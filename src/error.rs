use laravel::errors::Status;

/// The errors the package's own operations return, each with its HTTP status.
#[derive(Debug, thiserror::Error, Status)]
pub enum PbacError {
    /// A login did not resolve to an identifiable, stored model.
    #[error("The login did not resolve to a stored PBAC actor.")]
    #[status(403)]
    ActorResolutionFailed,

    /// A role call left its place open while no context was active. The call never falls back
    /// to global roles, so this is a bug in the calling code.
    #[error("No active context. Name a context or pass Place::Global.")]
    #[status(500)]
    NoActiveContext,

    /// A role call left its place open while several contexts were active, so it can't tell
    /// which one is meant.
    #[error("Several active contexts. Name a context or pass Place::Global.")]
    #[status(500)]
    SeveralActiveContexts,

    /// [`with_contexts`](crate::with_contexts) was given two copies of one model whose columns
    /// differ, so it can't tell which one is current.
    #[error("Context [{context}] was passed twice with different attributes.")]
    #[status(500)]
    ConflictingContexts { context: String },

    /// No role has this name or key in the place it was looked up in.
    #[error("Role [{role}] not found in {place}.")]
    #[status(404)]
    RoleNotFound { role: String, place: String },

    /// The application has no callback registered under this condition name.
    #[error("Permission condition [{condition}] is not registered.")]
    #[status(422)]
    UnknownCondition { condition: String },

    /// A role, permission and target identify an existing grant with a different condition.
    #[error(
        "Revoke the existing grant for permission [{permission}] before changing its condition."
    )]
    #[status(409)]
    GrantConditionConflict { permission: String },
    /// A global role cannot be inherited, so it cannot have a membership limit.
    #[error("A global role cannot have an inheritance limit.")]
    #[status(422)]
    GlobalRoleLimit,

    /// A limit supplied by name must name a role.
    #[error("The inheritance limit must name a non-empty role.")]
    #[status(422)]
    EmptyRoleLimit,

    /// A console command was not told one place: `--global`, or a context type and id.
    #[error("{0}")]
    #[status(422)]
    InvalidPlace(&'static str),

    /// A stored scope cannot be resolved to a context.
    #[error("Policy entry [{id}] has an incomplete context.")]
    #[status(500)]
    InvalidPolicyContext { id: String },

    #[error("Unregistered access policy [{name}].")]
    #[status(422)]
    UnregisteredPolicy { name: String },

    #[error("Choose users, guests or all for the policy audience, found [{audience}].")]
    #[status(422)]
    InvalidPolicyAudience { audience: String },

    #[error("Permission [{name}] does not exist.")]
    #[status(404)]
    PolicyPermissionNotFound { name: String },

    #[error("Permission ID [{id}] cannot be stored exactly in a policy link.")]
    #[status(422)]
    InvalidPolicyPermissionId { id: String },

    #[error("Invalid policy entry ID [{id}].")]
    #[status(422)]
    InvalidPolicyId { id: String },

    #[error("Unknown policy entry [{id}].")]
    #[status(404)]
    PolicyEntryNotFound { id: String },

    #[error("Deletion requires confirmation or --force.")]
    #[status(422)]
    PolicyConfirmationRequired,

    /// A table or column name in [`PbacConfig`](crate::PbacConfig) can't be used. Found at boot.
    #[error("PbacConfig::{setting} is invalid: {reason}")]
    #[status(500)]
    InvalidConfig {
        setting: &'static str,
        reason: String,
    },

    /// The database still holds roles of an organisation, and the migration doesn't know which
    /// model the organisations are.
    #[error(
        "{roles} role(s) still belong to an organisation. Set PbacConfig::upgrade.organisation_morph \
         to the morph type of the organisation model, then migrate again. Nothing was changed."
    )]
    #[status(500)]
    MissingOrganisationMorph { roles: i64 },

    /// Several roles without an organisation share a name, which global roles can't.
    #[error(
        "Conflicting roles: {names}. Rename or merge them, then migrate again. Nothing was changed."
    )]
    #[status(500)]
    ConflictingRoles { names: String },

    /// An existing UTC value falls outside the database's timestamp range.
    #[error(
        "The legacy timestamp column {table}.{column} contains a value outside the TIMESTAMP range."
    )]
    #[status(500)]
    InvalidLegacyTimestamp { table: String, column: String },

    /// An identity column has a type the migration can't convert to an exact comparison.
    #[error("Convert the custom identity column {table}.{column} to {collation} before migrating.")]
    #[status(500)]
    CustomIdentityColumn {
        table: String,
        column: String,
        collation: &'static str,
    },

    /// A foreign key of the application points at a key whose collation the migration changes.
    #[error(
        "Coordinate the application foreign key {table}.{column} with the collation change to \
         {parent}.id before migrating."
    )]
    #[status(500)]
    ForeignKeyInTheWay {
        table: String,
        column: String,
        parent: String,
    },

    /// The holder's identity cannot be stored exactly in the assignment table.
    #[error("Invalid PBAC holder key [{holder}].")]
    #[status(422)]
    InvalidHolderKey { holder: String },

    /// The target's identity cannot be stored exactly in the grant table.
    #[error("Invalid PBAC target key [{target}].")]
    #[status(422)]
    InvalidTargetKey { target: String },

    /// A typed holder is missing from its model table.
    #[error("PBAC holder [{holder}] could not be found.")]
    #[status(404)]
    HolderNotFound { holder: String },

    /// The holder is stored on a different connection from its assignments.
    #[error("PBAC holder [{holder}] must use the PBAC connection.")]
    #[status(422)]
    HolderConnectionMismatch { holder: String },

    /// The role was obtained from a different PBAC connection.
    #[error("Role [{role}] must use the PBAC connection.")]
    #[status(422)]
    RoleConnectionMismatch { role: String },

    /// An existing PBAC primary key cannot be bound with the configured key type.
    #[error("Invalid PBAC primary key [{key}].")]
    #[status(422)]
    InvalidPrimaryKey { key: String },
}
