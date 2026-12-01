use laravel::config::Env;

/// The package's config section. [`PbacServiceProvider`](crate::PbacServiceProvider) sets it from
/// the environment, and the application changes the rest in its config callback:
///
/// ```ignore
/// Application::configure().with_config(|config, _| {
///     let pbac = config.section_mut::<laravel_pbac::PbacConfig>();
///     pbac.organisation_enabled = true;
///     pbac.keys.model_morph = laravel_pbac::KeyType::Uuid;
/// });
/// ```
///
/// Table names, column names and key types shape the migrations, so set them before migrating.
#[derive(Clone, Debug)]
pub struct PbacConfig {
    pub tables: Tables,
    pub columns: Columns,
    pub keys: Keys,
    /// Whether roles may belong to an organisation; a role without one is global.
    /// `PBAC_ORGANISATION_ENABLED`, default `false`.
    pub organisation_enabled: bool,
    /// Whether an ability without a permission row is left undecided (`None`) for the
    /// application's own policies to decide, rather than denied.
    /// `PBAC_MANAGE_EXISTING_PERMISSIONS_ONLY`, default `true`.
    pub manage_existing_permissions_only: bool,
    /// Whether decision traces drop their context. `None` redacts in production.
    /// `PBAC_TRACE_REDACT`.
    pub redact_traces: Option<bool>,
    /// Whether the application runs in production, read from `APP_ENV`.
    pub production: bool,
    pub log: DecisionLog,
    /// The morph type the console commands assume when `--type` is left out.
    /// `PBAC_DEFAULT_MORPH`, default `user`.
    pub default_morph: String,
}

/// The package's table names.
#[derive(Clone, Debug)]
pub struct Tables {
    pub roles: String,
    pub permissions: String,
    pub role_has_permissions: String,
    pub model_has_roles: String,
}

/// The pivot, morph and organisation column names.
#[derive(Clone, Debug)]
pub struct Columns {
    pub role_pivot_key: String,
    pub permission_pivot_key: String,
    pub model_morph_key: String,
    pub target_morph_key: String,
    pub organisation_foreign_key: String,
}

/// The column type of each kind of key.
#[derive(Clone, Copy, Debug)]
pub struct Keys {
    /// The `id` of roles and permissions.
    pub primary: KeyType,
    /// The key of the models that hold roles, such as users.
    pub model_morph: KeyType,
    /// The key of the models a grant targets.
    pub target_morph: KeyType,
    pub organisation: KeyType,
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

/// Which decisions are written to the log, under the `pbac` tracing target.
#[derive(Clone, Copy, Debug)]
pub struct DecisionLog {
    /// `PBAC_TRACE_LOG`, default `false`.
    pub enabled: bool,
    /// `PBAC_TRACE_LOG_ON`: `deny` (the default) or `all`.
    pub on: LogOn,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LogOn {
    #[default]
    Deny,
    All,
}

impl PbacConfig {
    pub(crate) fn from_env(env: &Env) -> Self {
        let defaults = Self::default();
        Self {
            organisation_enabled: env.get("PBAC_ORGANISATION_ENABLED").unwrap_or(false),
            manage_existing_permissions_only: env
                .get("PBAC_MANAGE_EXISTING_PERMISSIONS_ONLY")
                .unwrap_or(true),
            redact_traces: env.get("PBAC_TRACE_REDACT"),
            production: env
                .get::<String>("APP_ENV")
                .unwrap_or_else(|| "production".to_owned())
                == "production",
            log: DecisionLog {
                enabled: env.get("PBAC_TRACE_LOG").unwrap_or(false),
                on: match env.get::<String>("PBAC_TRACE_LOG_ON").as_deref() {
                    Some("all") => LogOn::All,
                    _ => LogOn::Deny,
                },
            },
            default_morph: env
                .get("PBAC_DEFAULT_MORPH")
                .unwrap_or(defaults.default_morph),
            ..Self::default()
        }
    }

    /// Whether decision traces are redacted.
    #[must_use]
    pub fn traces_redacted(&self) -> bool {
        self.redact_traces.unwrap_or(self.production)
    }
}

impl Default for PbacConfig {
    fn default() -> Self {
        Self {
            tables: Tables {
                roles: "roles".to_owned(),
                permissions: "permissions".to_owned(),
                role_has_permissions: "role_has_permissions".to_owned(),
                model_has_roles: "model_has_roles".to_owned(),
            },
            columns: Columns {
                role_pivot_key: "role_id".to_owned(),
                permission_pivot_key: "permission_id".to_owned(),
                model_morph_key: "model_id".to_owned(),
                target_morph_key: "target_id".to_owned(),
                organisation_foreign_key: "organisation_id".to_owned(),
            },
            keys: Keys {
                primary: KeyType::Id,
                model_morph: KeyType::Id,
                target_morph: KeyType::Id,
                organisation: KeyType::Id,
            },
            organisation_enabled: false,
            manage_existing_permissions_only: true,
            redact_traces: None,
            production: true,
            log: DecisionLog {
                enabled: false,
                on: LogOn::Deny,
            },
            default_morph: "user".to_owned(),
        }
    }
}
