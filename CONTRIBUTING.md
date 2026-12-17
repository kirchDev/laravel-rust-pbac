# Contributing to laravel-rust-pbac

This page is the short version. How the code is laid out, how the website is built and how a release is made are in the [contributing docs](https://laravel-pbac.duxt.page/rust/contributing).

## Code of Conduct

This project follows the [Contributor Covenant Code of Conduct](CODE_OF_CONDUCT.md).

## Reporting issues

- **Bugs**: a [Bug report](https://github.com/kirchDev/laravel-rust-pbac/issues/new?template=bug_report.yml), ideally with a failing test.
- **Features**: a [Feature request](https://github.com/kirchDev/laravel-rust-pbac/issues/new?template=feature_request.yml).
- **Questions, ideas, maybe-bugs**: the [Discord forum](https://discord.kirch.dev/).
- **Security vulnerabilities**: never a public issue — see [SECURITY.md](SECURITY.md).

## Development setup

Rust 1.99+ (the crate's `rust-version`), Node 24+ and pnpm 12 — pinned in `Cargo.toml`, `.nvmrc` and `package.json`.

```bash
git clone https://github.com/kirchDev/laravel-rust-pbac.git
cd laravel-rust-pbac
pnpm install   # wires the husky hooks
cargo test
```

## Checks

`cargo test`, `cargo fmt --all --check`, `cargo clippy --all-features --all-targets -- -D warnings`, `cargo deny check` and `pnpm check` (`check:fix`). CI runs the same; keep them green. Husky runs lint-staged on every commit — don't `--no-verify` unless the maintainer asks.

## Branching & PRs

1. Branch off `dev` and target `dev`; `main` only receives promotions.
2. Sign commits to `dev` and use Conventional Commits. Commitlint enforces the format. Mark breaking changes with `feat!:` or a `BREAKING CHANGE:` footer.
3. One concern per PR.
4. Code changes need tests: a regression test for a fix, the happy path plus an edge case for a feature.
5. Changing a default means updating the README, the `PbacConfig` docs and, where it applies, the migration.

Every `Partly` comparison rating needs a short hover note explaining the limitation. Verify the rating against project documentation or code. See the [comparison page rules](https://laravel-pbac.duxt.page/php/contributing/website#comparison-pages).

## Releases

bumpthis prepares the Release App-signed pull request on `main`. Review the version and changelog, verify the signature and checks, then merge with a merge commit. If publication fails, rerun the original release-merge workflow. See [Releases](https://laravel-pbac.duxt.page/rust/contributing/releases).

## Agent instructions

Agent guidance lives in [AGENTS.md](AGENTS.md), which Claude Code 2.1.277+ reads only while no `CLAUDE.md` or `CLAUDE.local.md` sits in the working directory or above it — don't commit one.

## License

Contributions are licensed under the [MIT License](LICENSE).
