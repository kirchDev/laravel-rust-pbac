use laravel::errors::Status;

/// The errors the package's own operations return, each with its HTTP status.
#[derive(Debug, thiserror::Error, Status)]
pub enum PbacError {
    /// A role was looked up by name while organisations are enabled, outside
    /// [`with_organisation`](crate::with_organisation). The lookup never falls back to a global
    /// role, so this is a bug in the calling code.
    #[error(
        "Refusing to resolve role [{name}]: no active organisation. Use Role::global for a global \
         role, or run the call inside laravel_pbac::with_organisation."
    )]
    #[status(500)]
    NoActiveOrganisation { name: String },

    /// No role has this name in the scope it was looked up in.
    #[error("Role [{name}] not found (organisation: {scope}).")]
    #[status(404)]
    RoleNotFound { name: String, scope: String },

    /// A console command was given a scope flag that the organisation setting rules out.
    #[error("{0}")]
    #[status(422)]
    InvalidScope(&'static str),

    /// A table or column name in [`PbacConfig`](crate::PbacConfig) can't be used. Found at boot.
    #[error("PbacConfig::{setting} is invalid: {reason}")]
    #[status(500)]
    InvalidConfig {
        setting: &'static str,
        reason: String,
    },
}
