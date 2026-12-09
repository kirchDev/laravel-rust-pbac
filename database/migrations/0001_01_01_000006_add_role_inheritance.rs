use laravel::db::{AnyTransaction, Driver};

use crate::config::KeyType;
use crate::migration::{config, key_column, mysql, quote, rows, statement};

/// Lets an assignment be limited to the holders of one role (`only_for_role_id`), and keeps an
/// assignment unique with and without such a limit.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    let config = config();
    let driver = tx.driver();
    let assignments = config.tables.model_has_roles.as_str();
    let roles = config.tables.roles.as_str();
    let role = config.columns.role_pivot_key.as_str();
    let model = config.columns.model_morph_key.as_str();
    let table = quote(driver, assignments);
    let text_key = config.keys.primary != KeyType::Id;

    if mysql(driver) {
        // The role's foreign key needs an index that outlives the unique index dropped below.
        tx.schema()
            .alter(assignments, |table| {
                table.index([role]).name("model_has_roles_role_index");
            })
            .await?;
    }

    if driver == Driver::Sqlite {
        // An inline reference adds the column without rebuilding the table.
        let kind = if text_key { "varchar" } else { "integer" };
        statement(
            tx,
            format!(
                "ALTER TABLE {table} ADD COLUMN only_for_role_id {kind} REFERENCES {}(id) ON DELETE CASCADE",
                quote(driver, roles)
            ),
        )
        .await?;
    } else {
        // A text key references the roles key, and MySQL needs both sides in one collation.
        let parent = if mysql(driver) && text_key {
            rows(
                tx,
                "SELECT COLUMN_TYPE, COLLATION_NAME FROM information_schema.COLUMNS \
                 WHERE TABLE_SCHEMA = DATABASE() AND TABLE_NAME = ? AND COLUMN_NAME = 'id'"
                    .to_owned(),
                &[roles],
            )
            .await?
            .into_iter()
            .next()
        } else {
            None
        };
        match parent {
            Some(parent) => {
                let kind = parent[0].clone().unwrap_or_default();
                let collation = parent[1].as_ref().map_or_else(String::new, |collation| {
                    let charset = collation.split('_').next().unwrap_or_default();
                    format!(" CHARACTER SET {charset} COLLATE {collation}")
                });
                statement(
                    tx,
                    format!("ALTER TABLE {table} ADD only_for_role_id {kind}{collation} NULL"),
                )
                .await?;
            }
            None => {
                tx.schema()
                    .alter(assignments, |table| {
                        key_column(table, "only_for_role_id", config.keys.primary).nullable();
                    })
                    .await?;
            }
        }
        tx.schema()
            .alter(assignments, |table| {
                table
                    .foreign(["only_for_role_id"])
                    .references(roles, ["id"])
                    .cascade_on_delete();
            })
            .await?;
    }

    tx.schema()
        .alter(assignments, |table| {
            table
                .unique([role, "model_type", model, "only_for_role_id"])
                .name("model_has_roles_restricted_unique");
        })
        .await?;

    // An assignment without a limit has a NULL there, and NULLs never collide in a unique index.
    if mysql(driver) {
        // RTRIM keeps a CHAR key from being padded under MariaDB's PAD_CHAR_TO_FULL_LENGTH.
        let limit = if driver == Driver::MariaDb {
            "RTRIM(only_for_role_id)"
        } else {
            "only_for_role_id"
        };
        statement(
            tx,
            format!(
                "ALTER TABLE {table} ADD pbac_unrestricted TINYINT(1) \
                 AS (CASE WHEN {limit} IS NULL THEN 1 ELSE NULL END)"
            ),
        )
        .await?;
        tx.schema()
            .alter(assignments, |table| {
                table
                    .unique([role, "model_type", model, "pbac_unrestricted"])
                    .name("model_has_roles_unrestricted_unique");
            })
            .await?;
    } else {
        statement(
            tx,
            format!(
                "CREATE UNIQUE INDEX model_has_roles_unrestricted_unique ON {table} ({}, {}, {}) \
                 WHERE only_for_role_id IS NULL",
                quote(driver, role),
                quote(driver, "model_type"),
                quote(driver, model),
            ),
        )
        .await?;
    }

    tx.schema()
        .alter(assignments, |table| {
            table.drop_unique("model_has_roles_role_model_unique");
        })
        .await
}
