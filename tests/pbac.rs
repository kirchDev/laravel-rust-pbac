mod common;

use common::{fixtures, schema, statement};
use laravel::db::DatabaseManager;
use laravel::testing::prelude::*;
use laravel_pbac::{
    HasRoles, Pbac, PbacConfig, Role, Target, current_organisation, with_organisation,
    without_organisation,
};

#[laravel::test(app = common::create)]
async fn the_migrations_follow_the_organisation_setting(_app: Application) -> laravel::Result<()> {
    let names = schema().await?;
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
        statement("SELECT organisation_id FROM roles")
            .await
            .is_err(),
        "no organisation column while organisations are disabled"
    );

    let migrations = laravel::resolve::<DatabaseManager>()
        .await?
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
    Ok(())
}

#[laravel::test(app = common::with_organisations)]
async fn organisations_add_the_column_and_a_unique_index_per_scope(
    _app: Application,
) -> laravel::Result<()> {
    let names = schema().await?;
    for expected in ["roles_global_name_unique", "roles_organisation_name_unique"] {
        assert!(
            names.iter().any(|name| name == expected),
            "missing {expected} in {names:?}"
        );
    }
    statement("SELECT organisation_id FROM roles").await
}

#[laravel::test(app = common::create)]
async fn a_broad_grant_allows_the_ability_and_an_unmanaged_ability_stays_undecided(
    app: Application,
) -> laravel::Result<()> {
    let (taylor, abigail, ..) = fixtures().await?;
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
}

#[laravel::test(app = common::managing_every_ability)]
async fn an_unmanaged_ability_is_denied_when_pbac_manages_every_ability(
    app: Application,
) -> laravel::Result<()> {
    let (taylor, ..) = fixtures().await?;
    let decision = app
        .resolve::<Pbac>()
        .await
        .inspect(&taylor, "billing.view", None)
        .await?
        .expect("decided");
    assert_eq!(decision.reason(), "pbac.permission_not_found");
    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_targeted_grant_only_covers_its_target(app: Application) -> laravel::Result<()> {
    let (taylor, abigail, first, second) = fixtures().await?;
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
}

#[laravel::test(app = common::with_organisations)]
async fn organisation_roles_only_apply_inside_their_organisation(
    app: Application,
) -> laravel::Result<()> {
    let (taylor, ..) = fixtures().await?;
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
}

#[laravel::test(app = common::with_organisations)]
async fn role_names_resolve_strictly_within_their_scope(_app: Application) -> laravel::Result<()> {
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

    let missing = with_organisation(3, Role::named("admin"))
        .await
        .expect_err("no such role");
    assert!(
        missing
            .to_string()
            .contains("Role [admin] not found (organisation: 3)"),
        "{missing}"
    );
    Ok(())
}

#[laravel::test(app = common::with_organisations)]
async fn the_database_rejects_duplicate_roles_and_grants(_app: Application) -> laravel::Result<()> {
    statement("INSERT INTO roles (name) VALUES ('editor')").await?;
    assert!(
        statement("INSERT INTO roles (name) VALUES ('editor')")
            .await
            .is_err(),
        "a global role name is unique"
    );
    statement("INSERT INTO roles (name, organisation_id) VALUES ('editor', 1)").await?;

    statement("INSERT INTO permissions (name) VALUES ('posts.edit')").await?;
    statement("INSERT INTO role_has_permissions (role_id, permission_id) VALUES (1, 1)").await?;
    assert!(
        statement("INSERT INTO role_has_permissions (role_id, permission_id) VALUES (1, 1)")
            .await
            .is_err(),
        "a broad grant is unique although its target columns are NULL"
    );
    assert!(
        statement("INSERT INTO role_has_permissions (role_id, permission_id, target_type) VALUES (1, 1, 'post')")
            .await
            .is_err(),
        "a target needs both columns"
    );
    Ok(())
}

#[laravel::test(app = common::create)]
async fn traces_record_each_step(app: Application) -> laravel::Result<()> {
    let (taylor, ..) = fixtures().await?;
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
    Ok(())
}

#[laravel::test(app = common::redacting)]
async fn redacted_traces_keep_only_the_step_names(app: Application) -> laravel::Result<()> {
    let (taylor, ..) = fixtures().await?;
    Role::find_or_create("editor", None)
        .await?
        .give_permission_to("posts.edit", None)
        .await?;
    let decision = app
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
}

#[laravel::test]
async fn an_invalid_table_name_stops_the_application_from_booting() {
    let error = common::changing(common::unmigrated(), |config| {
        config.tables.roles = "roles; DROP TABLE users".to_owned()
    })
    .create()
    .boot()
    .await
    .expect_err("booting should fail")
    .to_string();
    assert!(
        error.contains("PbacConfig::tables.roles is invalid"),
        "{error}"
    );
}

#[laravel::test]
async fn two_tables_with_one_name_stop_the_application_from_booting() {
    let error = common::changing(common::unmigrated(), |config| {
        config.tables.permissions = "roles".to_owned()
    })
    .create()
    .boot()
    .await
    .expect_err("booting should fail")
    .to_string();
    assert!(
        error.contains("every table needs a name of its own"),
        "{error}"
    );
}

#[test]
fn the_defaults_match_the_documented_ones() {
    let config = PbacConfig::default();
    assert!(!config.organisation_enabled);
    assert!(config.manage_existing_permissions_only);
    assert_eq!(config.redact_traces, None);
    assert_eq!(config.default_morph, "user");
    assert_eq!(config.tables.roles, "roles");
    assert_eq!(config.columns.model_morph_key, "model_id");
}
