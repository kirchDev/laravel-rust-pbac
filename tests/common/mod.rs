//! The test application each test boots its own copy of, and the host models the tests use.
#![allow(dead_code)]

use laravel::config::database::ConnectionConfig;
use laravel::db::{self, DatabaseManager, values};
use laravel::foundation::ApplicationBuilder;
use laravel::model::model;
use laravel::str::Uuid;
use laravel::testing::prelude::*;
use laravel_pbac::{KeyType, Pbac, PbacConfig, PbacServiceProvider, Role};

/// A host model that holds roles.
#[model]
pub struct User {
    pub id: i64,
    pub name: String,
}

/// A host model that grants target.
#[model]
pub struct Post {
    pub id: i64,
    pub user_id: i64,
}

/// A host model keyed by UUID, under a morph type of its own.
#[model(morph = "member")]
pub struct Member {
    pub id: Uuid,
    pub name: String,
}

/// A host model that roles belong to.
#[model]
pub struct Organisation {
    pub id: i64,
    pub name: String,
}

/// A second kind of context, keyed by UUID.
#[model]
pub struct Team {
    pub id: Uuid,
    pub name: String,
}

/// One in-memory SQLite database for the whole test: a second connection would open a second,
/// empty database.
fn memory() -> ConnectionConfig {
    let mut connection =
        ConnectionConfig::new("sqlite::memory:").initialize("PRAGMA foreign_keys = ON");
    connection.max_connections = 1;
    connection.idle_timeout = None;
    connection.max_lifetime = None;
    connection
}

/// The test application without migrating its database, for tests about booting.
pub fn unmigrated() -> ApplicationBuilder {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_providers(|providers| {
            providers.add(PbacServiceProvider);
        })
        .with_config(|config, _| {
            config.database.default = "primary".into();
            config.database.add_connection("primary", memory());
        })
        .with_routing(|routing, _| {
            routing.api(|route| {
                route.get("/check-twice", check_twice);
            });
        })
}

pub fn configure() -> ApplicationBuilder {
    unmigrated().refresh_database()
}

/// `builder` with the package config changed by `change`.
pub fn changing(
    builder: ApplicationBuilder,
    change: impl FnOnce(&mut PbacConfig) + 'static,
) -> ApplicationBuilder {
    builder.with_config(move |config, _| change(config.section_mut::<PbacConfig>()))
}

/// `configure()` with the package config changed by `change`.
pub fn configure_with(change: impl FnOnce(&mut PbacConfig) + 'static) -> ApplicationBuilder {
    changing(configure(), change)
}

pub fn create() -> Application {
    configure().create()
}

pub fn with_permission_conditions() -> Application {
    configure_with(register_permission_conditions).create()
}

pub fn with_inherited_permission_conditions() -> Application {
    configure_with(|config| {
        register_permission_conditions(config);
        config.holder_models.register::<Organisation>(None);
    })
    .create()
}

pub fn register_permission_conditions(config: &mut PbacConfig) {
    config
        .conditions
        .register("owns-post", |input| {
            Box::pin(async move {
                let Some(user) = input.actor.downcast_ref::<User>() else {
                    return Ok(false);
                };
                let Some(post) = input.record.downcast_ref::<Post>() else {
                    return Ok(false);
                };
                Ok(user.id == post.user_id
                    && input.permission.name == "posts.update"
                    && input
                        .contexts
                        .iter()
                        .any(|context| context.morph() == "team"))
            })
        })
        .expect("nonempty name");
    config
        .conditions
        .register("always", |_| Box::pin(async { Ok(true) }))
        .expect("nonempty name");
    config
        .conditions
        .register("unavailable", |_| {
            Box::pin(async { Err(std::io::Error::other("condition unavailable").into()) })
        })
        .expect("nonempty name");
}

pub fn managing_every_ability() -> Application {
    configure_with(|config| config.manage_existing_permissions_only = false).create()
}

pub fn redacting() -> Application {
    configure()
        .with_envs([("PBAC_TRACE_REDACT", "true")])
        .create()
}

pub fn with_holders() -> Application {
    configure_with(|config| {
        config
            .holder_models
            .register::<Organisation>(Some("retired_at"));
    })
    .create()
}

pub fn with_custom_schema() -> Application {
    configure_with(|config| {
        config.tables.roles = "acl_roles".to_owned();
        config.tables.permissions = "acl_permissions".to_owned();
        config.tables.role_has_permissions = "acl_grants".to_owned();
        config.tables.model_has_roles = "acl_assignments".to_owned();
        config.tables.assignment_locks = "acl_locks".to_owned();
        config.tables.policies = "acl_policies".to_owned();
        config.tables.policy_has_permissions = "acl_policy_permissions".to_owned();
        config.columns.role_pivot_key = "role_uuid".to_owned();
        config.columns.permission_pivot_key = "permission_uuid".to_owned();
        config.columns.model_morph_key = "model_uuid".to_owned();
        config.columns.target_morph_key = "target_uuid".to_owned();
        config.keys.primary = KeyType::Uuid;
        config.keys.model_morph = KeyType::Uuid;
        config.keys.target_morph = KeyType::Uuid;
    })
    .create()
}

/// Run raw SQL on the default connection.
pub async fn statement(sql: impl Into<String>) -> laravel::Result<()> {
    laravel::resolve::<DatabaseManager>()
        .await?
        .default_connection()?
        .query(laravel::db::AssertSqlSafe(sql.into()))
        .statement()
        .await?;
    Ok(())
}

/// The first column of every row `sql` returns, as text.
pub async fn column(sql: impl Into<String>) -> laravel::Result<Vec<String>> {
    let rows = laravel::resolve::<DatabaseManager>()
        .await?
        .default_connection()?
        .query(laravel::db::AssertSqlSafe(sql.into()))
        .select()
        .await?;
    rows.iter().map(|row| row.try_get(0)).collect()
}

/// The names of the tables and indexes in the database.
pub async fn schema() -> laravel::Result<Vec<String>> {
    column("SELECT name FROM sqlite_master WHERE name NOT LIKE 'sqlite_%' ORDER BY name").await
}

/// The statements that created the tables and indexes of the database, as SQLite keeps them.
pub async fn definitions() -> laravel::Result<Vec<String>> {
    column(
        "SELECT sql FROM sqlite_master WHERE sql IS NOT NULL AND name NOT LIKE 'sqlite_%' \
         AND name <> 'migrations' ORDER BY tbl_name, type DESC, name",
    )
    .await
}

/// The host application's tables, with two users and two posts by the first.
pub async fn fixtures() -> laravel::Result<(User, User, Post, Post)> {
    statement("CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL)").await?;
    statement("CREATE TABLE posts (id INTEGER PRIMARY KEY, user_id INTEGER NOT NULL)").await?;
    let taylor = User::create().name("Taylor".to_owned()).await?;
    let abigail = User::create().name("Abigail".to_owned()).await?;
    let first = Post::create().user_id(taylor.id).await?;
    let second = Post::create().user_id(taylor.id).await?;
    Ok((taylor, abigail, first, second))
}

/// Two organisations and a team, in tables of their own.
pub async fn contexts() -> laravel::Result<(Organisation, Organisation, Team)> {
    statement("CREATE TABLE organisations (id INTEGER PRIMARY KEY, name TEXT NOT NULL)").await?;
    statement("CREATE TABLE teams (id TEXT PRIMARY KEY, name TEXT NOT NULL)").await?;
    let acme = Organisation::create().name("Acme".to_owned()).await?;
    let globex = Organisation::create().name("Globex".to_owned()).await?;
    let team = Team::create()
        .id(laravel::str::uuid7())
        .name("Platform".to_owned())
        .await?;
    Ok((acme, globex, team))
}

/// Assign `role` to `user` behind the package's back, so the package can't forget its cache.
pub async fn assign_directly(user: &User, role: &Role) -> laravel::Result<()> {
    db::table("model_has_roles")
        .insert(values! { role_id: role.id.clone(), model_type: "user", model_id: user.id })
        .await?;
    Ok(())
}

/// Checks one ability twice in one request, with an assignment made between the two checks.
pub async fn check_twice() -> laravel::Result<String> {
    let pbac = laravel::resolve::<Pbac>().await?;
    let user = User::query().first().await?.expect("a user");
    let before = pbac.allows(&user, "posts.edit", None).await?;
    if !before {
        assign_directly(&user, &Role::global("editor").await?).await?;
    }
    let after = pbac.allows(&user, "posts.edit", None).await?;
    Ok(format!("{before} {after}"))
}

pub fn with_record_access() -> Application {
    configure_with(|config| {
        config.holder_models.register::<Organisation>(None);
        register_permission_conditions(config);
        config.policies.insert(
            "deny-abigail".to_owned(),
            laravel_pbac::AccessPolicy::new(|check| {
                let target = check.target.and_then(laravel_pbac::Target::record::<Post>);
                Ok(target.filter(|post| post.user_id == 2).map(|_| false))
            }),
        );
    })
    .create()
}

pub fn with_runtime_replica() -> Application {
    unmigrated()
        .with_config(|config, _| {
            let mut connection = memory();
            connection.read = Some(laravel::config::database::Endpoint::new("sqlite::memory:"));
            connection.sticky = false;
            config.database.add_connection("primary", connection);
        })
        .create()
}

pub fn with_named_runtime() -> Application {
    changing(
        unmigrated().with_config(|config, _| {
            config.database.add_connection("access", memory());
        }),
        |config| config.connection = Some("access".to_owned()),
    )
    .create()
}

pub fn with_uuid_targets() -> Application {
    configure_with(|config| config.keys.target_morph = KeyType::Uuid).create()
}
