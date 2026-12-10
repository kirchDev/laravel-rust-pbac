mod common;

use common::fixtures;
use laravel::testing::prelude::*;
use laravel_pbac::{HasRoles, Pbac, PbacConfig, Place, Role, Target, with_contexts};

#[laravel::test(app = common::create)]
async fn a_broad_grant_allows_the_ability_and_an_unmanaged_ability_stays_undecided(
    app: Application,
) -> laravel::Result<()> {
    let (taylor, abigail, ..) = fixtures().await?;
    let editor = Role::find_or_create("editor", Place::Global).await?;
    editor.give_permission_to("posts.edit", None).await?;
    taylor.assign_role(&editor, Place::Global).await?;
    taylor.assign_role(&editor, Place::Global).await?;

    let pbac = app.resolve::<Pbac>().await;
    let allowed = pbac
        .inspect(&taylor, "posts.edit", None)
        .await?
        .expect("managed");
    assert!(allowed.allowed());
    assert_eq!(allowed.reason(), "pbac.role_permission_allowed");

    let denied = pbac
        .inspect(&abigail, "posts.edit", None)
        .await?
        .expect("managed");
    assert!(denied.denied());
    assert_eq!(denied.reason(), "pbac.no_matching_role_permission");

    assert!(pbac.inspect(&taylor, "billing.view", None).await?.is_none());
    assert!(!pbac.allows(&taylor, "billing.view", None).await?);
    assert!(taylor.has_role(&editor, Place::Global).await?);

    taylor.remove_role(&editor, Place::Global).await?;
    assert!(!pbac.allows(&taylor, "posts.edit", None).await?);
    Ok(())
}

#[laravel::test(app = common::managing_every_ability)]
async fn an_unmanaged_ability_is_denied_when_pbac_manages_every_ability(
    app: Application,
) -> laravel::Result<()> {
    let (taylor, ..) = fixtures().await?;
    let decision = app
        .resolve::<Pbac>()
        .await
        .inspect(&taylor, "billing.view", None)
        .await?
        .expect("decided");
    assert_eq!(decision.reason(), "pbac.permission_not_found");
    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_targeted_grant_only_covers_its_target(app: Application) -> laravel::Result<()> {
    let (taylor, abigail, first, second) = fixtures().await?;
    let pbac = app.resolve::<Pbac>().await;

    let owner = Role::find_or_create("first-owner", Place::Global).await?;
    owner
        .give_permission_to("posts.delete", Some(&Target::of(&first)))
        .await?;
    owner
        .give_permission_to("posts.delete", Some(&Target::of(&first)))
        .await?;
    taylor.assign_role(&owner, Place::Global).await?;

    assert!(
        pbac.allows(&taylor, "posts.delete", Some(Target::of(&first)))
            .await?
    );
    assert!(
        !pbac
            .allows(&taylor, "posts.delete", Some(Target::of(&second)))
            .await?
    );
    assert!(!pbac.allows(&taylor, "posts.delete", None).await?);

    let moderator = Role::find_or_create("moderator", Place::Global).await?;
    moderator.give_permission_to("posts.delete", None).await?;
    abigail.assign_role(&moderator, Place::Global).await?;
    assert!(
        pbac.allows(&abigail, "posts.delete", Some(Target::of(&second)))
            .await?
    );

    assert!(
        owner
            .has_permission_to("posts.delete", Some(&Target::of(&first)))
            .await?
    );
    owner
        .revoke_permission_to("posts.delete", Some(&Target::of(&first)))
        .await?;
    assert!(
        !pbac
            .allows(&taylor, "posts.delete", Some(Target::of(&first)))
            .await?
    );
    Ok(())
}

#[laravel::test(app = common::create)]
async fn traces_record_each_step(app: Application) -> laravel::Result<()> {
    let (taylor, abigail, ..) = fixtures().await?;
    let editor = Role::find_or_create("editor", Place::Global).await?;
    editor.give_permission_to("posts.edit", None).await?;
    taylor.assign_role(&editor, Place::Global).await?;
    let pbac = app.resolve::<Pbac>().await;

    let allowed = pbac
        .inspect(&taylor, "posts.edit", None)
        .await?
        .expect("managed");
    assert_eq!(
        allowed.trace().formatted(),
        "role_permission_grant(role_id=1, role=\"editor\", context_type=null, context_id=null, holder_type=\"user\", holder_id=1) → \
         role_permission_query(allowed=true, targeted=false) → role_permission_allowed"
    );

    let denied = pbac
        .inspect(&abigail, "posts.edit", None)
        .await?
        .expect("managed");
    assert_eq!(
        denied.trace().formatted(),
        "role_permission_query(allowed=false, targeted=false) → no_matching_role_permission"
    );
    Ok(())
}

#[laravel::test(app = common::create)]
async fn the_trace_names_the_first_role_that_grants_access(
    app: Application,
) -> laravel::Result<()> {
    let (taylor, ..) = fixtures().await?;
    let (acme, ..) = common::contexts().await?;
    let pbac = app.resolve::<Pbac>().await;
    let admin = Role::find_or_create("admin", Place::of(&acme)).await?;
    admin.give_permission_to("posts.edit", None).await?;
    let editor = Role::find_or_create("editor", Place::Global).await?;
    editor.give_permission_to("posts.edit", None).await?;
    taylor.assign_role(&editor, Place::Global).await?;
    taylor.assign_role(&admin, Place::of(&acme)).await?;

    let granted_by = async || -> laravel::Result<String> {
        let decision = pbac
            .inspect(&taylor, "posts.edit", None)
            .await?
            .expect("managed");
        let trace = decision.trace().formatted();
        Ok(trace.split(" → ").next().unwrap_or_default().to_owned())
    };
    assert_eq!(
        with_contexts([&acme], granted_by()).await?,
        "role_permission_grant(role_id=1, role=\"admin\", context_type=\"organisation\", context_id=\"1\", holder_type=\"user\", holder_id=1)",
        "of the roles that grant access, the one with the lowest key is named"
    );
    assert_eq!(
        granted_by().await?,
        "role_permission_grant(role_id=2, role=\"editor\", context_type=null, context_id=null, holder_type=\"user\", holder_id=1)"
    );
    Ok(())
}

#[laravel::test(app = common::redacting)]
async fn redacted_traces_keep_only_the_step_names(app: Application) -> laravel::Result<()> {
    let (taylor, ..) = fixtures().await?;
    let editor = Role::find_or_create("editor", Place::Global).await?;
    editor.give_permission_to("posts.edit", None).await?;
    let pbac = app.resolve::<Pbac>().await;

    let denied = pbac
        .inspect(&taylor, "posts.edit", None)
        .await?
        .expect("managed");
    assert_eq!(
        denied.trace().formatted(),
        "role_permission_query → no_matching_role_permission"
    );

    taylor.assign_role(&editor, Place::Global).await?;
    let allowed = pbac
        .inspect(&taylor, "posts.edit", None)
        .await?
        .expect("managed");
    assert_eq!(
        allowed.trace().formatted(),
        "role_permission_grant → role_permission_query → role_permission_allowed"
    );
    Ok(())
}

#[laravel::test]
async fn an_invalid_table_name_stops_the_application_from_booting() {
    let error = common::changing(common::unmigrated(), |config| {
        config.tables.roles = "roles; DROP TABLE users".to_owned()
    })
    .create()
    .boot()
    .await
    .expect_err("booting should fail")
    .to_string();
    assert!(
        error.contains("PbacConfig::tables.roles is invalid"),
        "{error}"
    );
}

#[laravel::test]
async fn two_tables_with_one_name_stop_the_application_from_booting() {
    for change in [
        (|config| config.tables.permissions = "roles".to_owned()) as fn(&mut PbacConfig),
        |config| config.tables.policies = "permissions".to_owned(),
        |config| config.tables.assignment_locks = "policy_has_permissions".to_owned(),
    ] {
        let error = common::changing(common::unmigrated(), change)
            .create()
            .boot()
            .await
            .expect_err("booting should fail")
            .to_string();
        assert!(
            error.contains("every table needs a name of its own"),
            "{error}"
        );
    }
}

#[laravel::test]
async fn an_organisation_column_named_like_a_legacy_roles_column_stops_booting() {
    let error = common::changing(common::unmigrated(), |config| {
        config.upgrade.organisation_column = "NAME".to_owned()
    })
    .create()
    .boot()
    .await
    .expect_err("booting should fail")
    .to_string();
    assert!(
        error.contains("PbacConfig::upgrade.organisation_column is invalid"),
        "{error}"
    );
}

#[test]
fn the_defaults_match_the_documented_ones() {
    let config = PbacConfig::default();
    assert!(config.manage_existing_permissions_only);
    assert_eq!(config.redact_traces, None);
    assert_eq!(config.default_morph, "user");
    assert_eq!(config.tables.roles, "roles");
    assert_eq!(config.tables.assignment_locks, "pbac_assignment_locks");
    assert_eq!(config.tables.policies, "policies");
    assert_eq!(
        config.tables.policy_has_permissions,
        "policy_has_permissions"
    );
    assert_eq!(config.columns.model_morph_key, "model_id");
    assert_eq!(config.upgrade.organisation_morph, None);
    assert_eq!(config.upgrade.organisation_column, "organisation_id");
}
