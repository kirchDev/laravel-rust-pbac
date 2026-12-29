# Changelog

# 0.5.1 (2026-12-29)

## Bug Fixes

- keep context denials for ULIDs stored in uppercase (#53, [a7734cc](https://github.com/kirchdev/laravel-rust-pbac/commit/a7734cc601f66a37b5f64ebab6d816aec7b5c1ee))

# 0.5.0 (2026-12-29)

## ⚠ BREAKING CHANGES

- support Laravel for Rust 0.7 (#51, [67c82ea](https://github.com/kirchdev/laravel-rust-pbac/commit/67c82ea61351b9463240b67bdd29c765b5c43b54))

# 0.4.0 (2026-12-17)

## ⚠ BREAKING CHANGES

- add record access discovery and tighten authorization (#36, [8b29453](https://github.com/kirchdev/laravel-rust-pbac/commit/8b2945302f1fd0cac1c0791c8cd01413772c8d71))

## [0.3.0](https://github.com/kirchDev/laravel-rust-pbac/compare/v0.2.0...v0.3.0) (2026-12-11)


### Features

* **docs:** add a contributing section and source the comparison ([#31](https://github.com/kirchDev/laravel-rust-pbac/issues/31)) ([27cc235](https://github.com/kirchDev/laravel-rust-pbac/commit/27cc2357ec7ef5f88fcb2436c26f76d546b63055))

## [0.2.0](https://github.com/kirchDev/laravel-rust-pbac/compare/v0.1.0...v0.2.0) (2026-12-11)


### ⚠ BREAKING CHANGES

* support laravel-rust 0.3 ([#26](https://github.com/kirchDev/laravel-rust-pbac/issues/26))
* replace organisations with contexts ([#19](https://github.com/kirchDev/laravel-rust-pbac/issues/19))

### Features

* add conditions to role permissions ([#20](https://github.com/kirchDev/laravel-rust-pbac/issues/20)) ([4851a46](https://github.com/kirchDev/laravel-rust-pbac/commit/4851a460ff7caae9e9637d98635d2e28cd960f11))
* add role-independent access policies ([#21](https://github.com/kirchDev/laravel-rust-pbac/issues/21)) ([dba8eb5](https://github.com/kirchDev/laravel-rust-pbac/commit/dba8eb5af33fa3cdfdddbac4abbddf65140bcccf))
* clean up access data for deleted models ([#24](https://github.com/kirchDev/laravel-rust-pbac/issues/24)) ([05fd2c1](https://github.com/kirchDev/laravel-rust-pbac/commit/05fd2c18f4bd2f5a189bb3a09396e8985d6fac06))
* inherit roles through team membership ([#22](https://github.com/kirchDev/laravel-rust-pbac/issues/22)) ([4187743](https://github.com/kirchDev/laravel-rust-pbac/commit/418774357a8e280fdb900dfc0cc7ef6c25deaf9a))
* replace organisations with contexts ([#19](https://github.com/kirchDev/laravel-rust-pbac/issues/19)) ([26b61f5](https://github.com/kirchDev/laravel-rust-pbac/commit/26b61f5c4bbeea867d8927b07a86250a53eec5b6))
* support laravel-rust 0.3 ([#26](https://github.com/kirchDev/laravel-rust-pbac/issues/26)) ([d61e76f](https://github.com/kirchDev/laravel-rust-pbac/commit/d61e76fe4f67e2c5e441430a39d4b707fcf991e0))


### Bug Fixes

* **deps:** bump serde_json to 1.0.157 ([#18](https://github.com/kirchDev/laravel-rust-pbac/issues/18)) ([16994c6](https://github.com/kirchDev/laravel-rust-pbac/commit/16994c6cf93aca56953608a1fe96fa1ca0da34ba))

## 0.1.0 (2026-12-01)


### Features

* follow laravel-rust's package guide ([dd459c1](https://github.com/kirchDev/laravel-rust-pbac/commit/dd459c1cbd6f009c1b303ad2bdc41b3ee953512d))
* port policy-based access control to laravel-rust ([373f654](https://github.com/kirchDev/laravel-rust-pbac/commit/373f6541f15375d5a4f4d6d9c949f2b2e45b3919))
