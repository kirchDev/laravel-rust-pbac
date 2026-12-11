use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

use laravel::db;
use serde_json::json;

use crate::config::PbacConfig;
use crate::context::{ActiveContext, active_context_values};
use crate::decision::{Decision, DecisionTrace};
use crate::models::Permission;
use crate::policy_store::{self, PolicyEntry};
use crate::target::Target;

/// The application data passed to an access policy on each matching check.
pub struct PolicyCheck<'a> {
    pub actor: Option<&'a Target>,
    pub ability: &'a str,
    pub contexts: &'a [ActiveContext],
    pub target: Option<&'a Target>,
}

type Decide = dyn Fn(&PolicyCheck<'_>) -> laravel::Result<Option<bool>> + Send + Sync;

/// Application code registered under a short name in [`PbacConfig::policies`].
#[derive(Clone)]
pub struct AccessPolicy(Arc<Decide>);

impl AccessPolicy {
    /// Return `Some(true)` to allow, `Some(false)` to deny, or `None` to defer.
    /// An error or a panic that unwinds is a denial.
    pub fn new(
        decide: impl Fn(&PolicyCheck<'_>) -> laravel::Result<Option<bool>> + Send + Sync + 'static,
    ) -> Self {
        Self(Arc::new(decide))
    }
}

impl fmt::Debug for AccessPolicy {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AccessPolicy")
            .finish_non_exhaustive()
    }
}

pub(crate) async fn evaluate(
    config: &PbacConfig,
    redact: bool,
    actor: Option<&Target>,
    ability: &str,
    target: Option<&Target>,
) -> Option<Decision> {
    let loaded = async {
        let connection = db::default_connection()?;
        let entries = policy_store::enabled_entries(&connection, config).await?;
        let permission = if entries.is_empty() {
            None
        } else {
            Permission::find_on(&connection, config, ability).await?
        };
        Ok::<_, laravel::Error>((entries, permission))
    }
    .await;
    let Ok((entries, permission)) = loaded else {
        let mut trace = DecisionTrace::new(redact);
        trace.add("policy_load_failed", json!({}));
        return Some(Decision::deny("pbac.policy_denied", trace));
    };
    if entries.is_empty() {
        return None;
    }

    let contexts = active_context_values();
    let check = PolicyCheck {
        actor,
        ability,
        contexts: &contexts,
        target,
    };
    let audience = if actor.is_some() { "users" } else { "guests" };
    let mut allowed = None;
    for stored in entries.iter() {
        let entry = &stored.entry;
        if entry.applies_to != "all" && entry.applies_to != audience {
            continue;
        }
        if !entry.all_permissions
            && !permission
                .as_ref()
                .is_some_and(|permission| stored.permissions.contains(&permission.id))
        {
            continue;
        }
        let Some(can_allow) = matching_scope(entry, &check) else {
            continue;
        };
        let result = config
            .policies
            .get(&entry.name)
            .map_or(Some(false), |policy| {
                catch_unwind(AssertUnwindSafe(|| (policy.0)(&check)))
                    .ok()
                    .and_then(Result::ok)
                    .unwrap_or(Some(false))
            });
        match result {
            Some(false) => return Some(decision(entry, false, redact)),
            Some(true) if can_allow && permission.is_some() => {
                allowed.get_or_insert(entry);
            }
            _ => {}
        }
    }
    allowed.map(|entry| decision(entry, true, redact))
}

/// A matching scope can deny. It can allow only while active and eligible for this record.
fn matching_scope(entry: &PolicyEntry, check: &PolicyCheck<'_>) -> Option<bool> {
    let Some(scope) = &entry.context else {
        return Some(true);
    };
    let active = check.contexts.iter().any(|entry| entry.context() == scope);
    let named = check.target.and_then(Target::contexts);
    let owned = named.is_some_and(|named| named.contains(scope));
    let same_record = check
        .target
        .is_some_and(|record| record.morph() == scope.morph() && record.id() == scope.id());
    (active || owned || same_record).then(|| {
        active
            && match named {
                Some(_) => owned,
                None => check
                    .target
                    .is_none_or(|record| record.morph() != scope.morph() || same_record),
            }
    })
}

fn decision(entry: &PolicyEntry, allowed: bool, redact: bool) -> Decision {
    let mut trace = DecisionTrace::new(redact);
    let (step, reason) = if allowed {
        ("policy_allowed", "pbac.policy_allowed")
    } else {
        ("policy_denied", "pbac.policy_denied")
    };
    trace.add(
        step,
        json!({
            "id": entry.id,
            "name": entry.name,
            "context_type": entry.context.as_ref().map(|context| context.morph()),
            "context_id": entry.context.as_ref().map(|context| context.id()),
        }),
    );
    if allowed {
        Decision::allow(reason, trace)
    } else {
        Decision::deny(reason, trace)
    }
}
