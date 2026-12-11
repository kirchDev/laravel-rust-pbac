mod common;

use common::{contexts, fixtures};
use laravel::testing::prelude::*;
use laravel_pbac::{Context, HasRoles, Place, Role, RoleRef, with_contexts};

#[laravel::test(app = common::create)]
async fn a_role_name_is_unique_in_its_context_and_among_the_global_roles(
    _app: Application,
) -> laravel::Result<()> {
    let (acme, globex, _) = contexts().await?;
    let acme_admin = Role::find_or_create("admin", Place::of(&acme)).await?;
    let global_admin = Role::find_or_create("admin", Place::Global).await?;
    let globex_admin = Role::find_or_create("admin", Place::of(&globex)).await?;
    assert_ne!(acme_admin.id, global_admin.id);
    assert_ne!(acme_admin.id, globex_admin.id);
    assert_eq!(acme_admin.context, Some(Context::of(&acme)));
    assert_eq!(global_admin.context, None);

    assert_eq!(
        Role::find_or_create("admin", Place::of(&acme)).await?.id,
        acme_admin.id
    );
    assert_eq!(
        Role::find_or_create("admin", Place::Global).await?.id,
        global_admin.id
    );
    assert_eq!(Role::find(&globex_admin.id).await?, Some(globex_admin));
    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_role_is_looked_up_in_one_place_only(_app: Application) -> laravel::Result<()> {
    let (acme, globex, team) = contexts().await?;
    let acme_admin = Role::find_or_create("admin", Place::of(&acme)).await?;
    let global_admin = Role::find_or_create("admin", Place::Global).await?;

    let none = Role::named("admin").await.expect_err("no active context");
    assert!(none.to_string().contains("No active context"), "{none}");
    let several = with_contexts([&acme, &globex], Role::named("admin"))
        .await
        .expect_err("several active contexts");
    assert!(
        several.to_string().contains("Several active contexts"),
        "{several}"
    );

    assert_eq!(
        with_contexts([&acme], Role::named("admin")).await?.id,
        acme_admin.id
    );
    assert_eq!(Role::global("admin").await?.id, global_admin.id);
    assert_eq!(
        Role::resolve("admin", Place::of(&acme)).await?.id,
        acme_admin.id
    );
    assert_eq!(
        Role::resolve(&acme_admin.id, Place::of(&acme)).await?.id,
        acme_admin.id
    );

    let missing = with_contexts([&globex], Role::named("admin"))
        .await
        .expect_err("no such role");
    assert!(
        missing
            .to_string()
            .contains("Role [admin] not found in organisation:2"),
        "{missing}"
    );
    let elsewhere = Role::resolve(&acme_admin.id, Place::of(&team))
        .await
        .expect_err("a key is resolved in the place too");
    assert!(
        elsewhere.to_string().contains("not found in team:"),
        "{elsewhere}"
    );
    let not_global = Role::resolve(&acme_admin, Place::Global)
        .await
        .expect_err("the role belongs to a context");
    assert!(
        not_global.to_string().contains("not found in global"),
        "{not_global}"
    );
    Ok(())
}

#[laravel::test(app = common::create)]
async fn role_calls_work_in_exactly_one_place(_app: Application) -> laravel::Result<()> {
    let (taylor, ..) = fixtures().await?;
    let (acme, globex, _) = contexts().await?;
    let admin = Role::find_or_create("admin", Place::of(&acme)).await?;
    Role::find_or_create("admin", Place::of(&globex)).await?;
    let support = Role::find_or_create("support", Place::Global).await?;

    // Without a place the sole active context is used, and nothing else.
    with_contexts([&acme], taylor.assign_role("admin", Place::Active)).await?;
    assert!(with_contexts([&acme], taylor.has_role("admin", Place::Active)).await?);
    assert!(taylor.has_role(&admin, Place::of(&acme)).await?);
    assert!(
        !with_contexts([&globex], taylor.has_role("admin", Place::Active)).await?,
        "the role of the same name in another context is another role"
    );

    // With none or several active, the caller has to name the place.
    let none = taylor
        .assign_role("support", Place::Active)
        .await
        .expect_err("no active context");
    assert!(none.to_string().contains("No active context"), "{none}");
    let several = with_contexts([&acme, &globex], taylor.assign_role("admin", Place::Active))
        .await
        .expect_err("several active contexts");
    assert!(
        several.to_string().contains("Several active contexts"),
        "{several}"
    );
    assert!(!taylor.has_role("support", Place::Active).await?);
    assert!(!with_contexts([&acme, &globex], taylor.has_role("admin", Place::Active)).await?);
    with_contexts(
        [&acme, &globex],
        taylor.assign_role("admin", Place::of(&globex)),
    )
    .await?;
    with_contexts(
        [&acme, &globex],
        taylor.assign_role("support", Place::Global),
    )
    .await?;

    // A role that doesn't belong to the place fails the change and changes nothing.
    let abroad = taylor
        .assign_role(&support, Place::of(&acme))
        .await
        .expect_err("a global role is not a role of the organisation");
    assert!(
        abroad.to_string().contains("not found in organisation:1"),
        "{abroad}"
    );
    let misplaced = taylor
        .remove_role(&admin, Place::Global)
        .await
        .expect_err("the role belongs to a context");
    assert!(
        misplaced.to_string().contains("not found in global"),
        "{misplaced}"
    );
    assert!(
        taylor.has_role(&admin, Place::of(&acme)).await?,
        "nothing was removed"
    );
    assert!(!taylor.has_role(&admin, Place::Global).await?);
    assert!(!taylor.has_role(&admin, Place::of(&globex)).await?);

    let held: Vec<String> = taylor
        .roles()
        .await?
        .iter()
        .map(|role| {
            let context = role.context.as_ref().map(ToString::to_string);
            format!("{}@{}", role.name, context.as_deref().unwrap_or("global"))
        })
        .collect();
    assert_eq!(
        held,
        [
            "admin@organisation:1",
            "admin@organisation:2",
            "support@global"
        ]
    );

    taylor.remove_role("admin", Place::of(&acme)).await?;
    assert!(!taylor.has_role(&admin, Place::of(&acme)).await?);
    assert!(taylor.has_role("admin", Place::of(&globex)).await?);
    assert!(taylor.has_role("support", Place::Global).await?);
    Ok(())
}

/// The roles `user` holds, each as `name@place`.
async fn held(user: &common::User) -> laravel::Result<Vec<String>> {
    Ok(user
        .roles()
        .await?
        .iter()
        .map(|role| {
            let context = role.context.as_ref().map(ToString::to_string);
            format!("{}@{}", role.name, context.as_deref().unwrap_or("global"))
        })
        .collect())
}

#[laravel::test(app = common::create)]
async fn syncing_replaces_the_roles_of_one_place_and_leaves_the_others(
    _app: Application,
) -> laravel::Result<()> {
    let (taylor, abigail, ..) = fixtures().await?;
    let (acme, globex, _) = contexts().await?;
    for name in ["admin", "editor", "viewer"] {
        Role::find_or_create(name, Place::of(&acme)).await?;
        Role::find_or_create(name, Place::of(&globex)).await?;
        Role::find_or_create(name, Place::Global).await?;
    }
    let editor = Role::resolve("editor", Place::of(&acme)).await?;
    taylor.assign_role("admin", Place::of(&acme)).await?;
    taylor.assign_role("admin", Place::of(&globex)).await?;
    taylor.assign_role("admin", Place::Global).await?;
    abigail.assign_role("admin", Place::of(&acme)).await?;

    taylor
        .sync_roles(
            [RoleRef::from(&editor.id), RoleRef::from("viewer")],
            Place::of(&acme),
        )
        .await?;
    assert_eq!(
        held(&taylor).await?,
        [
            "admin@organisation:2",
            "admin@global",
            "editor@organisation:1",
            "viewer@organisation:1"
        ]
    );
    assert_eq!(
        held(&abigail).await?,
        ["admin@organisation:1"],
        "another holder is untouched"
    );

    // The sole active context is the place when none is named.
    with_contexts([&globex], taylor.sync_roles(["viewer"], Place::Active)).await?;
    taylor
        .sync_roles(["editor", "editor"], Place::Global)
        .await?;
    assert_eq!(
        held(&taylor).await?,
        [
            "editor@organisation:1",
            "editor@global",
            "viewer@organisation:1",
            "viewer@organisation:2"
        ]
    );

    // A role the place doesn't have leaves the roles as they were.
    let unknown = taylor
        .sync_roles(["admin", "owner"], Place::of(&acme))
        .await
        .expect_err("no such role");
    assert!(
        unknown
            .to_string()
            .contains("Role [owner] not found in organisation:1"),
        "{unknown}"
    );
    let misplaced = taylor
        .sync_roles([&editor], Place::of(&globex))
        .await
        .expect_err("the role belongs to another context");
    assert!(
        misplaced
            .to_string()
            .contains("not found in organisation:2"),
        "{misplaced}"
    );
    let open = taylor
        .sync_roles(["admin"], Place::Active)
        .await
        .expect_err("no active context");
    assert!(open.to_string().contains("No active context"), "{open}");
    assert_eq!(held(&taylor).await?.len(), 4, "nothing was changed");

    // An empty list clears the place.
    taylor
        .sync_roles(Vec::<RoleRef>::new(), Place::of(&acme))
        .await?;
    assert_eq!(
        held(&taylor).await?,
        ["editor@global", "viewer@organisation:2"]
    );
    Ok(())
}
