//! Policy-based access control for [laravel-rust](https://docs.rs/laravel-rust): roles,
//! permissions, organisation-scoped authorization and decision traces.
//!
//! The schema matches [`kirchdev/laravel-pbac`](https://github.com/kirchDev/laravel-pbac), so a
//! PHP and a Rust application can share one database.

#[cfg(not(any(
    feature = "database-sqlite",
    feature = "database-postgres",
    feature = "database-mysql"
)))]
compile_error!(
    "laravel-rust-pbac needs a database: enable `database-sqlite`, `database-postgres` or `database-mysql`."
);

mod cache;
mod config;
mod console;
mod decision;
mod has_roles;
mod key;
mod migration;
mod models;
mod organisation;
mod pbac;
mod provider;
mod query;
mod target;

pub use cache::{cache_per_request, cached, forget_cached};
pub use config::{Columns, DecisionLog, KeyType, Keys, LogOn, PbacConfig, Tables};
pub use console::{AssignRole, RevokeRole};
pub use decision::{Decision, DecisionTrace, TraceEntry};
pub use has_roles::HasRoles;
pub use key::Key;
pub use models::{Permission, Role};
pub use organisation::{current_organisation, with_organisation, without_organisation};
pub use pbac::Pbac;
pub use provider::PbacServiceProvider;
pub use target::Target;
