mod common;

use laravel::db::{self, Value, values};
use laravel::model::model;
use laravel::str::Ulid;
use laravel::testing::prelude::*;
use laravel_pbac::{
    AccessPolicy, Context, HasRoles, KeyType, Pbac, PbacConfig, PbacError, Permission, Place,
    PolicySettings, Role, Target, cached, with_contexts,
};

#[laravel::test(app = common::create)]
async fn a_stored_denial_wins_over_a_cached_global_role(app: Application) -> laravel::Result<()> {
    let (user, _, post, _) = common::fixtures().await?;
    let (team, _, _) = common::contexts().await?;
    let pbac = app.resolve::<Pbac>().await;
    let role = Role::find_or_create("admin", Place::Global).await?;
    role.give_permission_to("posts.edit", None).await?;
    user.assign_role(&role, Place::Global).await?;

    db::table("policies")
        .insert(values! {
            name: "removed-policy", applies_to: "users", all_permissions: true,
            context_type: "organisation", context_id: team.id.to_string(),
        })
        .await?;

    cached(async {
        assert!(
            pbac.allows(&user, "posts.edit", Some(Target::of(&post)))
                .await?
        );
        let target = Target::of(&post).in_contexts([Context::of(&team)]);
        let decision = pbac
            .inspect(&user, "posts.edit", Some(target))
            .await?
            .unwrap();
        assert_eq!(decision.reason(), "pbac.policy_denied");
        assert_eq!(decision.trace().all()[0].context["name"], "removed-policy");
        Ok(())
    })
    .await
}

fn with_policy() -> Application {
    common::configure_with(register_policies).create()
}

fn with_ulid_policy() -> Application {
    common::configure_with(|config| {
        config.keys.primary = KeyType::Ulid;
        register_policies(config);
    })
    .create()
}

fn with_policy_and_conditions() -> Application {
    common::configure_with(|config| {
        common::register_permission_conditions(config);
        config
            .policies
            .insert("sealed".to_owned(), AccessPolicy::new(|_| Ok(Some(false))));
    })
    .create()
}

#[laravel::test(app = with_policy_and_conditions)]
async fn policy_denials_take_precedence_over_conditional_role_grants(
    app: Application,
) -> laravel::Result<()> {
    let (author, other, mut post, _) = common::fixtures().await?;
    let (organisation, _, team) = common::contexts().await?;
    let pbac = app.resolve::<Pbac>().await;
    let ability = "posts.update";
    let role = Role::find_or_create("author", Place::Global).await?;
    role.give_permission_to_with_condition(ability, None, "owns-post")
        .await?;
    author.assign_role(&role, Place::Global).await?;
    pbac.policies()
        .save(
            PolicySettings {
                name: "sealed",
                applies_to: "users",
                all_permissions: true,
                permissions: &[],
                context: Some(Context::of(&organisation)),
            },
            None,
        )
        .await?;

    cached(with_contexts([&team], async {
        let target = Target::of(&post);
        let grant = pbac
            .inspect(&author, ability, Some(target.clone()))
            .await?
            .expect("managed permission");
        assert_eq!(grant.reason(), "pbac.role_permission_allowed");
        assert_eq!(grant.trace().visible()[0].context["condition"], "owns-post");

        let denied_target = target.in_contexts([Context::of(&team), Context::of(&organisation)]);
        let denial = pbac
            .inspect(&author, ability, Some(denied_target))
            .await?
            .expect("managed permission");
        assert_eq!(denial.reason(), "pbac.policy_denied");

        post.user_id = other.id;
        let decision = pbac
            .inspect(&author, ability, Some(Target::of(&post)))
            .await?
            .expect("managed permission");
        assert_eq!(decision.reason(), "pbac.no_matching_role_permission");
        Ok(())
    }))
    .await
}

fn with_policy_and_holders() -> Application {
    common::configure_with(|config| {
        config.holder_models.register::<common::Organisation>(None);
        config
            .policies
            .insert("sealed".to_owned(), AccessPolicy::new(|_| Ok(Some(false))));
    })
    .create()
}

#[laravel::test(app = with_policy_and_holders)]
async fn policy_denials_take_precedence_and_inherited_grants_stay_live(
    app: Application,
) -> laravel::Result<()> {
    let (user, _, post, _) = common::fixtures().await?;
    let (team, project, _) = common::contexts().await?;
    let pbac = app.resolve::<Pbac>().await;
    let member = Role::find_or_create("member", Place::of(&team)).await?;
    user.assign_role(&member, Place::of(&team)).await?;
    let editor = Role::find_or_create("editor", Place::of(&project)).await?;
    editor.give_permission_to("posts.edit", None).await?;
    team.assign_role(&editor, Place::of(&project)).await?;
    pbac.policies()
        .save(
            PolicySettings {
                name: "sealed",
                applies_to: "users",
                all_permissions: true,
                permissions: &[],
                context: Some(Context::of(&team)),
            },
            None,
        )
        .await?;

    let target = Target::of(&post);
    with_contexts(
        [&project],
        cached(async {
            let grant = pbac
                .inspect(&user, "posts.edit", Some(target.clone()))
                .await?
                .expect("managed permission");
            assert_eq!(grant.reason(), "pbac.role_permission_allowed");
            assert_eq!(grant.trace().visible()[0].context["holder_id"], team.id);

            let denied_target = target
                .clone()
                .in_contexts([Context::of(&project), Context::of(&team)]);
            let denial = pbac
                .inspect(&user, "posts.edit", Some(denied_target))
                .await?
                .expect("managed permission");
            assert_eq!(denial.reason(), "pbac.policy_denied");

            common::statement("DELETE FROM organisations WHERE id = 1").await?;
            let decision = pbac
                .inspect(&user, "posts.edit", Some(target))
                .await?
                .expect("managed permission");
            assert_eq!(decision.reason(), "pbac.no_matching_role_permission");
            Ok(())
        }),
    )
    .await
}

fn register_policies(config: &mut PbacConfig) {
    config.policies.insert(
        "open-post".to_owned(),
        AccessPolicy::new(|check| {
            let owner = check.target.and_then(|record| record.attribute("user_id"));
            Ok(Some(owner != Some(&Value::BigInteger(Some(0)))))
        }),
    );
    config.policies.insert(
        "error".to_owned(),
        AccessPolicy::new(|_| Err(PbacError::NoActiveContext.into())),
    );
    config.policies.insert(
        "panic".to_owned(),
        AccessPolicy::new(|_| panic!("test policy failed")),
    );
}

#[laravel::test(app = with_policy)]
async fn entries_are_remembered_but_the_policy_reads_current_attributes(
    app: Application,
) -> laravel::Result<()> {
    let (user, _, post, _) = common::fixtures().await?;
    Permission::find_or_create("posts.edit").await?;
    let pbac = app.resolve::<Pbac>().await;
    db::table("policies")
        .insert(values! {
            name: "open-post", applies_to: "users", all_permissions: true,
        })
        .await?;

    cached(async {
        let target = Target::of(&post);
        assert!(
            pbac.allows(&user, "posts.edit", Some(target.clone()))
                .await?
        );
        db::table("policies")
            .insert(values! {
                name: "not-registered", applies_to: "users", all_permissions: true,
            })
            .await?;
        assert!(pbac.allows(&user, "posts.edit", Some(target)).await?);

        let mut archived = post.clone();
        archived.user_id = 0;
        let decision = pbac
            .inspect(&user, "posts.edit", Some(Target::of(&archived)))
            .await?
            .unwrap();
        assert_eq!(decision.reason(), "pbac.policy_denied");
        assert_eq!(decision.trace().all()[0].context["name"], "open-post");
        Ok::<_, laravel::Error>(())
    })
    .await?;
    assert!(
        !pbac
            .allows(&user, "posts.edit", Some(Target::of(&post)))
            .await?
    );
    Ok(())
}

#[laravel::test(app = common::create)]
async fn console_manages_entries_with_missing_code(app: Application) -> laravel::Result<()> {
    let (user, ..) = common::fixtures().await?;
    Permission::find_or_create("posts.edit").await?;
    let pbac = app.resolve::<Pbac>().await;
    db::table("policies")
        .insert(values! {
            name: "removed-policy", applies_to: "users", all_permissions: true,
        })
        .await?;

    app.command("pbac:policy")
        .await
        .assert_successful()
        .assert_output_contains("removed-policy")
        .assert_output_contains("users");
    app.command("pbac:policy --enable=1 --disable=1")
        .await
        .assert_failed();
    app.command("pbac:policy --disable=bad")
        .await
        .assert_failed();
    app.command("pbac:policy --disable=999")
        .await
        .assert_failed();
    assert_eq!(
        pbac.inspect(&user, "posts.edit", None)
            .await?
            .unwrap()
            .reason(),
        "pbac.policy_denied"
    );

    app.command("pbac:policy --disable=1")
        .await
        .assert_successful();
    assert_eq!(
        pbac.inspect(&user, "posts.edit", None)
            .await?
            .unwrap()
            .reason(),
        "pbac.no_matching_role_permission"
    );
    app.command("pbac:policy --enable=1")
        .await
        .assert_successful();

    app.command("pbac:policy --delete=1 --no-interaction")
        .await
        .assert_failed()
        .assert_error_output_contains("Deletion requires confirmation or --force");
    app.command("pbac:policy --delete=1")
        .expects_confirmation("Delete policy entry [1]?", false)
        .await
        .assert_failed();
    app.command("pbac:policy --delete=1 --force")
        .await
        .assert_successful();
    app.command("pbac:policy --enable=1").await.assert_failed();
    Ok(())
}

#[laravel::test(app = with_policy)]
async fn replacing_a_disabled_entry_is_atomic_and_keeps_it_disabled(
    app: Application,
) -> laravel::Result<()> {
    let (user, ..) = common::fixtures().await?;
    let pbac = app.resolve::<Pbac>().await;
    Permission::find_or_create("posts.read").await?;
    Permission::find_or_create("posts.edit").await?;
    let settings = |permissions| PolicySettings {
        name: "open-post",
        applies_to: "users",
        all_permissions: false,
        permissions,
        context: None,
    };
    let store = pbac.policies();
    let id = store.save(settings(&["posts.read"]), None).await?;

    cached(async {
        assert!(pbac.allows(&user, "posts.read", None).await?);
        store.set_enabled(&id, false).await?;
        assert!(!pbac.allows(&user, "posts.read", None).await?);

        let failed = store
            .save(settings(&["posts.edit", "unknown"]), Some(&id))
            .await;
        assert!(
            failed
                .expect_err("unknown permission")
                .is::<laravel_pbac::PbacError>()
        );
        store.set_enabled(&id, true).await?;
        assert!(pbac.allows(&user, "posts.read", None).await?);
        assert!(!pbac.allows(&user, "posts.edit", None).await?);

        store.set_enabled(&id, false).await?;
        store
            .save(settings(&["posts.edit", "posts.edit"]), Some(&id))
            .await?;
        assert!(!store.entries().await?[0].enabled);
        assert!(!pbac.allows(&user, "posts.edit", None).await?);
        store.set_enabled(&id, true).await?;
        assert!(!pbac.allows(&user, "posts.read", None).await?);
        assert!(pbac.allows(&user, "posts.edit", None).await?);

        store.delete(&id).await?;
        assert!(!pbac.allows(&user, "posts.edit", None).await?);
        assert!(store.entries().await?.is_empty());
        Ok(())
    })
    .await
}

#[laravel::test(app = with_policy)]
async fn entries_from_a_rolled_back_transaction_are_never_remembered(
    app: Application,
) -> laravel::Result<()> {
    let pbac = app.resolve::<Pbac>().await;
    let store = pbac.policies();
    Permission::find_or_create("posts.read").await?;
    cached(async {
        assert!(!pbac.allows_guest("posts.read", None).await?);
        let rolled_back = db::transaction(async |_| {
            db::table("policies")
                .insert(values! {
                    name: "open-post", applies_to: "guests", all_permissions: true,
                })
                .await?;
            assert!(pbac.allows_guest("posts.read", None).await?);
            Err::<(), _>(PbacError::NoActiveContext.into())
        })
        .await;
        assert!(
            rolled_back
                .expect_err("intentional rollback")
                .is::<PbacError>()
        );
        assert!(store.entries().await?.is_empty());
        assert!(!pbac.allows_guest("posts.read", None).await?);
        Ok(())
    })
    .await
}

#[laravel::test(app = with_policy)]
async fn a_request_caches_entries_and_permissions_for_each_connection(
    app: Application,
) -> laravel::Result<()> {
    let pbac = app.resolve::<Pbac>().await;
    let connection = db::default_connection()?;
    db::manager().add_connection("secondary", connection.configuration().clone());
    app.command("migrate --database=secondary")
        .await
        .assert_successful();
    Permission::find_or_create("posts.read").await?;
    pbac.policies()
        .save(
            PolicySettings {
                name: "open-post",
                applies_to: "all",
                all_permissions: true,
                permissions: &[],
                context: None,
            },
            None,
        )
        .await?;

    cached(async {
        assert!(pbac.allows_guest("posts.read", None).await?);
        db::using_connection("secondary", async {
            assert!(pbac.inspect_guest("posts.read", None).await?.is_none());
            Ok::<_, laravel::Error>(())
        })
        .await?;
        assert!(pbac.allows_guest("posts.read", None).await?);
        Ok(())
    })
    .await
}

#[laravel::test(app = with_policy)]
async fn policy_failures_deny_and_a_failed_entry_load_is_retried(
    app: Application,
) -> laravel::Result<()> {
    let pbac = app.resolve::<Pbac>().await;
    let store = pbac.policies();
    Permission::find_or_create("posts.read").await?;
    store
        .save(
            PolicySettings {
                name: "open-post",
                applies_to: "all",
                all_permissions: true,
                permissions: &[],
                context: None,
            },
            None,
        )
        .await?;

    for name in ["error", "panic"] {
        let id = store
            .save(
                PolicySettings {
                    name,
                    applies_to: "all",
                    all_permissions: true,
                    permissions: &[],
                    context: None,
                },
                None,
            )
            .await?;
        for ability in ["posts.read", "unknown"] {
            let decision = pbac.inspect_guest(ability, None).await?.unwrap();
            assert_eq!(decision.reason(), "pbac.policy_denied");
            assert_eq!(decision.trace().all()[0].context["name"], name);
        }
        store.delete(&id).await?;
    }

    common::statement("ALTER TABLE policies RENAME TO hidden_policies").await?;
    cached(async {
        let decision = pbac.inspect_guest("posts.read", None).await?.unwrap();
        assert_eq!(decision.reason(), "pbac.policy_denied");
        assert_eq!(decision.trace().all()[0].step, "policy_load_failed");
        common::statement("ALTER TABLE hidden_policies RENAME TO policies").await?;
        assert!(pbac.allows_guest("posts.read", None).await?);
        Ok(())
    })
    .await
}

fn with_uuid_policies() -> Application {
    common::configure_with(|config| {
        register_policies(config);
        config.tables.policies = "acl_policies".to_owned();
        config.tables.policy_has_permissions = "acl_links".to_owned();
        config.columns.permission_pivot_key = "policy_id".to_owned();
        config.keys.primary = KeyType::Uuid;
        config.redact_traces = Some(true);
    })
    .create()
}

#[laravel::test(app = with_uuid_policies)]
async fn policies_use_configured_keys_and_columns_and_redact_the_trace(
    app: Application,
) -> laravel::Result<()> {
    let pbac = app.resolve::<Pbac>().await;
    Permission::find_or_create("posts.read").await?;
    let id = pbac
        .policies()
        .save(
            PolicySettings {
                name: "open-post",
                applies_to: "guests",
                all_permissions: false,
                permissions: &["posts.read"],
                context: None,
            },
            None,
        )
        .await?;
    let decision = pbac.inspect_guest("posts.read", None).await?.unwrap();
    assert_eq!(decision.reason(), "pbac.policy_allowed");
    assert_eq!(decision.trace().visible()[0].step, "policy_allowed");
    assert!(decision.trace().visible()[0].context.is_empty());
    app.command(&format!("pbac:policy --disable={id}"))
        .await
        .assert_successful();
    assert!(!pbac.allows_guest("posts.read", None).await?);
    Ok(())
}

#[laravel::test(app = with_policy)]
async fn a_guest_allowance_requires_a_known_permission_and_an_eligible_context(
    app: Application,
) -> laravel::Result<()> {
    let (user, ..) = common::fixtures().await?;
    let (acme, globex, _) = common::contexts().await?;
    let pbac = app.resolve::<Pbac>().await;
    Permission::find_or_create("teams.read").await?;
    pbac.policies()
        .save(
            PolicySettings {
                name: "open-post",
                applies_to: "guests",
                all_permissions: true,
                permissions: &[],
                context: Some(Context::of(&acme)),
            },
            None,
        )
        .await?;

    assert!(
        !pbac
            .allows_guest("teams.read", Some(Target::of(&acme)))
            .await?
    );
    with_contexts([&acme], async {
        assert!(
            pbac.allows_guest("teams.read", Some(Target::of(&acme)))
                .await?
        );
        assert!(
            !pbac
                .allows_guest("teams.read", Some(Target::of(&globex)))
                .await?
        );
        let owned = Target::of(&globex).in_contexts([Context::of(&acme)]);
        assert!(pbac.allows_guest("teams.read", Some(owned.clone())).await?);
        assert!(!pbac.allows(&user, "teams.read", Some(owned)).await?);
        assert!(
            pbac.inspect_guest("unknown", Some(Target::of(&acme)))
                .await?
                .is_none()
        );
        Ok(())
    })
    .await
}

#[laravel::test(app = with_ulid_policy)]
async fn entries_keep_the_stored_spelling_of_a_ulid(app: Application) -> laravel::Result<()> {
    let pbac = app.resolve::<Pbac>().await;
    let store = pbac.policies();
    let settings = || PolicySettings {
        name: "open-post",
        applies_to: "users",
        all_permissions: true,
        permissions: &[],
        context: None,
    };
    let created = store.save(settings(), None).await?.to_string();
    assert_eq!(created, created.to_lowercase());

    // Releases before laravel-rust 0.4 stored new keys in uppercase.
    let older = "01JZ8Q4T5V6W7X8Y9Z0A1B2C3D";
    db::table("policies")
        .insert(values! {
            id: older, name: "open-post", applies_to: "users", all_permissions: true,
        })
        .await?;

    for id in [older, created.as_str()] {
        app.command(&format!("pbac:policy --disable={id}"))
            .await
            .assert_successful();
        store.save(settings(), Some(&id.into())).await?;
        app.command(&format!("pbac:policy --delete={id} --force"))
            .await
            .assert_successful();
    }
    assert!(store.entries().await?.is_empty());
    Ok(())
}

#[model]
struct Workspace {
    id: Ulid,
    name: String,
}

fn with_opening_and_sealing_policies() -> Application {
    common::configure_with(|config| {
        for (name, allow) in [("open", true), ("sealed", false)] {
            config
                .policies
                .insert(name.to_owned(), AccessPolicy::new(move |_| Ok(Some(allow))));
        }
    })
    .create()
}

#[laravel::test(app = with_opening_and_sealing_policies)]
async fn a_ulid_context_in_another_spelling_can_deny_but_not_allow(
    app: Application,
) -> laravel::Result<()> {
    let (user, _, post, _) = common::fixtures().await?;
    common::statement("CREATE TABLE workspaces (id TEXT PRIMARY KEY, name TEXT NOT NULL)").await?;
    let older = "01JZ8Q4T5V6W7X8Y9Z0A1B2C3D";
    let workspace = Workspace::create()
        .id(older.parse::<Ulid>()?)
        .name("Acme".to_owned())
        .await?;
    let other = Workspace::create()
        .id("01JZ8Q4T5V6W7X8Y9Z0A1B2C3E".parse::<Ulid>()?)
        .name("Globex".to_owned())
        .await?;
    let pbac = app.resolve::<Pbac>().await;
    let viewer = Role::find_or_create("viewer", Place::Global).await?;
    viewer.give_permission_to("posts.view", None).await?;
    Permission::find_or_create("posts.edit").await?;
    user.assign_role(&viewer, Place::Global).await?;
    let entry = |name: &'static str, id: &str| {
        db::table("policies").insert(values! {
            name: name, applies_to: "users", all_permissions: true,
            context_type: "workspace", context_id: id.to_owned(),
        })
    };
    entry("open", older).await?;

    let inspect = async |ability: &str, target: Option<Target>| {
        let decision = pbac.inspect(&user, ability, target).await?;
        Ok::<_, laravel::Error>(decision.expect("a managed ability").reason().to_owned())
    };
    assert_eq!(
        with_contexts([&workspace], inspect("posts.edit", None)).await?,
        "pbac.no_matching_role_permission",
        "another spelling must not allow"
    );
    entry("sealed", older).await?;

    let in_context = |workspace| Some(Target::of(&post).in_contexts([Context::of(workspace)]));
    let denied = "pbac.policy_denied";
    assert_eq!(
        with_contexts([&workspace], inspect("posts.view", None)).await?,
        denied
    );
    assert_eq!(inspect("posts.view", in_context(&workspace)).await?, denied);
    assert_eq!(
        inspect("posts.view", Some(Target::of(&workspace))).await?,
        denied
    );

    let allowed = "pbac.role_permission_allowed";
    assert_eq!(
        with_contexts([&other], inspect("posts.view", None)).await?,
        allowed
    );
    assert_eq!(inspect("posts.view", in_context(&other)).await?, allowed);

    // Only a ULID has two spellings. Other text keys compare exactly.
    db::table("policies").delete().await?;
    entry("sealed", "ACME").await?;
    let named = |id: &str| Some(Target::new("workspace", id));
    assert_eq!(inspect("posts.view", named("acme")).await?, allowed);
    assert_eq!(inspect("posts.view", named("ACME")).await?, denied);

    db::table("policies").delete().await?;
    entry("open", &older.to_lowercase()).await?;
    assert_eq!(
        with_contexts([&workspace], inspect("posts.edit", None)).await?,
        "pbac.policy_allowed",
        "the converted entry allows again"
    );
    Ok(())
}
