use crate::Context;

/// The identities that might be accessible for one ability.
///
/// These candidates can narrow a record query. Inspect the records with PBAC and any native
/// authorization rules before returning them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PermissionCandidates {
    pub managed: bool,
    pub global: bool,
    pub contexts: Vec<Context>,
    pub targets: Vec<TargetCandidate>,
    pub requires_inspection: bool,
}

/// A targeted grant and the optional context in which its role belongs.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct TargetCandidate {
    pub target: Context,
    pub context: Option<Context>,
}
