mod common;

use common::{Member, assign_directly, fixtures, statement};
use laravel::str::Uuid;
use laravel::testing::prelude::*;
use laravel_pbac::{HasRoles, Pbac, Role, Target, cached, forget_cached, with_organisation};

#[laravel::test(app = common::create)]
async fn a_cache_answers_repeated_checks_until_a_write(app: Application) -> laravel::Result<()> {
    let (taylor, ..) = fixtures().await?;
    let editor = Role::find_or_create("editor", None).await?;
    editor.give_permission_to("posts.edit", None).await?;
    let pbac = app.resolve::<Pbac>().await;

    cached(async {
        assert!(!pbac.allows(&taylor, "posts.edit", None).await?);
        assign_directly(&taylor, &editor).await?;
        assert!(
            !pbac.allows(&taylor, "posts.edit", None).await?,
            "the cache still holds the first decision"
        );
        forget_cached();
        assert!(pbac.allows(&taylor, "posts.edit", None).await?);

        taylor.remove_role(&editor).await?;
        assert!(
            !pbac.allows(&taylor, "posts.edit", None).await?,
            "a write through the package forgets the cache"
        );
        Ok::<_, laravel::Error>(())
    })
    .await?;

    assign_directly(&taylor, &editor).await?;
    assert!(
        pbac.allows(&taylor, "posts.edit", None).await?,
        "outside a cache, every check reads the database"
    );
    Ok(())
}

#[laravel::test(app = common::create)]
async fn each_request_gets_its_own_cache(app: Application) -> laravel::Result<()> {
    fixtures().await?;
    Role::find_or_create("editor", None)
        .await?
        .give_permission_to("posts.edit", None)
        .await?;

    app.get("/api/check-twice")
        .await
        .assert_ok()
        .assert_see("false false");
    app.get("/api/check-twice")
        .await
        .assert_ok()
        .assert_see("true true");
    Ok(())
}

#[laravel::test(app = common::create)]
async fn commands_assign_and_revoke_roles(app: Application) -> laravel::Result<()> {
    fixtures().await?;
    Role::find_or_create("editor", None).await?;

    app.command("pbac:role:assign 1 editor")
        .await
        .assert_successful()
        .assert_output_contains("editor");
    app.command("pbac:role:assign 1 missing")
        .await
        .assert_failed()
        .assert_error_output_contains("Role [missing] not found");
    app.command("pbac:role:assign 1 editor --global")
        .await
        .assert_failed()
        .assert_error_output_contains("Organisations are disabled");
    app.command("pbac:role:revoke 1 editor")
        .await
        .assert_successful()
        .assert_error_output_contains("No roles assigned.");
    Ok(())
}

#[laravel::test(app = common::with_organisations)]
async fn commands_require_an_explicit_scope_with_organisations(
    app: Application,
) -> laravel::Result<()> {
    fixtures().await?;
    Role::find_or_create("admin", Some(7.into())).await?;
    Role::find_or_create("support", None).await?;

    app.command("pbac:role:assign 1 admin")
        .await
        .assert_failed()
        .assert_error_output_contains("A scope is required");
    app.command("pbac:role:assign 1 admin --global --organisation=7")
        .await
        .assert_failed()
        .assert_error_output_contains("not both");
    app.command("pbac:role:assign 1 admin --organisation=7")
        .await
        .assert_successful();
    app.command("pbac:role:assign 1 support --global")
        .await
        .assert_successful()
        .assert_output_contains("admin")
        .assert_output_contains("7")
        .assert_output_contains("global");
    Ok(())
}

#[laravel::test(app = common::with_custom_schema)]
async fn table_names_columns_and_uuid_keys_come_from_the_config(
    app: Application,
) -> laravel::Result<()> {
    statement("CREATE TABLE members (id TEXT PRIMARY KEY, name TEXT NOT NULL)").await?;
    let member = Member::create()
        .id(laravel::str::uuid7())
        .name("Taylor".to_owned())
        .await?;
    let other = Member::create()
        .id(laravel::str::uuid7())
        .name("Abigail".to_owned())
        .await?;
    let tenant = laravel::str::ulid();

    let role = Role::find_or_create("owner", Some(tenant.into())).await?;
    assert!(
        Uuid::parse_str(&role.id.to_string()).is_ok(),
        "{:?}",
        role.id
    );
    role.give_permission_to("members.manage", Some(&Target::of(&other)))
        .await?;
    member.assign_role(&role).await?;

    let pbac = app.resolve::<Pbac>().await;
    let manage = |target: &Member| pbac.allows(&member, "members.manage", Some(Target::of(target)));
    assert!(
        !manage(&other).await?,
        "the role only applies in its tenant"
    );
    assert!(with_organisation(tenant, manage(&other)).await?);
    assert!(!with_organisation(tenant, manage(&member)).await?);

    let roles = member.roles().await?;
    assert_eq!(roles.len(), 1);
    assert_eq!(roles[0].organisation_id, Some(tenant.into()));
    Ok(())
}
