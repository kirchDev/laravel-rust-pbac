use laravel::db::AnyTransaction;

use crate::migration::config;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter(&config().tables.role_has_permissions, |table| {
            table.string("condition").nullable();
        })
        .await
}
