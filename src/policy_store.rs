use std::collections::HashSet;
use std::sync::Arc;

use laravel::db::{Builder, Connection, Decode, FromRow, Row, Values, col, values};
use laravel::str::{Ulid, Uuid};

use crate::cache;
use crate::config::{KeyType, PbacConfig};
use crate::context::Context;
use crate::error::PbacError;
use crate::key::{Key, morph_key};
use crate::models::Permission;

/// A stored access policy, including entries whose application code is unavailable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PolicyEntry {
    pub id: Key,
    pub name: String,
    pub applies_to: String,
    pub context: Option<Context>,
    pub all_permissions: bool,
    pub enabled: bool,
}

/// The settings and permission links to save together for one policy entry.
#[derive(Clone, Debug)]
pub struct PolicySettings<'a> {
    pub name: &'a str,
    /// `users`, `guests`, or `all`.
    pub applies_to: &'a str,
    pub all_permissions: bool,
    /// Existing permission names. An empty list matches nothing unless `all_permissions` is set.
    pub permissions: &'a [&'a str],
    /// The entry's context, or `None` for a global policy.
    pub context: Option<Context>,
}

/// Manage the stored entries used by an authorizer. Entry IDs use the configured primary key type.
#[derive(Clone, Copy)]
pub struct PolicyStore<'a> {
    config: &'a PbacConfig,
}

impl<'a> PolicyStore<'a> {
    pub(crate) const fn new(config: &'a PbacConfig) -> Self {
        Self { config }
    }

    /// Save a new enabled entry, or replace `id` while preserving its enabled state.
    /// # Errors
    /// Fails for unknown policies, audiences, permissions or entry IDs, or if a query fails.
    pub async fn save(
        &self,
        settings: PolicySettings<'_>,
        id: Option<&Key>,
    ) -> laravel::Result<Key> {
        if settings.name.is_empty() || !self.config.policies.contains_key(settings.name) {
            return Err(PbacError::UnregisteredPolicy {
                name: settings.name.to_owned(),
            }
            .into());
        }
        if !matches!(settings.applies_to, "users" | "guests" | "all") {
            return Err(PbacError::InvalidPolicyAudience {
                audience: settings.applies_to.to_owned(),
            }
            .into());
        }
        if let Some(id) = id {
            self.validate_id(id)?;
        }
        let connection = self.config.connection()?;
        let kind = self.config.keys.primary;
        let scope = settings.context.as_ref();
        let attributes = values! {
            name: settings.name,
            applies_to: settings.applies_to,
            all_permissions: settings.all_permissions,
            context_type: scope.map(Context::morph),
            context_id: scope.map(Context::id),
        };
        let result = connection
            .transaction(async |_| {
                let id = match id {
                    Some(id) => {
                        // The parent update serializes replacements before either edits the links.
                        let entry = self.entry(&connection, id);
                        if entry.update(attributes).await? == 0 && !entry.exists().await? {
                            return Err(not_found(id).into());
                        }
                        id.clone()
                    }
                    None => {
                        let entries = connection.table(self.config.tables.policies.as_str());
                        match Key::generate(kind) {
                            Some(id) => {
                                entries.insert(attributes.set("id", id.bind(kind))).await?;
                                id
                            }
                            None => Key::Int(entries.insert_get_id(attributes, "id").await?),
                        }
                    }
                };
                let mut permissions = HashSet::new();
                for name in settings.permissions {
                    let permission = Permission::find_on(&connection, self.config, name)
                        .await?
                        .ok_or_else(|| PbacError::PolicyPermissionNotFound {
                            name: (*name).to_owned(),
                        })?;
                    permissions.insert(permission.id);
                }
                self.links(&connection, &id).delete().await?;
                let rows = permissions
                    .into_iter()
                    .map(|permission| {
                        let key = morph_key(&permission.to_string(), kind, connection.driver())
                            .ok_or_else(|| PbacError::InvalidPolicyPermissionId {
                                id: permission.to_string(),
                            })?;
                        Ok(Values::new()
                            .set(self.config.policy_pivot_key(), id.bind(kind))
                            .set(self.config.columns.permission_pivot_key.as_str(), key))
                    })
                    .collect::<Result<Vec<_>, PbacError>>()?;
                connection
                    .table(self.config.tables.policy_has_permissions.as_str())
                    .insert(rows)
                    .await?;
                Ok(id)
            })
            .await;
        cache::forget_cached();
        result
    }

    /// List stored entries by ID, including disabled entries.
    /// # Errors
    /// Fails when a stored entry cannot be read.
    pub async fn entries(&self) -> laravel::Result<Vec<PolicyEntry>> {
        self.config
            .connection()?
            .table(self.config.tables.policies.as_str())
            .use_write_connection()
            .order_by("id")
            .get()
            .await
    }

    /// Enable or disable an existing entry.
    /// # Errors
    /// Fails for an invalid or unknown entry ID or when a query fails.
    pub async fn set_enabled(&self, id: &Key, enabled: bool) -> laravel::Result<()> {
        self.validate_id(id)?;
        let connection = self.config.connection()?;
        let entry = self.entry(&connection, id);
        let result = connection
            .transaction(async |_| {
                if entry.update(values! { enabled: enabled }).await? == 0 && !entry.exists().await?
                {
                    return Err(not_found(id).into());
                }
                Ok(())
            })
            .await;
        cache::forget_cached();
        result
    }

    /// Delete an entry and its permission links.
    /// # Errors
    /// Fails for an invalid or unknown entry ID or when a query fails.
    pub async fn delete(&self, id: &Key) -> laravel::Result<()> {
        self.validate_id(id)?;
        let connection = self.config.connection()?;
        let result = connection
            .transaction(async |_| {
                if self.entry(&connection, id).delete().await? == 0 {
                    return Err(not_found(id).into());
                }
                // Some SQLite connections run with foreign key enforcement disabled.
                self.links(&connection, id).delete().await?;
                Ok(())
            })
            .await;
        cache::forget_cached();
        result
    }

    pub(crate) fn parse_id(&self, input: &str) -> Result<Key, PbacError> {
        let id = Key::parse(input, self.config.keys.primary);
        self.validate_id(&id)?;
        Ok(id)
    }

    fn validate_id(&self, id: &Key) -> Result<(), PbacError> {
        let valid = match (self.config.keys.primary, id) {
            (KeyType::Id, Key::Int(id)) => *id > 0,
            (KeyType::Uuid, Key::Text(id)) => Uuid::parse_str(id).is_ok(),
            (KeyType::Ulid, Key::Text(id)) => id.parse::<Ulid>().is_ok(),
            _ => false,
        };
        if valid {
            Ok(())
        } else {
            Err(PbacError::InvalidPolicyId { id: id.to_string() })
        }
    }

    fn entry(&self, connection: &Connection, id: &Key) -> Builder {
        connection
            .table(self.config.tables.policies.as_str())
            .use_write_connection()
            .filter(col("id").eq(id.bind(self.config.keys.primary)))
    }

    fn links(&self, connection: &Connection, id: &Key) -> Builder {
        connection
            .table(self.config.tables.policy_has_permissions.as_str())
            .filter(col(self.config.policy_pivot_key()).eq(id.bind(self.config.keys.primary)))
    }
}

fn not_found(id: &Key) -> PbacError {
    PbacError::PolicyEntryNotFound { id: id.to_string() }
}

#[derive(Debug)]
pub(crate) struct StoredPolicy {
    pub entry: PolicyEntry,
    pub permissions: HashSet<Key>,
}

struct LinkedPolicy {
    entry: PolicyEntry,
    permission: Option<Key>,
}

struct ContextText(String);

impl Decode for ContextText {
    fn decode(row: &Row, index: usize) -> laravel::Result<Self> {
        match String::decode(row, index) {
            Ok(text) => Ok(Self(text)),
            Err(_) => Ok(Self(String::from_utf8(Vec::<u8>::decode(row, index)?)?)),
        }
    }
}

impl FromRow for PolicyEntry {
    fn from_row(row: &Row) -> laravel::Result<Self> {
        let id: Key = row.try_get("id")?;
        let context = match (row.try_get("context_type")?, row.try_get("context_id")?) {
            (None, None) => None,
            (Some(ContextText(morph)), Some(ContextText(key))) => Some(Context::new(morph, key)),
            _ => return Err(PbacError::InvalidPolicyContext { id: id.to_string() }.into()),
        };
        Ok(Self {
            id,
            name: row.try_get("name")?,
            applies_to: row.try_get("applies_to")?,
            context,
            all_permissions: row.try_get("all_permissions")?,
            enabled: row.try_get("enabled")?,
        })
    }
}

impl FromRow for LinkedPolicy {
    fn from_row(row: &Row) -> laravel::Result<Self> {
        Ok(Self {
            entry: PolicyEntry::from_row(row)?,
            permission: row.try_get("permission_id")?,
        })
    }
}

/// A single statement reads the entries and links from the same database snapshot.
pub(crate) async fn enabled_entries(
    connection: &Connection,
    config: &PbacConfig,
) -> laravel::Result<Arc<[StoredPolicy]>> {
    if let Some(cache) = cache::policy_entries(connection, config).await {
        return cache
            .get_or_try_init(|| load_entries(connection, config))
            .await
            .cloned();
    }
    load_entries(connection, config).await
}

async fn load_entries(
    connection: &Connection,
    config: &PbacConfig,
) -> laravel::Result<Arc<[StoredPolicy]>> {
    let rows = connection
        .table(format!("{} as p", config.tables.policies))
        .use_write_connection()
        .left_join(
            format!("{} as link", config.tables.policy_has_permissions),
            col("p.id").eq(col(format!("link.{}", config.policy_pivot_key()))),
        )
        .select([
            "p.id",
            "p.name",
            "p.applies_to",
            "p.context_type",
            "p.context_id",
            "p.all_permissions",
            "p.enabled",
        ])
        .add_select([
            col(format!("link.{}", config.columns.permission_pivot_key)).alias("permission_id")
        ])
        .filter(col("p.enabled").eq(true))
        .order_by("p.id")
        .get::<LinkedPolicy>()
        .await?;
    let mut entries: Vec<StoredPolicy> = Vec::new();
    for LinkedPolicy { entry, permission } in rows {
        if entries.last().is_none_or(|last| last.entry.id != entry.id) {
            entries.push(StoredPolicy {
                entry,
                permissions: HashSet::new(),
            });
        }
        if let Some(permission) = permission {
            entries
                .last_mut()
                .expect("entry for the current row")
                .permissions
                .insert(permission);
        }
    }
    Ok(entries.into())
}
