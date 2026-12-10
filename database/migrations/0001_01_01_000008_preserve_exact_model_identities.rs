use laravel::db::{AnyTransaction, Driver};

use crate::error::PbacError;
use crate::migration::{Exact, config, mysql, quote, rows, statement};

/// An identity column whose collation folds case or pads, and what it has to keep.
struct Change {
    table: String,
    column: String,
    variable: bool,
    length: u32,
    nullable: bool,
    default: Option<String>,
    comment: String,
}

/// Makes MySQL and MariaDB compare keys, morph types and contexts exactly: `User` and `user`, or
/// `a` and `a `, are different models. PostgreSQL and SQLite compare text that way already.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    let driver = tx.driver();
    if !mysql(driver) {
        return Ok(());
    }
    let config = config();
    let exact = Exact::of(tx).await?;
    let collation = match exact {
        Exact::Collation(collation) => collation,
        Exact::Binary => "utf8mb4_0900_bin",
    };
    let (tables, columns) = (&config.tables, &config.columns);
    let (roles, permissions) = (tables.roles.as_str(), tables.permissions.as_str());
    let (assignments, grants) = (
        tables.model_has_roles.as_str(),
        tables.role_has_permissions.as_str(),
    );
    let (role, permission) = (
        columns.role_pivot_key.as_str(),
        columns.permission_pivot_key.as_str(),
    );
    let identities: [(&str, Vec<&str>); 4] = [
        (roles, vec!["id", "context_type", "context_id"]),
        (permissions, vec!["id"]),
        (
            assignments,
            vec![
                role,
                "model_type",
                columns.model_morph_key.as_str(),
                "only_for_role_id",
            ],
        ),
        (
            grants,
            vec![
                role,
                permission,
                "target_type",
                columns.target_morph_key.as_str(),
                "condition",
            ],
        ),
    ];
    let named = |names: &[&str], column: &str| names.iter().any(|name| name.eq_ignore_ascii_case(column));

    let mut changes = Vec::new();
    for (table, names) in &identities {
        let found = rows(
            tx,
            "SELECT COLUMN_NAME, COLUMN_TYPE, COLLATION_NAME, IS_NULLABLE, COLUMN_DEFAULT, EXTRA, \
             COLUMN_COMMENT FROM information_schema.COLUMNS \
             WHERE TABLE_SCHEMA = DATABASE() AND TABLE_NAME = ? ORDER BY ORDINAL_POSITION"
                .to_owned(),
            &[table],
        )
        .await?;
        for row in found {
            let mut row = row.into_iter();
            let mut next = || row.next().flatten();
            let (column, kind, stored) = (next().unwrap_or_default(), next().unwrap_or_default(), next());
            let (nullable, default, extra, comment) = (next(), next(), next(), next());
            let Some(stored) = stored.filter(|stored| stored != collation) else {
                continue;
            };
            if !named(names, &column) {
                continue;
            }
            let _ = stored;
            let Some((variable, length)) = text_type(&kind) else {
                return Err(PbacError::CustomIdentityColumn {
                    table: (*table).to_owned(),
                    column,
                    collation,
                }
                .into());
            };
            let generated = extra.unwrap_or_default().contains("DEFAULT_GENERATED");
            changes.push(Change {
                table: (*table).to_owned(),
                column,
                variable,
                length,
                nullable: nullable.as_deref() == Some("YES"),
                default: default.map(|default| default_clause(driver, &default, generated)),
                comment: comment.unwrap_or_default(),
            });
        }
    }
    let changing = |table: &str, column: &str| {
        changes
            .iter()
            .any(|change| change.table == table && change.column.eq_ignore_ascii_case(column))
    };

    // A foreign key of the application on one of these keys would be left in the old collation.
    for parent in [roles, permissions] {
        if !changing(parent, "id") {
            continue;
        }
        let references = rows(
            tx,
            "SELECT IF(TABLE_SCHEMA = DATABASE(), '1', '0'), TABLE_NAME, COLUMN_NAME \
             FROM information_schema.KEY_COLUMN_USAGE WHERE REFERENCED_TABLE_SCHEMA = DATABASE() \
             AND REFERENCED_TABLE_NAME = ? AND REFERENCED_COLUMN_NAME = 'id'"
                .to_owned(),
            &[parent],
        )
        .await?;
        for reference in references {
            let mut reference = reference.into_iter();
            let local = reference.next().flatten().as_deref() == Some("1");
            let table = reference.next().flatten().unwrap_or_default();
            let column = reference.next().flatten().unwrap_or_default();
            let own = local
                && identities
                    .iter()
                    .any(|(name, names)| [assignments, grants].contains(name) && *name == table && named(names, &column));
            if !own {
                return Err(PbacError::ForeignKeyInTheWay {
                    table,
                    column,
                    parent: parent.to_owned(),
                }
                .into());
            }
        }
    }

    let references = [
        (roles, assignments, role),
        (roles, assignments, "only_for_role_id"),
        (roles, grants, role),
        (permissions, grants, permission),
    ];
    // A child key may spell its parent's key in another case, which the old collation accepted.
    for (parent, child, key) in references {
        if changing(parent, "id") {
            let key = quote(driver, key);
            statement(
                tx,
                format!(
                    "UPDATE {} AS child JOIN {} AS parent ON child.{key} = parent.id \
                     SET child.{key} = parent.id WHERE BINARY child.{key} <> BINARY parent.id",
                    quote(driver, child),
                    quote(driver, parent),
                ),
            )
            .await?;
        }
    }

    // MariaDB rejects collation changes on referenced keys. MySQL rejects changing them from
    // character to binary storage even with foreign key checks off.
    let rebuild_keys = driver == Driver::MariaDb || exact == Exact::Binary;
    if rebuild_keys {
        for (parent, child, key) in references {
            if !changing(parent, "id") && !changing(child, key) {
                continue;
            }
            for foreign in tx.schema().foreign_keys(child).await? {
                let on_key = foreign.columns.len() == 1 && foreign.columns[0].eq_ignore_ascii_case(key);
                if let (true, Some(name)) = (on_key, foreign.name) {
                    statement(
                        tx,
                        format!(
                            "ALTER TABLE {} DROP FOREIGN KEY {}",
                            quote(driver, child),
                            quote(driver, &name)
                        ),
                    )
                    .await?;
                }
            }
        }
    }

    // Both sides of a text foreign key need the same collation, so the checks are off in between.
    statement(tx, "SET FOREIGN_KEY_CHECKS = 0".to_owned()).await?;
    let converted = convert(tx, &changes, exact).await;
    statement(tx, "SET FOREIGN_KEY_CHECKS = 1".to_owned()).await?;
    converted?;

    if rebuild_keys {
        for (parent, child, key) in references {
            let foreign = tx.schema().foreign_keys(child).await?;
            let kept = foreign
                .iter()
                .any(|foreign| foreign.columns.len() == 1 && foreign.columns[0].eq_ignore_ascii_case(key));
            if !kept && tx.schema().has_column(child, key).await? {
                tx.schema()
                    .alter(child, |table| {
                        table
                            .foreign([key])
                            .references(parent, ["id"])
                            .cascade_on_delete();
                    })
                    .await?;
            }
        }
    }
    Ok(())
}

async fn convert(tx: &mut AnyTransaction<'_>, changes: &[Change], exact: Exact) -> laravel::Result<()> {
    let driver = tx.driver();
    for change in changes {
        let kind = match exact {
            // One character of utf8mb4 takes up to four bytes.
            Exact::Binary => format!("VARBINARY({})", change.length * 4),
            Exact::Collation(collation) => format!(
                "{}({}) CHARACTER SET utf8mb4 COLLATE {collation}",
                if change.variable { "VARCHAR" } else { "CHAR" },
                change.length
            ),
        };
        let null = if change.nullable { "NULL" } else { "NOT NULL" };
        let default = change
            .default
            .as_ref()
            .map_or_else(String::new, |default| format!(" DEFAULT {default}"));
        let comment = if change.comment.is_empty() {
            String::new()
        } else {
            format!(" COMMENT {}", literal(&change.comment))
        };
        statement(
            tx,
            format!(
                "ALTER TABLE {} MODIFY {} {kind} {null}{default}{comment}",
                quote(driver, &change.table),
                quote(driver, &change.column),
            ),
        )
        .await?;
    }
    Ok(())
}

/// `(variable, length)` of a `char(n)` or `varchar(n)` column type.
fn text_type(kind: &str) -> Option<(bool, u32)> {
    let kind = kind.to_ascii_lowercase();
    let (variable, rest) = match kind.strip_prefix("var") {
        Some(rest) => (true, rest),
        None => (false, kind.as_str()),
    };
    let length = rest.strip_prefix("char(")?.strip_suffix(')')?;
    Some((variable, length.parse().ok()?))
}

fn literal(text: &str) -> String {
    format!("'{}'", text.replace('\\', "\\\\").replace('\'', "''"))
}

/// The column's default as SQL, from what `information_schema` reports for it.
fn default_clause(driver: Driver, default: &str, generated: bool) -> String {
    if driver == Driver::MariaDb {
        // MariaDB reports SQL: literals with their quotes, and the bare keyword NULL.
        format!("({default})")
    } else if generated {
        // MySQL reports an expression without its parentheses and with its strings escaped once.
        let mut expression = String::with_capacity(default.len());
        let mut characters = default.chars();
        while let Some(character) = characters.next() {
            if character != '\\' {
                expression.push(character);
                continue;
            }
            match characters.next() {
                Some('0') => expression.push('\0'),
                Some('n') => expression.push('\n'),
                Some('r') => expression.push('\r'),
                Some('Z') => expression.push('\u{1a}'),
                Some(other) => expression.push(other),
                None => expression.push('\\'),
            }
        }
        format!("({expression})")
    } else {
        literal(default)
    }
}
