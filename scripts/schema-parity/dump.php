<?php

declare(strict_types=1);

// Prints what the package's tables are made of on the database the environment names: columns
// with their types, collations and defaults, indexes, foreign keys and checks, then the rows of
// the role tables. Two databases with the same dump have the same schema and the same roles.

require __DIR__.'/common.php';

$connection = connection();
$driver = $connection['driver'];
$pdo = match ($driver) {
    'sqlite' => new PDO('sqlite:'.$connection['database']),
    'pgsql' => new PDO("pgsql:host={$connection['host']};dbname={$connection['database']}", $connection['username'], $connection['password']),
    default => new PDO("mysql:host={$connection['host']};dbname={$connection['database']};charset=utf8mb4", $connection['username'], $connection['password']),
};
$pdo->setAttribute(PDO::ATTR_ERRMODE, PDO::ERRMODE_EXCEPTION);

/** @return list<array<string, mixed>> */
$select = static function (string $sql, array $bindings = []) use ($pdo): array {
    $statement = $pdo->prepare($sql);
    $statement->execute($bindings);

    return $statement->fetchAll(PDO::FETCH_ASSOC);
};

$line = static function (array $row): string {
    $parts = [];
    foreach ($row as $key => $value) {
        $parts[] = $key.'='.($value === null ? 'NULL' : (string) $value);
    }

    return '  '.implode(' | ', $parts);
};

// SQLite keeps a table as the statement that created it, in its writer's quotes and spacing, and
// shows a check nowhere else. The checks are cut out of it; everything else is in the pragmas.
$normalise = static function (string $sql): string {
    $sql = strtolower(str_replace(['`', '"'], '', $sql));
    $sql = (string) preg_replace('/\s+/', ' ', $sql);

    return str_replace(['( ', ' )'], ['(', ')'], trim($sql));
};

/** @return list<array{check: string}> */
$checks = static function (string $sql) use ($normalise): array {
    $sql = $normalise($sql);
    $found = [];
    $from = 0;
    while (preg_match('/\bcheck ?\(/', $sql, $match, PREG_OFFSET_CAPTURE, $from) === 1) {
        $open = $match[0][1] + strlen($match[0][0]) - 1;
        $depth = 0;
        for ($end = $open; $end < strlen($sql); $end++) {
            $depth += ($sql[$end] === '(') <=> ($sql[$end] === ')');
            if ($depth === 0) {
                break;
            }
        }
        $found[] = ['check' => substr($sql, $open, $end - $open + 1)];
        $from = $end;
    }

    return $found;
};

$sections = match ($driver) {
    'sqlite' => [
        'columns' => static fn (string $table): array => $select("SELECT name, type, \"notnull\", dflt_value, pk, hidden FROM pragma_table_xinfo('{$table}') ORDER BY cid"),
        'checks' => static fn (string $table): array => $checks(
            $select("SELECT sql FROM sqlite_master WHERE type = 'table' AND name = ?", [$table])[0]['sql'] ?? '',
        ),
        'index definitions' => static fn (string $table): array => array_map(
            static fn (array $row): array => ['sql' => $normalise($row['sql'])],
            $select("SELECT sql FROM sqlite_master WHERE type = 'index' AND tbl_name = ? AND sql IS NOT NULL ORDER BY name", [$table]),
        ),
        'indexes' => static function (string $table) use ($select): array {
            $indexes = [];
            foreach ($select("SELECT name, \"unique\", origin, partial FROM pragma_index_list('{$table}') ORDER BY name") as $index) {
                $columns = array_column($select("SELECT name FROM pragma_index_info('{$index['name']}') ORDER BY seqno"), 'name');
                // SQLite names the index behind a primary key or an inline unique itself.
                $name = str_starts_with($index['name'], 'sqlite_autoindex_') ? '(automatic)' : $index['name'];
                $indexes[] = ['name' => $name, 'unique' => $index['unique'], 'origin' => $index['origin'], 'partial' => $index['partial'], 'columns' => implode(',', $columns)];
            }

            return $indexes;
        },
        'foreign keys' => static fn (string $table): array => $select("SELECT \"from\", \"table\", \"to\", on_update, on_delete FROM pragma_foreign_key_list('{$table}') ORDER BY \"from\""),
    ],
    'pgsql' => [
        'columns' => static fn (string $table): array => $select(
            'SELECT column_name, data_type, udt_name, character_maximum_length, numeric_precision, datetime_precision, is_nullable, column_default, collation_name, is_generated, generation_expression
             FROM information_schema.columns WHERE table_schema = current_schema() AND table_name = ? ORDER BY ordinal_position', [$table]),
        'indexes' => static fn (string $table): array => $select('SELECT indexname, indexdef FROM pg_indexes WHERE schemaname = current_schema() AND tablename = ? ORDER BY indexname', [$table]),
        'constraints' => static fn (string $table): array => $select(
            "SELECT conname, contype, pg_get_constraintdef(oid) AS definition FROM pg_constraint
             WHERE conrelid = (quote_ident(current_schema()) || '.' || quote_ident(?))::regclass ORDER BY conname", [$table]),
    ],
    default => [
        'table' => static fn (string $table): array => $select('SELECT ENGINE, TABLE_COLLATION FROM information_schema.TABLES WHERE TABLE_SCHEMA = DATABASE() AND TABLE_NAME = ?', [$table]),
        'columns' => static fn (string $table): array => $select(
            'SELECT COLUMN_NAME, COLUMN_TYPE, IS_NULLABLE, COLUMN_DEFAULT, CHARACTER_SET_NAME, COLLATION_NAME, EXTRA, GENERATION_EXPRESSION
             FROM information_schema.COLUMNS WHERE TABLE_SCHEMA = DATABASE() AND TABLE_NAME = ? ORDER BY ORDINAL_POSITION', [$table]),
        'indexes' => static fn (string $table): array => $select(
            "SELECT INDEX_NAME, NON_UNIQUE, GROUP_CONCAT(CONCAT(COLUMN_NAME, COALESCE(CONCAT('(', SUB_PART, ')'), '')) ORDER BY SEQ_IN_INDEX) AS COLUMNS
             FROM information_schema.STATISTICS WHERE TABLE_SCHEMA = DATABASE() AND TABLE_NAME = ? GROUP BY INDEX_NAME, NON_UNIQUE ORDER BY INDEX_NAME", [$table]),
        'foreign keys' => static fn (string $table): array => $select(
            'SELECT k.CONSTRAINT_NAME, k.COLUMN_NAME, k.REFERENCED_TABLE_NAME, k.REFERENCED_COLUMN_NAME, r.UPDATE_RULE, r.DELETE_RULE
             FROM information_schema.KEY_COLUMN_USAGE k JOIN information_schema.REFERENTIAL_CONSTRAINTS r
               ON r.CONSTRAINT_SCHEMA = k.CONSTRAINT_SCHEMA AND r.CONSTRAINT_NAME = k.CONSTRAINT_NAME AND r.TABLE_NAME = k.TABLE_NAME
             WHERE k.TABLE_SCHEMA = DATABASE() AND k.TABLE_NAME = ? AND k.REFERENCED_TABLE_NAME IS NOT NULL ORDER BY k.CONSTRAINT_NAME', [$table]),
        'checks' => static fn (string $table): array => $select(
            "SELECT t.CONSTRAINT_NAME, c.CHECK_CLAUSE FROM information_schema.TABLE_CONSTRAINTS t JOIN information_schema.CHECK_CONSTRAINTS c
               ON c.CONSTRAINT_SCHEMA = t.CONSTRAINT_SCHEMA AND c.CONSTRAINT_NAME = t.CONSTRAINT_NAME
             WHERE t.TABLE_SCHEMA = DATABASE() AND t.TABLE_NAME = ? AND t.CONSTRAINT_TYPE = 'CHECK' ORDER BY t.CONSTRAINT_NAME", [$table]),
    ],
};

$tables = tables(getenv('PBAC_PARITY_SETTINGS') ?: 'default');
foreach ($tables as $table) {
    foreach ($sections as $section => $read) {
        echo "{$table}: {$section}\n";
        foreach ($read($table) as $row) {
            echo $line($row), "\n";
        }
    }
}

// The timestamps are the moment of the insert, which the two databases don't share.
foreach (array_slice($tables, 0, 4) as $table) {
    echo "{$table}: rows\n";
    $rows = array_map(static function (array $row) use ($line): string {
        unset($row['created_at'], $row['updated_at']);

        return $line($row);
    }, $select('SELECT * FROM '.($driver === 'pgsql' || $driver === 'sqlite' ? '"'.$table.'"' : '`'.$table.'`')));
    sort($rows);
    echo implode("\n", $rows), $rows === [] ? '' : "\n";
}

// laravel-pbac converts organisation roles in a migration of its own, which an application
// publishes. Here the migration that adds the contexts converts them, so that name has no twin.
echo "migrations\n";
foreach ($select("SELECT migration FROM migrations WHERE migration NOT LIKE '%convert_organisation_roles_to_contexts' ORDER BY migration") as $row) {
    echo $line($row), "\n";
}
