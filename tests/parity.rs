//! This crate's half of `scripts/schema-parity/run.sh`, which compares the tables these
//! migrations create with the ones laravel-pbac creates on SQLite, PostgreSQL, MySQL and MariaDB.
//! Without the script's environment the test does nothing.

mod common;

use laravel::config::database::ConnectionConfig;
use laravel::testing::prelude::*;
use laravel_pbac::{KeyType, PbacConfig, PbacServiceProvider};

/// The settings the script runs both packages with, by name.
fn settings(name: &str, config: &mut PbacConfig) {
    match name {
        "default" => {}
        "uuid" => {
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
        }
        "ulid" => {
            config.keys.primary = KeyType::Ulid;
            config.keys.model_morph = KeyType::Ulid;
            config.keys.target_morph = KeyType::Ulid;
        }
        other => panic!("unknown settings `{other}`"),
    }
}

#[laravel::test]
async fn the_migrations_run_on_the_database_the_script_names() {
    let Ok(url) = std::env::var("PBAC_PARITY_URL") else {
        return;
    };
    let name = std::env::var("PBAC_PARITY_SETTINGS").unwrap_or_else(|_| "default".to_owned());
    let organisation = std::env::var("PBAC_PARITY_ORGANISATION_MORPH").ok();

    let app = Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_providers(|providers| {
            providers.add(PbacServiceProvider);
        })
        .with_config(move |config, _| {
            config.database.default = "primary".into();
            config
                .database
                .add_connection("primary", ConnectionConfig::new(url));
            let pbac = config.section_mut::<PbacConfig>();
            settings(&name, pbac);
            pbac.upgrade.organisation_morph = organisation;
        })
        .create();
    app.boot().await.expect("the application boots");
    app.command("migrate").await.assert_successful();
}
