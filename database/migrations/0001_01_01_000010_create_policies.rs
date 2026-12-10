use laravel::db::schema::Blueprint;
use laravel::db::AnyTransaction;

use crate::config::KeyType;
use crate::migration::{config, mysql, rows};

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    let config = config();
    let tables = &config.tables;
    let kind = config.keys.primary;
    let binary = mysql(tx.driver());
    let permission = config.columns.permission_pivot_key.as_str();
    // The link's two keys can't share a name.
    let policy = if permission.eq_ignore_ascii_case("policy_id") {
        "policy_entry_id"
    } else {
        "policy_id"
    };

    // Both sides of the foreign key must use the parent key's collation or binary storage.
    let parent = if binary && kind != KeyType::Id {
        rows(
            tx,
            "SELECT COLUMN_TYPE, COLLATION_NAME FROM information_schema.COLUMNS \
             WHERE TABLE_SCHEMA = DATABASE() AND TABLE_NAME = ? AND COLUMN_NAME = 'id'"
                .to_owned(),
            &[tables.permissions.as_str()],
        )
        .await?
        .into_iter()
        .next()
    } else {
        None
    };
    let (binary_length, collation) = match parent.as_deref() {
        Some([Some(column_type), collation]) => (
            column_type
                .strip_prefix("varbinary(")
                .and_then(|length| length.strip_suffix(')'))
                .and_then(|length| length.parse::<u32>().ok()),
            collation.as_deref(),
        ),
        _ => (None, None),
    };
    let key = |table: &mut Blueprint, name: &str, primary: bool| {
        let column = match (kind, binary_length) {
            (KeyType::Id, _) if primary => table.big_increments(name),
            (KeyType::Id, _) => table.big_integer(name).unsigned(),
            (_, Some(length)) => table.binary(name).length(length),
            (KeyType::Uuid, None) => table.uuid(name),
            (KeyType::Ulid, None) => table.ulid(name),
        };
        if kind == KeyType::Id {
            return;
        }
        if let Some(collation) = collation {
            let charset = collation.split('_').next().unwrap_or_default();
            column.charset(charset).collation(collation);
        }
        if primary {
            column.primary();
        }
    };

    tx.schema()
        .create(&tables.policies, |table| {
            key(table, "id", true);
            table.string("name");
            table.string("applies_to").length(6);
            table.boolean("all_permissions");
            // As text: SQLite keeps a default the way it was spelled, and every application on
            // these tables has to find the same definition. The databases store it as true.
            table.boolean("enabled").default("1");
            if binary {
                // Bytes keep both case and trailing spaces on MySQL and MariaDB.
                table.binary("context_type").length(1020).nullable();
                table.binary("context_id").length(764).nullable();
            } else {
                table.string("context_type").nullable();
                table.string("context_id").length(191).nullable();
            }
            table
                .index(["context_type", "context_id"])
                .name("pbac_policy_context_index");
        })
        .await?;

    tx.schema()
        .create(&tables.policy_has_permissions, |table| {
            key(table, policy, false);
            key(table, permission, false);
            table.primary([policy, permission]);
            table
                .foreign([policy])
                .references(tables.policies.as_str(), ["id"])
                .cascade_on_delete();
            table
                .foreign([permission])
                .references(tables.permissions.as_str(), ["id"])
                .cascade_on_delete();
        })
        .await
}
