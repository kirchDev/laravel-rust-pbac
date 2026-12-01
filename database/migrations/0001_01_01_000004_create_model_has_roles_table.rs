use laravel::db::AnyTransaction;

use crate::migration::{config, key_column};

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    let config = config();
    let tables = &config.tables;
    let role = config.columns.role_pivot_key.as_str();
    let model = config.columns.model_morph_key.as_str();

    tx.schema()
        .create(&tables.model_has_roles, |table| {
            key_column(table, role, config.keys.primary);
            table.string("model_type");
            key_column(table, model, config.keys.model_morph);

            // The model side is polymorphic, so it has no foreign key: when a model that holds
            // roles is deleted, removing its assignments is the application's job.
            table
                .foreign([role])
                .references(tables.roles.as_str(), ["id"])
                .cascade_on_delete();

            table
                .index(["model_type", model])
                .name("model_has_roles_model_index");
            table
                .unique([role, "model_type", model])
                .name("model_has_roles_role_model_unique");
        })
        .await
}
