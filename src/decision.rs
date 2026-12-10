use serde::Serialize;
use serde_json::{Map, Value};

/// The outcome of a PBAC check, with the reason and the steps that led to it.
#[derive(Clone, Debug, Serialize)]
pub struct Decision {
    allowed: bool,
    reason: &'static str,
    trace: DecisionTrace,
}

impl Decision {
    pub(crate) const fn allow(reason: &'static str, trace: DecisionTrace) -> Self {
        Self {
            allowed: true,
            reason,
            trace,
        }
    }

    pub(crate) const fn deny(reason: &'static str, trace: DecisionTrace) -> Self {
        Self {
            allowed: false,
            reason,
            trace,
        }
    }

    #[must_use]
    pub const fn allowed(&self) -> bool {
        self.allowed
    }

    #[must_use]
    pub const fn denied(&self) -> bool {
        !self.allowed
    }

    /// A stable reason code such as `pbac.role_permission_allowed`, the same codes the PHP package uses.
    #[must_use]
    pub const fn reason(&self) -> &'static str {
        self.reason
    }

    #[must_use]
    pub const fn trace(&self) -> &DecisionTrace {
        &self.trace
    }

    /// The decision as a Laravel for Rust [`Access`](laravel::auth::Access),
    /// ready to return from a policy method.
    #[must_use]
    pub fn access(&self) -> laravel::auth::Access {
        if self.allowed {
            laravel::auth::Access::allow()
        } else {
            laravel::auth::Access::deny(self.reason)
        }
    }
}

/// One step of a [`DecisionTrace`].
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TraceEntry {
    pub step: &'static str,
    pub context: Map<String, Value>,
}

/// The steps a check went through, in order.
#[derive(Clone, Debug, Default, Serialize)]
pub struct DecisionTrace {
    entries: Vec<TraceEntry>,
    #[serde(skip)]
    redacted: bool,
}

impl DecisionTrace {
    pub(crate) fn new(redacted: bool) -> Self {
        Self {
            entries: Vec::new(),
            redacted,
        }
    }

    pub(crate) fn add(&mut self, step: &'static str, context: Value) -> &mut Self {
        let context = match context {
            Value::Object(map) => map,
            _ => Map::new(),
        };
        self.entries.push(TraceEntry { step, context });
        self
    }

    /// Every entry with its context.
    #[must_use]
    pub fn all(&self) -> &[TraceEntry] {
        &self.entries
    }

    /// The entries honouring the redaction policy: in production, only the step names.
    #[must_use]
    pub fn visible(&self) -> Vec<TraceEntry> {
        self.entries
            .iter()
            .map(|entry| TraceEntry {
                step: entry.step,
                context: if self.redacted {
                    Map::new()
                } else {
                    entry.context.clone()
                },
            })
            .collect()
    }

    /// A compact form for logs, such as `role_permission_query(allowed=true, targeted=false) → role_permission_allowed`.
    #[must_use]
    pub fn formatted(&self) -> String {
        self.visible()
            .iter()
            .map(|entry| {
                if entry.context.is_empty() {
                    entry.step.to_owned()
                } else {
                    let context = entry
                        .context
                        .iter()
                        .map(|(key, value)| format!("{key}={value}"))
                        .collect::<Vec<_>>()
                        .join(", ");
                    format!("{}({context})", entry.step)
                }
            })
            .collect::<Vec<_>>()
            .join(" → ")
    }
}
