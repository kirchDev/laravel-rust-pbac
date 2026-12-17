mod common;

use common::{Organisation, Team, contexts, fixtures, statement};
use laravel::db;
use laravel::testing::prelude::*;
use laravel_pbac::{
    AccessPolicy, Context, HasRoles, Pbac, PbacError, Permission, Place, PolicySettings, Role,
    Target, cached, with_contexts,
};

#[laravel::test(app = common::with_holders)]
async fn deleting_a_registered_holder_revokes_its_cached_access(
    app: Application,
) -> laravel::Result<()> {
    let (holder, other, _) = contexts().await?;
    let (user, ..) = fixtures().await?;
    let pbac = app.resolve::<Pbac>().await;
    let role = Role::find_or_create("editor", Place::Global).await?;
    role.give_permission_to("posts.edit", None).await?;
    holder.assign_role(&role, Place::Global).await?;
    other.assign_role(&role, Place::Global).await?;
    user.assign_role(&role, Place::Global).await?;

    cached(async {
        assert!(pbac.allows(&holder, "posts.edit", None).await?);
        holder.clone().delete().await?;
        assert!(!pbac.allows(&holder, "posts.edit", None).await?);
        assert!(pbac.allows(&other, "posts.edit", None).await?);
        assert!(pbac.allows(&user, "posts.edit", None).await?);
        Ok(())
    })
    .await
}

#[laravel::test(app = common::with_custom_schema)]
async fn manual_cleanup_can_be_retried_after_a_rollback(app: Application) -> laravel::Result<()> {
    let (_, _, team) = contexts().await?;
    let pbac = app.resolve::<Pbac>().await;
    let global = Role::find_or_create("editor", Place::Global).await?;
    global.give_permission_to("posts.edit", None).await?;
    team.assign_role(&global, Place::Global).await?;
    let owned = Role::find_or_create("member", Place::of(&team)).await?;

    cached(async {
        assert!(pbac.allows(&team, "posts.edit", None).await?);
        let rolled_back = db::transaction(async |_| {
            team.clone().delete_quietly().await?;
            assert!(pbac.allows(&team, "posts.edit", None).await?);
            pbac.cleanup_model("team", team.id).await?;
            assert!(!pbac.allows(&team, "posts.edit", None).await?);
            assert!(Role::find(&owned.id).await?.is_none());
            Err::<(), _>(PbacError::NoActiveContext.into())
        })
        .await;
        assert!(rolled_back.unwrap_err().is::<PbacError>());
        assert!(Team::find(team.id).await?.is_some());
        assert!(pbac.allows(&team, "posts.edit", None).await?);
        assert!(Role::find(&owned.id).await?.is_some());

        team.clone().delete().await?;
        assert!(pbac.allows(&team, "posts.edit", None).await?);
        pbac.cleanup_model("team", team.id).await?;
        pbac.cleanup_model("team", team.id).await?;
        assert!(!pbac.allows(&team, "posts.edit", None).await?);
        assert!(Role::find(&owned.id).await?.is_none());
        assert!(!db::table("acl_locks").exists().await?);
        Ok(())
    })
    .await
}

fn with_context_policy() -> Application {
    common::configure_with(|config| {
        config.holder_models.register::<Organisation>(None);
        config
            .policies
            .insert("allow".to_owned(), AccessPolicy::new(|_| Ok(Some(true))));
    })
    .create()
}

#[laravel::test(app = with_context_policy)]
async fn destroying_a_registered_context_removes_only_its_roles_and_policies(
    app: Application,
) -> laravel::Result<()> {
    let (context, other, _) = contexts().await?;
    let (user, ..) = fixtures().await?;
    let pbac = app.resolve::<Pbac>().await;
    let removed = Role::find_or_create("editor", Place::of(&context)).await?;
    removed.give_permission_to("posts.edit", None).await?;
    user.assign_role(&removed, Place::of(&context)).await?;
    let same_key = Context::new("other_type", context.id);
    let surviving = Role::find_or_create("editor", same_key.clone()).await?;
    let other_role = Role::find_or_create("editor", Place::of(&other)).await?;
    let global = Role::find_or_create("viewer", Place::Global).await?;
    let target = Target::of(&context);
    global
        .give_permission_to("posts.view", Some(&target))
        .await?;
    user.assign_role(&global, Place::Global).await?;

    Permission::find_or_create("posts.publish").await?;
    let policies = pbac.policies();
    let scoped = PolicySettings {
        name: "allow",
        applies_to: "users",
        all_permissions: false,
        permissions: &["posts.publish"],
        context: Some(Context::of(&context)),
    };
    policies.save(scoped.clone(), None).await?;
    let disabled = policies.save(scoped.clone(), None).await?;
    policies.set_enabled(&disabled, false).await?;
    let survivor = policies
        .save(
            PolicySettings {
                context: Some(same_key),
                ..scoped
            },
            None,
        )
        .await?;

    cached(with_contexts([&context], async {
        assert!(pbac.allows(&user, "posts.edit", None).await?);
        assert!(pbac.allows(&user, "posts.publish", None).await?);
        assert_eq!(Organisation::destroy([context.id]).await?, 1);
        assert!(!pbac.allows(&user, "posts.edit", None).await?);
        assert!(!pbac.allows(&user, "posts.publish", None).await?);
        Ok::<(), laravel::Error>(())
    }))
    .await?;

    assert!(Role::find(&removed.id).await?.is_none());
    assert_eq!(Role::find(&surviving.id).await?, Some(surviving));
    assert_eq!(Role::find(&other_role.id).await?, Some(other_role));
    assert!(Permission::find_by_name("posts.publish").await?.is_some());
    assert!(!pbac.allows(&user, "posts.view", Some(target)).await?);
    let remaining = policies.entries().await?;
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].id, survivor);
    Ok(())
}

#[laravel::test(app = with_context_policy)]
async fn deleting_a_model_reports_a_failed_cleanup_and_preserves_its_access_data(
    app: Application,
) -> laravel::Result<()> {
    let (context, ..) = contexts().await?;
    let pbac = app.resolve::<Pbac>().await;
    let role = Role::find_or_create("member", Place::of(&context)).await?;
    pbac.policies()
        .save(
            PolicySettings {
                name: "allow",
                applies_to: "users",
                all_permissions: true,
                permissions: &[],
                context: Some(Context::of(&context)),
            },
            None,
        )
        .await?;
    statement(
        "CREATE TRIGGER reject_cleanup BEFORE DELETE ON policies \
         BEGIN SELECT RAISE(ABORT, 'policy cleanup failed'); END",
    )
    .await?;

    assert!(
        db::transaction(async |_| context.clone().delete().await)
            .await
            .is_err()
    );
    assert!(Organisation::find(context.id).await?.is_some());
    assert!(Role::find(&role.id).await?.is_some());

    assert!(context.clone().delete().await.is_err());
    assert!(Organisation::find(context.id).await?.is_none());
    assert!(Role::find(&role.id).await?.is_some());
    assert_eq!(pbac.policies().entries().await?.len(), 1);

    statement("DROP TRIGGER reject_cleanup").await?;
    pbac.cleanup_model("organisation", context.id).await?;
    assert!(Role::find(&role.id).await?.is_none());
    assert!(pbac.policies().entries().await?.is_empty());
    Ok(())
}
