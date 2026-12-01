use laravel::Application;
use laravel::config::Env;
use laravel::config::database::ConnectionConfig;
use laravel::db::DatabaseManager;
use laravel::model::model;
use laravel_pbac::{
    HasRoles, Pbac, PbacConfig, PbacServiceProvider, Role, Target, current_organisation,
    with_organisation, without_organisation,
};

#[model]
pub struct User {
    pub id: i64,
    pub name: String,
}

#[model]
pub struct Post {
    pub id: i64,
    pub title: String,
}

fn memory() -> ConnectionConfig {
    let mut config =
        ConnectionConfig::new("sqlite::memory:").initialize("PRAGMA foreign_keys = ON");
    config.max_connections = 1;
    config.idle_timeout = None;
    config.max_lifetime = None;
    config
}

fn application(configure: impl FnOnce(&mut PbacConfig) + 'static) -> Application {
    Application::configure()
        .replace_env(Env::from_iter([("APP_ENV", "testing")]))
        .with_providers(|providers| {
            providers.add(PbacServiceProvider);
        })
        .with_config(move |config, _| {
            config.database.default = "primary".into();
            config.database.add_connection("primary", memory());
            configure(config.section_mut::<PbacConfig>());
        })
        .refresh_database()
        .create()
}

async fn statement(app: &Application, sql: &'static str) -> laravel::Result<()> {
    app.resolve::<DatabaseManager>()
        .await
        .default_connection()?
        .query(sql)
        .statement()
        .await?;
    Ok(())
}

/// The host application's own tables: users act, posts are targets.
async fn fixtures(app: &Application) -> laravel::Result<(User, User, Post, Post)> {
    statement(
        app,
        "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL)",
    )
    .await?;
    statement(
        app,
        "CREATE TABLE posts (id INTEGER PRIMARY KEY, title TEXT NOT NULL)",
    )
    .await?;
    let taylor = User::create().name("Taylor".to_owned()).await?;
    let abigail = User::create().name("Abigail".to_owned()).await?;
    let first = Post::create().title("First".to_owned()).await?;
    let second = Post::create().title("Second".to_owned()).await?;
    Ok((taylor, abigail, first, second))
}

async fn schema(app: &Application) -> laravel::Result<Vec<String>> {
    let rows = app
        .resolve::<DatabaseManager>()
        .await
        .default_connection()?
        .query("SELECT name FROM sqlite_master WHERE name NOT LIKE 'sqlite_%' ORDER BY name")
        .select()
        .await?;
    rows.iter().map(|row| row.try_get("name")).collect()
}

#[tokio::test]
async fn the_migrations_follow_the_organisation_setting() -> laravel::Result<()> {
    let app = application(|_| {});
    app.scope(async || {
        let names = schema(&app).await?;
        for expected in [
            "model_has_roles",
            "permissions",
            "role_has_permissions",
            "roles",
            "roles_name_unique",
            "role_has_permissions_broad_unique",
            "role_has_permissions_target_unique",
        ] {
            assert!(
                names.iter().any(|name| name == expected),
                "missing {expected} in {names:?}"
            );
        }
        assert!(!names.iter().any(|name| name == "roles_global_name_unique"));
        assert!(
            statement(&app, "SELECT organisation_id FROM roles")
                .await
                .is_err(),
            "no organisation column while organisations are disabled"
        );

        let migrations = app
            .resolve::<DatabaseManager>()
            .await
            .default_connection()?
            .query("SELECT migration FROM migrations ORDER BY migration")
            .select()
            .await?;
        let migrations: Vec<String> = migrations
            .iter()
            .map(|row| row.try_get("migration"))
            .collect::<Result<_, _>>()?;
        assert_eq!(
            migrations,
            [
                "0001_01_01_000001_create_roles_table",
                "0001_01_01_000002_create_permissions_table",
                "0001_01_01_000003_create_role_has_permissions_table",
                "0001_01_01_000004_create_model_has_roles_table",
            ],
            "the names of laravel-pbac's migrations, so a shared database counts them as run"
        );
        Ok::<_, laravel::Error>(())
    })
    .await?;

    let organisations = application(|config| config.organisation_enabled = true);
    organisations
        .scope(async || {
            let names = schema(&organisations).await?;
            for expected in ["roles_global_name_unique", "roles_organisation_name_unique"] {
                assert!(
                    names.iter().any(|name| name == expected),
                    "missing {expected} in {names:?}"
                );
            }
            statement(&organisations, "SELECT organisation_id FROM roles").await
        })
        .await
}

#[tokio::test]
async fn a_broad_grant_allows_the_ability_and_an_unmanaged_ability_stays_undecided()
-> laravel::Result<()> {
    let app = application(|_| {});
    app.scope(async || {
        let (taylor, abigail, ..) = fixtures(&app).await?;
        let editor = Role::find_or_create("editor", None).await?;
        editor.give_permission_to("posts.edit", None).await?;
        taylor.assign_role(&editor).await?;
        taylor.assign_role(&editor).await?;

        let pbac = app.resolve::<Pbac>().await;
        let allowed = pbac
            .inspect(&taylor, "posts.edit", None)
            .await?
            .expect("managed");
        assert!(allowed.allowed());
        assert_eq!(allowed.reason(), "pbac.role_permission_allowed");

        let denied = pbac
            .inspect(&abigail, "posts.edit", None)
            .await?
            .expect("managed");
        assert!(denied.denied());
        assert_eq!(denied.reason(), "pbac.no_matching_role_permission");

        assert!(pbac.inspect(&taylor, "billing.view", None).await?.is_none());
        assert!(!pbac.allows(&taylor, "billing.view", None).await?);
        assert!(taylor.has_role(&editor).await?);

        taylor.remove_role(&editor).await?;
        assert!(!pbac.allows(&taylor, "posts.edit", None).await?);
        Ok(())
    })
    .await
}

#[tokio::test]
async fn an_unmanaged_ability_is_denied_when_pbac_manages_every_ability() -> laravel::Result<()> {
    let app = application(|config| config.manage_existing_permissions_only = false);
    app.scope(async || {
        let (taylor, ..) = fixtures(&app).await?;
        let decision = app
            .resolve::<Pbac>()
            .await
            .inspect(&taylor, "billing.view", None)
            .await?
            .expect("decided");
        assert_eq!(decision.reason(), "pbac.permission_not_found");
        Ok(())
    })
    .await
}

#[tokio::test]
async fn a_targeted_grant_only_covers_its_target() -> laravel::Result<()> {
    let app = application(|_| {});
    app.scope(async || {
        let (taylor, abigail, first, second) = fixtures(&app).await?;
        let pbac = app.resolve::<Pbac>().await;

        let owner = Role::find_or_create("first-owner", None).await?;
        owner
            .give_permission_to("posts.delete", Some(&Target::of(&first)))
            .await?;
        owner
            .give_permission_to("posts.delete", Some(&Target::of(&first)))
            .await?;
        taylor.assign_role(&owner).await?;

        assert!(
            pbac.allows(&taylor, "posts.delete", Some(Target::of(&first)))
                .await?
        );
        assert!(
            !pbac
                .allows(&taylor, "posts.delete", Some(Target::of(&second)))
                .await?
        );
        assert!(!pbac.allows(&taylor, "posts.delete", None).await?);

        let moderator = Role::find_or_create("moderator", None).await?;
        moderator.give_permission_to("posts.delete", None).await?;
        abigail.assign_role(&moderator).await?;
        assert!(
            pbac.allows(&abigail, "posts.delete", Some(Target::of(&second)))
                .await?
        );

        assert!(
            owner
                .has_permission_to("posts.delete", Some(&Target::of(&first)))
                .await?
        );
        owner
            .revoke_permission_to("posts.delete", Some(&Target::of(&first)))
            .await?;
        assert!(
            !pbac
                .allows(&taylor, "posts.delete", Some(Target::of(&first)))
                .await?
        );
        Ok(())
    })
    .await
}

#[tokio::test]
async fn organisation_roles_only_apply_inside_their_organisation() -> laravel::Result<()> {
    let app = application(|config| config.organisation_enabled = true);
    app.scope(async || {
        let (taylor, ..) = fixtures(&app).await?;
        let pbac = app.resolve::<Pbac>().await;

        let acme_admin = Role::find_or_create("admin", Some(1.into())).await?;
        acme_admin
            .give_permission_to("members.invite", None)
            .await?;
        let support = Role::find_or_create("support", None).await?;
        support.give_permission_to("tickets.view", None).await?;
        taylor.assign_role(&acme_admin).await?;
        taylor.assign_role(&support).await?;

        assert!(!pbac.allows(&taylor, "members.invite", None).await?);
        assert!(with_organisation(1, pbac.allows(&taylor, "members.invite", None)).await?);
        assert!(!with_organisation(2, pbac.allows(&taylor, "members.invite", None)).await?);

        // Global roles apply in every organisation and outside of one.
        assert!(pbac.allows(&taylor, "tickets.view", None).await?);
        assert!(with_organisation(2, pbac.allows(&taylor, "tickets.view", None)).await?);

        assert_eq!(taylor.permission_names().await?, ["tickets.view"]);
        assert_eq!(
            with_organisation(1, taylor.permission_names()).await?,
            ["members.invite", "tickets.view"]
        );

        let scope = with_organisation(1, async {
            assert_eq!(current_organisation(), Some(1.into()));
            without_organisation(async { current_organisation() }).await
        })
        .await;
        assert_eq!(scope, None);
        assert_eq!(current_organisation(), None);
        Ok(())
    })
    .await
}

#[tokio::test]
async fn role_names_resolve_strictly_within_their_scope() -> laravel::Result<()> {
    let app = application(|config| config.organisation_enabled = true);
    app.scope(async || {
        let acme_admin = Role::find_or_create("admin", Some(1.into())).await?;
        let global_admin = Role::find_or_create("admin", None).await?;
        let other_admin = Role::find_or_create("admin", Some(2.into())).await?;
        assert_ne!(acme_admin.id, global_admin.id);
        assert_ne!(acme_admin.id, other_admin.id);

        let error = Role::named("admin")
            .await
            .expect_err("no active organisation");
        assert!(
            error.to_string().contains("no active organisation"),
            "{error}"
        );
        assert_eq!(
            with_organisation(1, Role::named("admin")).await?.id,
            acme_admin.id
        );
        assert_eq!(Role::global("admin").await?.id, global_admin.id);
        assert!(with_organisation(3, Role::named("admin")).await.is_err());
        Ok(())
    })
    .await
}

#[tokio::test]
async fn the_database_rejects_duplicate_roles_and_grants() -> laravel::Result<()> {
    let app = application(|config| config.organisation_enabled = true);
    app.scope(async || {
        statement(&app, "INSERT INTO roles (name) VALUES ('editor')").await?;
        assert!(
            statement(&app, "INSERT INTO roles (name) VALUES ('editor')").await.is_err(),
            "a global role name is unique"
        );
        statement(&app, "INSERT INTO roles (name, organisation_id) VALUES ('editor', 1)").await?;

        statement(&app, "INSERT INTO permissions (name) VALUES ('posts.edit')").await?;
        statement(&app, "INSERT INTO role_has_permissions (role_id, permission_id) VALUES (1, 1)").await?;
        assert!(
            statement(&app, "INSERT INTO role_has_permissions (role_id, permission_id) VALUES (1, 1)")
                .await
                .is_err(),
            "a broad grant is unique although its target columns are NULL"
        );
        assert!(
            statement(
                &app,
                "INSERT INTO role_has_permissions (role_id, permission_id, target_type) VALUES (1, 1, 'post')"
            )
            .await
            .is_err(),
            "a target needs both columns"
        );
        Ok(())
    })
    .await
}

#[tokio::test]
async fn traces_record_each_step_and_redact_in_production() -> laravel::Result<()> {
    let app = application(|_| {});
    app.scope(async || {
        let (taylor, ..) = fixtures(&app).await?;
        let editor = Role::find_or_create("editor", None).await?;
        editor.give_permission_to("posts.edit", None).await?;
        taylor.assign_role(&editor).await?;

        let decision = app
            .resolve::<Pbac>()
            .await
            .inspect(&taylor, "posts.edit", None)
            .await?
            .expect("managed");
        assert_eq!(
            decision.trace().formatted(),
            "role_permission_query(allowed=true, targeted=false) → role_permission_allowed"
        );
        Ok::<_, laravel::Error>(())
    })
    .await?;

    let production = application(|config| config.production = true);
    production
        .scope(async || {
            let (taylor, ..) = fixtures(&production).await?;
            // Taylor has no role, so the check is decided and denied.
            Role::find_or_create("editor", None)
                .await?
                .give_permission_to("posts.edit", None)
                .await?;
            let decision = production
                .resolve::<Pbac>()
                .await
                .inspect(&taylor, "posts.edit", None)
                .await?
                .expect("managed");
            assert_eq!(
                decision.trace().formatted(),
                "role_permission_query → no_matching_role_permission"
            );
            Ok(())
        })
        .await
}
