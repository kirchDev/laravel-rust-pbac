use laravel::db::AnyTransaction;

use crate::migration::{config, key_column, partial_indexes, primary_key, quote};

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    let config = config();
    let roles = config.tables.roles.clone();
    let organisation = config.columns.organisation_foreign_key.clone();

    tx.schema()
        .create(&roles, |table| {
            primary_key(table, config.keys.primary);
            if config.organisation_enabled {
                key_column(table, &organisation, config.keys.organisation).nullable();
                table
                    .index([organisation.as_str()])
                    .name("roles_organisation_foreign_key_index");
            }
            table.string("name");
            table.timestamps();
            if !config.organisation_enabled {
                table.unique(["name"]).name("roles_name_unique");
            }
        })
        .await?;

    if !config.organisation_enabled {
        return Ok(());
    }

    // NULL never equals NULL in a unique index, so a composite index on (organisation, name)
    // would let two global roles share a name. A partial index per scope closes that gap where
    // the database supports one.
    let driver = tx.driver();
    if !partial_indexes(driver) {
        let sql = format!(
            "CREATE UNIQUE INDEX roles_name_unique ON {} ({}, name)",
            quote(driver, &roles),
            quote(driver, &organisation),
        );
        tx.query(laravel::db::sqlx::AssertSqlSafe(sql)).statement().await?;
        return Ok(());
    }

    let (roles, organisation) = (quote(driver, &roles), quote(driver, &organisation));
    for sql in [
        format!("CREATE UNIQUE INDEX roles_global_name_unique ON {roles} (name) WHERE {organisation} IS NULL"),
        format!(
            "CREATE UNIQUE INDEX roles_organisation_name_unique ON {roles} ({organisation}, name) \
             WHERE {organisation} IS NOT NULL"
        ),
    ] {
        tx.query(laravel::db::sqlx::AssertSqlSafe(sql)).statement().await?;
    }
    Ok(())
}
