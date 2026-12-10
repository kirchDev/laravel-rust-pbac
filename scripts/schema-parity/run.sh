#!/bin/sh
# Compares the tables this crate's migrations create with the ones laravel-pbac creates, on
# SQLite, PostgreSQL, MySQL and MariaDB: on an empty database under three sets of settings, and as
# an upgrade from each package's previous schema with organisation roles.
#
#   scripts/schema-parity/run.sh [result directory]
#
# Needs Docker, and network access for the images, laravel-pbac and both packages' dependencies.
# The databases and the two packages then run in containers on a network without a way out, and
# everything the script starts is removed when it ends. A difference is printed and fails the run.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
results=${1:-$root/target/schema-parity}
new=${PBAC_NEW_REF:-v0.8.0}
old=${PBAC_OLD_REF:-v0.7.2}
repository=${PBAC_REPOSITORY:-https://github.com/kirchDev/laravel-pbac}
rust_image=${PBAC_RUST_IMAGE:-rust:1.100}
php_image=pbac-schema-parity-php
id=pbac-parity-$$
mkdir -p "$results"
results=$(cd "$results" && pwd)
sqlite=$(mktemp -d "${TMPDIR:-/tmp}/pbac-schema-parity.XXXXXX")

cleanup() {
  docker rm -f "$id-postgres" "$id-mysql" "$id-mariadb" >/dev/null 2>&1 || true
  docker network rm "$id" >/dev/null 2>&1 || true
  docker volume rm "$id-php" "$id-target" >/dev/null 2>&1 || true
  rm -rf -- "$sqlite"
}
trap cleanup EXIT
trap 'exit 1' INT TERM

echo "== images, laravel-pbac $new and $old, dependencies"
docker build -q -t "$php_image" "$here" >/dev/null
docker volume create "$id-php" >/dev/null
docker volume create "$id-target" >/dev/null
docker volume create pbac-schema-parity-cargo >/dev/null
docker run --rm -v "$id-php:/php" "$php_image" sh -euc "
  git clone -q --depth 1 --branch $new $repository /php/new 2>/dev/null
  git clone -q --depth 1 --branch $old $repository /php/old 2>/dev/null
  cd /php/new && composer install -q --no-interaction --no-progress --no-scripts
"
docker run --rm -v "$root:/src:ro" -v pbac-schema-parity-cargo:/usr/local/cargo/registry \
  -w /src "$rust_image" cargo fetch --locked -q

docker network create --internal "$id" >/dev/null
docker run -d --name "$id-postgres" --network "$id" --tmpfs /var/lib/postgresql/data \
  -e POSTGRES_USER=pbac -e POSTGRES_PASSWORD=pbac postgres:17-alpine >/dev/null
docker run -d --name "$id-mysql" --network "$id" --tmpfs /var/lib/mysql \
  -e MYSQL_ROOT_PASSWORD=pbac mysql:8.4 >/dev/null
docker run -d --name "$id-mariadb" --network "$id" --tmpfs /var/lib/mysql \
  -e MARIADB_ROOT_PASSWORD=pbac mariadb:11.8 >/dev/null

echo "== waiting for the databases"
until docker exec "$id-postgres" psql -q -U pbac -c 'SELECT 1' >/dev/null 2>&1; do sleep 1; done
until docker exec "$id-mysql" mysql -uroot -ppbac -e 'SELECT 1' >/dev/null 2>&1; do sleep 1; done
until docker exec "$id-mariadb" mariadb -uroot -ppbac -e 'SELECT 1' >/dev/null 2>&1; do sleep 1; done

# database <engine> <name>: an empty database of that name.
database() {
  case $1 in
    sqlite) docker run --rm -v "$sqlite:/sqlite" "$php_image" touch "/sqlite/$2.sqlite" ;;
    postgres) docker exec "$id-postgres" psql -q -U pbac -c "CREATE DATABASE $2" ;;
    mysql) docker exec "$id-mysql" mysql -uroot -ppbac -e "CREATE DATABASE $2" 2>/dev/null ;;
    mariadb) docker exec "$id-mariadb" mariadb -uroot -ppbac -e "CREATE DATABASE $2" ;;
  esac
}

# php <engine> <name> <settings> <script> [argument]: run one of the PHP scripts on a database.
php() {
  case $1 in
    sqlite) connection=sqlite host= user= database=/sqlite/$2.sqlite ;;
    postgres) connection=pgsql host=$id-postgres user=pbac database=$2 ;;
    mysql) connection=mysql host=$id-mysql user=root database=$2 ;;
    mariadb) connection=mariadb host=$id-mariadb user=root database=$2 ;;
  esac
  docker run --rm --network "$id" -v "$id-php:/php" -v "$here:/scripts:ro" \
    -v "$sqlite:/sqlite" -e DB_CONNECTION="$connection" -e DB_HOST="$host" \
    -e DB_DATABASE="$database" -e DB_USERNAME="$user" -e DB_PASSWORD=pbac \
    -e PBAC_PARITY_SETTINGS="$3" -e PBAC_NEW=/php/new -e PBAC_OLD=/php/old \
    "$php_image" php "/scripts/$4" ${5-}
}

# rust <engine> <name> <settings> [organisation morph]: run this crate's migrations on a database.
rust() {
  case $1 in
    sqlite) url="sqlite:///sqlite/$2.sqlite" ;;
    postgres) url="postgres://pbac:pbac@$id-postgres/$2" ;;
    mysql) url="mysql://root:pbac@$id-mysql/$2" ;;
    mariadb) url="mariadb://root:pbac@$id-mariadb/$2" ;;
  esac
  case $1:$2 in
    mysql:upgrade_rust_own|mariadb:upgrade_rust_own) url="$url?timezone=%2B05%3A30" ;;
  esac
  docker run --rm --network "$id" -v "$root:/src:ro" -v "$id-target:/target" \
    -v pbac-schema-parity-cargo:/usr/local/cargo/registry:ro -v "$sqlite:/sqlite" \
    -e CARGO_TARGET_DIR=/target -e PBAC_PARITY_URL="$url" -e PBAC_PARITY_SETTINGS="$3" \
    ${4:+-e PBAC_PARITY_ORGANISATION_MORPH="$4"} -w /src "$rust_image" \
    cargo test -q --offline --locked --test parity \
    --features laravel-rust/database-postgres,laravel-rust/database-mysql >"$results/cargo.log" 2>&1 ||
    { cat "$results/cargo.log"; return 1; }
}

failed=0
# compare <engine> <case> <settings> [reference case]: dump both databases and print differences.
compare() {
  php "$1" "${4:-$2}_reference" "$3" dump.php >"$results/$1-$2.laravel-pbac.txt"
  php "$1" "${2}_own" "$3" dump.php >"$results/$1-$2.laravel-rust-pbac.txt"
  if diff -u "$results/$1-$2.laravel-pbac.txt" "$results/$1-$2.laravel-rust-pbac.txt" \
    >"$results/$1-$2.diff"; then
    echo "same      $1 $2"
  else
    echo "DIFFERENT $1 $2"
    cat "$results/$1-$2.diff"
    failed=1
  fi
}

for engine in ${PBAC_ENGINES:-sqlite postgres mysql mariadb}; do
  for settings in default uuid ulid; do
    case=fresh_$settings
    database "$engine" "${case}_reference"
    database "$engine" "${case}_own"
    php "$engine" "${case}_reference" "$settings" reference.php fresh
    rust "$engine" "${case}_own" "$settings"
    compare "$engine" "$case" "$settings"
  done

  case=upgrade
  database "$engine" "${case}_reference"
  database "$engine" "${case}_own"
  php "$engine" "${case}_reference" default reference.php baseline
  php "$engine" "${case}_own" default reference.php baseline
  php "$engine" "${case}_reference" default reference.php upgrade
  rust "$engine" "${case}_own" default organisation
  compare "$engine" "$case" default

  case=upgrade_rust
  database "$engine" "${case}_own"
  fixture="$root/tests/fixtures/organisation-roles.$engine.sql"
  case $engine in
    sqlite) docker run --rm -i --network none -v "$sqlite:/sqlite" \
      "$php_image" php -r '$db = new PDO("sqlite:".$argv[1]); $db->exec(stream_get_contents(STDIN));' \
      "/sqlite/${case}_own.sqlite" <"$fixture" ;;
    postgres) docker exec -i "$id-postgres" psql -q -v ON_ERROR_STOP=1 -U pbac "${case}_own" <"$fixture" ;;
    mysql) docker exec -i "$id-mysql" mysql -uroot -ppbac "${case}_own" <"$fixture" ;;
    mariadb) docker exec -i "$id-mariadb" mariadb -uroot -ppbac "${case}_own" \
      <"$root/tests/fixtures/organisation-roles.mysql.sql" ;;
  esac
  rust "$engine" "${case}_own" default organisation
  compare "$engine" "$case" default upgrade
done

rm -f "$results/cargo.log"
echo "== results in $results"
exit "$failed"
