//! Helpers the migrations in `database/migrations` share.

use laravel::db::schema::{Blueprint, ColumnDefinition};
use laravel::db::{AnyTransaction, Driver, Value};

use crate::config::{KeyType, PbacConfig};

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
        KeyType::Uuid => {
            table.uuid("id").primary();
        }
        KeyType::Ulid => {
            table.ulid("id").primary();
        }
    }
}

/// Create the table `name` from `columns`, with `created_at` and `updated_at` after them.
///
/// The two hold whole seconds whatever precision the connection writes with, and on MySQL and
/// MariaDB they are `timestamp` columns, a type the schema builder doesn't have. A table that
/// several applications create has one definition.
pub(crate) async fn create_with_timestamps(
    tx: &mut AnyTransaction<'_>,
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

/// Add a column holding a key of `kind`.
pub(crate) fn key_column<'t>(
    table: &'t mut Blueprint,
    name: &str,
    kind: KeyType,
) -> &'t mut ColumnDefinition {
    match kind {
        KeyType::Id => table.big_integer(name).unsigned(),
        KeyType::Uuid => table.uuid(name),
        KeyType::Ulid => table.ulid(name),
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
pub(crate) async fn statement(tx: &mut AnyTransaction<'_>, sql: String) -> laravel::Result<()> {
    tx.query(laravel::db::sqlx::AssertSqlSafe(sql))
        .statement()
        .await?;
    Ok(())
}

/// The rows of a raw query, each as the text of its columns, `None` for NULL.
pub(crate) async fn rows(
    tx: &mut AnyTransaction<'_>,
    sql: String,
    bindings: &[&str],
) -> laravel::Result<Vec<Vec<Option<String>>>> {
    let mut query = tx.query(laravel::db::sqlx::AssertSqlSafe(sql));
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
    pub(crate) async fn of(tx: &mut AnyTransaction<'_>) -> laravel::Result<Self> {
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
