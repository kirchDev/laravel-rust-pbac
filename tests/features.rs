use std::io::Write;
use std::sync::{Arc, Mutex};

use laravel::Application;
use laravel::config::Env;
use laravel::config::database::ConnectionConfig;
use laravel::db::{self, DatabaseManager, values};
use laravel::model::model;
use laravel::str::Uuid;
use laravel::testing::{MakesConsoleRequests, MakesHttpRequests};
use laravel_pbac::{
    HasRoles, KeyType, LogOn, Pbac, PbacConfig, PbacServiceProvider, Role, Target, cached,
    forget_cached,
};

#[model]
pub struct User {
    pub id: i64,
    pub name: String,
}

#[model(morph = "member")]
pub struct Member {
    pub id: Uuid,
    pub name: String,
}

fn application(configure: impl FnOnce(&mut PbacConfig) + 'static) -> Application {
    let mut connection =
        ConnectionConfig::new("sqlite::memory:").initialize("PRAGMA foreign_keys = ON");
    connection.max_connections = 1;
    connection.idle_timeout = None;
    connection.max_lifetime = None;
    Application::configure()
        .replace_env(Env::from_iter([("APP_ENV", "testing")]))
        .with_providers(|providers| {
            providers.add(PbacServiceProvider);
        })
        .with_config(move |config, _| {
            config.database.default = "primary".into();
            config.database.add_connection("primary", connection);
            configure(config.section_mut::<PbacConfig>());
        })
        .with_routing(|routing, _| {
            routing.api(|route| {
                route.get("/check-twice", check_twice);
            });
        })
        .refresh_database()
        .create()
}

async fn users(app: &Application) -> laravel::Result<User> {
    app.resolve::<DatabaseManager>()
        .await
        .default_connection()?
        .query("CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL)")
        .statement()
        .await?;
    User::create().name("Taylor".to_owned()).await
}

/// Assign `role` to `user` behind the package's back, so the package can't forget its cache.
async fn assign_directly(user: &User, role: &Role) -> laravel::Result<()> {
    db::table("model_has_roles")
        .insert(values! { role_id: role.id.clone(), model_type: "user", model_id: user.id })
        .await?;
    Ok(())
}

/// Checks one ability twice in one request, with an assignment made between the two checks.
async fn check_twice() -> laravel::Result<String> {
    let pbac = laravel::resolve::<Pbac>().await?;
    let user = User::query().first().await?.expect("a user");
    let before = pbac.allows(&user, "posts.edit", None).await?;
    if !before {
        assign_directly(&user, &Role::global("editor").await?).await?;
    }
    let after = pbac.allows(&user, "posts.edit", None).await?;
    Ok(format!("{before} {after}"))
}

#[tokio::test]
async fn a_cache_answers_repeated_checks_until_a_write() -> laravel::Result<()> {
    let app = application(|_| {});
    app.scope(async || {
        let taylor = users(&app).await?;
        let editor = Role::find_or_create("editor", None).await?;
        editor.give_permission_to("posts.edit", None).await?;
        let pbac = app.resolve::<Pbac>().await;

        cached(async {
            assert!(!pbac.allows(&taylor, "posts.edit", None).await?);
            assign_directly(&taylor, &editor).await?;
            assert!(
                !pbac.allows(&taylor, "posts.edit", None).await?,
                "the cache still holds the first decision"
            );
            forget_cached();
            assert!(pbac.allows(&taylor, "posts.edit", None).await?);

            taylor.remove_role(&editor).await?;
            assert!(
                !pbac.allows(&taylor, "posts.edit", None).await?,
                "a write through the package forgets the cache"
            );
            Ok::<_, laravel::Error>(())
        })
        .await?;

        assign_directly(&taylor, &editor).await?;
        assert!(
            pbac.allows(&taylor, "posts.edit", None).await?,
            "outside a cache, every check reads the database"
        );
        Ok(())
    })
    .await
}

#[tokio::test]
async fn each_request_gets_its_own_cache() -> laravel::Result<()> {
    let app = application(|_| {});
    app.scope(async || {
        users(&app).await?;
        Role::find_or_create("editor", None)
            .await?
            .give_permission_to("posts.edit", None)
            .await?;
        Ok::<_, laravel::Error>(())
    })
    .await?;

    app.get("/api/check-twice")
        .await
        .assert_successful()
        .assert_see("false false");
    app.get("/api/check-twice")
        .await
        .assert_successful()
        .assert_see("true true");
    Ok(())
}

#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl Write for Captured {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn decisions_are_logged_when_enabled() -> laravel::Result<()> {
    let captured = Captured::default();
    let writer = captured.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(move || writer.clone())
        .with_ansi(false)
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);

    let app = application(|config| {
        config.log.enabled = true;
        config.log.on = LogOn::Deny;
    });
    app.scope(async || {
        let taylor = users(&app).await?;
        let editor = Role::find_or_create("editor", None).await?;
        editor.give_permission_to("posts.edit", None).await?;
        let pbac = app.resolve::<Pbac>().await;

        assert!(!pbac.allows(&taylor, "posts.edit", None).await?);
        taylor.assign_role(&editor).await?;
        assert!(pbac.allows(&taylor, "posts.edit", None).await?);
        Ok::<_, laravel::Error>(())
    })
    .await?;

    let output = String::from_utf8(captured.0.lock().unwrap().clone()).unwrap();
    let decisions: Vec<&str> = output
        .lines()
        .filter(|line| line.contains("pbac.decision"))
        .collect();
    assert_eq!(decisions.len(), 1, "only the denial is logged: {output}");
    assert!(
        decisions[0].contains("reason=\"pbac.no_matching_role_permission\""),
        "{output}"
    );
    assert!(decisions[0].contains("actor=user:1"), "{output}");
    Ok(())
}

#[tokio::test]
async fn commands_assign_and_revoke_roles() -> laravel::Result<()> {
    let app = application(|_| {});
    app.scope(async || {
        users(&app).await?;
        Role::find_or_create("editor", None).await?;
        Ok::<_, laravel::Error>(())
    })
    .await?;

    app.command("pbac:role:assign 1 editor")
        .await
        .assert_successful()
        .assert_output_contains("editor");
    app.command("pbac:role:assign 1 missing")
        .await
        .assert_failed()
        .assert_error_output_contains("Role [missing] not found");
    app.command("pbac:role:assign 1 editor --global")
        .await
        .assert_failed()
        .assert_error_output_contains("Organisations are disabled");
    app.command("pbac:role:revoke 1 editor")
        .await
        .assert_successful()
        .assert_error_output_contains("No roles assigned.");
    Ok(())
}

#[tokio::test]
async fn commands_require_an_explicit_scope_with_organisations() -> laravel::Result<()> {
    let app = application(|config| config.organisation_enabled = true);
    app.scope(async || {
        users(&app).await?;
        Role::find_or_create("admin", Some(7.into())).await?;
        Role::find_or_create("support", None).await?;
        Ok::<_, laravel::Error>(())
    })
    .await?;

    app.command("pbac:role:assign 1 admin")
        .await
        .assert_failed()
        .assert_error_output_contains("A scope is required");
    app.command("pbac:role:assign 1 admin --global --organisation=7")
        .await
        .assert_failed()
        .assert_error_output_contains("not both");
    app.command("pbac:role:assign 1 admin --organisation=7")
        .await
        .assert_successful();
    app.command("pbac:role:assign 1 support --global")
        .await
        .assert_successful()
        .assert_output_contains("admin")
        .assert_output_contains("7")
        .assert_output_contains("global");
    Ok(())
}

#[tokio::test]
async fn table_names_columns_and_uuid_keys_come_from_the_config() -> laravel::Result<()> {
    let app = application(|config| {
        config.tables.roles = "acl_roles".to_owned();
        config.tables.permissions = "acl_permissions".to_owned();
        config.tables.role_has_permissions = "acl_grants".to_owned();
        config.tables.model_has_roles = "acl_assignments".to_owned();
        config.columns.role_pivot_key = "role_uuid".to_owned();
        config.columns.permission_pivot_key = "permission_uuid".to_owned();
        config.columns.model_morph_key = "model_uuid".to_owned();
        config.columns.target_morph_key = "target_uuid".to_owned();
        config.columns.organisation_foreign_key = "tenant_id".to_owned();
        config.keys.primary = KeyType::Uuid;
        config.keys.model_morph = KeyType::Uuid;
        config.keys.target_morph = KeyType::Uuid;
        config.keys.organisation = KeyType::Ulid;
        config.organisation_enabled = true;
    });
    app.scope(async || {
        app.resolve::<DatabaseManager>()
            .await
            .default_connection()?
            .query("CREATE TABLE members (id TEXT PRIMARY KEY, name TEXT NOT NULL)")
            .statement()
            .await?;
        let member = Member::create()
            .id(laravel::str::uuid7())
            .name("Taylor".to_owned())
            .await?;
        let other = Member::create()
            .id(laravel::str::uuid7())
            .name("Abigail".to_owned())
            .await?;
        let tenant = laravel::str::ulid();

        let role = Role::find_or_create("owner", Some(tenant.into())).await?;
        assert!(
            Uuid::parse_str(&role.id.to_string()).is_ok(),
            "{:?}",
            role.id
        );
        role.give_permission_to("members.manage", Some(&Target::of(&other)))
            .await?;
        member.assign_role(&role).await?;

        let pbac = app.resolve::<Pbac>().await;
        let manage =
            |target: &Member| pbac.allows(&member, "members.manage", Some(Target::of(target)));
        assert!(
            !manage(&other).await?,
            "the role only applies in its tenant"
        );
        assert!(laravel_pbac::with_organisation(tenant, manage(&other)).await?);
        assert!(!laravel_pbac::with_organisation(tenant, manage(&member)).await?);

        let roles = member.roles().await?;
        assert_eq!(roles.len(), 1);
        assert_eq!(roles[0].organisation_id, Some(tenant.into()));
        Ok(())
    })
    .await
}
