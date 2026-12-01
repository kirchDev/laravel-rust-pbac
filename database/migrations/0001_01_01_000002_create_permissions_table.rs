use laravel::db::AnyTransaction;

use crate::migration::{config, primary_key};

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    let config = config();
    tx.schema()
        .create(&config.tables.permissions, |table| {
            primary_key(table, config.keys.primary);
            table.string("name");
            table.timestamps();
            table.unique(["name"]).name("permissions_name_unique");
        })
        .await
}
