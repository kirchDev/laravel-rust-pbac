# laravel-rust-pbac

A Rust **library crate**, not an app: policy-based access control for [Laravel for Rust](https://docs.rs/laravel-rust) — roles, permissions, roles that belong to a context, a per-request cache, decision traces. Imported as `laravel_pbac`. It follows Laravel for Rust's package guide (https://laravel.com/rust/docs/packages). There is no host app: each test boots its own application from `tests/common/mod.rs` (`for_testing`, `#[laravel::test(app = …)]`) on in-memory SQLite.

## Commands

- `cargo test`, `cargo fmt --all` (`--check` in CI), `cargo clippy --all-features --all-targets -- -D warnings`, `cargo deny check`.
- `pnpm check` / `check:fix` — oxlint + oxfmt over JS, JSON, YAML and Markdown, the TypeScript typecheck, and the permission-policy parity check.
- The full local check is `pnpm check && cargo fmt --all --check && cargo clippy --all-features --all-targets -- -D warnings && cargo test && cargo deny check`.
- Conventional Commits, enforced by commitlint. Never `--no-verify` unless asked.
- `dev` accepts signed commits only. Keep commit signing enabled. If signing fails, stop and report it.
- bumpthis uses `bumpthis.toml` to prepare a signed release PR for `main`. Merging it starts the GitHub release and the crates.io publish job.
- Leave the version fields in `Cargo.toml`, `Cargo.lock` and `package.json`, and entries in `CHANGELOG.md`, to the release PR. The release-owned files check refuses them on `dev` and allows ordinary dependency updates.
- The shared website is built and deployed from the PHP repository. This repository provides the Rust documentation under `docs/`.

## Comparison pages

- Explain every `Partly` rating with a short hover note and verify the limitation against the project's documentation or code. Add a note to a `Yes` or `No` rating when the rating could otherwise mislead.
- Keep source links out of rating cells and hover notes. State the review date once in the introduction, use a heading and table for each area, and omit rows you cannot verify.

## Architecture

- `src/provider.rs` wires everything: the `PbacConfig` section, the migrations, the two `pbac:role:*` commands, the `cache_per_request` middleware and the `Pbac` singleton.
- A check runs `Pbac::inspect` → the task-local cache (`src/cache.rs`), keyed on actor + ability + the contexts that count + target → `query::granting_role`, the single source of truth.
- The active contexts are a tokio task-local (`src/context.rs`), set only by `with_contexts` / `without_contexts`. A role call names its `Place`; `Place::Active` reads the task-local inside the future, never while the future is built.
- Table names, column names and key types come from `PbacConfig` at run time — in the queries and in the migrations (`database/migrations/*.rs`, helpers in `src/migration.rs`). That is why `Role` and `Permission` are plain structs over `db::table`, not `#[model]`s, whose table is fixed at compile time.
- `Key` binds per `KeyType` (`Key::bind`): a UUID binds as a UUID so PostgreSQL compares `uuid` columns without a cast.

## Things that are easy to get wrong

- Every write to roles, permissions, grants or assignments calls `cache::forget_cached()`. A new write path that skips it serves stale decisions for the rest of the request.
- The contexts that count for a check are part of the cache key. That is the tenant isolation — keep it.
- Nothing is read from or written to the cache while a transaction is open on the PBAC connection (`Connection::in_transaction` in `cache::with_cache`).
- A ULID key binds as the text it was stored as (`Key::bind`). `laravel::str::Ulid` is lowercase since laravel-rust 0.4, and older rows may hold uppercase keys.
- A policy entry's denial applies to every spelling of its context's ULID; an allowance, a role and a grant need the exact key (`access_policy::matching_scope`). Never let a respelled key grant access.
- `Pbac::inspect` returning `None` means "not managed, the application decides" (`manage_existing_permissions_only`) — never deny there.
- The migrations keep laravel-pbac's file names (`0001_01_01_<sequence>_<name>.rs`) and produce its schema for the same settings, so a shared database counts them as run. Don't rename them; a new migration takes the next sequence number.
- Uniqueness over a nullable column needs a partial index (PostgreSQL, SQLite) or a generated column (MySQL, MariaDB); each migration does what laravel-pbac does on that driver. Raw SQL quotes configured identifiers through `migration::quote`.
- A migration checks everything that can stop it before its first change: MySQL and MariaDB commit each schema change on its own.
- `scripts/schema-parity/run.sh` compares the tables with laravel-pbac's on the four databases. Run it after touching a migration.
- The crate depends on `laravel-rust` with `database` only; the application picks the driver. A plain `cargo build` therefore fails: tests and Clippy with `--all-targets` get SQLite from the dev-dependency, while `cargo doc`, docs.rs and publishing pass `--features laravel-rust/database-sqlite`.
- `build.rs` makes Cargo watch `database/migrations`; `migrations!` embeds the directory at compile time and would miss a new file otherwise.
- Errors the package returns are `PbacError` variants with a `#[status]`; don't return a bare `anyhow` error.
- A test that changes the package config uses a factory in `tests/common/mod.rs`; a test that needs booting to fail uses `common::unmigrated()`, because `refresh_database` migrates during boot.
- Console output from `Console::info` and `Console::error` goes to stderr; assert it with `assert_error_output_contains`.
- Code comments explain the why on their own terms — don't justify code by pointing at the PHP package.
