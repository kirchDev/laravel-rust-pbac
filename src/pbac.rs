use std::any::Any;
use std::collections::BTreeSet;
use std::fmt::Display;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use laravel::db::{self, Connection, col};
use laravel::model::Model;
use serde_json::json;

use crate::actor::{ActorSnapshot, HasPbacActor};
use crate::config::{KeyType, LogOn, PbacConfig};
use crate::context::{Context, active_contexts, effective_for};
use crate::decision::{Decision, DecisionTrace};
use crate::discovery::{PermissionCandidates, TargetCandidate};
use crate::error::PbacError;
use crate::has_roles;
use crate::models::Permission;
use crate::policy_store::{self, PolicyStore, StoredPolicy};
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
    cache_namespace: u64,
}

impl Pbac {
    /// `production` decides whether traces are redacted when
    /// [`redact_traces`](PbacConfig::redact_traces) leaves it open.
    #[must_use]
    pub fn new(config: PbacConfig, production: bool) -> Self {
        let redact_traces = config.redact_traces.unwrap_or(production);
        static NEXT_NAMESPACE: AtomicU64 = AtomicU64::new(0);
        Self {
            config,
            redact_traces,
            cache_namespace: NEXT_NAMESPACE.fetch_add(1, Ordering::Relaxed),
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
    /// existing transaction on the PBAC connection and can be repeated safely.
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
        self.inspect_actor(Actor::Model(&identity, actor), ability, target.as_ref())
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
        self.inspect_actor(Actor::Guest, ability, target.as_ref())
            .await
    }

    /// Inspect as an actor captured before subsequent model edits.
    /// # Errors
    /// Fails when the role or fallback permission query fails.
    pub async fn inspect_snapshot(
        &self,
        actor: &ActorSnapshot,
        ability: &str,
        target: Option<Target>,
    ) -> laravel::Result<Option<Decision>> {
        let actor = &actor.0;
        let model = actor.model().expect("an actor snapshot includes its model");
        self.inspect_actor(Actor::Model(actor, model), ability, target.as_ref())
            .await
    }

    /// Inspect as the model selected by the login's actor resolver.
    /// # Errors
    /// Fails when the role or fallback permission query fails.
    pub async fn inspect_login<L: HasPbacActor>(
        &self,
        login: &L,
        ability: &str,
        target: Option<Target>,
    ) -> laravel::Result<Option<Decision>> {
        match resolve_login(login).await {
            Ok(actor) => self.inspect(&actor, ability, target).await,
            Err(_) => {
                let identity = Target::of(login);
                self.inspect_actor(Actor::Unresolved(&identity), ability, target.as_ref())
                    .await
            }
        }
    }

    /// Inspect a batch in input order. Each record gets its own policy and condition evaluation.
    /// # Errors
    /// Fails when the role or fallback permission query fails.
    pub async fn inspect_many<A: Model>(
        &self,
        actor: &A,
        ability: &str,
        targets: impl IntoIterator<Item = Target>,
    ) -> laravel::Result<Vec<Option<Decision>>> {
        let identity = Target::of(actor);
        self.inspect_batch(Actor::Model(&identity, actor), ability, targets.into_iter())
            .await
    }

    /// Inspect a batch with no signed-in actor.
    /// # Errors
    /// Fails when the fallback permission query fails.
    pub async fn inspect_many_guest(
        &self,
        ability: &str,
        targets: impl IntoIterator<Item = Target>,
    ) -> laravel::Result<Vec<Option<Decision>>> {
        self.inspect_batch(Actor::Guest, ability, targets.into_iter())
            .await
    }

    /// Inspect a batch using a captured actor identity and model.
    /// # Errors
    /// Fails when the role or fallback permission query fails.
    pub async fn inspect_many_snapshot(
        &self,
        actor: &ActorSnapshot,
        ability: &str,
        targets: impl IntoIterator<Item = Target>,
    ) -> laravel::Result<Vec<Option<Decision>>> {
        let actor = &actor.0;
        let model = actor.model().expect("an actor snapshot includes its model");
        self.inspect_batch(Actor::Model(actor, model), ability, targets.into_iter())
            .await
    }

    /// Resolve the login once and inspect the batch in input order.
    /// # Errors
    /// Fails when the role or fallback permission query fails.
    pub async fn inspect_many_login<L: HasPbacActor>(
        &self,
        login: &L,
        ability: &str,
        targets: impl IntoIterator<Item = Target>,
    ) -> laravel::Result<Vec<Option<Decision>>> {
        let mut targets = targets.into_iter().peekable();
        if targets.peek().is_none() {
            return Ok(Vec::new());
        }
        match resolve_login(login).await {
            Ok(actor) => self.inspect_many(&actor, ability, targets).await,
            Err(_) => {
                let identity = Target::of(login);
                self.inspect_batch(Actor::Unresolved(&identity), ability, targets)
                    .await
            }
        }
    }

    async fn inspect_actor(
        &self,
        actor: Actor<'_>,
        ability: &str,
        target: Option<&Target>,
    ) -> laravel::Result<Option<Decision>> {
        let active = active_contexts();
        let mut read = Authorization::load(self, actor, ability).await?;
        read.inspect(target, &active, false).await
    }

    async fn inspect_batch(
        &self,
        actor: Actor<'_>,
        ability: &str,
        mut targets: impl Iterator<Item = Target>,
    ) -> laravel::Result<Vec<Option<Decision>>> {
        let Some(first) = targets.next() else {
            return Ok(Vec::new());
        };
        let active = active_contexts();
        let mut read = Authorization::load(self, actor, ability).await?;
        let mut decisions = Vec::new();
        for target in std::iter::once(first).chain(targets) {
            decisions.push(read.inspect(Some(&target), &active, true).await?);
        }
        Ok(decisions)
    }

    /// Every context of this morph type where the actor has a direct or inherited role.
    /// # Errors
    /// Fails when the assignment or holder query fails.
    pub async fn role_contexts<A: Model>(
        &self,
        actor: &A,
        context_morph: &str,
    ) -> laravel::Result<Vec<Context>> {
        query::role_contexts(&Target::identity_of(actor), context_morph, &self.config).await
    }

    /// Discover role contexts for a mapped login.
    /// # Errors
    /// Fails when actor resolution or a query fails.
    pub async fn role_contexts_login<L: HasPbacActor>(
        &self,
        login: &L,
        context_morph: &str,
    ) -> laravel::Result<Vec<Context>> {
        self.role_contexts(&resolve_login(login).await?, context_morph)
            .await
    }

    /// Discover potential access for a signed-in actor or guest, independently of active contexts.
    /// # Errors
    /// Fails when permission, policy or role data cannot be read.
    pub async fn permission_candidates<A: Model>(
        &self,
        actor: Option<&A>,
        ability: &str,
        context_morph: &str,
    ) -> laravel::Result<PermissionCandidates> {
        let actor = actor.map(Target::identity_of);
        self.candidates(actor.as_ref(), ability, context_morph)
            .await
    }

    /// Discover potential access for a guest.
    /// # Errors
    /// Fails when permission or policy data cannot be read.
    pub async fn permission_candidates_guest(
        &self,
        ability: &str,
        context_morph: &str,
    ) -> laravel::Result<PermissionCandidates> {
        self.candidates(None, ability, context_morph).await
    }

    /// Discover potential access for a mapped login.
    /// # Errors
    /// Fails when actor resolution or a query fails.
    pub async fn permission_candidates_login<L: HasPbacActor>(
        &self,
        login: &L,
        ability: &str,
        context_morph: &str,
    ) -> laravel::Result<PermissionCandidates> {
        self.permission_candidates(Some(&resolve_login(login).await?), ability, context_morph)
            .await
    }

    async fn candidates(
        &self,
        actor: Option<&Target>,
        ability: &str,
        context_morph: &str,
    ) -> laravel::Result<PermissionCandidates> {
        let connection = self.config.connection()?;
        let Some(permission) = Permission::find_on(&connection, &self.config, ability).await?
        else {
            let managed = !self.config.manage_existing_permissions_only;
            return Ok(PermissionCandidates {
                managed,
                requires_inspection: !managed,
                ..PermissionCandidates::default()
            });
        };
        let mut candidates = PermissionCandidates {
            managed: true,
            ..PermissionCandidates::default()
        };
        if actor.is_some_and(|actor| !actor.matches_connection(&connection)) {
            return Ok(candidates);
        }
        let mut contexts = BTreeSet::new();
        let mut targets = BTreeSet::new();
        if let Some(actor) = actor {
            let grants =
                query::grants_for(&connection, actor, &permission, None, None, &self.config)
                    .await?;
            for grant in grants.rows {
                candidates.requires_inspection |= grant.item.condition.is_some();
                let context = grant.item.role.context;
                if let Some(target) = grant.item.target {
                    targets.insert(TargetCandidate { target, context });
                } else {
                    add_scope(&mut candidates, &mut contexts, context, context_morph);
                }
            }
        }
        for policy in policy_store::enabled_entries(&connection, &self.config)
            .await?
            .iter()
            .filter(|policy| access_policy::applies(policy, actor.is_some(), Some(&permission)))
        {
            candidates.requires_inspection = true;
            add_scope(
                &mut candidates,
                &mut contexts,
                policy.entry.context.clone(),
                context_morph,
            );
        }
        candidates.contexts = contexts.into_iter().collect();
        candidates.targets = targets.into_iter().collect();
        Ok(candidates)
    }

    /// Validate a model's connection before an application hook deletes it.
    /// # Errors
    /// Fails when the model uses another connection or the configured PBAC connection is unavailable.
    pub fn validate_holder_connection<A: Model>(&self, actor: &A) -> laravel::Result<()> {
        let connection = self.config.connection()?;
        let identity = Target::identity_of(actor);
        if !identity.matches_connection(&connection) {
            return Err(PbacError::HolderConnectionMismatch {
                holder: identity.to_string(),
            }
            .into());
        }
        Ok(())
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

#[derive(Clone, Copy)]
enum Actor<'a> {
    Model(&'a Target, &'a (dyn Any + Send + Sync)),
    Guest,
    Unresolved(&'a Target),
}

impl<'a> Actor<'a> {
    const fn identity(self) -> Option<&'a Target> {
        match self {
            Self::Model(identity, _) | Self::Unresolved(identity) => Some(identity),
            Self::Guest => None,
        }
    }
}

struct Authorization<'a> {
    pbac: &'a Pbac,
    actor: Actor<'a>,
    ability: &'a str,
    connection: Connection,
    policies: laravel::Result<Arc<[StoredPolicy]>>,
    permission: laravel::Result<Option<Permission>>,
    grants: Option<query::Grants>,
    cache_generation: Option<u64>,
}

impl<'a> Authorization<'a> {
    async fn load(pbac: &'a Pbac, actor: Actor<'a>, ability: &'a str) -> laravel::Result<Self> {
        let connection = pbac.config.connection()?;
        let cache_generation = cache::generation();
        let policies = policy_store::enabled_entries(&connection, &pbac.config).await;
        let permission = Permission::find_on(&connection, &pbac.config, ability).await;
        Ok(Self {
            pbac,
            actor,
            ability,
            connection,
            policies,
            permission,
            grants: None,
            cache_generation,
        })
    }

    fn failure(&self, target: Option<&Target>) -> Option<&'static str> {
        if matches!(self.actor, Actor::Unresolved(_)) {
            Some("actor_resolution_failed")
        } else if self
            .actor
            .identity()
            .is_some_and(|actor| !actor.matches_connection(&self.connection))
        {
            Some("connection_mismatch")
        } else if target.is_some_and(Target::context_failed) {
            Some("context_resolution_failed")
        } else {
            None
        }
    }

    async fn inspect(
        &mut self,
        target: Option<&Target>,
        active: &[Context],
        batch: bool,
    ) -> laravel::Result<Option<Decision>> {
        let identity = self.actor.identity();
        if let Some(failure) = self.failure(target) {
            let unmanaged = self.pbac.config.manage_existing_permissions_only
                && matches!(self.permission, Ok(None))
                && self.policies.as_ref().is_ok_and(|entries| {
                    !access_policy::can_deny_unknown(entries, identity.is_some(), target)
                });
            return Ok((!unmanaged).then(|| self.publish(failed(failure, self.pbac.redact_traces))));
        }

        let entries = match &self.policies {
            Ok(entries) => entries,
            Err(_) => {
                return Ok(Some(
                    self.publish(failed("policy_load_failed", self.pbac.redact_traces)),
                ));
            }
        };
        let permission = match &self.permission {
            Ok(permission) => permission.as_ref(),
            Err(_) if !entries.is_empty() => {
                return Ok(Some(
                    self.publish(failed("policy_load_failed", self.pbac.redact_traces)),
                ));
            }
            Err(error) => return Err(error.clone()),
        };
        if let Some(decision) = access_policy::evaluate(
            entries,
            permission,
            &self.pbac.config,
            self.pbac.redact_traces,
            identity,
            self.ability,
            target,
        ) {
            return Ok(Some(self.publish(decision)));
        }

        let contexts = effective_for(target, active);
        let key = (!batch).then(|| {
            cache_key(
                self.pbac.cache_namespace,
                identity,
                self.ability,
                &contexts,
                target,
            )
        });
        if let Some(key) = &key
            && let Some(decision) = cache::decision(&self.connection, key).await
        {
            return Ok(decision);
        }

        let (decision, cacheable) = self
            .role_decision(permission.cloned(), target, &contexts, active, batch)
            .await?;
        if cacheable && let Some(key) = key {
            cache::remember_decision(
                &self.connection,
                key,
                decision.as_ref(),
                self.cache_generation,
            )
            .await;
        }
        Ok(decision.map(|decision| self.publish(decision)))
    }

    async fn role_decision(
        &mut self,
        permission: Option<Permission>,
        target: Option<&Target>,
        contexts: &[Context],
        active: &[Context],
        batch: bool,
    ) -> laravel::Result<(Option<Decision>, bool)> {
        let mut trace = DecisionTrace::new(self.pbac.redact_traces);
        let Some(permission) = permission else {
            trace.add("permission_not_managed", json!({ "ability": self.ability }));
            return Ok((
                (!self.pbac.config.manage_existing_permissions_only)
                    .then(|| Decision::deny("pbac.permission_not_found", trace)),
                true,
            ));
        };

        let config = &self.pbac.config;
        let (grant, cacheable) = if let Actor::Model(identity, model) = self.actor {
            if self.grants.is_none() {
                self.grants = Some(
                    query::grants_for(
                        &self.connection,
                        identity,
                        &permission,
                        Some(if batch { active } else { contexts }),
                        (!batch).then_some(target),
                        config,
                    )
                    .await?,
                );
            }
            self.grants
                .as_ref()
                .expect("grants were loaded")
                .matching(model, &permission, target, contexts, config)
                .await
        } else {
            (None, true)
        };
        if let Some(grant) = grant {
            let role = &grant.item.role;
            let context = role.context.as_ref();
            let holder_id = if config.keys.model_morph == KeyType::Id {
                grant
                    .holder
                    .key
                    .parse::<u64>()
                    .map_or_else(|_| json!(grant.holder.key), |key| json!(key))
            } else {
                json!(grant.holder.key)
            };
            let mut detail = json!({
                "role_id": role.id,
                "role": role.name,
                "context_type": context.map(Context::morph),
                "context_id": context.map(Context::id),
                "holder_type": grant.holder.morph,
                "holder_id": holder_id,
            });
            if let Some(condition) = &grant.item.condition {
                detail["condition"] = json!(condition);
            }
            trace.add("role_permission_grant", detail);
        }
        trace.add(
            "role_permission_query",
            json!({ "allowed": grant.is_some(), "targeted": target.and_then(Target::identity).is_some() }),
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

    fn publish(&self, decision: Decision) -> Decision {
        self.pbac
            .log(self.actor.identity(), self.ability, &decision);
        decision
    }
}

async fn resolve_login<L: HasPbacActor>(login: &L) -> laravel::Result<L::Actor> {
    let actor = login.pbac_actor().await?;
    let identity = Target::identity_of(&actor);
    let meta = <L::Actor as Model>::META;
    let connection = match actor.__connection().name().or(meta.connection) {
        Some(name) => db::connection(name)?,
        None => db::default_connection()?,
    };
    let key = meta.key.get(&actor);
    let stored = connection
        .table(meta.table)
        .use_write_connection()
        .filter(col(meta.key.name()).eq(key.clone()))
        .value::<<L::Actor as Model>::Key>(meta.key.name())
        .await?;
    if identity.identity().is_none() || stored.as_ref() != Some(key) {
        return Err(PbacError::ActorResolutionFailed.into());
    }
    Ok(actor)
}

fn failed(step: &'static str, redact: bool) -> Decision {
    let mut trace = DecisionTrace::new(redact);
    trace.add(step, json!({}));
    let reason = match step {
        "connection_mismatch" => "pbac.connection_mismatch",
        "context_resolution_failed" => "pbac.context_resolution_failed",
        "actor_resolution_failed" => "pbac.actor_resolution_failed",
        _ => "pbac.policy_denied",
    };
    Decision::deny(reason, trace)
}

fn add_scope(
    candidates: &mut PermissionCandidates,
    contexts: &mut BTreeSet<Context>,
    context: Option<Context>,
    context_morph: &str,
) {
    match context {
        None => candidates.global = true,
        Some(context) if context.morph() == context_morph => {
            contexts.insert(context);
        }
        _ => {}
    }
}

fn cache_key(
    namespace: u64,
    actor: Option<&Target>,
    ability: &str,
    contexts: &[Context],
    target: Option<&Target>,
) -> String {
    let contexts: Vec<_> = contexts
        .iter()
        .map(|context| (context.morph(), context.id()))
        .collect();
    json!([
        namespace,
        actor.and_then(Target::identity),
        ability,
        contexts,
        target.and_then(Target::identity),
    ])
    .to_string()
}
