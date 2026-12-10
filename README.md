<div align="center">

# 🛡️ laravel-rust-pbac

**Policy-based access control for [Laravel for Rust](https://docs.rs/laravel-rust) — roles, permissions, roles that belong to an organisation, a team or any other model, and decision tracing, on the same schema as [laravel-pbac](https://github.com/kirchDev/laravel-pbac).**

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
with_contexts([&organisation], pbac.allows(&user, "members.invite", None)).await?; // ✅
```

That's it. Tenant-aware authorization in one call, answered from a per-request cache, with a trace of why.

## 📦 Installation

```bash
cargo add laravel-rust-pbac
```

The package brings no database driver of its own: it uses whichever one your application enables on `laravel-rust` (`database-sqlite`, `database-postgres` or `database-mysql`).

Register the provider. It brings the config, migrations, console commands, per-request cache and the `Pbac` service:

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
use laravel_pbac::{HasRoles, Pbac, Place, Role, Target};

let editor = Role::find_or_create("editor", Place::Global).await?;
editor.give_permission_to("posts.update", None).await?;
user.assign_role(&editor, Place::Global).await?;

let pbac = laravel::resolve::<Pbac>().await?;
pbac.allows(&user, "posts.update", None).await?;                      // ✅ true
pbac.allows(&user, "posts.update", Some(Target::of(&post))).await?;   // ✅ true — a grant for every post
pbac.inspect(&user, "posts.update", None).await?;                     // ✅ Some(Decision) with a trace
```

A grant can also target a single model: `role.give_permission_to("posts.delete", Some(&Target::of(&post)))`.

## ✨ Features

- **🎭 Roles & permissions** — grants for every model or for one target model, integer / UUID / ULID keys.
- **🏢 Contexts** — a role is global or belongs to one model: an organisation, a team, a project. The active contexts are task-local, so they end with the future they wrap and never leak into another request.
- **🚪 Policy integration** — `Pbac::access` returns a Laravel for Rust `Access`, ready for `#[policy]` methods.
- **⚡ Per-request cache** — reuse eligible role decisions, permission lookups and policy entries. Every write through the package clears it.
- **🔍 Decision trace** — the steps behind every decision, redacted in production; optional structured logging.
- **🧰 Configurable schema** — table names, column names and key types, read when the migrations run.
- **🔁 Shared database with laravel-pbac** — same tables, same migration names: a PHP and a Rust application can authorize against one database.

## Conditions on role permissions

Register an async callback in the application's config. The grant stores its name in the shared database, so use the same name in each application that needs to evaluate it.

```rust
Application::configure().with_config(|config, _| {
    config
        .section_mut::<laravel_pbac::PbacConfig>()
        .conditions
        .register("owns-post", |input| {
            Box::pin(async move {
                let Some(user) = input.actor.downcast_ref::<User>() else {
                    return Ok(false);
                };
                let Some(post) = input.record.downcast_ref::<Post>() else {
                    return Ok(false);
                };
                Ok(user.id == post.user_id)
            })
        })
        .expect("condition name is nonempty");
});

author.give_permission_to_with_condition("posts.update", None, "owns-post").await?;
pbac.allows(&user, "posts.update", Some(Target::of(&post))).await?;
```

Each callback receives the actor, permission, all active contexts and the supplied record. A grant with a condition can allow only when there is a record from `Target::of` and the registered callback returns `Ok(true)`. Other eligible grants can still allow. Checks with any eligible conditional grant run without caching the decision.

To change a grant's condition, revoke the grant and grant it again. `permission_names` lists abilities granted without a target or condition.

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

`inspect` returns `None` for an ability no permission row names when no stored access policy denies it. Set `PbacConfig::manage_existing_permissions_only` to `false` to deny those abilities as well.

## Access policies

Register application rules by short name in `PbacConfig::policies`. Store an entry to select the audience, permissions and optional context for a rule:

```rust
use laravel::db::Value;
use laravel_pbac::{AccessPolicy, Context, PbacConfig, PolicySettings};

// In the application's config callback:
let pbac_config = config.section_mut::<PbacConfig>();
pbac_config.policies.insert("archive-freeze".to_owned(), AccessPolicy::new(|check| {
    let archived = check.target.and_then(|record| record.attribute("archived"));
    Ok((archived == Some(&Value::Boolean(Some(true)))).then_some(false))
}));

// Once the application is running and posts.update exists:
let id = pbac.policies().save(PolicySettings {
    name: "archive-freeze",
    applies_to: "all",
    all_permissions: false,
    permissions: &["posts.update"],
    context: Some(Context::of(&organisation)),
}, None).await?;
```

A rule returns `Some(false)` to deny, `Some(true)` to allow or `None` to defer. One denial overrides any allowance or role grant. An error, an unwinding panic or a missing registration also denies a matching check. Rules receive the actor, ability, active contexts and target. `Target::of` captures model attributes for the rule. Use `inspect_guest`, `allows_guest` or `access_guest` for checks without an actor.

A scoped denial can apply when the context is active, named by the target, or is the target itself. A scoped allowance needs an active context. If the target names its contexts, the list must include that context. Otherwise a target of the same type must be that context. An allowance also needs a permission row.

Pass the existing ID to `save` to replace an entry and its permission links while preserving its enabled state. `cargo run -- pbac:policy` lists entries. Use `--enable=<id>`, `--disable=<id>` or `--delete=<id>` to manage them. Deleting prompts for confirmation and requires `--force` when running without interaction.

## 🏢 Contexts

A role is global, or it belongs to exactly one model — its context — from the moment it is created. A global role always counts. A role with a context counts while that context is active:

```rust
use laravel_pbac::{Place, with_contexts, without_contexts};

let admin = Role::find_or_create("admin", Place::of(&organisation)).await?;   // belongs to the organisation
let support = Role::find_or_create("support", Place::Global).await?;          // global

with_contexts([&organisation], async {
    pbac.allows(&user, "members.invite", None).await   // the organisation's roles + global roles
}).await?;

without_contexts(pbac.allows(&user, "admin.impersonate", None)).await?;       // global roles only
```

Any `#[model]` can be a context. It is stored as its morph type and its key as a string, and both are compared exactly. Several contexts can be active at once, and a matching role in any of them is enough; models of different types go in through `ActiveContext::of(&model)`. The order and repeats make no difference, but two copies of one model with different column values are refused, and the set that was active stays active.

A record can name the contexts it belongs to. A role with a context then counts only if its context is active **and** named by the record:

```rust
let target = Target::of(&post).in_contexts([&organisation]);
pbac.allows(&user, "posts.update", Some(target)).await?;
```

A target that names no contexts belongs to every active one; one that names an empty list is left with the global roles.

<details>
<summary>Role calls work in exactly one place</summary>

`assign_role`, `remove_role`, `has_role` and `sync_roles` take the role — a name, a key or a `Role` — and the `Place` to look it up in:

| Place                   | Where the role is looked up                                          |
| :---------------------- | :------------------------------------------------------------------- |
| `Place::Global`         | Among the global roles.                                              |
| `Place::of(&model)`     | Among the roles of that context, active or not.                      |
| `Place::Active`         | In the one active context. Fails when none or several are active.    |

A role that doesn't belong to the place fails the call and changes nothing; `has_role` answers `false` there. The lookup never falls back, so a forgotten context can't silently pick a global role of the same name.

```rust
user.assign_role("admin", Place::of(&organisation)).await?;
user.sync_roles(["editor", "viewer"], Place::of(&organisation)).await?;   // replaces the roles of this place only
user.sync_roles(Vec::<RoleRef>::new(), Place::Global).await?;             // clears the global roles
```

`sync_roles` runs in one transaction: an unknown role or a failed write leaves the roles as they were.

</details>

### Inherit roles through a team

Register each model type that can pass roles on. Use its soft-delete column, or pass `None` if every existing row is live.

```rust
Application::configure().with_config(|config, _| {
    let pbac = config.section_mut::<laravel_pbac::PbacConfig>();
    pbac.holder_models.register::<Team>(Some("deleted_at"));
});
```

A member directly holds a role that belongs to the team. An assignment can reach all members or just those with a particular team role.

```rust
use laravel_pbac::{HasRoles, Place, Role, RoleAssignment, with_contexts};

let lead = Role::find_or_create("lead", Place::of(&team)).await?;
user.assign_role(&lead, Place::of(&team)).await?;

let viewer = Role::find_or_create("viewer", Place::of(&project)).await?;
viewer.give_permission_to("projects.view", None).await?;
team.assign_role(RoleAssignment::only_for(&viewer, &lead), Place::of(&project)).await?;

assert!(with_contexts([&project], pbac.allows(&user, "projects.view", None)).await?);
```

Only the project needs to be active for the permission check. Global roles stay with their direct holders, and inheritance stops after one hop. Unregistered, missing and soft-deleted holders pass on no roles. `has_role` and `permission_names` include inherited roles, while `roles()` reports direct assignments.

The same role can have several assignments with different limits, alongside an unrestricted assignment. A limit affects inheritance and the team still holds the role directly. `remove_role` takes a `RoleAssignment::only_for` to remove that one assignment, or a plain role to remove every assignment of it in the named place. `sync_roles` replaces the assignments and their limits in one place. A global role cannot have a limit.

Role changes for the same holder serialize through `pbac_assignment_locks` in the transaction that changes the assignments. The package returns database conflicts to the caller. A caller that retries a conflict must retry its whole outer transaction.

### Clean up access after deletion

Register model types in `holder_models` for automatic cleanup, including models that only hold roles directly or serve as contexts. A registered model's `delete` or `destroy` removes its assignments and assignment lock, along with roles and policy entries that belong to it. A soft delete keeps the data for restoration. Keep soft-deleted contexts out of the active contexts.

After a query delete, quiet delete or deletion by another service, call `pbac.cleanup_model("team", team.id).await?` with the model's morph type and key. Finish writes for the old identity before the final cleanup and before reusing its key.

For atomic deletion and cleanup, run both in a transaction on PBAC's default database connection. A cleanup error propagates to the caller. If the model was already deleted outside a transaction, retry cleanup before reusing the key.

<details>
<summary>Coming from organisations (0.1)</summary>

`with_organisation`, `without_organisation`, `current_organisation` and the settings `organisation_enabled`, `columns.organisation_foreign_key` and `keys.organisation` are gone. An organisation is now one kind of context.

The migrations convert existing organisation roles: each becomes a role whose context is its organisation and keeps its key, its grants and its assignments. The migration can't know which model the organisations are, so name it before migrating:

```rust
Application::configure().with_config(|config, _| {
    let pbac = config.section_mut::<laravel_pbac::PbacConfig>();
    pbac.upgrade.organisation_morph = Some("organisation".to_owned());   // the model's morph type
    // pbac.upgrade.organisation_column = "tenant_id".to_owned();        // if the column had another name
});
```

Without it, the migration stops before it changes anything and says which setting is missing. It also stops when several roles without an organisation share a name, and lists the names. A database that only has global roles needs neither setting. Back the database up first: the migrations only run forward.

</details>

## 🧰 Console commands

Bootstrapping the first administrator is a data operation, not a migration:

```bash
# Grant a global role to the user with key 1
cargo run -- pbac:role:assign 1 superadmin --global

# Grant a role of organisation 42 to a model of another morph type
cargo run -- pbac:role:assign 0190c3e2-… owner --context-type=organisation --context-id=42 --type=member

# Take it away again
cargo run -- pbac:role:revoke 1 superadmin --global
```

<details>
<summary>All command options</summary>

| Option           | What it does                                                                                   |
| :--------------- | :--------------------------------------------------------------------------------------------- |
| `--global`       | Look the role up among the global roles.                                                       |
| `--context-type` | Morph type of the model the role belongs to, such as `organisation`. Needs `--context-id`.     |
| `--context-id`   | Key of the model the role belongs to. Needs `--context-type`.                                  |
| `--type`         | Morph type of the model that holds the role. Defaults to `PbacConfig::default_morph` (`user`). |
| `--only-for-role` | Limit inheritance to members with this role of the holder. Supply a non-empty role name.      |

</details>

> [!IMPORTANT]
> **The place is never inferred.** Every call names one: `--global`, or both `--context-type` and `--context-id`. A missing, half or contradictory choice is rejected before anything changes. The command doesn't load the context's record; it looks the role up by the pair as typed.

Both commands print the model's resulting direct roles.

## 🔍 Decision trace

Every decision carries its reason code and the steps that led to it:

```rust
let decision = pbac.inspect(&user, "posts.update", None).await?.expect("managed");

decision.reason();               // "pbac.role_permission_allowed" | "pbac.no_matching_role_permission" | …
decision.trace().formatted();    // "role_permission_grant(role_id=1, role=\"editor\", context_type=null, context_id=null, holder_type=\"user\", holder_id=1) → role_permission_query(allowed=true, targeted=false) → role_permission_allowed"
```

The `role_permission_grant` step names the granting role with the lowest key, its context and the holder that supplied it. The holder is the actor for a direct grant. The context fields are `null` for global roles.

Policy decisions use `pbac.policy_allowed` or `pbac.policy_denied` and identify the entry in the `policy_allowed` or `policy_denied` step. A policy load failure appears as `policy_load_failed`. Production redacts the trace context and keeps the step names. `PBAC_TRACE_REDACT=true|false` sets redaction explicitly.

<details>
<summary>Structured logging of decisions</summary>

`PBAC_TRACE_LOG=true` writes each fresh decision to the `pbac` tracing target. `PBAC_TRACE_LOG_ON=deny` (the default) logs denials only, `all` logs every decision.

</details>

## ⚡ The per-request cache

The provider's middleware gives every HTTP request its own cache for role decisions, permission lookups and enabled policy entries, scoped to the database connection. A queued job or a command that checks many abilities can opt in too:

```rust
laravel_pbac::cached(async {
    // Checks based only on direct assignments and unconditional grants can be cached.
}).await;
```

Policy entries are cached, and matching policy code runs on every check. A role decision is remembered for the actor, the ability, the target and the contexts that counted for the check. When a check matches an inherited assignment, the next check looks up the holder again, even if the previous check found it deleted. Eligible conditional grants are evaluated again so each check can use the current record. The cache is bypassed inside a database transaction because the transaction can roll back.

Every write to roles, permissions, grants, assignments or policy entries through the package clears the cache. A write that bypasses the package calls `laravel_pbac::forget_cached()`. To drop the middleware, remove it in your application's `with_middleware` using `middleware.remove::<laravel_pbac::cache_per_request>()`.

## 🔁 Sharing a database with laravel-pbac

The migrations carry the same names, tables, columns and indexes as [laravel-pbac](https://github.com/kirchDev/laravel-pbac)'s for the same settings, so either application can migrate first. Which versions fit together is in the guide. The one thing to align is the morph type: Laravel for Rust stores `user`, Laravel stores `App\Models\User` unless a morph map says otherwise. The [guide](docs/1.guides/2.share-a-database-with-laravel-pbac.md) walks through it.

## 🚨 Errors and boot checks

The package's own errors are a `PbacError` with an HTTP status attached: a role that isn't found in its place answers **404**; a role call that leaves its place open while none or several contexts are active, and `with_contexts` given two differing copies of one model, answer **500** — those are bugs in the calling code. Map either differently in your application's `with_errors`.

The provider checks the configured table and column names when the application boots, so a name the migrations or queries couldn't use stops the deploy instead of failing the first request.

## 🧹 Cascade behaviour on delete

| When you delete…               | These rows go away automatically                                            |
| :----------------------------- | :-------------------------------------------------------------------------- |
| A role                         | Its grants, its assignments and the assignments limited to it.           |
| A permission                   | All `role_has_permissions` rows referencing it.                             |
| A host model (e.g. a user) row | **Not** automatic. `model_has_roles` rows on the morph side are orphaned.   |

The host-model side is polymorphic (`model_type` + `model_id`), so no foreign key enforces it. Remove a model's roles when you delete it, or prune them periodically.

## ⚙️ Configuration

| Setting                                    | Env                                     | What it controls                                                    |
| :----------------------------------------- | :-------------------------------------- | :------------------------------------------------------------------ |
| `manage_existing_permissions_only`         | `PBAC_MANAGE_EXISTING_PERMISSIONS_ONLY` | Leave abilities without a permission row undecided. Default `true`. |
| `redact_traces`                            | `PBAC_TRACE_REDACT`                     | Force trace redaction on or off. Default: redact in production.     |
| `log_decisions` / `log_on`                 | `PBAC_TRACE_LOG` / `PBAC_TRACE_LOG_ON`  | Log decisions to the `pbac` tracing target.                         |
| `default_morph`                            | `PBAC_DEFAULT_MORPH`                    | Morph type the console commands assume. Default `user`.             |
| `tables.*` / `columns.*`                   | —                                       | Table and column names. Set **before** migrating.                   |
| `keys.*`                                   | —                                       | `Id` / `Uuid` / `Ulid` per key kind. Set **before** migrating.      |
| `upgrade.*`                                | —                                       | The organisation model and column of a database from 0.1.           |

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
