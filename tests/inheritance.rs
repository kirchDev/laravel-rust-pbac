mod common;

use common::{column, contexts, fixtures, statement};
use laravel::testing::prelude::*;
use laravel_pbac::{
    Context, HasRoles, Pbac, Place, Role, RoleAssignment, Target, cached, with_contexts,
};

#[laravel::test(app = common::create)]
async fn assignment_changes_use_the_shared_holder_lock(_app: Application) -> laravel::Result<()> {
    let (taylor, abigail, ..) = fixtures().await?;
    let role = Role::find_or_create("editor", Place::Global).await?;
    taylor.assign_role(&role, Place::Global).await?;
    taylor.remove_role(&role, Place::Global).await?;
    taylor.sync_roles(Vec::<&str>::new(), Place::Global).await?;

    assert!(
        abigail.assign_role("unknown", Place::Global).await.is_err(),
        "a failed change rolls back the lock row too"
    );
    assert_eq!(
        column("SELECT holder FROM pbac_assignment_locks ORDER BY holder").await?,
        ["0a57baf8f06db1496cc56e6a5443d4d34975dc8b8456c4091b8ce45eeb2d6e47"]
    );
    Ok(())
}

#[laravel::test(app = common::create)]
async fn role_commands_accept_a_limit_from_the_holders_own_roles(
    app: Application,
) -> laravel::Result<()> {
    let (team, project, _) = contexts().await?;
    let viewer = Role::find_or_create("viewer", Place::of(&project)).await?;
    Role::find_or_create("lead", Place::of(&team)).await?;
    Role::find_or_create("other", Place::of(&project)).await?;
    Role::find_or_create("global", Place::Global).await?;
    let place = "--type=organisation --context-type=organisation --context-id=2";

    app.command(&format!(
        "pbac:role:assign 1 viewer {place} --only-for-role=lead"
    ))
    .await
    .assert_successful()
    .assert_output_contains("viewer");
    team.assign_role(&viewer, Place::of(&project)).await?;
    app.command(&format!(
        "pbac:role:revoke 1 viewer {place} --only-for-role=lead"
    ))
    .await
    .assert_successful()
    .assert_output_contains("viewer");
    app.command(&format!("pbac:role:revoke 1 viewer {place}"))
        .await
        .assert_successful()
        .assert_error_output_contains("No roles assigned.");

    app.command(&format!(
        "pbac:role:assign 1 viewer {place} --only-for-role=other"
    ))
    .await
    .assert_failed()
    .assert_error_output_contains("Role [other] not found in organisation:1");
    app.command(&format!(
        "pbac:role:assign 1 viewer {place} --only-for-role="
    ))
    .await
    .assert_failed()
    .assert_error_output_contains("non-empty");
    app.command("pbac:role:assign 1 global --type=organisation --global --only-for-role=lead")
        .await
        .assert_failed()
        .assert_error_output_contains("global role");
    assert!(team.roles().await?.is_empty());
    Ok(())
}

#[laravel::test(app = common::with_holders)]
async fn permissions_follow_direct_membership_and_live_holders(
    app: Application,
) -> laravel::Result<()> {
    let (taylor, abigail, first, second) = fixtures().await?;
    let (team, project, _) = contexts().await?;
    statement("ALTER TABLE organisations ADD COLUMN retired_at TEXT").await?;
    let pbac = app.resolve::<Pbac>().await;
    let lead = Role::find_or_create("lead", Place::of(&team)).await?;
    let member = Role::find_or_create("member", Place::of(&team)).await?;
    let editor = Role::find_or_create("editor", Place::of(&project)).await?;
    let global = Role::find_or_create("admin", Place::Global).await?;
    let target = Target::of(&first);
    editor
        .give_permission_to("posts.edit", Some(&target))
        .await?;
    editor.give_permission_to("posts.view", None).await?;
    global.give_permission_to("posts.admin", None).await?;
    taylor.assign_role(&lead, Place::of(&team)).await?;
    abigail.assign_role(&member, Place::of(&team)).await?;
    team.assign_role(
        RoleAssignment::only_for(&editor, &lead),
        Place::of(&project),
    )
    .await?;
    team.assign_role(&global, Place::Global).await?;

    assert!(!pbac.allows(&taylor, "posts.view", None).await?);
    assert!(!with_contexts([&team], pbac.allows(&taylor, "posts.view", None)).await?);
    with_contexts(
        [&project],
        cached(async {
            let decision = pbac
                .inspect(&taylor, "posts.edit", Some(target.clone()))
                .await?
                .expect("managed");
            assert!(decision.allowed());
            let grant = &decision.trace().visible()[0];
            assert_eq!(grant.step, "role_permission_grant");
            assert_eq!(grant.context["holder_type"], "organisation");
            assert_eq!(grant.context["holder_id"], team.id);
            assert_eq!(grant.context["context_id"], project.id.to_string());
            assert!(
                !pbac
                    .allows(&taylor, "posts.edit", Some(Target::of(&second)))
                    .await?
            );
            assert!(
                !pbac
                    .allows(
                        &taylor,
                        "posts.edit",
                        Some(target.in_contexts([Context::of(&team)]))
                    )
                    .await?
            );
            assert!(!pbac.allows(&taylor, "posts.admin", None).await?);
            assert!(!pbac.allows(&abigail, "posts.view", None).await?);
            assert!(taylor.has_role(&editor, Place::Active).await?);
            assert_eq!(taylor.roles().await?, [lead]);
            assert_eq!(taylor.permission_names().await?, ["posts.view"]);

            assert!(pbac.allows(&taylor, "posts.view", None).await?);
            statement("UPDATE organisations SET retired_at = 'deleted' WHERE id = 1").await?;
            assert!(!pbac.allows(&taylor, "posts.view", None).await?);
            assert!(!taylor.has_role(&editor, Place::Active).await?);
            statement("UPDATE organisations SET retired_at = NULL WHERE id = 1").await?;
            assert!(pbac.allows(&taylor, "posts.view", None).await?);

            statement("DELETE FROM organisations WHERE id = 1").await?;
            assert!(!pbac.allows(&taylor, "posts.view", None).await?);
            taylor.assign_role(&editor, Place::of(&project)).await?;
            assert!(pbac.allows(&taylor, "posts.view", None).await?);
            Ok(())
        }),
    )
    .await
}

#[laravel::test(app = common::with_holders)]
async fn restricted_assignments_coexist_and_sync_replaces_them(
    app: Application,
) -> laravel::Result<()> {
    let (taylor, abigail, ..) = fixtures().await?;
    let (team, project, _) = contexts().await?;
    statement("ALTER TABLE organisations ADD COLUMN retired_at TEXT").await?;
    let lead = Role::find_or_create("lead", Place::of(&team)).await?;
    let member = Role::find_or_create("member", Place::of(&team)).await?;
    let viewer = Role::find_or_create("viewer", Place::of(&project)).await?;
    viewer.give_permission_to("projects.view", None).await?;
    taylor.assign_role(&lead, Place::of(&team)).await?;
    abigail.assign_role(&member, Place::of(&team)).await?;
    let for_lead = RoleAssignment::only_for(&viewer, &lead);
    team.assign_role(for_lead.clone(), Place::of(&project))
        .await?;
    team.assign_role(for_lead.clone(), Place::of(&project))
        .await?;
    team.assign_role(
        RoleAssignment::only_for(&viewer, &member),
        Place::of(&project),
    )
    .await?;
    let pbac = app.resolve::<Pbac>().await;

    with_contexts([&project], async {
        assert!(pbac.allows(&taylor, "projects.view", None).await?);
        assert!(pbac.allows(&abigail, "projects.view", None).await?);
        team.remove_role(for_lead.clone(), Place::Active).await?;
        assert!(!pbac.allows(&taylor, "projects.view", None).await?);
        assert!(pbac.allows(&abigail, "projects.view", None).await?);

        team.assign_role(&viewer, Place::Active).await?;
        let error = team
            .sync_roles(
                [
                    for_lead.clone(),
                    RoleAssignment::only_for(&viewer, "unknown"),
                ],
                Place::Active,
            )
            .await
            .expect_err("an unknown limit aborts the replacement");
        assert!(error.is::<laravel_pbac::PbacError>());
        assert!(pbac.allows(&taylor, "projects.view", None).await?);
        assert!(pbac.allows(&abigail, "projects.view", None).await?);

        team.sync_roles([for_lead], Place::Active).await?;
        assert!(pbac.allows(&taylor, "projects.view", None).await?);
        assert!(!pbac.allows(&abigail, "projects.view", None).await?);
        statement(format!("DELETE FROM roles WHERE id = {}", lead.id)).await?;
        assert!(!team.has_role(&viewer, Place::Active).await?);
        Ok(())
    })
    .await
}

#[laravel::test(app = common::with_holders)]
async fn inheritance_uses_one_hop_through_a_registered_holder(
    app: Application,
) -> laravel::Result<()> {
    let (taylor, abigail, ..) = fixtures().await?;
    let (inner, outer, project) = contexts().await?;
    statement("ALTER TABLE organisations ADD COLUMN retired_at TEXT").await?;
    let membership = Role::find_or_create("member", Place::of(&outer)).await?;
    let viewer = Role::find_or_create("viewer", Place::of(&project)).await?;
    viewer.give_permission_to("projects.view", None).await?;
    taylor
        .assign_role(
            &Role::find_or_create("member", Place::of(&inner)).await?,
            Place::of(&inner),
        )
        .await?;
    taylor
        .assign_role(
            &Role::find_or_create("member", Place::of(&abigail)).await?,
            Place::of(&abigail),
        )
        .await?;
    inner.assign_role(&membership, Place::of(&outer)).await?;
    outer.assign_role(&viewer, Place::of(&project)).await?;
    abigail.assign_role(&viewer, Place::of(&project)).await?;
    let pbac = app.resolve::<Pbac>().await;

    with_contexts([&project], async {
        assert!(pbac.allows(&inner, "projects.view", None).await?);
        assert!(pbac.allows(&abigail, "projects.view", None).await?);
        assert!(!pbac.allows(&taylor, "projects.view", None).await?);
        assert!(!taylor.has_role(&viewer, Place::Active).await?);
        Ok(())
    })
    .await
}

#[laravel::test(app = common::with_holders)]
async fn a_holder_lookup_error_is_returned_even_with_a_direct_grant(
    app: Application,
) -> laravel::Result<()> {
    let (taylor, ..) = fixtures().await?;
    let (team, project, _) = contexts().await?;
    let member = Role::find_or_create("member", Place::of(&team)).await?;
    let viewer = Role::find_or_create("viewer", Place::of(&project)).await?;
    viewer.give_permission_to("projects.view", None).await?;
    taylor.assign_role(&member, Place::of(&team)).await?;
    taylor.assign_role(&viewer, Place::of(&project)).await?;
    team.assign_role(&viewer, Place::of(&project)).await?;

    let pbac = app.resolve::<Pbac>().await;
    let error = with_contexts([&project], pbac.allows(&taylor, "projects.view", None))
        .await
        .expect_err("the registered deletion column is missing");
    assert!(error.to_string().contains("retired_at"), "{error}");
    Ok(())
}
