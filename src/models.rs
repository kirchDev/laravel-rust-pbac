use std::fmt;

use laravel::db::{
    self, AnyConnection, AnyRow, Builder, Condition, FromRow, IntoExpr, Values, col,
};

use crate::cache;
use crate::config::PbacConfig;
use crate::context::{Context, Place, describe};
use crate::error::PbacError;
use crate::key::Key;
use crate::target::Target;

/// The package config the application set up. Roles and permissions read their table and column
/// names from it, which a `#[model]` can't do because its table name is fixed at compile time.
pub(crate) fn settings() -> PbacConfig {
    laravel::config().section::<PbacConfig>().clone()
}

/// A role. It is global, or it belongs to one model — its context — for as long as it exists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Role {
    pub id: Key,
    /// The model the role belongs to, `None` for a global role.
    pub context: Option<Context>,
    pub name: String,
}

/// A role as a role call names it: by name or by key. Either is looked up in the call's place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RoleRef {
    Name(String),
    Id(Key),
}

impl fmt::Display for RoleRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Name(name) => f.write_str(name),
            Self::Id(id) => write!(f, "{id}"),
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
        Self::Id(role.id)
    }
}

impl From<&Role> for RoleRef {
    fn from(role: &Role) -> Self {
        Self::Id(role.id.clone())
    }
}

/// A permission, which a role is granted for every model or for one target model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Permission {
    pub id: Key,
    pub name: String,
}

impl FromRow for Role {
    fn from_row(row: &AnyRow) -> laravel::Result<Self> {
        let morph: Option<String> = row.try_get("context_type")?;
        let id: Option<String> = row.try_get("context_id")?;
        Ok(Self {
            id: row.try_get("id")?,
            context: morph.zip(id).map(|(morph, id)| Context::new(morph, id)),
            name: row.try_get("name")?,
        })
    }
}

impl FromRow for Permission {
    fn from_row(row: &AnyRow) -> laravel::Result<Self> {
        Ok(Self {
            id: row.try_get("id")?,
            name: row.try_get("name")?,
        })
    }
}

/// Insert `row` into `table` and return the new row's key: the generated UUID or ULID, or the
/// key the database assigned.
async fn insert(table: &str, row: Values, config: &PbacConfig) -> laravel::Result<Key> {
    let now = laravel::now();
    let row = row.set("created_at", now.clone()).set("updated_at", now);
    match Key::generate(config.keys.primary) {
        Some(key) => {
            db::table(table)
                .insert(row.set("id", key.bind(config.keys.primary)))
                .await?;
            Ok(key)
        }
        None => Ok(Key::Int(db::table(table).insert_get_id(row, "id").await?)),
    }
}

impl Permission {
    /// Find the permission named `name`.
    ///
    /// # Errors
    ///
    /// Fails when the query fails.
    pub async fn find_by_name(name: &str) -> laravel::Result<Option<Self>> {
        Self::find_on(&db::default_connection()?, &settings(), name).await
    }

    pub(crate) async fn find_on(
        connection: &AnyConnection,
        config: &PbacConfig,
        name: &str,
    ) -> laravel::Result<Option<Self>> {
        let table = &config.tables.permissions;
        if let Some(permission) = cache::permission(connection, table, name).await {
            return Ok(permission);
        }
        let permission = connection
            .table(table.as_str())
            .use_write_connection()
            .select(["id", "name"])
            .filter(col("name").eq(name))
            .first::<Self>()
            .await?;
        cache::remember_permission(connection, table, name, permission.as_ref()).await;
        Ok(permission)
    }

    /// Find the permission named `name`, or create it.
    ///
    /// # Errors
    ///
    /// Fails when a query fails.
    pub async fn find_or_create(name: &str) -> laravel::Result<Self> {
        if let Some(permission) = Self::find_by_name(name).await? {
            return Ok(permission);
        }
        let config = settings();
        let id = insert(
            &config.tables.permissions,
            Values::new().set("name", name.to_owned()),
            &config,
        )
        .await?;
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
    fn query(config: &PbacConfig) -> Builder {
        let roles = config.tables.roles.as_str();
        db::table(roles).select(role_columns(roles))
    }

    async fn find_in(
        role: &RoleRef,
        context: Option<&Context>,
        config: &PbacConfig,
    ) -> laravel::Result<Option<Self>> {
        let query = Self::query(config).filter(in_context(&config.tables.roles, context));
        match role {
            RoleRef::Name(name) => query.filter(col("name").eq(name.clone())),
            RoleRef::Id(id) => query.filter(col("id").eq(id.bind(config.keys.primary))),
        }
        .first()
        .await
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
        Self::query(&config)
            .filter(col("id").eq(id.bind(config.keys.primary)))
            .first()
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
        if let Some(role) = Self::find_in(&name.into(), context.as_ref(), &config).await? {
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
        let id = insert(&config.tables.roles, row, &config).await?;
        cache::forget_cached();
        Ok(Self {
            id,
            context,
            name: name.to_owned(),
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
        if let Some(name) = condition
            && config.conditions.get(name).is_none()
        {
            return Err(PbacError::UnknownCondition {
                condition: name.to_owned(),
            }
            .into());
        }

        let changed = db::transaction(async |_| {
            // A unique index with nullable target columns cannot serialize broad grants.
            if Self::query(&config)
                .filter(col("id").eq(self.id.bind(config.keys.primary)))
                .lock_for_update()
                .first::<Self>()
                .await?
                .is_none()
            {
                return Err(PbacError::RoleNotFound {
                    role: self.id.to_string(),
                    place: describe(self.context.as_ref()),
                }
                .into());
            }

            let permission = Permission::find_or_create(permission).await?;
            let grants = db::table(config.tables.role_has_permissions.as_str());
            let existing = grants
                .clone()
                .filter(self.grant(&permission, target, &config))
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
                grants
                    .insert(
                        Values::new()
                            .set(&columns.role_pivot_key, self.id.bind(config.keys.primary))
                            .set(
                                &columns.permission_pivot_key,
                                permission.id.bind(config.keys.primary),
                            )
                            .set(
                                "target_type",
                                target.map(|target| target.morph().to_owned()),
                            )
                            .set(
                                &columns.target_morph_key,
                                target.map_or_else(
                                    || Key::bind_option(None, config.keys.target_morph).into_expr(),
                                    Target::key,
                                ),
                            )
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
        let Some(permission) = Permission::find_by_name(permission).await? else {
            return Ok(());
        };
        let config = settings();
        db::table(config.tables.role_has_permissions.as_str())
            .filter(self.grant(&permission, target, &config))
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
        let Some(permission) = Permission::find_by_name(permission).await? else {
            return Ok(false);
        };
        let config = settings();
        db::table(config.tables.role_has_permissions.as_str())
            .filter(self.grant(&permission, target, &config))
            .exists()
            .await
    }

    fn grant(
        &self,
        permission: &Permission,
        target: Option<&Target>,
        config: &PbacConfig,
    ) -> Condition {
        let columns = &config.columns;
        let base = col(columns.role_pivot_key.as_str()).eq(self.id.bind(config.keys.primary))
            & col(columns.permission_pivot_key.as_str())
                .eq(permission.id.bind(config.keys.primary));
        match target {
            None => {
                base & col("target_type").is_null()
                    & col(columns.target_morph_key.as_str()).is_null()
            }
            Some(target) => {
                base & col("target_type").eq(target.morph())
                    & col(columns.target_morph_key.as_str()).eq(target.key())
            }
        }
    }
}
