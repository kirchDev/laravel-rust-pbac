<?php

declare(strict_types=1);

// Runs laravel-pbac's own migrations on the database the environment names.
//
//   php reference.php fresh     the migrations of the release under test, on an empty database
//   php reference.php baseline  the migrations of the release before contexts, with organisations
//                               on, and a few organisation roles
//   php reference.php upgrade   the release under test on a baseline database, with its
//                               organisation upgrade
//
// PBAC_NEW and PBAC_OLD are checkouts of the two releases; PBAC_NEW has its dependencies installed.

use Illuminate\Database\Eloquent\Model;
use Illuminate\Database\Eloquent\Relations\Relation;
use Illuminate\Support\Facades\DB;
use Orchestra\Testbench\Foundation\Application;

require __DIR__.'/common.php';

$step = $argv[1] ?? '';
$new = getenv('PBAC_NEW');
$old = getenv('PBAC_OLD');
$name = getenv('PBAC_PARITY_SETTINGS') ?: 'default';

require $new.'/vendor/autoload.php';

final class Organisation extends Model {}

$source = $step === 'baseline' ? $old : $new;
$config = array_replace_recursive(require $source.'/config/pbac.php', settings($name));
if ($step === 'baseline') {
    $config['organisation']['enabled'] = true;
}

$app = Application::create();
$app['config']->set('database.default', 'parity');
$app['config']->set('database.connections.parity', connection());
$app['config']->set('pbac', $config);
Relation::enforceMorphMap(['organisation' => Organisation::class]);

$paths = [$source.'/database/migrations'];
if ($step === 'upgrade') {
    // The application publishes this migration, names its organisation model in it, and gives it
    // a name that sorts before the migration that adds the context columns.
    $published = sys_get_temp_dir().'/pbac-organisation-upgrade';
    @mkdir($published);
    $upgrade = file_get_contents($new.'/database/organisation-upgrade/0001_01_01_000011_convert_organisation_roles_to_contexts.php');
    $upgrade = str_replace('public ?string $legacyContextModel = null;', 'public ?string $legacyContextModel = \\Organisation::class;', $upgrade, $named);
    if ($named !== 1) {
        throw new RuntimeException('The organisation upgrade migration has changed its shape.');
    }
    file_put_contents($published.'/0001_01_01_000005_convert_organisation_roles_to_contexts.php', $upgrade);
    $paths[] = $published;
}

$migrator = $app->make('migrator');
if (! $migrator->repositoryExists()) {
    $migrator->getRepository()->createRepository();
}
$migrator->run($paths);

if ($step === 'baseline') {
    DB::table('roles')->insert([
        ['id' => 1, 'organisation_id' => null, 'name' => 'support'],
        ['id' => 2, 'organisation_id' => 7, 'name' => 'admin'],
        ['id' => 3, 'organisation_id' => 8, 'name' => 'admin'],
        ['id' => 5, 'organisation_id' => 7, 'name' => 'editor'],
    ]);
    DB::table('permissions')->insert([['id' => 1, 'name' => 'tickets.view'], ['id' => 2, 'name' => 'members.invite']]);
    foreach (['roles', 'permissions'] as $table) {
        DB::table($table)->where('id', 1)->update([
            'created_at' => '2024-01-02 03:04:05',
            'updated_at' => '2024-02-03 04:05:06',
        ]);
    }
    DB::table('role_has_permissions')->insert([
        ['permission_id' => 1, 'role_id' => 1, 'target_type' => null, 'target_id' => null],
        ['permission_id' => 2, 'role_id' => 2, 'target_type' => null, 'target_id' => null],
        ['permission_id' => 2, 'role_id' => 3, 'target_type' => 'post', 'target_id' => 4],
    ]);
    DB::table('model_has_roles')->insert([
        ['role_id' => 1, 'model_type' => 'user', 'model_id' => 1],
        ['role_id' => 2, 'model_type' => 'user', 'model_id' => 1],
        ['role_id' => 3, 'model_type' => 'user', 'model_id' => 2],
    ]);
}
