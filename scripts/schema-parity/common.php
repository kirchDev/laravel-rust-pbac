<?php

declare(strict_types=1);

// Shared by reference.php and dump.php: the database the environment names, and the settings
// both packages run with.

/** @return array<string, mixed> */
function connection(): array
{
    $driver = getenv('DB_CONNECTION') ?: 'sqlite';
    if ($driver === 'sqlite') {
        return ['driver' => 'sqlite', 'database' => getenv('DB_DATABASE'), 'prefix' => '', 'foreign_key_constraints' => true];
    }

    $shared = [
        'driver' => $driver,
        'host' => getenv('DB_HOST'),
        'database' => getenv('DB_DATABASE'),
        'username' => getenv('DB_USERNAME') ?: 'pbac',
        'password' => getenv('DB_PASSWORD') ?: 'pbac',
        'prefix' => '',
    ];

    return $driver === 'pgsql'
        ? $shared + ['port' => 5432, 'charset' => 'utf8', 'schema' => 'public', 'sslmode' => 'disable']
        // Each engine's own default collation, which ignores case as most applications' tables do.
        : $shared + ['port' => 3306, 'charset' => 'utf8mb4', 'strict' => true, 'timezone' => '+00:00',
            'collation' => $driver === 'mysql' ? 'utf8mb4_0900_ai_ci' : 'utf8mb4_uca1400_ai_ci'];
}

/**
 * laravel-pbac's settings under one of the names tests/parity.rs knows.
 *
 * @return array<string, mixed>
 */
function settings(string $name): array
{
    $keys = static fn (string $type): array => [
        'primary_key_type' => $type, 'model_morph_key_type' => $type, 'target_morph_key_type' => $type,
    ];

    return match ($name) {
        'default' => [],
        'uuid' => [
            'table_names' => [
                'roles' => 'acl_roles', 'permissions' => 'acl_permissions',
                'role_has_permissions' => 'acl_grants', 'model_has_roles' => 'acl_assignments',
                'assignment_locks' => 'acl_locks', 'policies' => 'acl_policies',
                'policy_has_permissions' => 'acl_policy_permissions',
            ],
            'column_names' => [
                'role_pivot_key' => 'role_uuid', 'permission_pivot_key' => 'permission_uuid',
                'model_morph_key' => 'model_uuid', 'target_morph_key' => 'target_uuid',
            ],
            'keys' => $keys('uuid'),
        ],
        'ulid' => ['keys' => $keys('ulid')],
    };
}

/**
 * The names of the seven tables under the settings, in the order the migrations create them.
 *
 * @return list<string>
 */
function tables(string $name): array
{
    $custom = settings($name)['table_names'] ?? [];
    $tables = [];
    foreach (['roles', 'permissions', 'role_has_permissions', 'model_has_roles', 'policies', 'policy_has_permissions'] as $table) {
        $tables[] = $custom[$table] ?? $table;
    }
    $tables[] = $custom['assignment_locks'] ?? 'pbac_assignment_locks';

    return $tables;
}
