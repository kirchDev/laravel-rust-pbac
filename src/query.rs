use std::any::Any;
use std::collections::{HashMap, HashSet};

use laravel::db::{self, AnyRow, Builder, Condition, FromRow, col, sqlx::AssertSqlSafe};

use crate::conditions::ConditionInput;
use crate::config::PbacConfig;
use crate::context::{Context, active_contexts};
use crate::holders::Holder;
use crate::migration::{mysql, quote};
use crate::models::{Permission, Role, in_context, role_columns};
use crate::target::Target;

fn aliased(table: &str, alias: &str) -> String {
    format!("{table} as {alias}")
}

fn joined_roles(config: &PbacConfig) -> Builder {
    let columns = &config.columns;
    db::table(aliased(&config.tables.model_has_roles, "model_roles")).join(
        aliased(&config.tables.roles, "roles"),
        col(format!("model_roles.{}", columns.role_pivot_key)).eq(col("roles.id")),
    )
}

fn assigned_to(alias: &str, actor: &Target, config: &PbacConfig) -> Condition {
    col(format!("{alias}.model_type")).eq(actor.morph())
        & col(format!("{alias}.{}", config.columns.model_morph_key)).eq(actor.key())
}

fn direct_memberships(actor: &Target, config: &PbacConfig) -> laravel::Result<Builder> {
    let columns = &config.columns;
    let member_role = col(format!("members.{}", columns.role_pivot_key));
    let driver = db::default_connection()?.driver();
    let holder_key = quote(driver, &columns.model_morph_key);

    // A context stores its key as text even when the assignment stores an integer or UUID.
    let same_key = if mysql(driver) {
        format!(
            "CAST(membership_roles.context_id AS BINARY) = \
             CAST(CAST(model_roles.{holder_key} AS CHAR CHARACTER SET utf8mb4) AS BINARY)"
        )
    } else {
        format!("membership_roles.context_id = CAST(model_roles.{holder_key} AS TEXT)")
    };
    Ok(
        db::table(aliased(&config.tables.model_has_roles, "members"))
            .join(
                aliased(&config.tables.roles, "membership_roles"),
                member_role.clone().eq(col("membership_roles.id")),
            )
            .filter(assigned_to("members", actor, config))
            .filter(col("membership_roles.context_type").eq(col("model_roles.model_type")))
            .filter(db::raw!(AssertSqlSafe(same_key)))
            .filter(
                col("model_roles.only_for_role_id").is_null()
                    | col("model_roles.only_for_role_id").eq(member_role),
            ),
    )
}

/// The holder's own assignments and one hop through direct memberships.
fn actor_roles(
    actor: &Target,
    contexts: &[Context],
    config: &PbacConfig,
) -> laravel::Result<Builder> {
    let direct = assigned_to("model_roles", actor, config);
    let mut counting = in_context("roles", None);
    let holders = if contexts.is_empty() {
        direct
    } else {
        for context in contexts {
            counting |= in_context("roles", Some(context));
        }
        direct
            | (col("roles.context_type").is_not_null()
                & db::exists(direct_memberships(actor, config)?))
    };
    Ok(joined_roles(config).filter(counting & holders))
}

fn actor_grants(
    actor: &Target,
    contexts: &[Context],
    config: &PbacConfig,
) -> laravel::Result<Builder> {
    Ok(actor_roles(actor, contexts, config)?.join(
        aliased(&config.tables.role_has_permissions, "role_permissions"),
        col("roles.id").eq(col(format!(
            "role_permissions.{}",
            config.columns.role_pivot_key
        ))),
    ))
}

fn untargeted(config: &PbacConfig) -> Condition {
    col("role_permissions.target_type").is_null()
        & col(format!(
            "role_permissions.{}",
            config.columns.target_morph_key
        ))
        .is_null()
}

pub(crate) struct Assignment<T> {
    pub item: T,
    pub holder: Holder,
}

impl<T: FromRow> FromRow for Assignment<T> {
    fn from_row(row: &AnyRow) -> laravel::Result<Self> {
        Ok(Self {
            item: T::from_row(row)?,
            holder: Holder {
                morph: row.try_get("holder_type")?,
                key: row.try_get("holder_id")?,
            },
        })
    }
}

pub(crate) struct Grant {
    pub role: Role,
    pub condition: Option<String>,
}

impl FromRow for Grant {
    fn from_row(row: &AnyRow) -> laravel::Result<Self> {
        Ok(Self {
            role: Role::from_row(row)?,
            condition: row.try_get("condition")?,
        })
    }
}

/// Keep direct assignments and those still backed by a live holder. Even a dead holder makes
/// the outcome uncacheable, since that model can be restored without any PBAC write.
async fn live_assignments<T: FromRow + Send + 'static>(
    query: Builder,
    actor: &Target,
    config: &PbacConfig,
) -> laravel::Result<(Vec<Assignment<T>>, bool)> {
    let rows = query
        .add_select([
            col("model_roles.model_type").alias("holder_type"),
            col(format!("model_roles.{}", config.columns.model_morph_key)).alias("holder_id"),
        ])
        .get::<Assignment<T>>()
        .await?;
    let mut live = Vec::new();
    let mut checked = HashMap::new();
    for row in rows {
        if row.holder.morph == actor.morph() && row.holder.key.to_string() == actor.id() {
            live.push(row);
            continue;
        }
        let is_live = match checked.get(&row.holder) {
            Some(&is_live) => is_live,
            None => {
                let found = config
                    .holder_models
                    .is_live(&row.holder, config.keys.model_morph)
                    .await?;
                checked.insert(row.holder.clone(), found);
                found
            }
        };
        if is_live {
            live.push(row);
        }
    }
    Ok((live, checked.is_empty()))
}

/// A conditional candidate can affect later checks with the same cache key, even if an
/// unconditional grant allows this check.
pub(crate) async fn granting_role(
    actor: &Target,
    model: &(dyn Any + Send + Sync),
    permission: &Permission,
    target: Option<&Target>,
    contexts: &[Context],
    config: &PbacConfig,
) -> laravel::Result<(Option<Assignment<Grant>>, bool)> {
    let matching = match target {
        None => untargeted(config),
        Some(target) => {
            untargeted(config)
                | (col("role_permissions.target_type").eq(target.morph())
                    & col(format!(
                        "role_permissions.{}",
                        config.columns.target_morph_key
                    ))
                    .eq(target.key()))
        }
    };

    let query = actor_grants(actor, contexts, config)?
        .filter(
            col(format!(
                "role_permissions.{}",
                config.columns.permission_pivot_key
            ))
            .eq(permission.id.bind(config.keys.primary)),
        )
        .filter(matching)
        .select(role_columns("roles"))
        .add_select(["role_permissions.condition"])
        .order_by("roles.id");
    let (grants, direct_only) = live_assignments::<Grant>(query, actor, config).await?;
    let has_condition = grants.iter().any(|grant| grant.item.condition.is_some());
    let cacheable = direct_only && !has_condition;
    let record = target.and_then(Target::model);
    let active = if has_condition && record.is_some() {
        active_contexts()
    } else {
        Vec::new()
    };
    for grant in grants {
        if let Some(name) = grant.item.condition.as_deref() {
            let (Some(record), Some(condition)) = (record, config.conditions.get(name)) else {
                continue;
            };
            let input = ConditionInput {
                actor: model,
                permission,
                contexts: &active,
                record,
            };
            if !matches!(condition(input).await, Ok(true)) {
                continue;
            }
        }
        return Ok((Some(grant), cacheable));
    }
    Ok((None, cacheable))
}

pub(crate) async fn has_role(
    actor: &Target,
    role: &Role,
    config: &PbacConfig,
) -> laravel::Result<bool> {
    let query = actor_roles(actor, role.context.as_slice(), config)?
        .filter(col("roles.id").eq(role.id.bind(config.keys.primary)))
        .select(role_columns("roles"));
    let (roles, _) = live_assignments::<Role>(query, actor, config).await?;
    Ok(!roles.is_empty())
}

/// The names of the permissions the actor's roles grant for every model in these contexts.
pub(crate) async fn untargeted_permission_names(
    actor: &Target,
    contexts: &[Context],
    config: &PbacConfig,
) -> laravel::Result<Vec<String>> {
    let query = actor_grants(actor, contexts, config)?
        .join(
            aliased(&config.tables.permissions, "permissions"),
            col(format!(
                "role_permissions.{}",
                config.columns.permission_pivot_key
            ))
            .eq(col("permissions.id")),
        )
        .filter(untargeted(config))
        .filter(col("role_permissions.condition").is_null())
        .filter(col("permissions.name").ne(""))
        .select(["permissions.id", "permissions.name"])
        .distinct()
        .order_by("permissions.name");
    let (permissions, _) = live_assignments::<Permission>(query, actor, config).await?;
    let mut seen = HashSet::new();
    Ok(permissions
        .into_iter()
        .map(|permission| permission.item.name)
        .filter(|name| seen.insert(name.clone()))
        .collect())
}

/// Every role assigned to the actor, wherever it belongs, ordered by name and then by key.
pub(crate) async fn actor_role_list(
    actor: &Target,
    config: &PbacConfig,
) -> laravel::Result<Vec<Role>> {
    joined_roles(config)
        .filter(assigned_to("model_roles", actor, config))
        .select(role_columns("roles"))
        .distinct()
        .order_by("roles.name")
        .order_by("roles.id")
        .get()
        .await
}
