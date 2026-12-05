use laravel::model::Model;
use serde_json::json;

use crate::cache;
use crate::config::{LogOn, PbacConfig};
use crate::decision::{Decision, DecisionTrace};
use crate::models::Permission;
use crate::organisation::current_organisation;
use crate::query;
use crate::target::Target;

/// The authorizer: decides whether an actor's roles grant an ability.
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

    /// Decide whether `actor` may use `ability`, for every model or on `target`.
    ///
    /// Returns `None` when no permission is named `ability` and
    /// [`manage_existing_permissions_only`](PbacConfig::manage_existing_permissions_only) is on:
    /// PBAC doesn't manage that ability, so the caller's own rules decide.
    ///
    /// Inside [`cached`](crate::cached) — every request, through the provider's middleware — a
    /// repeated check is answered from memory.
    ///
    /// # Errors
    ///
    /// Fails when a query fails.
    pub async fn inspect<A: Model>(
        &self,
        actor: &A,
        ability: &str,
        target: Option<Target>,
    ) -> laravel::Result<Option<Decision>> {
        let actor = Target::of(actor);
        let key = cache_key(&actor, ability, target.as_ref());
        if let Some(decision) = cache::decision(&key) {
            return Ok(decision);
        }

        let decision = self.decide(&actor, ability, target.as_ref()).await?;
        cache::remember_decision(key, decision.as_ref());
        if let Some(decision) = &decision {
            self.log(&actor, ability, decision);
        }
        Ok(decision)
    }

    async fn decide(
        &self,
        actor: &Target,
        ability: &str,
        target: Option<&Target>,
    ) -> laravel::Result<Option<Decision>> {
        let mut trace = DecisionTrace::new(self.redact_traces);

        let Some(permission) = Permission::find_by_name(ability).await? else {
            trace.add("permission_not_managed", json!({ "ability": ability }));
            return Ok((!self.config.manage_existing_permissions_only)
                .then(|| Decision::deny("pbac.permission_not_found", trace)));
        };

        let allowed =
            query::actor_has_permission(actor, &permission.id, target, &self.config).await?;
        trace.add(
            "role_permission_query",
            json!({ "allowed": allowed, "targeted": target.is_some() }),
        );

        Ok(Some(if allowed {
            trace.add("role_permission_allowed", json!({}));
            Decision::allow("pbac.role_permission_allowed", trace)
        } else {
            trace.add("no_matching_role_permission", json!({}));
            Decision::deny("pbac.no_matching_role_permission", trace)
        }))
    }

    fn log(&self, actor: &Target, ability: &str, decision: &Decision) {
        if !self.config.log_decisions || (self.config.log_on == LogOn::Deny && decision.allowed()) {
            return;
        }
        let organisation = current_organisation().map(|organisation| organisation.to_string());
        tracing::info!(
            target: "pbac",
            allowed = decision.allowed(),
            reason = decision.reason(),
            ability,
            actor = %actor,
            organisation = organisation.as_deref(),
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
}

/// Everything a decision depends on. The organisation is part of it, so a decision made in one
/// organisation is never reused in another.
fn cache_key(actor: &Target, ability: &str, target: Option<&Target>) -> String {
    let organisation =
        current_organisation().map_or_else(String::new, |organisation| organisation.to_string());
    let target = target.map_or_else(String::new, ToString::to_string);
    format!("{actor}\u{0}{ability}\u{0}{organisation}\u{0}{target}")
}
