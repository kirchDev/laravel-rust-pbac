---
title: Introduction
description: What laravel-rust-pbac adds to a Laravel for Rust application, and what it leaves to your own code.
icon: lucide:rocket
---

laravel-rust-pbac stores who may do what, and where, in your database. You ask it with `Pbac::allows`, or from a Laravel for Rust policy with `Pbac::access`.

Here, Dana is a member of team dev, and members may write to the team's repositories.

```rust
use laravel_pbac::{HasRoles, Place, Role};

let member = Role::find_or_create("member", Place::of(&dev)).await?;
member.give_permission_to("repositories.write", None).await?;
dana.assign_role(&member, Place::of(&dev)).await?;
```

The same check then gives a different answer for each repository.

```rust
use laravel_pbac::{Pbac, Target, with_contexts};

let pbac = laravel::resolve::<Pbac>().await?;

let in_dev = Target::of(&api).in_contexts([&dev]);
assert!(with_contexts([&dev], pbac.allows(&dana, "repositories.write", Some(in_dev))).await?);

let in_web = Target::of(&landing).in_contexts([&web]);
assert!(!with_contexts([&web], pbac.allows(&dana, "repositories.write", Some(in_web))).await?);
```

`api` belongs to team dev and `landing` to team web. Your code names the teams that count for each check. If Dana later becomes an administrator of the whole organisation, both checks return `true` and the code stays as it is.

## The words used here

| Word           | Meaning                                          | In the example       |
| :------------- | :----------------------------------------------- | :------------------- |
| **Permission** | The name of something an actor can do            | `repositories.write` |
| **Role**       | Permissions, for everywhere or for one context   | `member` of team dev |
| **Context**    | The model a role belongs to                      | team dev             |
| **Target**     | The record a check is about                      | `api`, `landing`     |
| **Policy**     | A rule that denies or allows regardless of roles | not used             |

## What it does not do

- **It does not know your hierarchy.** That a team is part of an organisation is in your own tables. Your code says which contexts count for a check.
- **It does not grant permissions to users directly.** Every permission comes through a role or a policy.
- **It does not replace your own policies.** By default, an ability without a permission row returns `None` from `Pbac::access`, and your Laravel for Rust policy decides.

## Compare it with other packages

laravel-rust-pbac adds stored roles, permissions and decision traces to Laravel for Rust's policies. See how it [compares with Laravel for Rust policies on their own, Casbin and Cedar](/getting-started/comparison).

::page-cards
::

Next, [install it](/getting-started/installation), then go through the [first check](/getting-started/first-run).
