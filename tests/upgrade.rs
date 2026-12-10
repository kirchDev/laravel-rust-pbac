//! Upgrading a database whose roles still belong to organisations. Each test starts from the
//! tables the last release with organisations created, with the four migrations recorded as run.

mod common;

use common::{User, column, statement};
use laravel::foundation::ApplicationBuilder;
use laravel::testing::prelude::*;
use laravel_pbac::{Context, HasRoles, Pbac, Place, Role};

const ORGANISATION_ROLES: &str = include_str!("fixtures/organisation-roles.sqlite.sql");

fn knowing_the_organisation_model() -> ApplicationBuilder {
    common::changing(common::unmigrated(), |config| {
        config.upgrade.organisation_morph = Some("organisation".to_owned());
    })
}

fn unmigrated() -> Application {
    common::unmigrated().create()
}

fn upgrading() -> Application {
    knowing_the_organisation_model().create()
}

fn upgrading_column(column: &str) -> Application {
    let column = column.to_owned();
    common::changing(knowing_the_organisation_model(), move |config| {
        config.upgrade.organisation_column = column.clone();
    })
    .create()
}

async fn organisation_roles() -> laravel::Result<()> {
    organisation_roles_with_column("organisation_id").await
}

async fn organisation_roles_with_column(column: &str) -> laravel::Result<()> {
    for sql in ORGANISATION_ROLES.lines().filter(|line| !line.is_empty()) {
        statement(sql.trim_end_matches(';').replace("organisation_id", column)).await?;
    }
    Ok(())
}

async fn roles() -> laravel::Result<Vec<String>> {
    column(
        "SELECT id || ' ' || name || ' ' || COALESCE(context_type, '-') || ' ' || \
         COALESCE(context_id, '-') FROM roles ORDER BY id",
    )
    .await
}

/// What a table is made of: its columns and its indexes, as SQLite describes them.
async fn shape(table: &str) -> laravel::Result<Vec<String>> {
    let mut shape = column(format!(
        "SELECT name || ' ' || type || ' ' || \"notnull\" || ' ' || pk FROM pragma_table_info('{table}') ORDER BY cid"
    ))
    .await?;
    shape.extend(
        column(format!(
            "SELECT sql FROM sqlite_master WHERE type = 'index' AND tbl_name = '{table}' \
             AND sql IS NOT NULL ORDER BY name"
        ))
        .await?,
    );
    Ok(shape)
}

#[laravel::test(app = upgrading)]
async fn organisation_roles_become_roles_of_that_context(app: Application) -> laravel::Result<()> {
    organisation_roles().await?;

    app.command("migrate").await.assert_successful();

    assert_eq!(
        roles().await?,
        [
            "1 support - -",
            "2 admin organisation 7",
            "3 admin organisation 8",
            "5 editor organisation 7",
        ],
        "every role keeps its key"
    );
    assert_eq!(
        column(
            "SELECT permission_id || ' ' || role_id || ' ' || COALESCE(target_type, '-') || ' ' || \
             COALESCE(target_id, '-') FROM role_has_permissions ORDER BY role_id"
        )
        .await?,
        ["1 1 - -", "2 2 - -", "2 3 post 4"],
        "every grant stays"
    );
    assert_eq!(
        column(
            "SELECT role_id || ' ' || model_type || ' ' || model_id FROM model_has_roles ORDER BY role_id"
        )
        .await?,
        ["1 user 1", "2 user 1", "3 user 2"],
        "every assignment stays"
    );
    assert!(
        statement("SELECT organisation_id FROM roles")
            .await
            .is_err(),
        "the organisation column is gone"
    );

    // The converted roles work as roles of their context.
    statement("CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL)").await?;
    let taylor = User::create().name("Taylor".to_owned()).await?;
    let pbac = app.resolve::<Pbac>().await;
    let organisation = Context::new("organisation", 7);
    assert!(taylor.has_role("admin", &organisation).await?);
    assert!(!pbac.allows(&taylor, "members.invite", None).await?);
    assert_eq!(Role::resolve("editor", &organisation).await?.id, 5.into());
    assert!(taylor.has_role("support", Place::Global).await?);
    Ok(())
}

#[laravel::test(app = upgrading)]
async fn an_upgraded_database_has_the_tables_of_a_fresh_one(
    app: Application,
) -> laravel::Result<()> {
    async fn tables() -> laravel::Result<Vec<Vec<String>>> {
        let mut tables = Vec::new();
        for table in [
            "roles",
            "permissions",
            "role_has_permissions",
            "model_has_roles",
            "pbac_assignment_locks",
            "policies",
            "policy_has_permissions",
        ] {
            tables.push(shape(table).await?);
        }
        Ok(tables)
    }

    let fresh = unmigrated();
    let fresh_tables = fresh
        .scope(async || {
            fresh.command("migrate").await.assert_successful();
            tables().await
        })
        .await?;

    organisation_roles().await?;
    app.command("migrate").await.assert_successful();

    assert_eq!(tables().await?, fresh_tables);
    assert!(column(
        "SELECT name FROM sqlite_master WHERE name = 'role_has_permissions' AND sql LIKE '%CHECK%'"
    )
    .await?
    .is_empty());
    Ok(())
}

#[laravel::test(app = unmigrated)]
async fn the_upgrade_stops_before_changing_anything_when_it_does_not_know_the_organisation_model(
    app: Application,
) -> laravel::Result<()> {
    organisation_roles().await?;
    let before = common::definitions().await?;

    app.command("migrate")
        .await
        .assert_failed()
        .assert_error_output_contains("3 role(s) still belong to an organisation")
        .assert_error_output_contains("PbacConfig::upgrade.organisation_morph");

    assert_eq!(common::definitions().await?, before, "no table was changed");
    assert_eq!(
        column("SELECT id || ' ' || COALESCE(organisation_id, '-') FROM roles ORDER BY id").await?,
        ["1 -", "2 7", "3 8", "5 7"],
        "no row was changed"
    );
    assert_eq!(
        column("SELECT COUNT(*) || '' FROM migrations").await?,
        ["4"],
        "no migration was recorded"
    );
    Ok(())
}

#[laravel::test(app = upgrading)]
async fn the_upgrade_stops_before_changing_anything_when_global_roles_share_a_name(
    app: Application,
) -> laravel::Result<()> {
    organisation_roles().await?;
    // MySQL and MariaDB had no index that kept two global roles from sharing a name.
    statement("DROP INDEX roles_global_name_unique").await?;
    statement("INSERT INTO roles (name) VALUES ('support'), ('auditor'), ('auditor'), ('owner')")
        .await?;
    let before = common::definitions().await?;

    app.command("migrate")
        .await
        .assert_failed()
        .assert_error_output_contains("Conflicting roles: auditor, support");

    assert_eq!(common::definitions().await?, before, "no table was changed");
    assert_eq!(
        column("SELECT COUNT(*) || '' FROM migrations").await?,
        ["4"]
    );
    Ok(())
}

#[laravel::test(app = unmigrated)]
async fn a_database_with_only_global_roles_needs_no_organisation_model(
    app: Application,
) -> laravel::Result<()> {
    organisation_roles().await?;
    statement("DELETE FROM roles WHERE organisation_id IS NOT NULL").await?;

    app.command("migrate").await.assert_successful();

    assert_eq!(roles().await?, ["1 support - -"]);
    assert!(
        statement("SELECT organisation_id FROM roles")
            .await
            .is_err()
    );
    Ok(())
}

#[laravel::test]
async fn the_organisation_column_is_found_under_its_configured_name() -> laravel::Result<()> {
    for column in ["tenant_id", "context_type", "context_id"] {
        let app = upgrading_column(column);
        app.boot().await?;
        app.scope(async || {
            organisation_roles_with_column(column).await?;

            app.command("migrate").await.assert_successful();

            assert_eq!(
                roles().await?,
                [
                    "1 support - -",
                    "2 admin organisation 7",
                    "3 admin organisation 8",
                    "5 editor organisation 7"
                ]
            );
            let acme = Context::new("organisation", 7);
            assert_eq!(Role::resolve("admin", &acme).await?.context, Some(acme));
            Ok::<_, laravel::Error>(())
        })
        .await?;
    }
    Ok(())
}

#[laravel::test(app = upgrading)]
async fn the_upgrade_stops_if_the_organisation_index_names_a_different_column(
    app: Application,
) -> laravel::Result<()> {
    organisation_roles_with_column("tenant_id").await?;
    statement("UPDATE roles SET name = 'owner' WHERE id = 3").await?;
    let before = common::definitions().await?;

    app.command("migrate")
        .await
        .assert_failed()
        .assert_error_output_contains("PbacConfig::upgrade.organisation_column")
        .assert_error_output_contains("tenant_id");

    assert_eq!(common::definitions().await?, before);
    assert_eq!(
        column("SELECT tenant_id || '' FROM roles WHERE id = 2").await?,
        ["7"]
    );
    Ok(())
}

#[laravel::test]
async fn a_blank_morph_stops_the_upgrade_only_when_a_role_has_an_organisation()
-> laravel::Result<()> {
    for morph in ["", " \t"] {
        let app = common::changing(common::unmigrated(), move |config| {
            config.upgrade.organisation_morph = Some(morph.to_owned());
        })
        .create();
        app.boot().await?;
        app.scope(async || {
            organisation_roles().await?;
            let before = common::definitions().await?;

            app.command("migrate")
                .await
                .assert_failed()
                .assert_error_output_contains("PbacConfig::upgrade.organisation_morph");
            assert_eq!(common::definitions().await?, before);

            statement("DELETE FROM roles WHERE organisation_id IS NOT NULL").await?;
            app.command("migrate").await.assert_successful();
            assert_eq!(roles().await?, ["1 support - -"]);
            Ok::<_, laravel::Error>(())
        })
        .await?;
    }
    Ok(())
}
