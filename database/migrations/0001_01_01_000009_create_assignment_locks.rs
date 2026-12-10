use laravel::db::AnyTransaction;

use crate::migration::config;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create(&config().tables.assignment_locks, |table| {
            table.char("holder").length(64).primary();
        })
        .await
}
