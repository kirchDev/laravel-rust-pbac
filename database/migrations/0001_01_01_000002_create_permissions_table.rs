use laravel::db::AnyTransaction;

use crate::migration::{config, create_with_timestamps, primary_key};

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    let config = config();
    create_with_timestamps(tx, &config.tables.permissions, |table| {
        primary_key(table, config.keys.primary);
        table.string("name");
        table.unique(["name"]).name("permissions_name_unique");
    })
    .await
}
