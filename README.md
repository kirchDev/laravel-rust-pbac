<div align="center">

# 🛡️ laravel-rust-pbac

**Policy-based access control for [Laravel for Rust](https://docs.rs/laravel-rust) — roles, permissions, multi-tenant scoping and decision tracing, on the same schema as [laravel-pbac](https://github.com/kirchDev/laravel-pbac).**

[![Crates.io](https://img.shields.io/crates/v/laravel-rust-pbac.svg?style=flat-square&color=4f46e5)](https://crates.io/crates/laravel-rust-pbac)
[![Downloads](https://img.shields.io/crates/d/laravel-rust-pbac.svg?style=flat-square&color=4f46e5)](https://crates.io/crates/laravel-rust-pbac)
[![docs.rs](https://img.shields.io/docsrs/laravel-rust-pbac?style=flat-square)](https://docs.rs/laravel-rust-pbac)
[![Tests](https://img.shields.io/github/actions/workflow/status/kirchDev/laravel-rust-pbac/ci.yml?branch=main&style=flat-square&label=tests)](https://github.com/kirchDev/laravel-rust-pbac/actions/workflows/ci.yml)
[![MSRV](https://img.shields.io/crates/msrv/laravel-rust-pbac?style=flat-square&color=dea584)](https://crates.io/crates/laravel-rust-pbac)
[![License: MIT](https://img.shields.io/crates/l/laravel-rust-pbac.svg?style=flat-square&color=10b981)](LICENSE)

**Looking for Laravel or Laravel for Go?** → [laravel-pbac](https://github.com/kirchDev/laravel-pbac) · [laravel-go-pbac](https://github.com/kirchDev/laravel-go-pbac)

</div>

---

```rust
with_organisation(org.id, pbac.allows(&user, "members.invite", None)).await?; // ✅
```

That's it. Tenant-aware authorization in one call, answered from a per-request cache, with a trace of why.

## 📦 Installation

```bash
cargo add laravel-rust-pbac
```

The package brings no database driver of its own: it uses whichever one your application enables on `laravel-rust` (`database-sqlite`, `database-postgres` or `database-mysql`).

Register the provider. It brings the config, the migrations, two console commands, the per-request cache and the `Pbac` service:

```rust
use laravel::prelude::*;

fn main() -> ExitCode {
    Application::configure()
        .with_providers(|providers| {
            providers.add(laravel_pbac::PbacServiceProvider);
        })
        .run()
}
```

The migrations run with your own on the next `migrate`.

> [!IMPORTANT]
> Set table names, column names and key types (`PbacConfig::tables`, `columns`, `keys`) **before** you migrate — the migrations read the config when they run and bake it into the schema.

## 🚀 Quick start

Every `#[model]` can hold roles through the `HasRoles` trait — no derive, no attribute:

```rust
use laravel_pbac::{HasRoles, Pbac, Role, Target};

let editor = Role::find_or_create("editor", None).await?;
editor.give_permission_to("posts.update", None).await?;
user.assign_role(&editor).await?;

let pbac = laravel::resolve::<Pbac>().await?;
pbac.allows(&user, "posts.update", None).await?;                      // ✅ true
pbac.allows(&user, "posts.update", Some(Target::of(&post))).await?;   // ✅ true — a grant for every post
pbac.inspect(&user, "posts.update", None).await?;                     // ✅ Some(Decision) with a trace
```

A grant can also target a single model: `role.give_permission_to("posts.delete", Some(&Target::of(&post)))`.

## ✨ Features

- **🎭 Roles & permissions** — grants for every model or for one target model, integer / UUID / ULID keys.
- **🏢 Organisation/tenant scoping** — task-local, so a scope ends with the future it wraps and never leaks into another request.
- **🚪 Policy integration** — `Pbac::access` returns a Laravel for Rust `Access`, ready for `#[policy]` methods.
- **⚡ Per-request cache** — repeated checks in one request are free; every write through the package forgets it.
- **🔍 Decision trace** — the steps behind every decision, redacted in production; optional structured logging.
- **🧰 Configurable schema** — table names, column names and key types, read when the migrations run.
- **🔁 Shared database with laravel-pbac** — same tables, same migration names: a PHP and a Rust application can authorize against one database.

## 🚪 Authorizing in policies

Laravel for Rust has no global gate, so a policy asks PBAC and keeps its own rule for abilities PBAC doesn't manage:

```rust
use laravel::auth::{Access, policy};
use laravel_pbac::{Pbac, Target};

#[policy]
impl PostPolicy {
    async fn update(user: &User, post: &Post) -> laravel::Result<Access> {
        let pbac = laravel::resolve::<Pbac>().await?;
        Ok(match pbac.access(user, "posts.update", Some(Target::of(post))).await? {
            Some(access) => access,                              // PBAC manages the ability
            None if user.id == post.user_id => Access::allow(),  // no permission row: your rule
            None => Access::deny("You do not own this post."),
        })
    }
}
```

`inspect` returns `None` for an ability no permission row names, so your own rules keep deciding until you create one. Set `PbacConfig::manage_existing_permissions_only` to `false` to deny those instead.

## 🏢 Multi-tenant authorization

Enable organisation scoping (`PBAC_ORGANISATION_ENABLED=true`, or in your config callback), then scope the checks:

```rust
use laravel_pbac::{with_organisation, without_organisation};

let admin = Role::find_or_create("admin", Some(org.id.into())).await?;   // organisation-bound
let support = Role::find_or_create("support", None).await?;              // global

with_organisation(org.id, async {
    pbac.allows(&user, "members.invite", None).await   // org roles + global roles
}).await?;

without_organisation(pbac.allows(&user, "admin.impersonate", None)).await?; // global roles only
```

The organisation is part of the cache key, so a decision made in one organisation is never reused in another.

<details>
<summary>Resolving roles by name never crosses scopes</summary>

`Role::named("owner")` looks in the active organisation only and fails outside `with_organisation` while organisations are enabled — a forgotten scope must not silently pick a global role of the same name. `Role::global("superadmin")` finds a global role explicitly.

</details>

## 🧰 Console commands

Bootstrapping the first administrator is a data operation, not a migration:

```bash
# Grant a global role to the user with key 1
cargo run -- pbac:role:assign 1 superadmin --global

# Grant an organisation-bound role to a model of another morph type
cargo run -- pbac:role:assign 0190c3e2-… owner --organisation=42 --type=member

# Take it away again
cargo run -- pbac:role:revoke 1 superadmin --global
```

<details>
<summary>All command options</summary>

| Option           | What it does                                                                                     |
| :--------------- | :----------------------------------------------------------------------------------------------- |
| `--global`       | Target the global role. Required while organisations are enabled and the role isn't bound to one. |
| `--organisation` | Target the role bound to this organisation. Mutually exclusive with `--global`.                   |
| `--type`         | Morph type of the model that holds the role. Defaults to `PbacConfig::default_morph` (`user`).    |

</details>

> [!IMPORTANT]
> **Scope is never inferred.** While organisations are enabled, exactly one of `--global` / `--organisation=` is required. With them off, neither flag applies.

Both commands print the model's resulting roles, which is the verification a bootstrap call needs.

## 🔍 Decision trace

Every decision carries its reason code and the steps that led to it:

```rust
let decision = pbac.inspect(&user, "posts.update", None).await?.expect("managed");

decision.reason();               // "pbac.role_permission_allowed" | "pbac.no_matching_role_permission" | …
decision.trace().formatted();    // "role_permission_query(allowed=true, targeted=false) → role_permission_allowed"
```

Production redacts the trace context (step names stay). `PBAC_TRACE_REDACT=true|false` forces it either way.

<details>
<summary>Structured logging of decisions</summary>

`PBAC_TRACE_LOG=true` writes each fresh decision to the `pbac` tracing target. `PBAC_TRACE_LOG_ON=deny` (the default) logs denials only, `all` logs every decision.

</details>

## ⚡ The per-request cache

The provider's middleware gives every HTTP request its own cache for decisions and permission lookups. A queued job or a command that checks many abilities can opt in too:

```rust
laravel_pbac::cached(async {
    // every repeated check in here is answered from memory
}).await;
```

Every write through the package — roles, permissions, grants, assignments — forgets the cache. A write that bypasses the package calls `laravel_pbac::forget_cached()`. To drop the middleware, remove it in your application's `with_middleware`: `middleware.remove::<laravel_pbac::cache_per_request>()`.

## 🔁 Sharing a database with laravel-pbac

The migrations carry the same names, tables, columns and indexes as [laravel-pbac](https://github.com/kirchDev/laravel-pbac)'s for the same settings, so either application can migrate first. The one thing to align is the morph type: Laravel for Rust stores `user`, Laravel stores `App\Models\User` unless a morph map says otherwise. The [guide](docs/1.guides/2.share-a-database-with-laravel-pbac.md) walks through it.

## 🚨 Errors and boot checks

The package's own errors are a `PbacError` with an HTTP status attached: a role that isn't found answers **404**, a role looked up by name outside `with_organisation` while organisations are enabled answers **500** — that one is a bug in the calling code. Map either differently in your application's `with_errors`.

The provider checks the configured table and column names when the application boots, so a name the migrations or queries couldn't use stops the deploy instead of failing the first request.

## 🧹 Cascade behaviour on delete

| When you delete…               | These rows go away automatically                                            |
| :----------------------------- | :-------------------------------------------------------------------------- |
| A role                         | All `role_has_permissions` rows for that role + all `model_has_roles` rows. |
| A permission                   | All `role_has_permissions` rows referencing it.                             |
| A host model (e.g. a user) row | **Not** automatic. `model_has_roles` rows on the morph side are orphaned.   |

The host-model side is polymorphic (`model_type` + `model_id`), so no foreign key enforces it. Remove a model's roles when you delete it, or prune them periodically.

## ⚙️ Configuration

| Setting                                    | Env                                     | What it controls                                                    |
| :----------------------------------------- | :-------------------------------------- | :------------------------------------------------------------------ |
| `organisation_enabled`                     | `PBAC_ORGANISATION_ENABLED`             | Organisation-bound roles. Default `false`.                          |
| `manage_existing_permissions_only`         | `PBAC_MANAGE_EXISTING_PERMISSIONS_ONLY` | Leave abilities without a permission row undecided. Default `true`. |
| `redact_traces`                            | `PBAC_TRACE_REDACT`                     | Force trace redaction on or off. Default: redact in production.     |
| `log_decisions` / `log_on`                 | `PBAC_TRACE_LOG` / `PBAC_TRACE_LOG_ON`  | Log decisions to the `pbac` tracing target.                         |
| `default_morph`                            | `PBAC_DEFAULT_MORPH`                    | Morph type the console commands assume. Default `user`.             |
| `tables.*` / `columns.*`                   | —                                       | Table and column names. Set **before** migrating.                   |
| `keys.*`                                   | —                                       | `Id` / `Uuid` / `Ulid` per key kind. Set **before** migrating.      |

Change any of them in your config callback:

```rust
Application::configure().with_config(|config, _| {
    let pbac = config.section_mut::<laravel_pbac::PbacConfig>();
    pbac.keys.model_morph = laravel_pbac::KeyType::Uuid;
});
```

## 🤝 Contributing

PRs welcome — branch off and target `dev`. Conventional Commits required (enforced via commitlint); husky lints and formats on `git commit`. `cargo test` runs the suite on in-memory SQLite, each test on its own `#[laravel::test]` application — no host app required. Setup and the full set of checks: [CONTRIBUTING.md](CONTRIBUTING.md).

> [!TIP]
> Run `pnpm check:fix` (meta tooling) and `cargo fmt --all` before pushing — CI will catch what husky missed.

## 🛣️ Versioning

[Semantic Versioning](https://semver.org/) via [release-please](https://github.com/googleapis/release-please) — see [CHANGELOG.md](CHANGELOG.md). The `laravel-rust` crate is pre-1.0 as well, so a minor release of this crate may follow a breaking minor release of `laravel-rust`.

## 📄 License

[MIT](LICENSE) © [Titus Kirch](https://github.com/TitusKirch/) / [IT-Dienstleistungen Titus Kirch](https://kirch.dev)
