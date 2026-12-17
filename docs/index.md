---
title: laravel-rust-pbac documentation
description: Policy-based access control for Laravel for Rust.
navigation: false
icon: lucide:shield
---

laravel-rust-pbac gives Laravel for Rust applications database-backed roles and permissions scoped to organisations, teams or individual records. Use it from your application policies and inspect decisions when access differs from what you expect.

[Install the crate](/getting-started/installation), [make a first check](/getting-started/first-run), or [upgrade from 0.3](/upgrading/upgrade-from-0-3). For public Rust types and methods, see the [API reference](https://docs.rs/laravel-rust-pbac).

## Getting started

::page-cards{path="/getting-started"}
::

## Guides

Grant scoped roles, [combine PBAC with application policies](/guides/combine-pbac-with-laravel-policies) or [list accessible records](/guides/list-accessible-records).

::page-cards{path="/guides"}
::

## Integration

Use PBAC from Laravel for Rust policies and share its tables with laravel-pbac.

::page-cards{path="/integration"}
::

## Concepts

These pages explain the parts of PBAC that every feature shares: the order a check follows and the cache behind it.

::page-cards{path="/concepts"}
::

## Upgrading

Review authorization changes before upgrading and check existing permissions when sharing a database with PHP.

::page-cards{path="/upgrading"}
::

## Reference

Look up the configuration, database schema and decision reasons.

::page-cards{path="/reference"}
::

## Contributing

Find the checks for local development and the shared site's release and preview instructions.

::page-cards{path="/contributing"}
::
