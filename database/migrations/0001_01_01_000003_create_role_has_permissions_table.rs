use laravel::db::{AnyTransaction, Driver, col};

use crate::migration::{config, key_column, quote, statement};

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    let config = config();
    let tables = &config.tables;
    let role = config.columns.role_pivot_key.as_str();
    let permission = config.columns.permission_pivot_key.as_str();
    let target = config.columns.target_morph_key.as_str();
    let driver = tx.driver();
    // A grant for every model has NULL target columns, and NULLs never collide in a unique index.
    // PostgreSQL keeps such grants unique with a partial index; elsewhere the package itself never
    // writes a grant twice.
    let partial = driver == Driver::Postgres;

    tx.schema()
        .create(&tables.role_has_permissions, |table| {
            key_column(table, permission, config.keys.primary);
            key_column(table, role, config.keys.primary);
            table.string("target_type").nullable();
            key_column(table, target, config.keys.target_morph).nullable();

            // A grant means nothing once its permission or role is gone. An application that
            // needs a history of grants records it before deleting either.
            table
                .foreign([permission])
                .references(tables.permissions.as_str(), ["id"])
                .cascade_on_delete();
            table
                .foreign([role])
                .references(tables.roles.as_str(), ["id"])
                .cascade_on_delete();

            table
                .index([role, permission])
                .name("role_has_permissions_role_permission_index");
            table
                .index(["target_type", target])
                .name("role_has_permissions_target_index");

            if partial {
                table.check(
                    "role_has_permissions_target_pair_check",
                    (col("target_type").is_null() & col(target).is_null())
                        | (col("target_type").is_not_null() & col(target).is_not_null()),
                );
            } else {
                table
                    .unique([role, permission, "target_type", target])
                    .name("role_has_permissions_role_permission_target_unique");
            }
        })
        .await?;

    if !partial {
        return Ok(());
    }
    let (grants, role, permission, target) = (
        quote(driver, &tables.role_has_permissions),
        quote(driver, role),
        quote(driver, permission),
        quote(driver, target),
    );
    for sql in [
        format!(
            "CREATE UNIQUE INDEX role_has_permissions_broad_unique ON {grants} ({role}, {permission}) \
             WHERE target_type IS NULL AND {target} IS NULL"
        ),
        format!(
            "CREATE UNIQUE INDEX role_has_permissions_target_unique \
             ON {grants} ({role}, {permission}, target_type, {target}) \
             WHERE target_type IS NOT NULL AND {target} IS NOT NULL"
        ),
    ] {
        statement(tx, sql).await?;
    }
    Ok(())
}
