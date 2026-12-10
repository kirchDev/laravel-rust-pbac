mod common;

use common::{contexts, fixtures};
use laravel::testing::prelude::*;
use laravel_pbac::{
    ActiveContext, Context, HasRoles, Pbac, Place, Role, Target, active_contexts, with_contexts,
    without_contexts,
};

#[laravel::test(app = common::create)]
async fn a_role_counts_while_its_context_is_active_and_a_global_role_always(
    app: Application,
) -> laravel::Result<()> {
    let (taylor, ..) = fixtures().await?;
    let (acme, globex, _) = contexts().await?;
    let pbac = app.resolve::<Pbac>().await;

    let admin = Role::find_or_create("admin", Place::of(&acme)).await?;
    admin.give_permission_to("members.invite", None).await?;
    let support = Role::find_or_create("support", Place::Global).await?;
    support.give_permission_to("tickets.view", None).await?;
    taylor.assign_role(&admin, Place::of(&acme)).await?;
    taylor.assign_role(&support, Place::Global).await?;

    assert!(!pbac.allows(&taylor, "members.invite", None).await?);
    assert!(with_contexts([&acme], pbac.allows(&taylor, "members.invite", None)).await?);
    assert!(!with_contexts([&globex], pbac.allows(&taylor, "members.invite", None)).await?);

    assert!(pbac.allows(&taylor, "tickets.view", None).await?);
    assert!(with_contexts([&globex], pbac.allows(&taylor, "tickets.view", None)).await?);
    assert!(without_contexts(pbac.allows(&taylor, "tickets.view", None)).await?);

    assert_eq!(taylor.permission_names().await?, ["tickets.view"]);
    assert_eq!(
        with_contexts([&acme], taylor.permission_names()).await?,
        ["members.invite", "tickets.view"]
    );
    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_matching_role_in_any_of_several_active_contexts_is_enough(
    app: Application,
) -> laravel::Result<()> {
    let (taylor, ..) = fixtures().await?;
    let (acme, globex, team) = contexts().await?;
    let pbac = app.resolve::<Pbac>().await;

    let lead = Role::find_or_create("lead", Place::of(&team)).await?;
    lead.give_permission_to("deploys.approve", None).await?;
    taylor.assign_role(&lead, Place::of(&team)).await?;

    let several = [ActiveContext::of(&acme), ActiveContext::of(&team)];
    assert!(with_contexts(several, pbac.allows(&taylor, "deploys.approve", None)).await?);
    assert!(
        !with_contexts(
            [&acme, &globex],
            pbac.allows(&taylor, "deploys.approve", None)
        )
        .await?
    );
    Ok(())
}

#[laravel::test(app = common::create)]
async fn the_order_of_contexts_and_duplicates_make_no_difference(
    _app: Application,
) -> laravel::Result<()> {
    let (acme, globex, _) = contexts().await?;
    let expected = [Context::of(&acme), Context::of(&globex)];

    let forwards = with_contexts([&acme, &globex], async { Ok(active_contexts()) }).await?;
    let backwards = with_contexts([&globex, &acme], async { Ok(active_contexts()) }).await?;
    let repeated = with_contexts([&globex, &acme, &globex, &acme], async {
        Ok(active_contexts())
    })
    .await?;

    assert_eq!(forwards, expected);
    assert_eq!(backwards, expected);
    assert_eq!(repeated, expected);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn copies_of_one_context_with_different_attributes_are_refused(
    _app: Application,
) -> laravel::Result<()> {
    let (acme, globex, _) = contexts().await?;
    let mut renamed = acme.clone();
    renamed.name = "Acme Corp".to_owned();

    let seen = with_contexts([&globex], async {
        let ran = std::cell::Cell::new(false);
        let error = with_contexts([&acme, &renamed], async {
            ran.set(true);
            Ok(())
        })
        .await
        .expect_err("differing copies");
        assert!(!ran.get(), "the future must not run");
        assert!(
            error
                .to_string()
                .contains("Context [organisation:1] was passed twice with different attributes"),
            "{error}"
        );
        Ok(active_contexts())
    })
    .await?;
    assert_eq!(
        seen,
        [Context::of(&globex)],
        "the previous set stays active"
    );
    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_nested_call_gives_the_outer_set_back(_app: Application) -> laravel::Result<()> {
    let (acme, globex, _) = contexts().await?;
    assert!(active_contexts().is_empty());

    let (inside, cleared, after) = with_contexts([&acme], async {
        let inside = with_contexts([&globex], async { Ok(active_contexts()) }).await?;
        let cleared = without_contexts(async { active_contexts() }).await;
        Ok((inside, cleared, active_contexts()))
    })
    .await?;

    assert_eq!(inside, [Context::of(&globex)]);
    assert!(cleared.is_empty());
    assert_eq!(after, [Context::of(&acme)]);
    assert!(active_contexts().is_empty());
    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_context_is_its_morph_type_and_its_key_as_a_string(
    _app: Application,
) -> laravel::Result<()> {
    let (acme, _, team) = contexts().await?;

    let organisation = Context::of(&acme);
    assert_eq!(organisation.morph(), "organisation");
    assert_eq!(organisation.id(), "1");
    assert_eq!(organisation, Context::new("organisation", 1));
    assert_eq!(organisation.to_string(), "organisation:1");
    assert_eq!(Context::of(&team).id(), team.id.to_string());

    let role = Role::find_or_create("lead", Place::of(&team)).await?;
    assert_eq!(role.context, Some(Context::of(&team)));
    let stored = common::column("SELECT context_type || ':' || context_id FROM roles").await?;
    assert_eq!(stored, [format!("team:{}", team.id)]);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_record_can_name_the_contexts_it_belongs_to(app: Application) -> laravel::Result<()> {
    let (taylor, _, post, _) = fixtures().await?;
    let (acme, globex, _) = contexts().await?;
    let pbac = app.resolve::<Pbac>().await;

    let admin = Role::find_or_create("admin", Place::of(&acme)).await?;
    admin.give_permission_to("posts.edit", None).await?;
    let support = Role::find_or_create("support", Place::Global).await?;
    support.give_permission_to("posts.view", None).await?;
    taylor.assign_role(&admin, Place::of(&acme)).await?;
    taylor.assign_role(&support, Place::Global).await?;

    let edit = |target: Target| pbac.allows(&taylor, "posts.edit", Some(target));
    let view = |target: Target| pbac.allows(&taylor, "posts.view", Some(target));
    let unnamed = || Target::of(&post);
    let in_acme = || Target::of(&post).in_contexts([&acme]);
    let in_globex = || Target::of(&post).in_contexts([&globex]);
    let in_both = || Target::of(&post).in_contexts([&globex, &acme]);
    let in_none = || Target::of(&post).in_contexts(Vec::<Context>::new());

    // A record that names no contexts belongs to every active one.
    assert!(with_contexts([&acme, &globex], edit(unnamed())).await?);

    // A role with a context counts when its context is active and the record names it.
    assert!(with_contexts([&acme, &globex], edit(in_acme())).await?);
    assert!(with_contexts([&acme, &globex], edit(in_both())).await?);
    assert!(
        !with_contexts([&acme, &globex], edit(in_globex())).await?,
        "the record is not in the role's context"
    );
    assert!(
        !with_contexts([&globex], edit(in_acme())).await?,
        "the role's context is named but not active"
    );
    assert!(!edit(in_acme()).await?, "no context is active");

    // A record that belongs to no context is left with the global roles.
    assert!(!with_contexts([&acme], edit(in_none())).await?);
    assert!(with_contexts([&acme], view(in_none())).await?);
    assert!(with_contexts([&acme], view(in_globex())).await?);
    assert!(view(in_acme()).await?);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_decision_is_remembered_for_the_contexts_that_counted(
    app: Application,
) -> laravel::Result<()> {
    let (taylor, _, post, _) = fixtures().await?;
    let (acme, globex, _) = contexts().await?;
    let pbac = app.resolve::<Pbac>().await;
    let admin = Role::find_or_create("admin", Place::of(&acme)).await?;
    admin.give_permission_to("posts.edit", None).await?;
    taylor.assign_role(&admin, Place::of(&acme)).await?;
    let check = |target: Option<Target>| pbac.allows(&taylor, "posts.edit", target);

    laravel_pbac::cached(async {
        assert!(with_contexts([&acme], check(None)).await?);
        assert!(
            !with_contexts([&globex], check(None)).await?,
            "a decision of one context is not reused in another"
        );
        assert!(!check(None).await?);
        assert!(with_contexts([&acme, &globex], check(None)).await?);

        // Behind the package's back, so nothing forgets the cache.
        common::statement("DELETE FROM model_has_roles").await?;

        assert!(
            with_contexts([&globex, &acme, &globex], check(None)).await?,
            "the same set in another order, or with repeats, is the same set"
        );
        assert!(with_contexts([&acme], check(None)).await?);

        // The record's own contexts are part of what counted.
        let post_in = |named: &[&common::Organisation]| {
            Some(Target::of(&post).in_contexts(named.iter().copied()))
        };
        assert!(!with_contexts([&acme, &globex], check(post_in(&[&acme]))).await?);
        assert!(!with_contexts([&acme, &globex], check(post_in(&[&globex]))).await?);
        assert!(
            !with_contexts([&acme], check(Some(Target::of(&post)))).await?,
            "another target is another decision"
        );
        Ok::<_, laravel::Error>(())
    })
    .await
}
