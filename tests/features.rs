mod common;

use common::{Member, assign_directly, contexts, fixtures, statement};
use laravel::db::{self, values};
use laravel::str::Uuid;
use laravel::testing::prelude::*;
use laravel_pbac::{Context, HasRoles, Pbac, Place, Role, Target, cached, forget_cached};

#[laravel::test(app = common::create)]
async fn a_cache_answers_repeated_checks_until_a_write(app: Application) -> laravel::Result<()> {
    let (taylor, ..) = fixtures().await?;
    let editor = Role::find_or_create("editor", Place::Global).await?;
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

        taylor.remove_role(&editor, Place::Global).await?;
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
async fn nothing_is_remembered_inside_a_database_transaction(
    app: Application,
) -> laravel::Result<()> {
    let (taylor, ..) = fixtures().await?;
    let editor = Role::find_or_create("editor", Place::Global).await?;
    editor.give_permission_to("posts.edit", None).await?;
    let pbac = app.resolve::<Pbac>().await;

    cached(async {
        assert!(!pbac.allows(&taylor, "posts.edit", None).await?);
        assert!(
            pbac.inspect(&taylor, "reports.export", None)
                .await?
                .is_none()
        );

        let rolled_back = db::transaction(async |_| {
            // Behind the package's back, so nothing forgets the cache.
            assign_directly(&taylor, &editor).await?;
            statement("INSERT INTO permissions (name) VALUES ('reports.export')").await?;
            statement("INSERT INTO role_has_permissions (role_id, permission_id) VALUES (1, 2)")
                .await?;

            assert!(
                pbac.allows(&taylor, "posts.edit", None).await?,
                "a transaction reads its own writes, not a remembered decision"
            );
            assert!(
                pbac.allows(&taylor, "reports.export", None).await?,
                "nor a remembered permission lookup"
            );
            Err::<(), _>(laravel::Error::from(
                laravel_pbac::PbacError::NoActiveContext,
            ))
        })
        .await;
        assert!(rolled_back.is_err());

        assert!(
            !pbac.allows(&taylor, "posts.edit", None).await?,
            "what the rolled back transaction saw was not remembered"
        );
        assert!(
            pbac.inspect(&taylor, "reports.export", None)
                .await?
                .is_none()
        );
        Ok::<_, laravel::Error>(())
    })
    .await
}

#[laravel::test(app = common::create)]
async fn each_request_gets_its_own_cache(app: Application) -> laravel::Result<()> {
    fixtures().await?;
    Role::find_or_create("editor", Place::Global)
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
async fn commands_assign_and_revoke_roles_in_one_place(app: Application) -> laravel::Result<()> {
    fixtures().await?;
    let (acme, ..) = contexts().await?;
    Role::find_or_create("editor", Place::Global).await?;
    Role::find_or_create("admin", Place::of(&acme)).await?;

    app.command("pbac:role:assign 1 editor --global")
        .await
        .assert_successful()
        .assert_output_contains("editor")
        .assert_output_contains("global");
    app.command("pbac:role:assign 1 admin --context-type=organisation --context-id=1")
        .await
        .assert_successful()
        .assert_output_contains("admin")
        .assert_output_contains("organisation:1")
        .assert_output_contains("editor");
    app.command("pbac:role:assign 1 missing --global")
        .await
        .assert_failed()
        .assert_error_output_contains("Role [missing] not found in global");
    app.command("pbac:role:assign 1 admin --global")
        .await
        .assert_failed()
        .assert_error_output_contains("Role [admin] not found in global");
    app.command("pbac:role:assign 1 editor --context-type=organisation --context-id=2")
        .await
        .assert_failed()
        .assert_error_output_contains("Role [editor] not found in organisation:2");

    app.command("pbac:role:revoke 1 admin --context-type=organisation --context-id=1")
        .await
        .assert_successful()
        .assert_output_contains("editor");
    app.command("pbac:role:revoke 1 editor --global")
        .await
        .assert_successful()
        .assert_error_output_contains("No roles assigned.");
    Ok(())
}

#[laravel::test(app = common::create)]
async fn commands_refuse_a_place_that_is_missing_half_or_contradictory(
    app: Application,
) -> laravel::Result<()> {
    let (taylor, ..) = fixtures().await?;
    let (acme, ..) = contexts().await?;
    Role::find_or_create("admin", Place::of(&acme)).await?;
    Role::find_or_create("admin", Place::Global).await?;

    for (arguments, message) in [
        ("", "A place is required"),
        ("--context-type=organisation", "need each other"),
        ("--context-id=1", "need each other"),
        ("--context-type= --context-id=1", "need each other"),
        ("--global --context-type=", "not both"),
        ("--global --context-id=", "not both"),
        (
            "--global --context-type=organisation --context-id=1",
            "not both",
        ),
        ("--global --context-id=1", "not both"),
    ] {
        for command in ["pbac:role:assign", "pbac:role:revoke"] {
            app.command(&format!("{command} 1 admin {arguments}"))
                .await
                .assert_failed()
                .assert_error_output_contains(message);
        }
    }
    assert!(taylor.roles().await?.is_empty(), "nothing was changed");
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
    let tenant = Context::new("tenant", laravel::str::ulid());

    let role = Role::find_or_create("owner", &tenant).await?;
    assert!(
        Uuid::parse_str(&role.id.to_string()).is_ok(),
        "{:?}",
        role.id
    );
    role.give_permission_to("members.manage", Some(&Target::of(&other)))
        .await?;
    member.assign_role(&role, &tenant).await?;
    assert!(member.has_role(&role.id, &tenant).await?);

    let pbac = app.resolve::<Pbac>().await;
    let manage = |target: &Member| pbac.allows(&member, "members.manage", Some(Target::of(target)));
    assert!(
        !manage(&other).await?,
        "the role only applies in its tenant"
    );

    let roles = member.roles().await?;
    assert_eq!(roles.len(), 1);
    assert_eq!(roles[0].context, Some(tenant));

    for table in [
        "acl_roles",
        "acl_permissions",
        "acl_grants",
        "acl_assignments",
        "acl_locks",
        "acl_policies",
        "acl_policy_permissions",
    ] {
        statement(format!("SELECT * FROM {table}")).await?;
    }
    Ok(())
}

#[laravel::test(app = common::with_named_runtime)]
async fn a_transaction_on_another_connection_keeps_the_cache(
    app: Application,
) -> laravel::Result<()> {
    app.command("migrate --database=access")
        .await
        .assert_successful();
    let access = db::connection("access")?;
    let pbac = app.resolve::<Pbac>().await;
    let managed = async || {
        Ok::<_, laravel::Error>(pbac.inspect_guest("reports.export", None).await?.is_some())
    };

    cached(async {
        assert!(!managed().await?);
        access
            .table("permissions")
            .insert(values! { name: "reports.export" })
            .await?;
        db::transaction(async |_| {
            assert!(
                !managed().await?,
                "the application's own transaction doesn't change what PBAC reads"
            );
            Ok(())
        })
        .await?;
        access
            .transaction(async |_| {
                assert!(
                    managed().await?,
                    "a transaction on the PBAC connection reads the database"
                );
                Ok(())
            })
            .await?;
        assert!(!managed().await?, "the lookup from before is still held");
        Ok::<_, laravel::Error>(())
    })
    .await
}
