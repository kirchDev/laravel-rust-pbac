use std::collections::HashMap;
use std::fmt;
use std::str::FromStr;

use laravel::config::Section;
use laravel::db::{self, Connection};

use crate::access_policy::AccessPolicy;
use crate::conditions::PermissionConditions;
use crate::holders::HolderModels;

/// The package's config section. The environment variables set the switches; an application
/// changes the rest in its config callback:
///
/// ```ignore
/// Application::configure().with_config(|config, _| {
///     let pbac = config.section_mut::<laravel_pbac::PbacConfig>();
///     pbac.keys.model_morph = laravel_pbac::KeyType::Uuid;
/// });
/// ```
///
/// Table names, column names and key types shape the migrations, so set them before migrating.
#[derive(Clone, Debug, Section)]
pub struct PbacConfig {
    /// Connection that owns the PBAC tables. `None` uses the application's default.
    #[env("PBAC_CONNECTION")]
    pub connection: Option<String>,
    pub tables: Tables,
    pub columns: Columns,
    pub keys: Keys,
    pub upgrade: Upgrade,
    pub conditions: PermissionConditions,
    /// Models that pass on roles or have their access data cleaned up on deletion.
    pub holder_models: HolderModels,
    /// Application policies, keyed by the short names stored in policy entries.
    pub policies: HashMap<String, AccessPolicy>,
    /// Whether an ability without a permission row is left undecided (`None`) for the
    /// application's own policies to decide, rather than denied.
    #[env("PBAC_MANAGE_EXISTING_PERMISSIONS_ONLY", default = true)]
    pub manage_existing_permissions_only: bool,
    /// Whether decision traces drop their context. `None` redacts in production unless
    /// `APP_DEBUG` is on.
    #[env("PBAC_TRACE_REDACT")]
    pub redact_traces: Option<bool>,
    /// Whether decisions are written to the log, under the `pbac` tracing target.
    #[env("PBAC_TRACE_LOG", default = false)]
    pub log_decisions: bool,
    /// Which decisions the log receives.
    #[env("PBAC_TRACE_LOG_ON", default = LogOn::Deny)]
    pub log_on: LogOn,
    /// The morph type the console commands assume when `--type` is left out.
    #[env("PBAC_DEFAULT_MORPH", default = String::from("user"))]
    pub default_morph: String,
}

/// The package's table names.
#[derive(Clone, Debug)]
pub struct Tables {
    pub roles: String,
    pub permissions: String,
    pub role_has_permissions: String,
    pub model_has_roles: String,
    /// One row per model whose role assignments are being changed, which concurrent changes wait
    /// on.
    pub assignment_locks: String,
    pub policies: String,
    pub policy_has_permissions: String,
}

impl Default for Tables {
    fn default() -> Self {
        Self {
            roles: "roles".to_owned(),
            permissions: "permissions".to_owned(),
            role_has_permissions: "role_has_permissions".to_owned(),
            model_has_roles: "model_has_roles".to_owned(),
            assignment_locks: "pbac_assignment_locks".to_owned(),
            policies: "policies".to_owned(),
            policy_has_permissions: "policy_has_permissions".to_owned(),
        }
    }
}

/// The pivot and morph column names.
#[derive(Clone, Debug)]
pub struct Columns {
    pub role_pivot_key: String,
    pub permission_pivot_key: String,
    pub model_morph_key: String,
    pub target_morph_key: String,
}

impl Default for Columns {
    fn default() -> Self {
        Self {
            role_pivot_key: "role_id".to_owned(),
            permission_pivot_key: "permission_id".to_owned(),
            model_morph_key: "model_id".to_owned(),
            target_morph_key: "target_id".to_owned(),
        }
    }
}

/// The column type of each kind of key.
#[derive(Clone, Copy, Debug, Default)]
pub struct Keys {
    /// The `id` of roles and permissions.
    pub primary: KeyType,
    /// The key of the models that hold roles, such as users.
    pub model_morph: KeyType,
    /// The key of the models a grant targets.
    pub target_morph: KeyType,
}

/// What the migrations need to know about a database that still holds organisation roles.
///
/// Read only while migrating. A role that had an organisation becomes a role whose context is
/// that organisation, and the migration can't tell which model the organisations are.
#[derive(Clone, Debug)]
pub struct Upgrade {
    /// The morph type of the organisation model, such as `organisation`. Needed only while a role
    /// still has an organisation; the migration stops before changing anything without it.
    pub organisation_morph: Option<String>,
    /// The roles column that held the organisation's key.
    pub organisation_column: String,
}

impl Default for Upgrade {
    fn default() -> Self {
        Self {
            organisation_morph: None,
            organisation_column: "organisation_id".to_owned(),
        }
    }
}

/// How a key is stored.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum KeyType {
    /// An unsigned big integer, auto-incrementing as a primary key.
    #[default]
    Id,
    /// A UUID; new primary keys are time-ordered (version 7).
    Uuid,
    /// A ULID.
    Ulid,
}

/// Which decisions the log receives.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LogOn {
    /// Denials only.
    #[default]
    Deny,
    /// Every decision.
    All,
}

impl FromStr for LogOn {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "deny" => Ok(Self::Deny),
            "all" => Ok(Self::All),
            other => Err(format!("expected `deny` or `all`, found `{other}`")),
        }
    }
}

impl fmt::Display for LogOn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Deny => "deny",
            Self::All => "all",
        })
    }
}

impl PbacConfig {
    pub(crate) fn connection(&self) -> laravel::Result<Connection> {
        match self.connection.as_deref() {
            Some(name) => db::connection(name),
            None => db::default_connection(),
        }
    }

    pub(crate) fn policy_pivot_key(&self) -> &'static str {
        if self
            .columns
            .permission_pivot_key
            .eq_ignore_ascii_case("policy_id")
        {
            "policy_entry_id"
        } else {
            "policy_id"
        }
    }

    /// How many of [`identifiers`](Self::identifiers) are table names; they come first.
    pub(crate) const TABLES: usize = 7;

    /// Every configured table and column name, each with the setting it comes from.
    pub(crate) fn identifiers(&self) -> [(&'static str, &str); 12] {
        let (tables, columns) = (&self.tables, &self.columns);
        [
            ("tables.roles", &tables.roles),
            ("tables.permissions", &tables.permissions),
            ("tables.role_has_permissions", &tables.role_has_permissions),
            ("tables.model_has_roles", &tables.model_has_roles),
            ("tables.assignment_locks", &tables.assignment_locks),
            ("tables.policies", &tables.policies),
            (
                "tables.policy_has_permissions",
                &tables.policy_has_permissions,
            ),
            ("columns.role_pivot_key", &columns.role_pivot_key),
            (
                "columns.permission_pivot_key",
                &columns.permission_pivot_key,
            ),
            ("columns.model_morph_key", &columns.model_morph_key),
            ("columns.target_morph_key", &columns.target_morph_key),
            (
                "upgrade.organisation_column",
                &self.upgrade.organisation_column,
            ),
        ]
    }
}
