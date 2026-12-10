use laravel::db::Transaction;

use crate::migration::config;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create(&config().tables.assignment_locks, |table| {
            table.char("holder").length(64).primary();
        })
        .await
}
