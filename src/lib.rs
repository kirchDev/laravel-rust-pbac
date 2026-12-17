//! Policy-based access control for [Laravel for Rust](https://docs.rs/laravel-rust): roles,
//! permissions, roles that belong to a context, and decision traces.
//!
//! The schema matches [`kirchdev/laravel-pbac`](https://github.com/kirchDev/laravel-pbac), so a
//! PHP and a Rust application can share one database.

mod access_policy;
mod actor;
mod cache;
mod conditions;
mod config;
mod console;
mod context;
mod decision;
mod discovery;
mod error;
mod has_roles;
mod holders;
mod key;
mod migration;
mod models;
mod pbac;
mod policy_store;
mod provider;
mod query;
mod target;

pub use access_policy::{AccessPolicy, PolicyCheck};
pub use actor::{ActorSnapshot, HasPbacActor};
pub use cache::{cache_per_request, cached, forget_cached};
pub use conditions::{ConditionFuture, ConditionInput, PermissionConditions};
pub use config::{Columns, KeyType, Keys, LogOn, PbacConfig, Tables, Upgrade};
pub use console::{AssignRole, PolicyCommand, RevokeRole};
pub use context::{
    ActiveContext, Context, Place, active_contexts, with_contexts, without_contexts,
};
pub use decision::{Decision, DecisionTrace, TraceEntry};
pub use discovery::{PermissionCandidates, TargetCandidate};
pub use error::PbacError;
pub use has_roles::{HasRoles, RoleAssignment};
pub use holders::HolderModels;
pub use key::Key;
pub use models::{Permission, Role, RoleRef};
pub use pbac::Pbac;
pub use policy_store::{PolicyEntry, PolicySettings, PolicyStore};
pub use provider::PbacServiceProvider;
pub use target::Target;
