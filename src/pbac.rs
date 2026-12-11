use std::any::Any;
use std::fmt::Display;

use laravel::model::Model;
use serde_json::json;

use crate::config::{LogOn, PbacConfig};
use crate::context::{Context, active_contexts, effective};
use crate::decision::{Decision, DecisionTrace};
use crate::has_roles;
use crate::models::Permission;
use crate::policy_store::PolicyStore;
use crate::query;
use crate::target::Target;
use crate::{access_policy, cache};

/// Decides whether access policies or roles grant an ability.
///
/// Laravel for Rust has no global gate to hook into, so an application asks it from a policy:
///
/// ```ignore
/// #[policy]
/// impl PostPolicy {
///     async fn update(user: &User, post: &Post) -> laravel::Result<Access> {
///         let pbac = laravel::resolve::<Pbac>().await?;
///         Ok(pbac.access(user, "posts.update", Some(Target::of(post))).await?
///             .unwrap_or_else(|| Access::deny("Not managed by PBAC.")))
///     }
/// }
/// ```
#[derive(Clone, Debug)]
pub struct Pbac {
    config: PbacConfig,
    redact_traces: bool,
}

impl Pbac {
    /// `production` decides whether traces are redacted when
    /// [`redact_traces`](PbacConfig::redact_traces) leaves it open.
    #[must_use]
    pub fn new(config: PbacConfig, production: bool) -> Self {
        let redact_traces = config.redact_traces.unwrap_or(production);
        Self {
            config,
            redact_traces,
        }
    }

    #[must_use]
    pub const fn config(&self) -> &PbacConfig {
        &self.config
    }

    /// Manage the policy entries evaluated by this authorizer.
    #[must_use]
    pub const fn policies(&self) -> PolicyStore<'_> {
        PolicyStore::new(&self.config)
    }

    /// Remove the model's assignments, the roles and policies it owns, and its assignment lock.
    /// The model may already be gone and its type need not be registered. The cleanup joins an
    /// existing transaction on the default database connection and can be repeated safely.
    ///
    /// # Errors
    /// Returns database errors and rolls back a failed cleanup.
    pub async fn cleanup_model(&self, morph: &str, key: impl Display) -> laravel::Result<()> {
        has_roles::cleanup_model(&Context::new(morph, key), &self.config).await
    }

    /// Decide whether `actor` may use `ability`, for every model or on `target`.
    ///
    /// Global roles always count. A role with a context counts while its context is active
    /// ([`with_contexts`](crate::with_contexts)) and, when `target` names its contexts
    /// ([`Target::in_contexts`]), is among those too.
    ///
    /// Policies run before roles. Returns `None` when no policy denies, no permission is named `ability`, and
    /// [`manage_existing_permissions_only`](PbacConfig::manage_existing_permissions_only) is on:
    /// PBAC doesn't manage that ability, so the caller's own rules decide.
    ///
    /// Inside [`cached`](crate::cached), policy entries and eligible role decisions are reused
    /// outside database transactions. Matching policy code runs on every check. Role decisions
    /// that match inherited assignments or eligible conditional grants are evaluated again.
    ///
    /// # Errors
    ///
    /// Fails when a permission lookup or role query in the fallback fails.
    pub async fn inspect<A: Model>(
        &self,
        actor: &A,
        ability: &str,
        target: Option<Target>,
    ) -> laravel::Result<Option<Decision>> {
        let identity = Target::of(actor);
        self.inspect_actor(Some((&identity, actor)), ability, target.as_ref())
            .await
    }

    /// Inspect a check with no signed-in actor. Entries for `guests` or `all` may decide it.
    /// # Errors
    /// Fails when the fallback permission lookup fails.
    pub async fn inspect_guest(
        &self,
        ability: &str,
        target: Option<Target>,
    ) -> laravel::Result<Option<Decision>> {
        self.inspect_actor(None, ability, target.as_ref()).await
    }

    async fn inspect_actor(
        &self,
        actor: Option<(&Target, &(dyn Any + Send + Sync))>,
        ability: &str,
        target: Option<&Target>,
    ) -> laravel::Result<Option<Decision>> {
        let identity = actor.map(|(identity, _)| identity);
        if let Some(decision) =
            access_policy::evaluate(&self.config, self.redact_traces, identity, ability, target)
                .await
        {
            self.log(identity, ability, &decision);
            return Ok(Some(decision));
        }
        let contexts = effective(target.and_then(Target::contexts));
        let key = cache_key(identity, ability, &contexts, target);
        if let Some(decision) = cache::decision(&key).await {
            return Ok(decision);
        }

        let (decision, cacheable) = self.decide(actor, ability, target, &contexts).await?;
        if cacheable {
            cache::remember_decision(key, decision.as_ref()).await;
        }
        if let Some(decision) = &decision {
            self.log(identity, ability, decision);
        }
        Ok(decision)
    }

    async fn decide(
        &self,
        actor: Option<(&Target, &(dyn Any + Send + Sync))>,
        ability: &str,
        target: Option<&Target>,
        contexts: &[Context],
    ) -> laravel::Result<(Option<Decision>, bool)> {
        let mut trace = DecisionTrace::new(self.redact_traces);

        let Some(permission) = Permission::find_by_name(ability).await? else {
            trace.add("permission_not_managed", json!({ "ability": ability }));
            return Ok((
                (!self.config.manage_existing_permissions_only)
                    .then(|| Decision::deny("pbac.permission_not_found", trace)),
                true,
            ));
        };

        let (grant, cacheable) = match actor {
            Some((identity, model)) => {
                query::granting_role(identity, model, &permission, target, contexts, &self.config)
                    .await?
            }
            None => (None, true),
        };
        if let Some(grant) = &grant {
            let role = &grant.item.role;
            let context = role.context.as_ref();
            let mut detail = json!({
                "role_id": role.id,
                "role": role.name,
                "context_type": context.map(Context::morph),
                "context_id": context.map(Context::id),
                "holder_type": grant.holder.morph,
                "holder_id": grant.holder.key,
            });
            if let Some(condition) = &grant.item.condition {
                detail["condition"] = json!(condition);
            }
            trace.add("role_permission_grant", detail);
        }
        trace.add(
            "role_permission_query",
            json!({ "allowed": grant.is_some(), "targeted": target.is_some() }),
        );

        let decision = if grant.is_some() {
            trace.add("role_permission_allowed", json!({}));
            Decision::allow("pbac.role_permission_allowed", trace)
        } else {
            trace.add("no_matching_role_permission", json!({}));
            Decision::deny("pbac.no_matching_role_permission", trace)
        };
        Ok((Some(decision), cacheable))
    }

    fn log(&self, actor: Option<&Target>, ability: &str, decision: &Decision) {
        if !self.config.log_decisions || (self.config.log_on == LogOn::Deny && decision.allowed()) {
            return;
        }
        let contexts = active_contexts()
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        tracing::info!(
            target: "pbac",
            allowed = decision.allowed(),
            reason = decision.reason(),
            ability,
            actor = %actor.map_or_else(|| "guest".to_owned(), ToString::to_string),
            contexts,
            trace = %decision.trace().formatted(),
            "pbac.decision"
        );
    }

    /// Whether `actor` may use `ability`. An ability PBAC doesn't manage is denied.
    ///
    /// # Errors
    ///
    /// Fails when a query fails.
    pub async fn allows<A: Model>(
        &self,
        actor: &A,
        ability: &str,
        target: Option<Target>,
    ) -> laravel::Result<bool> {
        Ok(self
            .inspect(actor, ability, target)
            .await?
            .is_some_and(|decision| decision.allowed()))
    }

    /// The decision as an [`Access`](laravel::auth::Access) for a policy, or `None` when PBAC
    /// doesn't manage `ability`.
    ///
    /// # Errors
    ///
    /// Fails when a query fails.
    pub async fn access<A: Model>(
        &self,
        actor: &A,
        ability: &str,
        target: Option<Target>,
    ) -> laravel::Result<Option<laravel::auth::Access>> {
        Ok(self
            .inspect(actor, ability, target)
            .await?
            .map(|decision| decision.access()))
    }

    /// Whether a guest may use `ability`. An unmanaged ability is denied.
    /// # Errors
    /// Fails when the fallback permission lookup fails.
    pub async fn allows_guest(
        &self,
        ability: &str,
        target: Option<Target>,
    ) -> laravel::Result<bool> {
        Ok(self
            .inspect_guest(ability, target)
            .await?
            .is_some_and(|decision| decision.allowed()))
    }

    /// The guest decision as a Laravel for Rust [`Access`](laravel::auth::Access).
    /// # Errors
    /// Fails when the fallback permission lookup fails.
    pub async fn access_guest(
        &self,
        ability: &str,
        target: Option<Target>,
    ) -> laravel::Result<Option<laravel::auth::Access>> {
        Ok(self
            .inspect_guest(ability, target)
            .await?
            .map(|decision| decision.access()))
    }
}

/// Everything a decision depends on. The contexts that count for the check are part of it, so a
/// decision made with one set is never reused with another.
fn cache_key(
    actor: Option<&Target>,
    ability: &str,
    contexts: &[Context],
    target: Option<&Target>,
) -> String {
    let contexts: Vec<[&str; 2]> = contexts
        .iter()
        .map(|context| [context.morph(), context.id()])
        .collect();
    json!([
        actor.map(|actor| [actor.morph(), actor.id()]),
        ability,
        contexts,
        target.map(|target| [target.morph(), target.id()]),
    ])
    .to_string()
}
