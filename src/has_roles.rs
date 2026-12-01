use std::future::Future;

use laravel::db::{self, Values, col};
use laravel::model::Model;

use crate::cache;
use crate::config::PbacConfig;
use crate::key::Key;
use crate::models::{Role, settings};
use crate::organisation::current_organisation;
use crate::query;
use crate::target::Target;

/// Role assignment for any model. Every `#[model]` gets it through a blanket implementation:
/// `use laravel_pbac::HasRoles;`, then `user.assign_role(&role)`.
pub trait HasRoles: Model {
    /// Give the model `role`. Assigning a role it already has does nothing.
    fn assign_role(&self, role: &Role) -> impl Future<Output = laravel::Result<()>> + Send {
        assign(Target::of(self), role.clone())
    }

    /// Take `role` away from the model.
    fn remove_role(&self, role: &Role) -> impl Future<Output = laravel::Result<()>> + Send {
        remove(Target::of(self), role.clone())
    }

    /// Whether the model has `role`.
    fn has_role(&self, role: &Role) -> impl Future<Output = laravel::Result<bool>> + Send {
        has(Target::of(self), role.clone())
    }

    /// Every role assigned to the model, in any organisation, ordered by name.
    fn roles(&self) -> impl Future<Output = laravel::Result<Vec<Role>>> + Send {
        roles(Target::of(self))
    }

    /// The names of the permissions the model's roles grant for every model, in the active
    /// organisation.
    fn permission_names(&self) -> impl Future<Output = laravel::Result<Vec<String>>> + Send {
        let actor = Target::of(self);
        async move { query::untargeted_permission_names(&actor, &settings()).await }
    }
}

impl<M: Model> HasRoles for M {}

fn assignment(actor: &Target, role: &Role, config: &PbacConfig) -> Values {
    Values::new()
        .set(
            &config.columns.role_pivot_key,
            role.id.bind(config.keys.primary),
        )
        .set("model_type", actor.morph().to_owned())
        .set(&config.columns.model_morph_key, actor.key())
}

fn assignment_condition(actor: &Target, role: &Role, config: &PbacConfig) -> db::Condition {
    col(config.columns.role_pivot_key.as_str()).eq(role.id.bind(config.keys.primary))
        & col("model_type").eq(actor.morph())
        & col(config.columns.model_morph_key.as_str()).eq(actor.key())
}

pub(crate) async fn assign(actor: Target, role: Role) -> laravel::Result<()> {
    let config = settings();
    db::table(config.tables.model_has_roles.as_str())
        .insert_or_ignore(assignment(&actor, &role, &config))
        .await?;
    cache::forget_cached();
    Ok(())
}

pub(crate) async fn remove(actor: Target, role: Role) -> laravel::Result<()> {
    let config = settings();
    db::table(config.tables.model_has_roles.as_str())
        .filter(assignment_condition(&actor, &role, &config))
        .delete()
        .await?;
    cache::forget_cached();
    Ok(())
}

async fn has(actor: Target, role: Role) -> laravel::Result<bool> {
    let config = settings();
    db::table(config.tables.model_has_roles.as_str())
        .filter(assignment_condition(&actor, &role, &config))
        .exists()
        .await
}

pub(crate) async fn roles(actor: Target) -> laravel::Result<Vec<Role>> {
    query::actor_role_list(&actor, &settings()).await
}

impl Role {
    /// Find the role named `name` in the active organisation.
    ///
    /// The lookup never falls back across scopes, so a forgotten organisation can't silently
    /// pick a global role of the same name: with organisations enabled, it fails outside
    /// [`with_organisation`](crate::with_organisation). [`Role::global`] finds a global role.
    ///
    /// # Errors
    ///
    /// Fails when no organisation is active while organisations are enabled, when no role
    /// matches, or when the query fails.
    pub async fn named(name: &str) -> laravel::Result<Self> {
        let organisation = if settings().organisation_enabled {
            Some(current_organisation().ok_or_else(|| {
                laravel::Error::from(anyhow::anyhow!(
                    "Refusing to resolve role [{name}]: no active organisation. Use Role::global for a \
                     global role, or run the call inside laravel_pbac::with_organisation."
                ))
            })?)
        } else {
            None
        };
        Self::find_by_name(name, organisation.clone())
            .await?
            .ok_or_else(|| not_found(name, organisation.as_ref()))
    }

    /// Find the global role named `name`.
    ///
    /// # Errors
    ///
    /// Fails when no global role has that name, or when the query fails.
    pub async fn global(name: &str) -> laravel::Result<Self> {
        Self::find_by_name(name, None)
            .await?
            .ok_or_else(|| not_found(name, None))
    }
}

fn not_found(name: &str, organisation: Option<&Key>) -> laravel::Error {
    let scope = organisation.map_or_else(|| "global".to_owned(), ToString::to_string);
    anyhow::anyhow!("Role [{name}] not found (organisation: {scope}).").into()
}
