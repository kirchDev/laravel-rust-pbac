<div align="center">

# 🛡️ laravel-rust-pbac

**Policy-based access control for [Laravel for Rust](https://docs.rs/laravel-rust) — roles, permissions and decision traces across organisations, teams and other models.**

[![Crates.io](https://img.shields.io/crates/v/laravel-rust-pbac.svg?style=flat-square&color=4f46e5)](https://crates.io/crates/laravel-rust-pbac)
[![Downloads](https://img.shields.io/crates/d/laravel-rust-pbac.svg?style=flat-square&color=4f46e5)](https://crates.io/crates/laravel-rust-pbac)
[![docs.rs](https://img.shields.io/docsrs/laravel-rust-pbac?style=flat-square)](https://docs.rs/laravel-rust-pbac)
[![Tests](https://img.shields.io/github/actions/workflow/status/kirchDev/laravel-rust-pbac/ci.yml?branch=main&style=flat-square&label=tests)](https://github.com/kirchDev/laravel-rust-pbac/actions/workflows/ci.yml)
[![MSRV](https://img.shields.io/crates/msrv/laravel-rust-pbac?style=flat-square&color=dea584)](https://crates.io/crates/laravel-rust-pbac)
[![License: MIT](https://img.shields.io/crates/l/laravel-rust-pbac.svg?style=flat-square&color=10b981)](LICENSE)

**[📚 Documentation](https://laravel-pbac.duxt.page/rust)**

Also for [Laravel](https://github.com/kirchDev/laravel-pbac) and [Laravel for Go](https://github.com/kirchDev/laravel-go-pbac)

</div>

---

```rust
use laravel_pbac::{HasRoles, Pbac, Place, Role};

let editor = Role::find_or_create("editor", Place::Global).await?;
editor.give_permission_to("posts.update", None).await?;
user.assign_role(&editor, Place::Global).await?;

let pbac = laravel::resolve::<Pbac>().await?;
assert!(pbac.allows(&user, "posts.update", None).await?);
```

That's it. A role, a permission and a check, scoped globally or to any organisation, team or record.

## 📦 Install & run

Requires Laravel for Rust 0.3.

```bash
cargo add laravel-rust-pbac
```

Register the provider and choose the driver, table names and key types before the first migration. The [installation guide](https://laravel-pbac.duxt.page/rust/getting-started/installation) shows the setup. Continue with the [first check](https://laravel-pbac.duxt.page/rust/getting-started/first-run).

## 🤝 Contributing

Target `dev` and use Conventional Commits; setup and checks are in [CONTRIBUTING.md](CONTRIBUTING.md).

## 🎨 Branding

The shared documentation site uses the PBAC shield and key with lettering set in Geist Bold. See the [shared brand assets and rebuild instructions](https://laravel-pbac.duxt.page/php/contributing/branding).

## 🛣️ Versioning

This crate follows [Semantic Versioning](https://semver.org/). bumpthis prepares signed release pull requests. See [CHANGELOG.md](CHANGELOG.md), the [GitHub releases](https://github.com/kirchDev/laravel-rust-pbac/releases) and the [release workflow guide](https://laravel-pbac.duxt.page/rust/contributing/releases).

## 📄 License

[MIT](LICENSE) © [Titus Kirch](https://github.com/TitusKirch/) / [IT-Dienstleistungen Titus Kirch](https://kirch.dev)
