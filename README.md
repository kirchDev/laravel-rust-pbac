<div align="center">

# 🛡️ laravel-rust-pbac

**Policy-based access control for [Laravel for Rust](https://docs.rs/laravel-rust) — roles, permissions and decision traces across organisations, teams and other models.**

[![Crates.io](https://img.shields.io/crates/v/laravel-rust-pbac.svg?style=flat-square&color=4f46e5)](https://crates.io/crates/laravel-rust-pbac)
[![Downloads](https://img.shields.io/crates/d/laravel-rust-pbac.svg?style=flat-square&color=4f46e5)](https://crates.io/crates/laravel-rust-pbac)
[![docs.rs](https://img.shields.io/docsrs/laravel-rust-pbac?style=flat-square)](https://docs.rs/laravel-rust-pbac)
[![Tests](https://img.shields.io/github/actions/workflow/status/kirchDev/laravel-rust-pbac/ci.yml?branch=main&style=flat-square&label=tests)](https://github.com/kirchDev/laravel-rust-pbac/actions/workflows/ci.yml)
[![MSRV](https://img.shields.io/crates/msrv/laravel-rust-pbac?style=flat-square&color=dea584)](https://crates.io/crates/laravel-rust-pbac)
[![License: MIT](https://img.shields.io/crates/l/laravel-rust-pbac.svg?style=flat-square&color=10b981)](LICENSE)

**Looking for Laravel or Laravel for Go?** → [laravel-pbac](https://github.com/kirchDev/laravel-pbac) · [laravel-go-pbac](https://github.com/kirchDev/laravel-go-pbac)

</div>

---

## Installation

This package requires Laravel for Rust 0.3.

```bash
cargo add laravel-rust-pbac
```

Register the provider and run the migrations. See [Installation](docs/1.getting-started/1.installation.md) to choose a database driver and set up the schema.

## Quick start

With a user loaded in a migrated Laravel for Rust application, grant and check an ability.

```rust
use laravel_pbac::{HasRoles, Pbac, Place, Role};

let editor = Role::find_or_create("editor", Place::Global).await?;
editor.give_permission_to("posts.update", None).await?;
user.assign_role(&editor, Place::Global).await?;

let pbac = laravel::resolve::<Pbac>().await?;
assert!(pbac.allows(&user, "posts.update", None).await?);
```

## Features

- Scope roles to an organisation, team or another model, or grant access globally.
- Grant an ability for an entire place or for individual records, with optional conditions.
- Give roles to a team and let its members inherit them.
- Allow or deny through access policies and see which rule decided.
- Cache eligible authorization data for one request.
- Configure key types and table names, and share a database with laravel-pbac.

## Documentation

| I want to… | Read |
| :-------- | :--- |
| Install the package and try a check | [Getting started](docs/1.getting-started/index.md) |
| Understand how roles, targets and policies count | [Concepts](docs/2.concepts/index.md) |
| Set up organisations, teams and repositories | [Worked example](docs/3.guides/01.organisations-teams-and-repositories.md) |
| Integrate and test access rules | [Guides](docs/3.guides/index.md) |
| Upgrade an existing installation | [Upgrade from 0.1](docs/3.guides/08.upgrade-from-0-1.md) |
| Share data with a Laravel application | [Shared database](docs/3.guides/10.share-a-database-with-laravel-pbac.md) |
| Look up tables, console options or reason codes | [Reference](docs/4.reference/index.md) |

See [CONTRIBUTING.md](CONTRIBUTING.md) to work on the package.
