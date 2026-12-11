//! Helpers the migrations in `database/migrations` share.

use laravel::db::schema::{Blueprint, ColumnDefinition};
use laravel::db::{Driver, Transaction, Value};

use crate::config::{KeyType, PbacConfig};
use crate::error::PbacError;

/// The package config, read when the migration runs, so table names, column names and key types
/// set in the application's config shape the schema.
pub(crate) fn config() -> PbacConfig {
    laravel::config().section::<PbacConfig>().clone()
}

/// Add the `id` primary key in the column type `kind` stores.
pub(crate) fn primary_key(table: &mut Blueprint, kind: KeyType) {
    match kind {
        KeyType::Id => {
            table.id();
        }
        KeyType::Uuid | KeyType::Ulid => {
            key_column(table, "id", kind).primary();
        }
    }
}

/// Create the table `name` from `columns`, with `created_at` and `updated_at` after them.
///
/// The two hold whole seconds whatever precision the connection writes with, and on MySQL and
/// MariaDB they are `timestamp` columns, a type the schema builder doesn't have. A table that
/// several applications create has one definition.
pub(crate) async fn create_with_timestamps(
    tx: &mut Transaction<'_>,
    name: &str,
    columns: impl FnOnce(&mut Blueprint),
) -> laravel::Result<()> {
    let driver = tx.driver();
    tx.schema()
        .create(name, |table| {
            columns(table);
            if !mysql(driver) {
                table.timestamps().precision(0);
            }
        })
        .await?;
    if mysql(driver) {
        let table = quote(driver, name);
        statement(
            tx,
            format!(
                "ALTER TABLE {table} ADD `created_at` TIMESTAMP NULL, ADD `updated_at` TIMESTAMP NULL"
            ),
        )
        .await?;
    }
    Ok(())
}

/// Reconcile the columns left by the old migrations when the create steps are already recorded.
pub(crate) async fn reconcile_timestamps(
    tx: &mut Transaction<'_>,
    tables: [&str; 2],
) -> laravel::Result<()> {
    let driver = tx.driver();
    let (schema, legacy_type) = match driver {
        Driver::MySql | Driver::MariaDb => ("DATABASE()", "data_type = 'datetime'"),
        Driver::Postgres => (
            "current_schema()",
            "data_type = 'timestamp without time zone' AND datetime_precision <> 0",
        ),
        _ => return Ok(()),
    };
    let mut changes = Vec::new();
    let table_parameter = placeholder(driver, 1);
    for table in tables {
        let columns = rows(
            tx,
            format!(
                "SELECT column_name FROM information_schema.columns
                 WHERE table_schema = {schema} AND table_name = {table_parameter}
                 AND column_name IN ('created_at', 'updated_at') AND {legacy_type}"
            ),
            &[table],
        )
        .await?;
        if !columns.is_empty() {
            changes.push((
                table,
                columns.into_iter().flatten().flatten().collect::<Vec<_>>(),
            ));
        }
    }
    if changes.is_empty() {
        return Ok(());
    }

    if !mysql(driver) {
        for (table, columns) in &changes {
            let clauses = columns
                .iter()
                .map(|column| {
                    format!(
                        "ALTER COLUMN {} TYPE TIMESTAMP(0) WITHOUT TIME ZONE",
                        quote(driver, column)
                    )
                })
                .collect::<Vec<_>>()
                .join(", ");
            statement(
                tx,
                format!("ALTER TABLE {} {clauses}", quote(driver, table)),
            )
            .await?;
        }
        return Ok(());
    }

    let zone = tx
        .query("SELECT @@SESSION.time_zone")
        .scalar::<String>()
        .await?;
    if zone.as_deref() == Some("+00:00") {
        return convert_mysql_timestamps(tx, &changes).await;
    }
    // The old columns stored UTC as wall time. ALTER interprets that wall time in the session zone.
    statement(tx, "SET SESSION time_zone = '+00:00'".to_owned()).await?;
    let result = convert_mysql_timestamps(tx, &changes).await;
    let restore = tx
        .query("SET SESSION time_zone = ?")
        .bind(Value::Text(zone.map(Into::into)))
        .statement()
        .await;
    result?;
    restore?;
    Ok(())
}

async fn convert_mysql_timestamps(
    tx: &mut Transaction<'_>,
    changes: &[(&str, Vec<String>)],
) -> laravel::Result<()> {
    let driver = tx.driver();
    // MariaDB's UNIX_TIMESTAMP already enforces the range supported by that server.
    let upper = if driver == Driver::MariaDb {
        4_294_967_295_i64
    } else {
        2_147_483_647
    };
    for (table, columns) in changes {
        let name = quote(driver, table);
        for column in columns {
            let quoted = quote(driver, column);
            let invalid = tx
                .query(laravel::db::AssertSqlSafe(format!(
                    "SELECT 1 FROM {name} WHERE {quoted} IS NOT NULL AND COALESCE(
                     UNIX_TIMESTAMP(CAST({quoted} AS DATETIME(0))), 0) NOT BETWEEN 1 AND {upper} LIMIT 1"
                )))
                .scalar::<i64>()
                .await?;
            if invalid.is_some() {
                return Err(PbacError::InvalidLegacyTimestamp {
                    table: (*table).to_owned(),
                    column: column.clone(),
                }
                .into());
            }
        }
    }
    for (table, columns) in changes {
        let clauses = columns
            .iter()
            .map(|column| format!("MODIFY COLUMN {} TIMESTAMP NULL", quote(driver, column)))
            .collect::<Vec<_>>()
            .join(", ");
        statement(
            tx,
            format!("ALTER TABLE {} {clauses}", quote(driver, table)),
        )
        .await?;
    }
    Ok(())
}

/// Add a column holding a key of `kind`.
pub(crate) fn key_column<'t>(
    table: &'t mut Blueprint,
    name: &str,
    kind: KeyType,
) -> &'t mut ColumnDefinition {
    match kind {
        KeyType::Id => table.big_integer(name).unsigned(),
        KeyType::Uuid => table.uuid(name),
        // Keep the existing fixed-width column on PostgreSQL, where `ulid` uses VARCHAR.
        KeyType::Ulid => table.char(name).length(26),
    }
}

/// Quote `identifier` for raw SQL on `driver`.
pub(crate) fn quote(driver: Driver, identifier: &str) -> String {
    match driver {
        Driver::MySql | Driver::MariaDb => format!("`{}`", identifier.replace('`', "``")),
        _ => format!("\"{}\"", identifier.replace('"', "\"\"")),
    }
}

/// Whether `driver` is MySQL or MariaDB, which have no partial indexes (`CREATE INDEX … WHERE`)
/// and compare text by a collation.
pub(crate) const fn mysql(driver: Driver) -> bool {
    matches!(driver, Driver::MySql | Driver::MariaDb)
}

/// The `number`th placeholder of a raw statement on `driver`, counting from 1.
pub(crate) fn placeholder(driver: Driver, number: usize) -> String {
    match driver {
        Driver::Postgres => format!("${number}"),
        _ => "?".to_owned(),
    }
}

/// Run one raw statement.
pub(crate) async fn statement(tx: &mut Transaction<'_>, sql: String) -> laravel::Result<()> {
    tx.query(laravel::db::AssertSqlSafe(sql))
        .statement()
        .await?;
    Ok(())
}

/// The rows of a raw query, each as the text of its columns, `None` for NULL.
pub(crate) async fn rows(
    tx: &mut Transaction<'_>,
    sql: String,
    bindings: &[&str],
) -> laravel::Result<Vec<Vec<Option<String>>>> {
    let mut query = tx.query(laravel::db::AssertSqlSafe(sql));
    for binding in bindings {
        query = query.bind(Value::Text(Some((*binding).into())));
    }
    query
        .select()
        .await?
        .iter()
        .map(|row| (0..row.len()).map(|index| row.try_get(index)).collect())
        .collect()
}

/// How MySQL and MariaDB store text that has to compare exactly: by case and by trailing spaces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Exact {
    /// A binary collation that doesn't pad.
    Collation(&'static str),
    /// Bytes, on MySQL releases that have no such collation.
    Binary,
}

impl Exact {
    /// What `driver` — MySQL or MariaDB — offers.
    pub(crate) async fn of(tx: &mut Transaction<'_>) -> laravel::Result<Self> {
        if tx.driver() == Driver::MariaDb {
            return Ok(Self::Collation("utf8mb4_nopad_bin"));
        }
        let version = rows(tx, "SELECT VERSION()".to_owned(), &[]).await?;
        let version = version
            .into_iter()
            .flatten()
            .flatten()
            .next()
            .unwrap_or_default();
        let mut numbers = version
            .split(|character: char| !character.is_ascii_digit())
            .map(|number| number.parse::<u32>().unwrap_or(0));
        let release = [(); 3].map(|()| numbers.next().unwrap_or(0));
        Ok(if release < [8, 0, 17] {
            Self::Binary
        } else {
            Self::Collation("utf8mb4_0900_bin")
        })
    }
}
