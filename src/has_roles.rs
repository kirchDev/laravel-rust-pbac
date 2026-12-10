use std::collections::HashSet;
use std::future::Future;

use laravel::db::{self, AnyTransaction, Condition, Expr, Values, col, sqlx::AssertSqlSafe};
use laravel::model::Model;
use sha2::{Digest, Sha256};

use crate::cache;
use crate::config::PbacConfig;
use crate::context::{Context, Place, effective};
use crate::error::PbacError;
use crate::key::Key;
use crate::migration::{mysql, placeholder, quote};
use crate::models::{Role, RoleRef, in_context, settings};
use crate::query;
use crate::target::Target;

/// A direct assignment, optionally inherited only by members with a role of the holder.
///
/// A name, key or [`Role`] used by itself is an unrestricted assignment.
#[derive(Clone, Debug)]
pub struct RoleAssignment {
    role: RoleRef,
    limit: Option<RoleRef>,
}

impl<T: Into<RoleRef>> From<T> for RoleAssignment {
    fn from(role: T) -> Self {
        Self {
            role: role.into(),
            limit: None,
        }
    }
}

impl RoleAssignment {
    /// Assign a role to the holder and allow inheritance by members with `member_role`.
    ///
    /// The member role must belong to the holder. A global role cannot have a limit.
    pub fn only_for(role: impl Into<RoleRef>, member_role: impl Into<RoleRef>) -> Self {
        Self {
            role: role.into(),
            limit: Some(member_role.into()),
        }
    }
}

/// Role assignment for any model. Every `#[model]` gets it through a blanket implementation:
/// `use laravel_pbac::HasRoles;`, then `user.assign_role("editor", Place::Global)`.
///
/// A role call works in one [`Place`]: among the global roles or among the roles of one context.
/// The role — a name, a key or a [`Role`] — is looked up there, so a role that belongs elsewhere
/// fails the call and nothing changes.
pub trait HasRoles: Model {
    /// Give the model `role`. Assigning the same role and limit again does nothing.
    fn assign_role(
        &self,
        role: impl Into<RoleAssignment>,
        place: impl Into<Place>,
    ) -> impl Future<Output = laravel::Result<()>> + Send {
        assign(Target::identity_of(self), role.into(), place.into())
    }

    /// Remove all assignments of `role`, or just its matching assignment when a limit is supplied.
    fn remove_role(
        &self,
        role: impl Into<RoleAssignment>,
        place: impl Into<Place>,
    ) -> impl Future<Output = laravel::Result<()>> + Send {
        remove(Target::identity_of(self), role.into(), place.into())
    }

    /// Whether the model has `role`. `false` as well when the place is left open while none or
    /// several contexts are active, and when the place has no such role.
    fn has_role(
        &self,
        role: impl Into<RoleRef>,
        place: impl Into<Place>,
    ) -> impl Future<Output = laravel::Result<bool>> + Send {
        has(Target::identity_of(self), role.into(), place.into())
    }

    /// Make `roles` the roles the model has in `place`, leaving the roles it has elsewhere
    /// untouched. The list replaces any limits on the existing assignments too.
    ///
    /// The change is all or nothing: a role the place doesn't have, or a failed write, leaves
    /// the model's roles as they were.
    fn sync_roles(
        &self,
        roles: impl IntoIterator<Item = impl Into<RoleAssignment>>,
        place: impl Into<Place>,
    ) -> impl Future<Output = laravel::Result<()>> + Send {
        let roles = roles.into_iter().map(Into::into).collect();
        sync(Target::identity_of(self), roles, place.into())
    }

    /// Every role assigned to the model, wherever it belongs, ordered by name.
    fn roles(&self) -> impl Future<Output = laravel::Result<Vec<Role>>> + Send {
        roles(Target::identity_of(self))
    }

    /// The names of the permissions the model's roles grant without a target or condition,
    /// counting the global roles and the roles of the active contexts.
    fn permission_names(&self) -> impl Future<Output = laravel::Result<Vec<String>>> + Send {
        let actor = Target::identity_of(self);
        async move { query::untargeted_permission_names(&actor, &effective(None), &settings()).await }
    }
}

impl<M: Model> HasRoles for M {}

fn held_by(actor: &Target, config: &PbacConfig) -> Condition {
    col("model_type").eq(actor.morph())
        & col(config.columns.model_morph_key.as_str()).eq(actor.key())
}

#[derive(PartialEq, Eq, Hash)]
struct Assignment {
    role: Key,
    limit: Option<Key>,
}

async fn resolve_assignment(
    actor: &Target,
    assignment: &RoleAssignment,
    context: Option<&Context>,
    config: &PbacConfig,
) -> laravel::Result<Assignment> {
    let role = Role::resolve_in(&assignment.role, context, config)
        .await?
        .id;
    let limit = match &assignment.limit {
        Some(limit) => {
            if context.is_none() {
                return Err(PbacError::GlobalRoleLimit.into());
            }
            if matches!(limit, RoleRef::Name(name) if name.is_empty()) {
                return Err(PbacError::EmptyRoleLimit.into());
            }
            let holder = Context::new(actor.morph(), actor.id());
            Some(Role::resolve_in(limit, Some(&holder), config).await?.id)
        }
        None => None,
    };
    Ok(Assignment { role, limit })
}

fn assignment_values(actor: &Target, assignment: &Assignment, config: &PbacConfig) -> Values {
    Values::new()
        .set(
            &config.columns.role_pivot_key,
            assignment.role.bind(config.keys.primary),
        )
        .set("model_type", actor.morph().to_owned())
        .set(&config.columns.model_morph_key, actor.key())
        .set(
            "only_for_role_id",
            Key::bind_option(assignment.limit.as_ref(), config.keys.primary),
        )
}

fn assignment_condition(actor: &Target, role: &Key, config: &PbacConfig) -> Condition {
    col(config.columns.role_pivot_key.as_str()).eq(role.bind(config.keys.primary))
        & held_by(actor, config)
}

pub(crate) async fn assign(
    actor: Target,
    role: RoleAssignment,
    place: Place,
) -> laravel::Result<()> {
    let config = settings();
    let context = place.resolve()?;
    let changed = db::transaction(async |tx| {
        lock_holder(tx, actor.morph(), actor.id(), &config).await?;
        let assignment = resolve_assignment(&actor, &role, context.as_ref(), &config).await?;
        let limit = match &assignment.limit {
            Some(limit) => col("only_for_role_id").eq(limit.bind(config.keys.primary)),
            None => col("only_for_role_id").is_null(),
        };
        let table = db::table(config.tables.model_has_roles.as_str());
        let existing = table
            .clone()
            .filter(assignment_condition(&actor, &assignment.role, &config) & limit);
        // MySQL's consistent read can predate our lock in an outer repeatable-read transaction.
        let existing = if mysql(tx.driver()) {
            existing.lock_for_update()
        } else {
            existing
        };
        if !existing.exists().await? {
            table
                .insert(assignment_values(&actor, &assignment, &config))
                .await?;
        }
        Ok(())
    })
    .await;
    cache::forget_cached();
    changed
}

pub(crate) async fn remove(
    actor: Target,
    role: RoleAssignment,
    place: Place,
) -> laravel::Result<()> {
    let config = settings();
    let context = place.resolve()?;
    let changed = db::transaction(async |tx| {
        lock_holder(tx, actor.morph(), actor.id(), &config).await?;
        let assignment = resolve_assignment(&actor, &role, context.as_ref(), &config).await?;
        db::table(config.tables.model_has_roles.as_str())
            .filter(assignment_condition(&actor, &assignment.role, &config))
            .filter(
                assignment
                    .limit
                    .map(|limit| col("only_for_role_id").eq(limit.bind(config.keys.primary))),
            )
            .delete()
            .await?;
        Ok(())
    })
    .await;
    cache::forget_cached();
    changed
}

async fn has(actor: Target, role: RoleRef, place: Place) -> laravel::Result<bool> {
    let config = settings();
    let Ok(context) = place.resolve() else {
        return Ok(false);
    };
    let role = match Role::resolve_in(&role, context.as_ref(), &config).await {
        Ok(role) => role,
        Err(error) if error.is::<PbacError>() => return Ok(false),
        Err(error) => return Err(error),
    };
    query::has_role(&actor, &role, &config).await
}

async fn sync(actor: Target, roles: Vec<RoleAssignment>, place: Place) -> laravel::Result<()> {
    let config = settings();
    let context = place.resolve()?;
    let changed = db::transaction(async |tx| {
        lock_holder(tx, actor.morph(), actor.id(), &config).await?;
        replace(&actor, &roles, context.as_ref(), &config).await
    })
    .await;
    cache::forget_cached();
    changed
}

async fn lock_holder(
    tx: &mut AnyTransaction<'_>,
    morph: &str,
    id: &str,
    config: &PbacConfig,
) -> laravel::Result<String> {
    let mut digest = Sha256::new();
    digest.update(morph);
    digest.update([0]);
    digest.update(id);
    let lock = hex::encode(digest.finalize());

    // Updating even an existing lock row serializes all changes to the holder's assignments.
    let driver = tx.driver();
    let table = quote(driver, &config.tables.assignment_locks);
    let parameter = placeholder(driver, 1);
    let conflict = if mysql(driver) {
        "ON DUPLICATE KEY UPDATE holder = holder"
    } else {
        "ON CONFLICT (holder) DO UPDATE SET holder = excluded.holder"
    };
    tx.query(AssertSqlSafe(format!(
        "INSERT INTO {table} (holder) VALUES ({parameter}) {conflict}"
    )))
    .bind(lock.as_str())
    .statement()
    .await?;
    Ok(lock)
}

/// Make `roles` the roles `actor` has among the roles of `context`. Runs inside a transaction.
async fn replace(
    actor: &Target,
    roles: &[RoleAssignment],
    context: Option<&Context>,
    config: &PbacConfig,
) -> laravel::Result<()> {
    let mut wanted = HashSet::with_capacity(roles.len());
    for role in roles {
        wanted.insert(resolve_assignment(actor, role, context, config).await?);
    }

    let of_place = db::table(config.tables.roles.as_str())
        .filter(in_context(&config.tables.roles, context))
        .select(["id"]);
    db::table(config.tables.model_has_roles.as_str())
        .filter(held_by(actor, config))
        .filter(col(config.columns.role_pivot_key.as_str()).is_in(of_place))
        .delete()
        .await?;
    for role in &wanted {
        db::table(config.tables.model_has_roles.as_str())
            .insert(assignment_values(actor, role, config))
            .await?;
    }
    Ok(())
}

pub(crate) async fn roles(actor: Target) -> laravel::Result<Vec<Role>> {
    query::actor_role_list(&actor, &settings()).await
}

pub(crate) async fn cleanup_model(identity: &Context, config: &PbacConfig) -> laravel::Result<()> {
    db::transaction(async |tx| {
        let lock = lock_holder(tx, identity.morph(), identity.id(), config).await?;
        let driver = tx.driver();
        let key = quote(driver, &config.columns.model_morph_key);
        // A context can have a different key type from the assignment column.
        let key = if mysql(driver) {
            format!("CAST(CAST({key} AS CHAR CHARACTER SET utf8mb4) AS BINARY)")
        } else {
            format!("CAST({key} AS TEXT)")
        };
        let tables = &config.tables;
        db::table(tables.model_has_roles.as_str())
            .filter(col("model_type").eq(identity.morph()))
            .filter(Expr::from(db::raw!(AssertSqlSafe(key))).eq(identity.id()))
            .delete()
            .await?;
        for table in [&tables.roles, &tables.policies] {
            db::table(table.as_str())
                .filter(in_context(table, Some(identity)))
                .delete()
                .await?;
        }
        db::table(tables.assignment_locks.as_str())
            .filter(col("holder").eq(lock))
            .delete()
            .await?;
        Ok(())
    })
    .await?;
    cache::forget_cached();
    Ok(())
}
