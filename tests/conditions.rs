mod common;

use laravel::testing::prelude::*;
use laravel_pbac::{
    ActiveContext, HasRoles, Pbac, PbacError, Permission, Place, Role, Target, cached,
    with_contexts,
};

#[laravel::test(app = common::create)]
async fn an_unregistered_condition_from_a_shared_database_does_not_grant_access(
    app: Application,
) -> laravel::Result<()> {
    let (author, _, post, _) = common::fixtures().await?;
    let role = Role::find_or_create("author", Place::Global).await?;
    role.give_permission_to("posts.update", None).await?;
    author.assign_role(&role, Place::Global).await?;
    common::statement("UPDATE role_has_permissions SET condition = 'owns-post'").await?;

    let decision = app
        .resolve::<Pbac>()
        .await
        .inspect(&author, "posts.update", Some(Target::of(&post)))
        .await?
        .expect("managed permission");
    assert_eq!(decision.reason(), "pbac.no_matching_role_permission");
    Ok(())
}

#[laravel::test(app = common::with_permission_conditions)]
async fn conditions_see_the_models_and_all_active_contexts_on_each_check(
    app: Application,
) -> laravel::Result<()> {
    let (author, other, mut post, _) = common::fixtures().await?;
    let (organisation, _, team) = common::contexts().await?;
    let role = Role::find_or_create("author", Place::of(&organisation)).await?;
    role.give_permission_to_with_condition("posts.update", None, "owns-post")
        .await?;
    author.assign_role(&role, Place::of(&organisation)).await?;

    let pbac = app.resolve::<Pbac>().await;
    cached(with_contexts(
        [ActiveContext::of(&organisation), ActiveContext::of(&team)],
        async {
            let check = async |target: Target| {
                pbac.inspect(
                    &author,
                    "posts.update",
                    Some(target.in_contexts([&organisation])),
                )
                .await
                .map(|decision| decision.expect("managed permission"))
            };

            assert!(!pbac.allows(&author, "posts.update", None).await?);
            assert!(check(Target::new("post", post.id)).await?.denied());
            assert!(check(Target::of(&other)).await?.denied());

            let allowed = check(Target::of(&post)).await?;
            assert_eq!(allowed.reason(), "pbac.role_permission_allowed");
            assert!(
                allowed
                    .trace()
                    .formatted()
                    .contains("condition=\"owns-post\"")
            );

            post.user_id = other.id;
            assert!(check(Target::of(&post)).await?.denied());
            post.user_id = author.id;
            assert!(check(Target::of(&post)).await?.allowed());
            Ok(())
        },
    ))
    .await
}

#[laravel::test(app = common::with_inherited_permission_conditions)]
async fn an_inherited_grant_checks_its_condition_against_the_current_record(
    app: Application,
) -> laravel::Result<()> {
    let (author, other, mut post, _) = common::fixtures().await?;
    let (holder, project, team) = common::contexts().await?;
    let member = Role::find_or_create("member", Place::of(&holder)).await?;
    let editor = Role::find_or_create("editor", Place::of(&project)).await?;
    let ability = "posts.update";
    editor
        .give_permission_to_with_condition(ability, None, "owns-post")
        .await?;
    author.assign_role(&member, Place::of(&holder)).await?;
    holder.assign_role(&editor, Place::of(&project)).await?;

    let pbac = app.resolve::<Pbac>().await;
    cached(with_contexts(
        [ActiveContext::of(&project), ActiveContext::of(&team)],
        async {
            post.user_id = other.id;
            assert!(
                !pbac
                    .allows(&author, ability, Some(Target::of(&post)))
                    .await?
            );

            post.user_id = author.id;
            let decision = pbac
                .inspect(&author, ability, Some(Target::of(&post)))
                .await?
                .expect("managed permission");
            assert!(decision.allowed());
            let grant = &decision.trace().visible()[0];
            assert_eq!(grant.context["condition"], "owns-post");
            assert_eq!(grant.context["holder_id"], holder.id);
            assert!(author.permission_names().await?.is_empty());
            Ok(())
        },
    ))
    .await
}

#[laravel::test(app = common::with_permission_conditions)]
async fn a_grant_keeps_its_condition_until_it_is_revoked(_: Application) -> laravel::Result<()> {
    let (_, _, post, _) = common::fixtures().await?;
    let target = Target::of(&post);
    let role = Role::find_or_create("author", Place::Global).await?;
    let ability = "posts.update";

    let unknown = role
        .give_permission_to_with_condition(ability, None, "Owns-post")
        .await
        .expect_err("condition names are case-sensitive");
    assert!(matches!(
        unknown.downcast_ref::<PbacError>(),
        Some(PbacError::UnknownCondition { .. })
    ));
    assert!(Permission::find_by_name(ability).await?.is_none());

    role.give_permission_to_with_condition(ability, None, "owns-post")
        .await?;
    role.give_permission_to_with_condition(ability, None, "owns-post")
        .await?;
    role.give_permission_to_with_condition(ability, Some(&target), "always")
        .await?;

    for rejected in [
        role.give_permission_to(ability, None).await,
        role.give_permission_to_with_condition(ability, None, "always")
            .await,
    ] {
        let error = rejected.expect_err("an existing grant keeps its condition");
        assert!(matches!(
            error.downcast_ref::<PbacError>(),
            Some(PbacError::GrantConditionConflict { .. })
        ));
    }
    assert!(role.has_permission_to(ability, None).await?);
    role.revoke_permission_to(ability, None).await?;
    assert!(!role.has_permission_to(ability, None).await?);
    assert!(role.has_permission_to(ability, Some(&target)).await?);

    role.give_permission_to(ability, None).await?;
    let error = role
        .give_permission_to_with_condition(ability, None, "owns-post")
        .await
        .expect_err("an unconditional grant cannot gain a condition");
    assert!(matches!(
        error.downcast_ref::<PbacError>(),
        Some(PbacError::GrantConditionConflict { .. })
    ));
    Ok(())
}

#[laravel::test(app = common::with_permission_conditions)]
async fn other_grants_can_allow_when_conditions_return_an_error_or_false(
    app: Application,
) -> laravel::Result<()> {
    let (author, _, post, _) = common::fixtures().await?;
    let ability = "posts.update";
    for (name, condition) in [("restricted", "unavailable"), ("author", "owns-post")] {
        let role = Role::find_or_create(name, Place::Global).await?;
        role.give_permission_to_with_condition(ability, None, condition)
            .await?;
        author.assign_role(&role, Place::Global).await?;
    }

    let pbac = app.resolve::<Pbac>().await;
    assert!(
        !pbac
            .allows(&author, ability, Some(Target::of(&post)))
            .await?
    );

    let editor = Role::find_or_create("editor", Place::Global).await?;
    editor
        .give_permission_to_with_condition(ability, None, "always")
        .await?;
    author.assign_role(&editor, Place::Global).await?;
    let decision = pbac
        .inspect(&author, ability, Some(Target::of(&post)))
        .await?
        .expect("managed permission");
    assert!(decision.allowed());
    assert!(decision.trace().formatted().contains("role=\"editor\""));
    Ok(())
}

#[laravel::test(app = common::with_permission_conditions)]
async fn permission_names_only_include_unconditional_untargeted_grants(
    _: Application,
) -> laravel::Result<()> {
    let (author, _, post, _) = common::fixtures().await?;
    let role = Role::find_or_create("author", Place::Global).await?;
    role.give_permission_to_with_condition("posts.update", None, "always")
        .await?;
    role.give_permission_to("posts.delete", Some(&Target::of(&post)))
        .await?;
    role.give_permission_to_with_condition("posts.publish", None, "always")
        .await?;
    author.assign_role(&role, Place::Global).await?;

    let editor = Role::find_or_create("editor", Place::Global).await?;
    editor.give_permission_to("posts.publish", None).await?;
    author.assign_role(&editor, Place::Global).await?;

    assert_eq!(author.permission_names().await?, ["posts.publish"]);
    Ok(())
}

#[laravel::test(app = common::with_permission_conditions)]
async fn a_conditional_candidate_prevents_caching_an_unconditional_winner(
    app: Application,
) -> laravel::Result<()> {
    let (author, _, post, _) = common::fixtures().await?;
    let ability = "posts.update";
    let editor = Role::find_or_create("editor", Place::Global).await?;
    editor.give_permission_to(ability, None).await?;
    author.assign_role(&editor, Place::Global).await?;
    let contributor = Role::find_or_create("contributor", Place::Global).await?;
    contributor
        .give_permission_to_with_condition(ability, None, "unavailable")
        .await?;
    author.assign_role(&contributor, Place::Global).await?;

    let pbac = app.resolve::<Pbac>().await;
    cached(async {
        assert!(
            pbac.allows(&author, ability, Some(Target::of(&post)))
                .await?
        );
        // Simulate a change by another application sharing the database.
        common::statement("DELETE FROM role_has_permissions WHERE condition IS NULL").await?;
        assert!(
            !pbac
                .allows(&author, ability, Some(Target::of(&post)))
                .await?
        );
        Ok(())
    })
    .await
}
