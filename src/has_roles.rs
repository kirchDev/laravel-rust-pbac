use std::future::Future;

use laravel::db::{self, Condition, Values, col};
use laravel::model::Model;

use crate::cache;
use crate::config::PbacConfig;
use crate::context::{Context, Place, effective};
use crate::error::PbacError;
use crate::models::{Role, RoleRef, in_context, settings};
use crate::query;
use crate::target::Target;

/// Role assignment for any model. Every `#[model]` gets it through a blanket implementation:
/// `use laravel_pbac::HasRoles;`, then `user.assign_role("editor", Place::Global)`.
///
/// A role call works in one [`Place`]: among the global roles or among the roles of one context.
/// The role — a name, a key or a [`Role`] — is looked up there, so a role that belongs elsewhere
/// fails the call and nothing changes.
pub trait HasRoles: Model {
    /// Give the model `role`. Assigning a role it already has does nothing.
    fn assign_role(
        &self,
        role: impl Into<RoleRef>,
        place: impl Into<Place>,
    ) -> impl Future<Output = laravel::Result<()>> + Send {
        assign(Target::identity_of(self), role.into(), place.into())
    }

    /// Take `role` away from the model.
    fn remove_role(
        &self,
        role: impl Into<RoleRef>,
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
    /// untouched. An empty list takes away every role it has there.
    ///
    /// The change is all or nothing: a role the place doesn't have, or a failed write, leaves
    /// the model's roles as they were.
    fn sync_roles(
        &self,
        roles: impl IntoIterator<Item = impl Into<RoleRef>>,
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

fn assignment(actor: &Target, role: &Role, config: &PbacConfig) -> Values {
    Values::new()
        .set(
            &config.columns.role_pivot_key,
            role.id.bind(config.keys.primary),
        )
        .set("model_type", actor.morph().to_owned())
        .set(&config.columns.model_morph_key, actor.key())
}

fn assignment_condition(actor: &Target, role: &Role, config: &PbacConfig) -> Condition {
    col(config.columns.role_pivot_key.as_str()).eq(role.id.bind(config.keys.primary))
        & held_by(actor, config)
}

pub(crate) async fn assign(actor: Target, role: RoleRef, place: Place) -> laravel::Result<()> {
    let config = settings();
    let context = place.resolve()?;
    let role = Role::resolve_in(&role, context.as_ref(), &config).await?;
    db::table(config.tables.model_has_roles.as_str())
        .insert_or_ignore(assignment(&actor, &role, &config))
        .await?;
    cache::forget_cached();
    Ok(())
}

pub(crate) async fn remove(actor: Target, role: RoleRef, place: Place) -> laravel::Result<()> {
    let config = settings();
    let context = place.resolve()?;
    let role = Role::resolve_in(&role, context.as_ref(), &config).await?;
    db::table(config.tables.model_has_roles.as_str())
        .filter(assignment_condition(&actor, &role, &config))
        .delete()
        .await?;
    cache::forget_cached();
    Ok(())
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
    db::table(config.tables.model_has_roles.as_str())
        .filter(assignment_condition(&actor, &role, &config))
        .exists()
        .await
}

async fn sync(actor: Target, roles: Vec<RoleRef>, place: Place) -> laravel::Result<()> {
    let config = settings();
    let context = place.resolve()?;
    let changed =
        db::transaction(async |_| replace(&actor, &roles, context.as_ref(), &config).await).await;
    // A failed change may still have been seen by a check inside it.
    cache::forget_cached();
    changed
}

/// Make `roles` the roles `actor` has among the roles of `context`. Runs inside a transaction.
async fn replace(
    actor: &Target,
    roles: &[RoleRef],
    context: Option<&Context>,
    config: &PbacConfig,
) -> laravel::Result<()> {
    let mut wanted = Vec::with_capacity(roles.len());
    for role in roles {
        wanted.push(Role::resolve_in(role, context, config).await?);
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
            .insert_or_ignore(assignment(actor, role, config))
            .await?;
    }
    Ok(())
}

pub(crate) async fn roles(actor: Target) -> laravel::Result<Vec<Role>> {
    query::actor_role_list(&actor, &settings()).await
}
