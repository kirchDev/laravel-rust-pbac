use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Once};

use serde_json::json;

use crate::config::PbacConfig;
use crate::context::{ActiveContext, Context, active_context_values};
use crate::decision::{Decision, DecisionTrace};
use crate::models::Permission;
use crate::policy_store::{PolicyEntry, StoredPolicy};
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

pub(crate) fn applies(
    stored: &StoredPolicy,
    signed_in: bool,
    permission: Option<&Permission>,
) -> bool {
    let audience = if signed_in { "users" } else { "guests" };
    let entry = &stored.entry;
    (entry.applies_to == "all" || entry.applies_to == audience)
        && (entry.all_permissions
            || permission.is_some_and(|permission| stored.permissions.contains(&permission.id)))
}

pub(crate) fn can_deny_unknown(
    entries: &[StoredPolicy],
    signed_in: bool,
    target: Option<&Target>,
) -> bool {
    let contexts = active_context_values();
    let check = PolicyCheck {
        actor: None,
        ability: "",
        contexts: &contexts,
        target,
    };
    entries
        .iter()
        .filter(|entry| applies(entry, signed_in, None))
        .any(|entry| {
            target.is_some_and(Target::context_failed)
                || matching_scope(&entry.entry, &check).is_some()
        })
}

pub(crate) fn evaluate(
    entries: &[StoredPolicy],
    permission: Option<&Permission>,
    config: &PbacConfig,
    redact: bool,
    actor: Option<&Target>,
    ability: &str,
    target: Option<&Target>,
) -> Option<Decision> {
    let contexts = active_context_values();
    let check = PolicyCheck {
        actor,
        ability,
        contexts: &contexts,
        target,
    };
    let mut allowed = None;
    for stored in entries
        .iter()
        .filter(|stored| applies(stored, actor.is_some(), permission))
    {
        let entry = &stored.entry;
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
///
/// A ULID in another spelling still denies, so an entry stored before laravel-rust wrote lowercase
/// ULIDs keeps protecting its context. Allowing takes the exact key, as roles do.
fn matching_scope(entry: &PolicyEntry, check: &PolicyCheck<'_>) -> Option<bool> {
    let Some(scope) = &entry.context else {
        return Some(true);
    };
    let named = check.target.and_then(Target::contexts);
    let identity = check.target.and_then(Target::identity);
    let matches = |same: &dyn Fn(&str, &str) -> bool| {
        let same_context = |context: &Context| same(context.morph(), context.id());
        (
            check
                .contexts
                .iter()
                .any(|entry| same_context(entry.context())),
            named.is_some_and(|named| named.iter().any(same_context)),
            identity.is_some_and(|(morph, id)| same(morph, id)),
        )
    };
    let (active, owned, same_record) =
        matches(&|morph, id| scope.morph() == morph && scope.id() == id);
    if active || owned || same_record {
        return Some(
            active
                && match named {
                    Some(_) => owned,
                    None => identity.is_none_or(|(morph, _)| morph != scope.morph() || same_record),
                },
        );
    }
    let respelled = matches(&|morph, id| scope.same_model(morph, id));
    (respelled != (false, false, false)).then(|| {
        warn_about_spelling(entry, scope);
        false
    })
}

/// Once per process: the cause is stored data, and a check runs many times per request.
fn warn_about_spelling(entry: &PolicyEntry, scope: &Context) {
    static WARNED: Once = Once::new();
    WARNED.call_once(|| {
        tracing::warn!(
            target: "pbac",
            entry = %entry.id,
            context = %scope,
            "A policy entry stores its context's ULID in another spelling, so it can deny there but \
             not allow. Roles and grants stored that way don't apply. Lowercase the stored ULIDs: \
             https://github.com/kirchDev/laravel-rust-pbac/blob/main/docs/5.upgrading/3.upgrade-from-0-4.md"
        );
    });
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
