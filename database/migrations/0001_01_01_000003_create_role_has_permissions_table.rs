use laravel::db::{AnyTransaction, col};

use crate::migration::{config, key_column, partial_indexes, quote};

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    let config = config();
    let tables = &config.tables;
    let role = config.columns.role_pivot_key.as_str();
    let permission = config.columns.permission_pivot_key.as_str();
    let target = config.columns.target_morph_key.as_str();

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

            table.check(
                "role_has_permissions_target_pair_check",
                (col("target_type").is_null() & col(target).is_null())
                    | (col("target_type").is_not_null() & col(target).is_not_null()),
            );
        })
        .await?;

    // A grant for every model has NULL target columns, and NULLs never collide in a unique index,
    // so it needs a partial index of its own where the database supports one.
    let driver = tx.driver();
    let (grants, role, permission, target) = (
        quote(driver, &tables.role_has_permissions),
        quote(driver, role),
        quote(driver, permission),
        quote(driver, target),
    );
    let statements = if partial_indexes(driver) {
        vec![
            format!(
                "CREATE UNIQUE INDEX role_has_permissions_broad_unique ON {grants} ({role}, {permission}) \
                 WHERE target_type IS NULL AND {target} IS NULL"
            ),
            format!(
                "CREATE UNIQUE INDEX role_has_permissions_target_unique \
                 ON {grants} ({role}, {permission}, target_type, {target}) \
                 WHERE target_type IS NOT NULL AND {target} IS NOT NULL"
            ),
        ]
    } else {
        vec![format!(
            "CREATE UNIQUE INDEX role_has_permissions_role_permission_target_unique \
             ON {grants} ({role}, {permission}, target_type, {target})"
        )]
    };
    for sql in statements {
        tx.query(laravel::db::sqlx::AssertSqlSafe(sql)).statement().await?;
    }
    Ok(())
}
