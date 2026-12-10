use laravel::db::{AnyTransaction, Driver, Value};

use crate::error::PbacError;
use crate::migration::{
    Exact, config, mysql, placeholder, quote, reconcile_timestamps, rows, statement,
};

/// Gives roles their context columns. A role that still belongs to an organisation becomes a role
/// whose context is that organisation, keeping its key, its grants and its assignments.
///
/// Everything that can stop the migration is checked before the first change: MySQL and MariaDB
/// commit every schema change on its own, so a later stop would leave the tables half converted.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    let config = config();
    let driver = tx.driver();
    let roles = config.tables.roles.as_str();
    let table = quote(driver, roles);
    let configured = config.upgrade.organisation_column.as_str();
    let indexes = tx.schema().indexes(roles).await?;
    if let Some(column) = indexes
        .iter()
        .find(|index| index.name == "roles_organisation_foreign_key_index")
        .and_then(|index| index.columns.first())
        .filter(|column| !column.eq_ignore_ascii_case(configured))
    {
        return Err(PbacError::InvalidConfig {
            setting: "upgrade.organisation_column",
            reason: format!("the legacy roles index uses `{column}`, but the setting names `{configured}`"),
        }
        .into());
    }
    let legacy = tx
        .schema()
        .has_column(roles, configured)
        .await?
        .then_some(configured);
    let organisation = config
        .upgrade
        .organisation_morph
        .as_deref()
        .filter(|morph| !morph.trim().is_empty());

    if let Some(legacy) = &legacy {
        let legacy = quote(driver, legacy);
        let scoped = tx
            .query(laravel::db::sqlx::AssertSqlSafe(format!(
                "SELECT COUNT(*) FROM {table} WHERE {legacy} IS NOT NULL"
            )))
            .scalar::<i64>()
            .await?
            .unwrap_or(0);
        if scoped > 0 && organisation.is_none() {
            return Err(PbacError::MissingOrganisationMorph { roles: scoped }.into());
        }
    }
    let global = legacy
        .as_ref()
        .map_or_else(String::new, |legacy| {
            format!(" WHERE {} IS NULL", quote(driver, legacy))
        });
    let conflicts = rows(
        tx,
        format!("SELECT name FROM {table}{global} GROUP BY name HAVING COUNT(*) > 1 ORDER BY name"),
        &[],
    )
    .await?;
    if !conflicts.is_empty() {
        let names: Vec<String> = conflicts.into_iter().flatten().flatten().collect();
        return Err(PbacError::ConflictingRoles {
            names: names.join(", "),
        }
        .into());
    }

    // The context is compared exactly, by case and by trailing spaces, on every database.
    let (morph, id, check) = match driver {
        Driver::Sqlite => ("VARCHAR".to_owned(), "VARCHAR(191)".to_owned(), ""),
        Driver::MySql | Driver::MariaDb => match Exact::of(tx).await? {
            Exact::Binary => ("VARBINARY(1020)".to_owned(), "VARBINARY(764)".to_owned(), ", ADD"),
            Exact::Collation(collation) => (
                format!("VARCHAR(255) COLLATE {collation}"),
                format!("VARCHAR(191) COLLATE {collation}"),
                ", ADD",
            ),
        },
        _ => ("VARCHAR(255)".to_owned(), "VARCHAR(191)".to_owned(), ", ADD"),
    };

    // The old schema let the organisation use either of the names the new columns need.
    let colliding = legacy.filter(|column| {
        ["context_type", "context_id"]
            .iter()
            .any(|name| name.eq_ignore_ascii_case(column))
    });
    let temporary = "pbac_legacy_organisation";
    if let Some(column) = colliding
        && tx.schema().has_column(roles, temporary).await?
    {
        return Err(PbacError::InvalidConfig {
            setting: "upgrade.organisation_column",
            reason: format!("cannot move `{column}` while `{temporary}` exists on `{roles}`"),
        }
        .into());
    }

    reconcile_timestamps(tx, [roles, &config.tables.permissions]).await?;
    let legacy = if let Some(column) = colliding {
        tx.schema()
            .alter(roles, |table| table.rename_column(column, temporary))
            .await?;
        Some(temporary)
    } else {
        legacy
    };
    statement(tx, format!("ALTER TABLE {table} ADD COLUMN context_type {morph} NULL")).await?;
    statement(
        tx,
        format!(
            "ALTER TABLE {table} ADD COLUMN context_id {id} NULL{check} \
             CHECK ((context_type IS NULL) = (context_id IS NULL))"
        ),
    )
    .await?;
    tx.schema()
        .alter(roles, |table| {
            table
                .unique(["name", "context_type", "context_id"])
                .name("roles_name_context_unique");
        })
        .await?;

    if let Some(legacy) = legacy {
        if let Some(organisation) = organisation {
            let text = match driver {
                Driver::MySql | Driver::MariaDb => "CHAR",
                Driver::Postgres => "VARCHAR(191)",
                _ => "TEXT",
            };
            tx.query(laravel::db::sqlx::AssertSqlSafe(format!(
                "UPDATE {table} SET context_type = {}, context_id = CAST({legacy} AS {text}) \
                 WHERE {legacy} IS NOT NULL",
                placeholder(driver, 1),
                legacy = quote(driver, legacy),
            )))
            .bind(Value::Text(Some(organisation.into())))
            .statement()
            .await?;
        }
        drop_organisation(tx, roles, legacy).await?;
    }

    if mysql(driver) {
        // Without partial indexes, a generated column stands in: it is 1 for a global role and
        // NULL otherwise, and NULLs never collide in a unique index.
        statement(
            tx,
            format!(
                "ALTER TABLE {table} ADD pbac_global TINYINT(1) \
                 AS (CASE WHEN context_type IS NULL THEN 1 ELSE NULL END)"
            ),
        )
        .await?;
        tx.schema()
            .alter(roles, |table| {
                table
                    .unique(["name", "pbac_global"])
                    .name("roles_global_name_unique");
            })
            .await?;
    } else {
        statement(
            tx,
            format!("CREATE UNIQUE INDEX roles_global_name_unique ON {table} (name) WHERE context_type IS NULL"),
        )
        .await?;
    }
    if tx.schema().has_index(roles, "roles_name_unique").await? {
        tx.schema()
            .alter(roles, |table| table.drop_unique("roles_name_unique"))
            .await?;
    }
    Ok(())
}

/// Drop the organisation column, and first the indexes that name it.
async fn drop_organisation(
    tx: &mut AnyTransaction<'_>,
    roles: &str,
    column: &str,
) -> laravel::Result<()> {
    let driver = tx.driver();
    for index in tx.schema().indexes(roles).await? {
        let names_it = index
            .columns
            .iter()
            .any(|name| name.eq_ignore_ascii_case(column));
        // MySQL and MariaDB drop an index on the column alone together with the column.
        let alone = mysql(driver) && index.columns.len() == 1;
        if (names_it && !alone) || index.name == "roles_global_name_unique" {
            let name = quote(driver, &index.name);
            let sql = if mysql(driver) {
                format!("ALTER TABLE {} DROP INDEX {name}", quote(driver, roles))
            } else {
                format!("DROP INDEX {name}")
            };
            statement(tx, sql).await?;
        }
    }
    tx.schema()
        .alter(roles, |table| {
            table.drop_column([column]);
        })
        .await
}
