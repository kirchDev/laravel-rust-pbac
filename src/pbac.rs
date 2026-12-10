use laravel::model::Model;
use serde_json::json;

use crate::cache;
use crate::config::{LogOn, PbacConfig};
use crate::context::{Context, active_contexts, effective};
use crate::decision::{Decision, DecisionTrace};
use crate::models::Permission;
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
    /// Global roles always count. A role with a context counts while its context is active
    /// ([`with_contexts`](crate::with_contexts)) and, when `target` names its contexts
    /// ([`Target::in_contexts`]), is among those too.
    ///
    /// Returns `None` when no permission is named `ability` and
    /// [`manage_existing_permissions_only`](PbacConfig::manage_existing_permissions_only) is on:
    /// PBAC doesn't manage that ability, so the caller's own rules decide.
    ///
    /// Inside [`cached`](crate::cached), repeated checks can reuse decisions based only on
    /// direct assignments and unconditional grants outside a database transaction.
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
        let identity = Target::identity_of(actor);
        let contexts = effective(target.as_ref().and_then(Target::contexts));
        let key = cache_key(&identity, ability, &contexts, target.as_ref());
        if let Some(decision) = cache::decision(&key).await {
            return Ok(decision);
        }

        let (decision, cacheable) = self
            .decide(actor, &identity, ability, target.as_ref(), &contexts)
            .await?;
        if cacheable {
            cache::remember_decision(key, decision.as_ref()).await;
        }
        if let Some(decision) = &decision {
            self.log(&identity, ability, decision);
        }
        Ok(decision)
    }

    async fn decide(
        &self,
        actor: &impl Model,
        identity: &Target,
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

        let (grant, cacheable) =
            query::granting_role(identity, actor, &permission, target, contexts, &self.config)
                .await?;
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

    fn log(&self, actor: &Target, ability: &str, decision: &Decision) {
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
            actor = %actor,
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
}

/// Everything a decision depends on. The contexts that count for the check are part of it, so a
/// decision made with one set is never reused with another.
fn cache_key(
    actor: &Target,
    ability: &str,
    contexts: &[Context],
    target: Option<&Target>,
) -> String {
    let contexts: Vec<[&str; 2]> = contexts
        .iter()
        .map(|context| [context.morph(), context.id()])
        .collect();
    json!([
        actor.morph(),
        actor.id(),
        ability,
        contexts,
        target.map(|target| [target.morph(), target.id()]),
    ])
    .to_string()
}
