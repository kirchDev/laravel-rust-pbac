mod common;

use common::{column, schema, statement};
use laravel::testing::prelude::*;

#[laravel::test(app = common::create)]
async fn the_migrations_carry_the_names_of_laravel_pbac(_app: Application) -> laravel::Result<()> {
    assert_eq!(
        column("SELECT migration FROM migrations ORDER BY migration").await?,
        [
            "0001_01_01_000001_create_roles_table",
            "0001_01_01_000002_create_permissions_table",
            "0001_01_01_000003_create_role_has_permissions_table",
            "0001_01_01_000004_create_model_has_roles_table",
            "0001_01_01_000005_scope_role_assignments_to_contexts",
            "0001_01_01_000006_add_role_inheritance",
            "0001_01_01_000007_add_condition_to_role_permissions",
            "0001_01_01_000008_preserve_exact_model_identities",
            "0001_01_01_000009_create_assignment_locks",
            "0001_01_01_000010_create_policies",
        ],
        "a shared database counts a migration as run by its name"
    );
    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_fresh_database_gets_the_tables_columns_and_indexes_of_contexts(
    _app: Application,
) -> laravel::Result<()> {
    let names = schema().await?;
    for expected in [
        "model_has_roles",
        "model_has_roles_model_index",
        "model_has_roles_restricted_unique",
        "model_has_roles_unrestricted_unique",
        "pbac_assignment_locks",
        "pbac_policy_context_index",
        "permissions",
        "permissions_name_unique",
        "policies",
        "policy_has_permissions",
        "role_has_permissions",
        "role_has_permissions_role_permission_index",
        "role_has_permissions_role_permission_target_unique",
        "role_has_permissions_target_index",
        "roles",
        "roles_global_name_unique",
        "roles_name_context_unique",
    ] {
        assert!(
            names.iter().any(|name| name == expected),
            "missing {expected} in {names:?}"
        );
    }
    for replaced in [
        "roles_name_unique",
        "model_has_roles_role_model_unique",
        "roles_organisation_foreign_key_index",
    ] {
        assert!(!names.iter().any(|name| name == replaced), "{replaced}");
    }

    let columns = |table: &'static str| {
        column(format!(
            "SELECT name FROM pragma_table_info('{table}') ORDER BY cid"
        ))
    };
    assert_eq!(
        columns("roles").await?,
        [
            "id",
            "name",
            "created_at",
            "updated_at",
            "context_type",
            "context_id"
        ]
    );
    assert_eq!(
        columns("model_has_roles").await?,
        ["role_id", "model_type", "model_id", "only_for_role_id"]
    );
    assert_eq!(
        columns("role_has_permissions").await?,
        [
            "permission_id",
            "role_id",
            "target_type",
            "target_id",
            "condition"
        ]
    );
    assert_eq!(columns("pbac_assignment_locks").await?, ["holder"]);
    assert_eq!(
        columns("policies").await?,
        [
            "id",
            "name",
            "applies_to",
            "all_permissions",
            "enabled",
            "context_type",
            "context_id"
        ]
    );
    assert_eq!(
        columns("policy_has_permissions").await?,
        ["policy_id", "permission_id"]
    );
    Ok(())
}

#[laravel::test(app = common::create)]
async fn the_database_keeps_role_names_unique_per_context(
    _app: Application,
) -> laravel::Result<()> {
    statement("INSERT INTO roles (name) VALUES ('editor')").await?;
    assert!(
        statement("INSERT INTO roles (name) VALUES ('editor')")
            .await
            .is_err(),
        "a global role name is unique"
    );
    statement("INSERT INTO roles (name, context_type, context_id) VALUES ('editor', 'team', '1')")
        .await?;
    statement("INSERT INTO roles (name, context_type, context_id) VALUES ('editor', 'team', '2')")
        .await?;
    assert!(
        statement(
            "INSERT INTO roles (name, context_type, context_id) VALUES ('editor', 'team', '1')"
        )
        .await
        .is_err(),
        "a role name is unique in its context"
    );
    assert!(
        statement("INSERT INTO roles (name, context_type) VALUES ('half', 'team')")
            .await
            .is_err(),
        "a context needs both columns"
    );
    assert!(
        statement("INSERT INTO roles (name, context_id) VALUES ('half', '1')")
            .await
            .is_err(),
        "a context needs both columns"
    );

    statement("INSERT INTO model_has_roles (role_id, model_type, model_id) VALUES (1, 'user', 1)")
        .await?;
    assert!(
        statement(
            "INSERT INTO model_has_roles (role_id, model_type, model_id) VALUES (1, 'user', 1)"
        )
        .await
        .is_err(),
        "an assignment is unique although its restriction is NULL"
    );
    Ok(())
}
