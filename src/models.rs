use laravel::db::{self, AnyRow, Builder, Condition, FromRow, IntoExpr, Values, col};

use crate::cache;
use crate::config::PbacConfig;
use crate::key::Key;
use crate::target::Target;

/// The package config the application set up. Roles and permissions read their table and column
/// names from it, which a `#[model]` can't do because its table name is fixed at compile time.
pub(crate) fn settings() -> PbacConfig {
    laravel::config().section::<PbacConfig>().clone()
}

/// A role. `organisation_id` is `None` for a global role, and always `None` while organisations
/// are disabled.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Role {
    pub id: Key,
    pub organisation_id: Option<Key>,
    pub name: String,
}

/// A permission, which a role is granted for every model or for one target model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Permission {
    pub id: Key,
    pub name: String,
}

impl FromRow for Role {
    fn from_row(row: &AnyRow) -> laravel::Result<Self> {
        Ok(Self {
            id: row.try_get("id")?,
            organisation_id: if row.column_names().contains(&"organisation_id") {
                row.try_get::<Option<Key>>("organisation_id")?
            } else {
                None
            },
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
    fn query(config: &PbacConfig) -> Builder {
        db::table(config.tables.permissions.as_str()).select(["id", "name"])
    }

    /// Find the permission named `name`.
    ///
    /// # Errors
    ///
    /// Fails when the query fails.
    pub async fn find_by_name(name: &str) -> laravel::Result<Option<Self>> {
        if let Some(permission) = cache::permission(name) {
            return Ok(permission);
        }
        let permission = Self::query(&settings())
            .filter(col("name").eq(name))
            .first::<Self>()
            .await?;
        cache::remember_permission(name, permission.as_ref());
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

impl Role {
    fn query(config: &PbacConfig) -> Builder {
        let query = db::table(config.tables.roles.as_str());
        if config.organisation_enabled {
            query.select((
                "id",
                col(config.columns.organisation_foreign_key.as_str()).alias("organisation_id"),
                "name",
            ))
        } else {
            query.select(["id", "name"])
        }
    }

    fn in_scope(organisation: Option<&Key>, config: &PbacConfig) -> Option<Condition> {
        config.organisation_enabled.then(|| {
            col(config.columns.organisation_foreign_key.as_str())
                .eq(Key::bind_option(organisation, config.keys.organisation))
        })
    }

    /// Find the role named `name` in `organisation`, or the global one for `None`. With
    /// organisations disabled, `organisation` is ignored.
    ///
    /// # Errors
    ///
    /// Fails when the query fails.
    pub async fn find_by_name(
        name: &str,
        organisation: Option<Key>,
    ) -> laravel::Result<Option<Self>> {
        let config = settings();
        let mut query = Self::query(&config).filter(col("name").eq(name));
        if let Some(scope) = Self::in_scope(organisation.as_ref(), &config) {
            query = query.filter(scope);
        }
        query.first().await
    }

    /// Find the role with the key `id`.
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

    /// Find the role named `name` in `organisation`, or create it.
    ///
    /// # Errors
    ///
    /// Fails when a query fails.
    pub async fn find_or_create(name: &str, organisation: Option<Key>) -> laravel::Result<Self> {
        if let Some(role) = Self::find_by_name(name, organisation.clone()).await? {
            return Ok(role);
        }
        let config = settings();
        let organisation = organisation.filter(|_| config.organisation_enabled);
        let mut row = Values::new().set("name", name.to_owned());
        if config.organisation_enabled {
            row = row.set(
                &config.columns.organisation_foreign_key,
                Key::bind_option(organisation.as_ref(), config.keys.organisation),
            );
        }
        let id = insert(&config.tables.roles, row, &config).await?;
        cache::forget_cached();
        Ok(Self {
            id,
            organisation_id: organisation,
            name: name.to_owned(),
        })
    }

    /// Grant `permission` to the role, for every model or only for `target`. Creates the
    /// permission when none has that name.
    ///
    /// # Errors
    ///
    /// Fails when a query fails.
    pub async fn give_permission_to(
        &self,
        permission: &str,
        target: Option<&Target>,
    ) -> laravel::Result<()> {
        let permission = Permission::find_or_create(permission).await?;
        let config = settings();
        let columns = &config.columns;
        let grant = Values::new()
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
            );
        db::table(config.tables.role_has_permissions.as_str())
            .update_or_insert(grant, Values::new())
            .await?;
        cache::forget_cached();
        Ok(())
    }

    /// Revoke a grant that [`give_permission_to`](Self::give_permission_to) made with the same
    /// arguments.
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
