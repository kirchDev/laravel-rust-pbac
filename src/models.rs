use std::fmt;

use laravel::db::{self, Builder, Condition, Connection, FromRow, Row, Value, Values, col};

use crate::cache;
use crate::config::PbacConfig;
use crate::context::{Context, Place, describe};
use crate::error::PbacError;
use crate::key::{Key, morph_key};
use crate::target::Target;

/// The package config the application set up. Roles and permissions read their table and column
/// names from it, which a `#[model]` can't do because its table name is fixed at compile time.
pub(crate) fn settings() -> PbacConfig {
    laravel::config().section::<PbacConfig>().clone()
}

pub(crate) fn primary_key(
    id: &Key,
    connection: &Connection,
    config: &PbacConfig,
) -> laravel::Result<Value<'static>> {
    morph_key(&id.to_string(), config.keys.primary, connection.driver()).ok_or_else(|| {
        PbacError::InvalidPrimaryKey {
            key: id.to_string(),
        }
        .into()
    })
}

/// A role. It is global, or it belongs to one model — its context — for as long as it exists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Role {
    pub id: Key,
    /// The model the role belongs to, `None` for a global role.
    pub context: Option<Context>,
    pub name: String,
    connection: Option<RoleConnection>,
}

#[derive(Clone, Debug)]
struct RoleConnection(Connection);

impl PartialEq for RoleConnection {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self.0.configuration(), other.0.configuration())
    }
}

impl Eq for RoleConnection {}

/// A role as a role call names it: by name or by key. Either is looked up in the call's place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RoleRef {
    Name(String),
    Id(Key),
    Model(Role),
}

impl RoleRef {
    pub(crate) fn require_connection(&self, connection: &Connection) -> laravel::Result<()> {
        if let Self::Model(role) = self {
            role.require_connection(connection)?;
        }
        Ok(())
    }
}

impl fmt::Display for RoleRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Name(name) => f.write_str(name),
            Self::Id(id) => write!(f, "{id}"),
            Self::Model(role) => write!(f, "{}", role.id),
        }
    }
}

impl From<&str> for RoleRef {
    fn from(name: &str) -> Self {
        Self::Name(name.to_owned())
    }
}

impl From<String> for RoleRef {
    fn from(name: String) -> Self {
        Self::Name(name)
    }
}

impl From<&String> for RoleRef {
    fn from(name: &String) -> Self {
        Self::Name(name.clone())
    }
}

impl From<Key> for RoleRef {
    fn from(id: Key) -> Self {
        Self::Id(id)
    }
}

impl From<&Key> for RoleRef {
    fn from(id: &Key) -> Self {
        Self::Id(id.clone())
    }
}

impl From<Role> for RoleRef {
    fn from(role: Role) -> Self {
        Self::Model(role)
    }
}

impl From<&Role> for RoleRef {
    fn from(role: &Role) -> Self {
        Self::Model(role.clone())
    }
}

/// A permission, which a role is granted for every model or for one target model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Permission {
    pub id: Key,
    pub name: String,
}

impl FromRow for Role {
    fn from_row(row: &Row) -> laravel::Result<Self> {
        let morph: Option<String> = row.try_get("context_type")?;
        let id: Option<String> = row.try_get("context_id")?;
        Ok(Self {
            id: row.try_get("id")?,
            context: morph.zip(id).map(|(morph, id)| Context::new(morph, id)),
            name: row.try_get("name")?,
            connection: None,
        })
    }
}

impl FromRow for Permission {
    fn from_row(row: &Row) -> laravel::Result<Self> {
        Ok(Self {
            id: row.try_get("id")?,
            name: row.try_get("name")?,
        })
    }
}

/// Insert `row` into `table` and return the new row's key: the generated UUID or ULID, or the
/// key the database assigned.
async fn insert(
    connection: &Connection,
    table: &str,
    row: Values,
    config: &PbacConfig,
) -> laravel::Result<Key> {
    let now = laravel::now();
    let row = row.set("created_at", now.clone()).set("updated_at", now);
    // Keep an enclosing transaction usable after a failed insert.
    connection
        .transaction(async |_| {
            let query = connection.table(table);
            match Key::generate(config.keys.primary) {
                Some(key) => {
                    query
                        .insert(row.set("id", key.bind(config.keys.primary)))
                        .await?;
                    Ok(key)
                }
                None => Ok(Key::Int(query.insert_get_id(row, "id").await?)),
            }
        })
        .await
}

impl Permission {
    /// Find the permission named `name`.
    ///
    /// # Errors
    ///
    /// Fails when the query fails.
    pub async fn find_by_name(name: &str) -> laravel::Result<Option<Self>> {
        let config = settings();
        Self::find_on(&config.connection()?, &config, name).await
    }

    pub(crate) async fn find_on(
        connection: &Connection,
        config: &PbacConfig,
        name: &str,
    ) -> laravel::Result<Option<Self>> {
        let table = &config.tables.permissions;
        if let Some(permission) = cache::permission(connection, table, name).await {
            return Ok(permission);
        }
        let generation = cache::generation();
        let permission = connection
            .table(table.as_str())
            .use_write_connection()
            .select(["id", "name"])
            .filter(col("name").eq(name))
            .first::<Self>()
            .await?
            .filter(|permission| permission.name == name);
        cache::remember_permission(connection, table, name, permission.as_ref(), generation).await;
        Ok(permission)
    }

    /// Find the permission named `name`, or create it.
    ///
    /// # Errors
    ///
    /// Fails when a query fails.
    pub async fn find_or_create(name: &str) -> laravel::Result<Self> {
        let config = settings();
        Self::find_or_create_on(&config.connection()?, &config, name).await
    }

    async fn find_or_create_on(
        connection: &Connection,
        config: &PbacConfig,
        name: &str,
    ) -> laravel::Result<Self> {
        if let Some(permission) = Self::find_on(connection, config, name).await? {
            return Ok(permission);
        }
        let table = config.tables.permissions.as_str();
        let id = match insert(connection, table, Values::new().set("name", name), config).await {
            Ok(id) => id,
            Err(error) if db::is_unique_violation(&error) => {
                // A locking read sees the winning row even in a MySQL repeatable-read transaction.
                let permission = connection
                    .table(table)
                    .select(["id", "name"])
                    .filter(col("name").eq(name))
                    .shared_lock()
                    .first::<Self>()
                    .await?
                    .filter(|permission| permission.name == name)
                    .ok_or(error)?;
                cache::forget_cached();
                return Ok(permission);
            }
            Err(error) => return Err(error),
        };
        cache::forget_cached();
        Ok(Self {
            id,
            name: name.to_owned(),
        })
    }
}

/// The columns a [`Role`] is read from, of the roles table under the name `table`.
pub(crate) fn role_columns(table: &str) -> [String; 4] {
    ["id", "name", "context_type", "context_id"].map(|column| format!("{table}.{column}"))
}

/// The roles of `context`, or the global roles for `None`.
pub(crate) fn in_context(table: &str, context: Option<&Context>) -> Condition {
    match context {
        None => col(format!("{table}.context_type")).is_null(),
        Some(context) => {
            col(format!("{table}.context_type")).eq(context.morph().to_owned())
                & col(format!("{table}.context_id")).eq(context.id().to_owned())
        }
    }
}

impl Role {
    pub(crate) fn on_connection(mut self, connection: &Connection) -> Self {
        self.connection = Some(RoleConnection(connection.clone()));
        self
    }

    fn matches_connection(&self, connection: &Connection) -> bool {
        self.connection.as_ref().is_some_and(|origin| {
            std::ptr::eq(origin.0.configuration(), connection.configuration())
        })
    }

    fn require_connection(&self, connection: &Connection) -> laravel::Result<()> {
        if self.matches_connection(connection) {
            return Ok(());
        }
        Err(PbacError::RoleConnectionMismatch {
            role: self.id.to_string(),
        }
        .into())
    }

    fn query(connection: &Connection, config: &PbacConfig) -> Builder {
        let roles = config.tables.roles.as_str();
        connection
            .table(roles)
            .use_write_connection()
            .select(role_columns(roles))
    }

    async fn find_in(
        role: &RoleRef,
        context: Option<&Context>,
        config: &PbacConfig,
    ) -> laravel::Result<Option<Self>> {
        let connection = config.connection()?;
        let query =
            Self::query(&connection, config).filter(in_context(&config.tables.roles, context));
        Ok(Self::find_from(query, role, &connection, config)
            .await?
            .filter(|role| role.context.as_ref() == context))
    }

    async fn find_from(
        query: Builder,
        role: &RoleRef,
        connection: &Connection,
        config: &PbacConfig,
    ) -> laravel::Result<Option<Self>> {
        role.require_connection(connection)?;
        let query = match role {
            RoleRef::Name(name) => query.filter(col("name").eq(name)),
            RoleRef::Id(id) | RoleRef::Model(Self { id, .. }) => {
                let Some(key) =
                    morph_key(&id.to_string(), config.keys.primary, connection.driver())
                else {
                    return Ok(None);
                };
                query.filter(col("id").eq(key))
            }
        };
        Ok(query
            .first::<Self>()
            .await?
            .filter(|found| match role {
                RoleRef::Name(name) => &found.name == name,
                RoleRef::Id(id) | RoleRef::Model(Self { id, .. }) => {
                    found.id.to_string() == id.to_string()
                }
            })
            .map(|found| found.on_connection(connection)))
    }

    /// Find the role named `name` among the roles of `place`.
    ///
    /// # Errors
    ///
    /// Fails when `place` is [`Place::Active`] and not exactly one context is active, or when the
    /// query fails.
    pub async fn find_by_name(
        name: &str,
        place: impl Into<Place>,
    ) -> laravel::Result<Option<Self>> {
        let context = place.into().resolve()?;
        Self::find_in(&name.into(), context.as_ref(), &settings()).await
    }

    /// Find the role with the key `id`, wherever it belongs.
    ///
    /// # Errors
    ///
    /// Fails when the query fails.
    pub async fn find(id: &Key) -> laravel::Result<Option<Self>> {
        let config = settings();
        let connection = config.connection()?;
        Self::find_from(
            Self::query(&connection, &config),
            &id.into(),
            &connection,
            &config,
        )
        .await
    }

    /// Find `role`, a name or a key, among the roles of `place`. The lookup never leaves the
    /// place, so a role of the same name elsewhere is not found.
    ///
    /// # Errors
    ///
    /// Fails when `place` is [`Place::Active`] and not exactly one context is active, when the
    /// place has no such role, or when the query fails.
    pub async fn resolve(
        role: impl Into<RoleRef>,
        place: impl Into<Place>,
    ) -> laravel::Result<Self> {
        let (role, place) = (role.into(), place.into());
        let context = place.resolve()?;
        Self::resolve_in(&role, context.as_ref(), &settings()).await
    }

    pub(crate) async fn resolve_in(
        role: &RoleRef,
        context: Option<&Context>,
        config: &PbacConfig,
    ) -> laravel::Result<Self> {
        Self::find_in(role, context, config).await?.ok_or_else(|| {
            PbacError::RoleNotFound {
                role: role.to_string(),
                place: describe(context),
            }
            .into()
        })
    }

    /// Find the role named `name` in the one active context.
    ///
    /// The lookup never falls back to a global role, so a forgotten context can't silently pick
    /// one of the same name. [`Role::global`] finds a global role.
    ///
    /// # Errors
    ///
    /// Fails when none or several contexts are active, when no role matches, or when the query
    /// fails.
    pub async fn named(name: &str) -> laravel::Result<Self> {
        Self::resolve(name, Place::Active).await
    }

    /// Find the global role named `name`.
    ///
    /// # Errors
    ///
    /// Fails when no global role has that name, or when the query fails.
    pub async fn global(name: &str) -> laravel::Result<Self> {
        Self::resolve(name, Place::Global).await
    }

    /// Find the role named `name` among the roles of `place`, or create it there. A role keeps
    /// the place it was created in.
    ///
    /// # Errors
    ///
    /// Fails when `place` is [`Place::Active`] and not exactly one context is active, or when a
    /// query fails.
    pub async fn find_or_create(name: &str, place: impl Into<Place>) -> laravel::Result<Self> {
        let context = place.into().resolve()?;
        let config = settings();
        let connection = config.connection()?;
        let scoped = Self::query(&connection, &config)
            .filter(in_context(&config.tables.roles, context.as_ref()));
        let role = RoleRef::from(name);
        if let Some(role) = Self::find_from(scoped.clone(), &role, &connection, &config)
            .await?
            .filter(|role| role.context == context)
        {
            return Ok(role);
        }
        let row = Values::new()
            .set("name", name.to_owned())
            .set(
                "context_type",
                context.as_ref().map(|context| context.morph().to_owned()),
            )
            .set(
                "context_id",
                context.as_ref().map(|context| context.id().to_owned()),
            );
        let id = match insert(&connection, &config.tables.roles, row, &config).await {
            Ok(id) => id,
            Err(error) if db::is_unique_violation(&error) => {
                return Self::find_from(scoped.shared_lock(), &role, &connection, &config)
                    .await?
                    .filter(|role| role.context == context)
                    .ok_or(error);
            }
            Err(error) => return Err(error),
        };
        cache::forget_cached();
        Ok(Self {
            id,
            context,
            name: name.to_owned(),
            connection: Some(RoleConnection(connection)),
        })
    }

    /// Grant `permission` to the role, for every model or only for `target`. Creates the
    /// permission when none has that name.
    ///
    /// # Errors
    ///
    /// Fails when the existing grant has a condition or a query fails.
    pub async fn give_permission_to(
        &self,
        permission: &str,
        target: Option<&Target>,
    ) -> laravel::Result<()> {
        self.give_permission(permission, target, None).await
    }

    /// Grant `permission` under a condition registered in [`PbacConfig::conditions`].
    /// Revoke an existing grant before changing its condition.
    ///
    /// # Errors
    ///
    /// Fails when the condition is unknown, the existing grant has a different condition,
    /// or a query fails.
    pub async fn give_permission_to_with_condition(
        &self,
        permission: &str,
        target: Option<&Target>,
        condition: &str,
    ) -> laravel::Result<()> {
        self.give_permission(permission, target, Some(condition))
            .await
    }

    async fn give_permission(
        &self,
        permission: &str,
        target: Option<&Target>,
        condition: Option<&str>,
    ) -> laravel::Result<()> {
        let config = settings();
        let connection = config.connection()?;
        let role_key = self.role_key(&connection, &config)?;
        let target = match target {
            Some(target) => Some((
                target.morph(),
                Self::target_key(target, &connection, &config)?,
            )),
            None => None,
        };
        if let Some(name) = condition
            && config.conditions.get(name).is_none()
        {
            return Err(PbacError::UnknownCondition {
                condition: name.to_owned(),
            }
            .into());
        }

        let changed = connection
            .transaction(async |_| {
                // Serialize the condition check and insertion on the role row.
                if Self::find_from(
                    Self::query(&connection, &config).lock_for_update(),
                    &RoleRef::from(&self.id),
                    &connection,
                    &config,
                )
                .await?
                .is_none()
                {
                    return Err(PbacError::RoleNotFound {
                        role: self.id.to_string(),
                        place: describe(self.context.as_ref()),
                    }
                    .into());
                }

                let permission =
                    Permission::find_or_create_on(&connection, &config, permission).await?;
                let permission_key = primary_key(&permission.id, &connection, &config)?;
                let grants = connection.table(config.tables.role_has_permissions.as_str());
                let existing = grants
                    .clone()
                    .filter(Self::grant(
                        role_key.clone(),
                        permission_key.clone(),
                        target.clone(),
                        &config,
                    ))
                    .lock_for_update()
                    .pluck::<Option<String>>("condition")
                    .await?;
                if existing.iter().any(|name| name.as_deref() != condition) {
                    return Err(PbacError::GrantConditionConflict {
                        permission: permission.name,
                    }
                    .into());
                }
                if existing.is_empty() {
                    let columns = &config.columns;
                    let (target_type, target_key) = target.map_or_else(
                        || (None, Key::bind_option(None, config.keys.target_morph)),
                        |(morph, key)| (Some(morph), key),
                    );
                    grants
                        .insert(
                            Values::new()
                                .set(&columns.role_pivot_key, role_key)
                                .set(&columns.permission_pivot_key, permission_key)
                                .set("target_type", target_type)
                                .set(&columns.target_morph_key, target_key)
                                .set("condition", condition.map(str::to_owned)),
                        )
                        .await?;
                }
                Ok(())
            })
            .await;
        cache::forget_cached();
        changed
    }

    /// Revoke the grant for `permission` and `target`, including one with a condition.
    ///
    /// # Errors
    ///
    /// Fails when a query fails.
    pub async fn revoke_permission_to(
        &self,
        permission: &str,
        target: Option<&Target>,
    ) -> laravel::Result<()> {
        let config = settings();
        let connection = config.connection()?;
        let role_key = self.role_key(&connection, &config)?;
        let target = match target {
            Some(target) => Some((
                target.morph(),
                Self::target_key(target, &connection, &config)?,
            )),
            None => None,
        };
        let Some(permission) = Permission::find_on(&connection, &config, permission).await? else {
            return Ok(());
        };
        let permission_key = primary_key(&permission.id, &connection, &config)?;
        connection
            .table(config.tables.role_has_permissions.as_str())
            .filter(Self::grant(role_key, permission_key, target, &config))
            .delete()
            .await?;
        cache::forget_cached();
        Ok(())
    }

    /// Whether the role has exactly this grant. A grant for every model doesn't count for a
    /// target here; [`Pbac::inspect`](crate::Pbac::inspect) is the check that combines them.
    ///
    /// # Errors
    ///
    /// Fails when a query fails.
    pub async fn has_permission_to(
        &self,
        permission: &str,
        target: Option<&Target>,
    ) -> laravel::Result<bool> {
        let config = settings();
        let connection = config.connection()?;
        if !self.matches_connection(&connection) {
            return Ok(false);
        }
        let Some(role_key) = morph_key(
            &self.id.to_string(),
            config.keys.primary,
            connection.driver(),
        ) else {
            return Ok(false);
        };
        let target = match target {
            Some(target) => {
                let Some(key) = target.morph_key(config.keys.target_morph, connection.driver())
                else {
                    return Ok(false);
                };
                Some((target.morph(), key))
            }
            None => None,
        };
        let Some(permission) = Permission::find_on(&connection, &config, permission).await? else {
            return Ok(false);
        };
        let permission_key = primary_key(&permission.id, &connection, &config)?;
        connection
            .table(config.tables.role_has_permissions.as_str())
            .use_write_connection()
            .filter(Self::grant(role_key, permission_key, target, &config))
            .exists()
            .await
    }

    fn role_key(
        &self,
        connection: &Connection,
        config: &PbacConfig,
    ) -> laravel::Result<Value<'static>> {
        self.require_connection(connection)?;
        morph_key(
            &self.id.to_string(),
            config.keys.primary,
            connection.driver(),
        )
        .ok_or_else(|| {
            PbacError::RoleNotFound {
                role: self.id.to_string(),
                place: describe(self.context.as_ref()),
            }
            .into()
        })
    }

    fn target_key(
        target: &Target,
        connection: &Connection,
        config: &PbacConfig,
    ) -> laravel::Result<Value<'static>> {
        target
            .morph_key(config.keys.target_morph, connection.driver())
            .ok_or_else(|| {
                PbacError::InvalidTargetKey {
                    target: target.to_string(),
                }
                .into()
            })
    }

    fn grant(
        role_key: Value<'static>,
        permission_key: Value<'static>,
        target: Option<(&str, Value<'static>)>,
        config: &PbacConfig,
    ) -> Condition {
        let columns = &config.columns;
        let base = col(columns.role_pivot_key.as_str()).eq(role_key)
            & col(columns.permission_pivot_key.as_str()).eq(permission_key);
        match target {
            None => {
                base & col("target_type").is_null()
                    & col(columns.target_morph_key.as_str()).is_null()
            }
            Some((morph, key)) => {
                base & col("target_type").eq(morph) & col(columns.target_morph_key.as_str()).eq(key)
            }
        }
    }
}
