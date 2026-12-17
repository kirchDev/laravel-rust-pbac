use std::any::Any;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use laravel::db::{
    self, AssertSqlSafe, Builder, Condition, Connection, Driver, Expr, FromRow, Row, Value, col,
};

use crate::conditions::ConditionInput;
use crate::config::PbacConfig;
use crate::context::{Context, active_contexts};
use crate::holders::Holder;
use crate::key::morph_key;
use crate::migration::{mysql, quote};
use crate::models::{Permission, Role, role_columns};
use crate::target::Target;

// Leave room for the actor, permission, and target bindings in SQLite.
pub(crate) const BINDING_BUDGET: usize = 900;

fn aliased(table: &str, alias: &str) -> String {
    format!("{table} as {alias}")
}

pub(crate) fn text_key(driver: Driver, alias: &str, key: &str) -> String {
    let key = quote(driver, key);
    if mysql(driver) {
        format!("CAST({alias}.{key} AS CHAR CHARACTER SET utf8mb4)")
    } else {
        format!("CAST({alias}.{key} AS TEXT)")
    }
}

fn joined_roles(connection: &Connection, config: &PbacConfig) -> Builder {
    let columns = &config.columns;
    connection
        .table(aliased(&config.tables.model_has_roles, "model_roles"))
        .use_write_connection()
        .join(
            aliased(&config.tables.roles, "roles"),
            col(format!("model_roles.{}", columns.role_pivot_key)).eq(col("roles.id")),
        )
}

fn assigned_to(
    alias: &str,
    actor: &Target,
    key: &Value<'static>,
    config: &PbacConfig,
) -> Condition {
    col(format!("{alias}.model_type")).eq(actor.morph())
        & col(format!("{alias}.{}", config.columns.model_morph_key)).eq(key.clone())
}

fn actor_key(
    connection: &Connection,
    actor: &Target,
    config: &PbacConfig,
) -> Option<Value<'static>> {
    if !actor.matches_connection(connection) {
        return None;
    }
    actor.morph_key(config.keys.model_morph, connection.driver())
}

fn actor_roles(
    connection: &Connection,
    actor: &Target,
    key: &Value<'static>,
    inherited: bool,
    config: &PbacConfig,
) -> Builder {
    let query = joined_roles(connection, config);
    let direct = assigned_to("model_roles", actor, key, config);
    let types = config.holder_models.morphs(connection);
    if !inherited || types.is_empty() {
        return query.filter(direct);
    }

    let member_role = col(format!("members.{}", config.columns.role_pivot_key));
    let driver = connection.driver();
    let holder_key = text_key(driver, "model_roles", &config.columns.model_morph_key);
    // Membership scopes store keys as text, even when the assignment column has a native type.
    let same_key = if mysql(driver) {
        format!("CAST(membership_roles.context_id AS BINARY) = CAST({holder_key} AS BINARY)")
    } else {
        format!("membership_roles.context_id = {holder_key}")
    };
    let memberships = connection
        .table(aliased(&config.tables.model_has_roles, "members"))
        .join(
            aliased(&config.tables.roles, "membership_roles"),
            member_role.clone().eq(col("membership_roles.id")),
        )
        .filter(assigned_to("members", actor, key, config))
        .filter(col("membership_roles.context_type").eq(col("model_roles.model_type")))
        .filter(db::raw!(AssertSqlSafe(same_key)))
        .filter(
            col("model_roles.only_for_role_id").is_null()
                | col("model_roles.only_for_role_id").eq(member_role),
        );
    query.filter(
        direct
            | (col("roles.context_type").is_not_null()
                & col("model_roles.model_type").is_in(types)
                & db::exists(memberships)),
    )
}

fn actor_grants(query: Builder, config: &PbacConfig) -> Builder {
    query.join(
        aliased(&config.tables.role_has_permissions, "role_permissions"),
        col("roles.id").eq(col(format!(
            "role_permissions.{}",
            config.columns.role_pivot_key
        ))),
    )
}

fn target_column(config: &PbacConfig) -> Expr {
    col(format!(
        "role_permissions.{}",
        config.columns.target_morph_key
    ))
}

fn untargeted(config: &PbacConfig) -> Condition {
    col("role_permissions.target_type").is_null() & target_column(config).is_null()
}

fn scoped(query: Builder, contexts: Option<&[Context]>) -> Vec<Builder> {
    let Some(contexts) = contexts else {
        return vec![query.filter(
            global_scope()
                | (col("roles.context_type").is_not_null() & col("roles.context_id").is_not_null()),
        )];
    };

    let mut queries = Vec::new();
    let mut groups = BTreeMap::<&str, Vec<&str>>::new();
    let mut bindings = 0;
    for context in contexts {
        let cost = if groups.contains_key(context.morph()) {
            1
        } else {
            2
        };
        if bindings + cost > BINDING_BUDGET {
            queries.push(
                query
                    .clone()
                    .filter(scope_filter(&groups, queries.is_empty())),
            );
            groups.clear();
            bindings = 0;
        }
        bindings += if groups.contains_key(context.morph()) {
            1
        } else {
            2
        };
        groups
            .entry(context.morph())
            .or_default()
            .push(context.id());
    }
    queries.push(query.filter(scope_filter(&groups, queries.is_empty())));
    queries
}

fn global_scope() -> Condition {
    col("roles.context_type").is_null() & col("roles.context_id").is_null()
}

fn scope_filter(groups: &BTreeMap<&str, Vec<&str>>, global: bool) -> Condition {
    let mut filters = groups.iter().map(|(morph, ids)| {
        col("roles.context_type").eq(*morph) & col("roles.context_id").is_in(ids.clone())
    });
    let first = if global {
        global_scope()
    } else {
        filters.next().expect("nonempty context chunk")
    };
    filters.fold(first, |scope, filter| scope | filter)
}

pub(crate) struct Assignment<T> {
    pub item: T,
    pub holder: Holder,
}

impl<T: FromRow> FromRow for Assignment<T> {
    fn from_row(row: &Row) -> laravel::Result<Self> {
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
    pub target: Option<Context>,
    target_valid: bool,
}

impl FromRow for Grant {
    fn from_row(row: &Row) -> laravel::Result<Self> {
        let morph: Option<String> = row.try_get("target_type")?;
        let key: Option<String> = row.try_get("grant_target_id")?;
        Ok(Self {
            role: Role::from_row(row)?,
            condition: row.try_get("condition")?,
            target_valid: morph.is_some() == key.is_some(),
            target: morph.zip(key).map(|(morph, key)| Context::new(morph, key)),
        })
    }
}

async fn live_assignments<T: FromRow + Send + 'static>(
    connection: &Connection,
    query: Builder,
    actor: &Target,
    contexts: Option<&[Context]>,
    config: &PbacConfig,
) -> laravel::Result<(Vec<Assignment<T>>, bool)> {
    let holder_key = text_key(
        connection.driver(),
        "model_roles",
        &config.columns.model_morph_key,
    );
    let query = query
        .add_select([col("model_roles.model_type").alias("holder_type")])
        .add_select([db::raw!(AssertSqlSafe(format!(
            "{holder_key} AS holder_id"
        )))]);
    let mut rows = Vec::new();
    for query in scoped(query, contexts) {
        rows.extend(query.get::<Assignment<T>>().await?);
    }
    let valid = |holder: &Holder| {
        morph_key(&holder.key, config.keys.model_morph, connection.driver()).is_some()
    };
    let direct = |holder: &Holder| holder.morph == actor.morph() && holder.key == actor.id();
    let inherited: HashSet<_> = rows
        .iter()
        .map(|row| &row.holder)
        .filter(|holder| !direct(holder) && valid(holder))
        .cloned()
        .collect();
    // Inherited decisions can change after a holder is quietly deleted or restored.
    let direct_only = inherited.is_empty();
    let live = config
        .holder_models
        .live(connection, &inherited, config.keys.model_morph)
        .await?;
    rows.retain(|row| direct(&row.holder) || live.contains(&row.holder));
    Ok((rows, direct_only))
}

pub(crate) struct Grants {
    pub rows: Vec<Assignment<Grant>>,
    direct_only: bool,
    broad: Vec<usize>,
    targeted: HashMap<Context, Vec<usize>>,
}

impl Grants {
    fn new(rows: Vec<Assignment<Grant>>, direct_only: bool) -> Self {
        let mut broad = Vec::new();
        let mut targeted = HashMap::<_, Vec<_>>::new();
        for (index, row) in rows.iter().enumerate() {
            if let Some(target) = &row.item.target {
                targeted.entry(target.clone()).or_default().push(index);
            } else {
                broad.push(index);
            }
        }
        Self {
            rows,
            direct_only,
            broad,
            targeted,
        }
    }

    pub(crate) async fn matching(
        &self,
        model: &(dyn Any + Send + Sync),
        permission: &Permission,
        target: Option<&Target>,
        contexts: &[Context],
        config: &PbacConfig,
    ) -> (Option<&Assignment<Grant>>, bool) {
        let targeted = target
            .and_then(Target::identity)
            .and_then(|(morph, key)| self.targeted.get(&Context::new(morph, key)));
        let mut candidates = self.broad.clone();
        if let Some(targeted) = targeted {
            candidates.extend(targeted);
            candidates.sort_unstable();
        }
        let candidates = candidates
            .into_iter()
            .map(|index| &self.rows[index])
            .filter(|row| {
                row.item
                    .role
                    .context
                    .as_ref()
                    .is_none_or(|context| contexts.binary_search(context).is_ok())
            });
        let has_condition = candidates
            .clone()
            .any(|grant| grant.item.condition.is_some());
        let cacheable = self.direct_only && !has_condition;
        let record = target.and_then(Target::model);
        let active = if has_condition && record.is_some() {
            active_contexts()
        } else {
            Vec::new()
        };
        for grant in candidates {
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
            return (Some(grant), cacheable);
        }
        (None, cacheable)
    }
}

/// A single-record check adds the target filter in SQL. A batch or discovery loads all targets.
pub(crate) async fn grants_for(
    connection: &Connection,
    actor: &Target,
    permission: &Permission,
    contexts: Option<&[Context]>,
    record: Option<Option<&Target>>,
    config: &PbacConfig,
) -> laravel::Result<Grants> {
    let Some(key) = actor_key(connection, actor, config) else {
        return Ok(Grants::new(Vec::new(), true));
    };
    let inherited = contexts.is_none_or(|scopes| !scopes.is_empty());
    let driver = connection.driver();
    let Some(permission_key) = morph_key(&permission.id.to_string(), config.keys.primary, driver)
    else {
        return Ok(Grants::new(Vec::new(), true));
    };
    let target_key = text_key(driver, "role_permissions", &config.columns.target_morph_key);
    let mut query = actor_grants(
        actor_roles(connection, actor, &key, inherited, config),
        config,
    )
    .filter(
        col(format!(
            "role_permissions.{}",
            config.columns.permission_pivot_key
        ))
        .eq(permission_key),
    )
    .select(role_columns("roles"))
    .add_select(["role_permissions.condition", "role_permissions.target_type"])
    .add_select([db::raw!(AssertSqlSafe(format!(
        "{target_key} AS grant_target_id"
    )))]);
    if let Some(record) = record {
        let mut matching = untargeted(config);
        if let Some(target) = record
            && let Some(key) = target.morph_key(config.keys.target_morph, driver)
        {
            matching |= col("role_permissions.target_type").eq(target.morph())
                & target_column(config).eq(key);
        }
        query = query.filter(matching);
    }
    let (mut rows, direct_only) =
        live_assignments::<Grant>(connection, query, actor, contexts, config).await?;
    rows.retain(|row| {
        row.item.target_valid
            && row.item.target.as_ref().is_none_or(|target| {
                morph_key(target.id(), config.keys.target_morph, driver).is_some()
            })
    });
    rows.sort_by(
        |left, right| match (&left.item.role.id, &right.item.role.id) {
            (crate::Key::Int(left), crate::Key::Int(right)) => left.cmp(right),
            (left, right) => left.to_string().cmp(&right.to_string()),
        },
    );
    Ok(Grants::new(rows, direct_only))
}

pub(crate) async fn has_role(
    actor: &Target,
    role: &Role,
    config: &PbacConfig,
) -> laravel::Result<bool> {
    let connection = config.connection()?;
    let Some(key) = actor_key(&connection, actor, config) else {
        return Ok(false);
    };
    let Some(role_key) = morph_key(
        &role.id.to_string(),
        config.keys.primary,
        connection.driver(),
    ) else {
        return Ok(false);
    };
    let query = actor_roles(&connection, actor, &key, role.context.is_some(), config)
        .filter(col("roles.id").eq(role_key))
        .select(role_columns("roles"));
    let (roles, _) = live_assignments::<Role>(
        &connection,
        query,
        actor,
        Some(role.context.as_slice()),
        config,
    )
    .await?;
    Ok(!roles.is_empty())
}

pub(crate) async fn untargeted_permission_names(
    actor: &Target,
    contexts: &[Context],
    config: &PbacConfig,
) -> laravel::Result<Vec<String>> {
    let connection = config.connection()?;
    let Some(key) = actor_key(&connection, actor, config) else {
        return Ok(Vec::new());
    };
    let query = actor_grants(
        actor_roles(&connection, actor, &key, !contexts.is_empty(), config),
        config,
    )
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
    .select(["permissions.id", "permissions.name"])
    .distinct();
    let (permissions, _) =
        live_assignments::<Permission>(&connection, query, actor, Some(contexts), config).await?;
    let names: BTreeSet<_> = permissions
        .into_iter()
        .map(|permission| permission.item.name)
        .filter(|name| !name.is_empty())
        .collect();
    Ok(names.into_iter().collect())
}

pub(crate) async fn role_contexts(
    actor: &Target,
    morph: &str,
    config: &PbacConfig,
) -> laravel::Result<Vec<Context>> {
    let connection = config.connection()?;
    let Some(key) = actor_key(&connection, actor, config) else {
        return Ok(Vec::new());
    };
    let query = actor_roles(&connection, actor, &key, true, config)
        .filter(col("roles.context_type").eq(morph))
        .select(role_columns("roles"))
        .distinct();
    let (rows, _) = live_assignments::<Role>(&connection, query, actor, None, config).await?;
    let contexts: BTreeSet<_> = rows
        .into_iter()
        .filter_map(|row| row.item.context)
        .filter(|context| context.morph() == morph)
        .collect();
    Ok(contexts.into_iter().collect())
}

pub(crate) async fn actor_role_list(
    actor: &Target,
    config: &PbacConfig,
) -> laravel::Result<Vec<Role>> {
    let connection = config.connection()?;
    let Some(key) = actor_key(&connection, actor, config) else {
        return Ok(Vec::new());
    };
    let roles = joined_roles(&connection, config)
        .filter(assigned_to("model_roles", actor, &key, config))
        .select(role_columns("roles"))
        .distinct()
        .order_by("roles.name")
        .order_by("roles.id")
        .get::<Role>()
        .await?;
    Ok(roles
        .into_iter()
        .map(|role| role.on_connection(&connection))
        .collect())
}
