use laravel::db::{AnyTransaction, Driver};

use crate::migration::{config, mysql, rows};

const TARGET_PAIR_CHECK: &str = "role_has_permissions_target_pair_check";

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    let config = config();
    let grants = config.tables.role_has_permissions.as_str();
    let driver = tx.driver();
    let legacy_sqlite = driver == Driver::Sqlite
        && tx
            .schema()
            .has_index(grants, "role_has_permissions_broad_unique")
            .await?;
    let legacy_mysql = mysql(driver)
        && !rows(
            tx,
            "SELECT CONSTRAINT_NAME FROM information_schema.TABLE_CONSTRAINTS \
             WHERE TABLE_SCHEMA = DATABASE() AND TABLE_NAME = ? \
             AND CONSTRAINT_TYPE = 'CHECK' AND CONSTRAINT_NAME = ?"
                .to_owned(),
            &[grants, TARGET_PAIR_CHECK],
        )
        .await?
        .is_empty();

    tx.schema()
        .alter(grants, |table| {
            // A database that already ran the original grant migration keeps its checks and
            // indexes until they are explicitly reconciled with the current schema.
            if legacy_sqlite || legacy_mysql {
                table.drop_check(TARGET_PAIR_CHECK);
            }
            if legacy_sqlite {
                let columns = &config.columns;
                table.drop_unique("role_has_permissions_broad_unique");
                table.drop_unique("role_has_permissions_target_unique");
                table
                    .unique([
                        columns.role_pivot_key.as_str(),
                        columns.permission_pivot_key.as_str(),
                        "target_type",
                        columns.target_morph_key.as_str(),
                    ])
                    .name("role_has_permissions_role_permission_target_unique");
            }
            table.string("condition").nullable();
        })
        .await
}
