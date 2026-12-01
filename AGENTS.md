# laravel-rust-pbac

A Rust **library crate**, not an app: policy-based access control for [laravel-rust](https://docs.rs/laravel-rust) — roles, permissions, organisation scoping, a per-request cache, decision traces. Imported as `laravel_pbac`. There is no host app; the tests build a laravel-rust `Application` on in-memory SQLite.

## Commands

- `cargo test --all-features`, `cargo fmt --all` (`--check` in CI), `cargo clippy --all-features --all-targets -- -D warnings`, `cargo deny check`.
- `pnpm check` / `check:fix` — oxlint + oxfmt over JS, JSON, YAML and Markdown, the TypeScript typecheck, and the permission-policy parity check.
- The gate is `verify` in `.tituskirch-skills.json`.
- Conventional Commits, enforced by commitlint. Never `--no-verify` unless asked. release-please cuts releases on `main`, and the release publishes to crates.io.

## Architecture

- `src/provider.rs` wires everything: the `PbacConfig` section, the migrations, the two `pbac:role:*` commands, the `cache_per_request` middleware and the `Pbac` singleton.
- A check runs `Pbac::inspect` → the task-local cache (`src/cache.rs`), keyed on actor + ability + organisation + target → `query::actor_has_permission`, the single source of truth.
- The active organisation is a tokio task-local (`src/organisation.rs`), set only by `with_organisation` / `without_organisation`.
- Table names, column names and key types come from `PbacConfig` at run time — in the queries and in the migrations (`database/migrations/*.rs`, helpers in `src/migration.rs`). That is why `Role` and `Permission` are plain structs over `db::table`, not `#[model]`s, whose table is fixed at compile time.
- `Key` binds per `KeyType` (`Key::bind`): a UUID binds as a UUID so PostgreSQL compares `uuid` columns without a cast.

## Things that are easy to get wrong

- Every write to roles, permissions, grants or assignments calls `cache::forget_cached()`. A new write path that skips it serves stale decisions for the rest of the request.
- The organisation is part of the cache key. That is the tenant isolation — keep it.
- `Pbac::inspect` returning `None` means "not managed, the application decides" (`manage_existing_permissions_only`) — never deny there.
- The migrations keep laravel-pbac's file names (`0001_01_01_<sequence>_<name>.rs`) and produce its schema for the same settings, so a shared database counts them as run. Don't rename them; a new migration takes the next sequence number.
- Partial unique indexes exist where the driver supports them (PostgreSQL, SQLite); MySQL and MariaDB get the composite index. Raw SQL quotes configured identifiers through `migration::quote`.
- The crate compiles only with one of `database-sqlite` / `database-postgres` / `database-mysql`; CI builds with `--all-features`.
- Console output from `Console::info` and `Console::error` goes to stderr; assert it with `assert_error_output_contains`.
- Code comments explain the why on their own terms — don't justify code by pointing at the PHP package.
