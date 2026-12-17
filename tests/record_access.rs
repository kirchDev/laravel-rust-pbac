mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use laravel::db::{self, col, values};
use laravel::testing::prelude::*;
use laravel_pbac::{
    ActorSnapshot, Context, Decision, HasPbacActor, HasRoles, Pbac, Place, PolicySettings, Role,
    RoleAssignment, Target, active_contexts, cached, with_contexts,
};

use common::{User, contexts, fixtures, statement};

fn outcomes(decisions: &[Option<Decision>]) -> Vec<Option<bool>> {
    decisions
        .iter()
        .map(|decision| decision.as_ref().map(Decision::allowed))
        .collect()
}

#[laravel::test(app = common::with_record_access)]
async fn discovery_keeps_target_scopes_and_only_counts_live_inherited_roles(
    app: Application,
) -> laravel::Result<()> {
    let (reader, _, post, _) = fixtures().await?;
    let (holder, other, _) = contexts().await?;
    let pbac = app.resolve::<Pbac>().await;
    let first = Place::of(&holder);
    let second = Place::of(&other);
    let member = Role::find_or_create("member", first.clone()).await?;
    let lead = Role::find_or_create("lead", first.clone()).await?;
    reader.assign_role(&member, first.clone()).await?;

    let scoped = Role::find_or_create("reader", second.clone()).await?;
    scoped
        .give_permission_to("posts.view", Some(&Target::of(&post)))
        .await?;
    holder
        .assign_role(RoleAssignment::only_for(&scoped, &member), second.clone())
        .await?;

    let restricted = Role::find_or_create("lead", second.clone()).await?;
    restricted.give_permission_to("posts.view", None).await?;
    holder
        .assign_role(RoleAssignment::only_for(&restricted, &lead), second)
        .await?;

    let own = Role::find_or_create("reader", first.clone()).await?;
    own.give_permission_to("posts.view", None).await?;
    reader.assign_role(&own, first).await?;
    let global = Role::find_or_create("targeted", Place::Global).await?;
    global
        .give_permission_to("posts.view", Some(&Target::of(&post)))
        .await?;
    reader.assign_role(&global, Place::Global).await?;

    with_contexts([&holder], async {
        let coverage = pbac
            .permission_candidates(Some(&reader), "posts.view", "organisation")
            .await?;
        assert!(coverage.managed);
        assert!(!coverage.global);
        assert!(!coverage.requires_inspection);
        assert_eq!(coverage.contexts, [Context::of(&holder)]);
        assert_eq!(coverage.targets.len(), 2);
        assert_eq!(coverage.targets[0].target, Context::of(&post));
        assert_eq!(coverage.targets[0].context, None);
        assert_eq!(coverage.targets[1].context, Some(Context::of(&other)));
        assert_eq!(
            pbac.role_contexts(&reader, "organisation").await?,
            [Context::of(&holder), Context::of(&other)]
        );
        assert_eq!(active_contexts(), [Context::of(&holder)]);
        Ok(())
    })
    .await?;

    let mut unregistered = pbac.config().clone();
    unregistered.holder_models = Default::default();
    let direct = Pbac::new(unregistered, false);
    assert_eq!(
        direct.role_contexts(&reader, "organisation").await?,
        [Context::of(&holder)]
    );
    assert_eq!(
        direct
            .permission_candidates(Some(&reader), "posts.view", "organisation")
            .await?
            .targets
            .len(),
        1
    );

    db::table("organisations")
        .filter(col("id").eq(holder.id))
        .delete()
        .await?;
    assert_eq!(
        pbac.role_contexts(&reader, "organisation").await?,
        [Context::of(&holder)]
    );
    assert_eq!(
        pbac.permission_candidates(Some(&reader), "posts.view", "organisation")
            .await?
            .targets
            .len(),
        1
    );

    pbac.policies()
        .save(
            PolicySettings {
                name: "deny-abigail",
                applies_to: "all",
                all_permissions: true,
                permissions: &[],
                context: Some(Context::of(&other)),
            },
            None,
        )
        .await?;
    let covered = pbac
        .permission_candidates(Some(&reader), "posts.view", "organisation")
        .await?;
    assert_eq!(
        covered.contexts,
        [Context::of(&holder), Context::of(&other)]
    );
    assert!(covered.requires_inspection);
    assert_eq!(
        pbac.permission_candidates_guest("posts.view", "organisation")
            .await?
            .contexts,
        [Context::of(&other)]
    );
    let native = pbac
        .permission_candidates(Some(&reader), "native", "organisation")
        .await?;
    assert!(!native.managed && native.requires_inspection);
    Ok(())
}

#[laravel::test(app = common::with_record_access)]
async fn batch_reads_once_and_uses_each_record_for_permissions_and_policies(
    app: Application,
) -> laravel::Result<()> {
    let (reader, other, post, outside) = fixtures().await?;
    let (holder, scope, team) = contexts().await?;
    let pbac = app.resolve::<Pbac>().await;
    let member = Role::find_or_create("member", Place::of(&holder)).await?;
    reader.assign_role(&member, Place::of(&holder)).await?;
    let editor = Role::find_or_create("editor", Place::of(&scope)).await?;
    editor
        .give_permission_to_with_condition("posts.update", None, "owns-post")
        .await?;
    holder.assign_role(&editor, Place::of(&scope)).await?;
    let mut different_copy = post.clone();
    different_copy.user_id = other.id;
    let records = [
        Target::draft(&post),
        Target::of(&post),
        Target::of(&different_copy),
        Target::of(&outside).in_contexts(Vec::<Context>::new()),
        Target::of(&post).with_contexts_from(|| Ok([None, Some(Context::of(&scope))])),
    ];

    with_contexts(
        [
            laravel_pbac::ActiveContext::of(&scope),
            laravel_pbac::ActiveContext::of(&team),
        ],
        async {
            let expected = [Some(true), Some(true), Some(false), Some(false), Some(true)];
            let query_count = Arc::new(AtomicUsize::new(0));
            let count = Arc::clone(&query_count);
            db::listen(move |info| {
                if info.read {
                    count.fetch_add(1, Ordering::Relaxed);
                }
            });
            let decisions = db::transaction(async |_| {
                pbac.inspect_many(&reader, "posts.update", records.clone())
                    .await
            })
            .await?;
            assert_eq!(outcomes(&decisions), expected);
            assert_eq!(
                query_count.load(Ordering::Relaxed),
                4,
                "permission, policies, grants, holders"
            );
            for (target, expected) in records.into_iter().zip(expected) {
                assert_eq!(
                    pbac.inspect(&reader, "posts.update", Some(target))
                        .await?
                        .map(|decision| decision.allowed()),
                    expected
                );
            }
            Ok(())
        },
    )
    .await?;

    pbac.policies()
        .save(
            PolicySettings {
                name: "deny-abigail",
                applies_to: "users",
                all_permissions: true,
                permissions: &[],
                context: None,
            },
            None,
        )
        .await?;
    let decisions = pbac
        .inspect_many(
            &reader,
            "native",
            [Target::of(&different_copy), Target::of(&post)],
        )
        .await?;
    assert_eq!(
        decisions[0].as_ref().map(Decision::reason),
        Some("pbac.policy_denied")
    );
    assert!(decisions[1].is_none());
    assert!(pbac.inspect_many_guest("native", []).await?.is_empty());
    Ok(())
}

fn unavailable_context() -> laravel::Result<[Context; 0]> {
    Err(std::io::Error::other("ownership is unavailable").into())
}

#[laravel::test(app = common::with_record_access)]
async fn context_records_and_failed_resolution_keep_their_own_scope(
    app: Application,
) -> laravel::Result<()> {
    let (reader, _, post, _) = fixtures().await?;
    let (first, second, _) = contexts().await?;
    let pbac = app.resolve::<Pbac>().await;
    let editor = Role::find_or_create("editor", Place::of(&first)).await?;
    editor.give_permission_to("posts.edit", None).await?;
    reader.assign_role(&editor, Place::of(&first)).await?;

    let unavailable = Target::of(&post).with_contexts_from(unavailable_context);
    assert!(
        pbac.inspect(&reader, "native", Some(unavailable.clone()))
            .await?
            .is_none()
    );
    let own = Target::of(&first);
    let another = Target::of(&second);
    let explicit = another.clone().in_contexts([&first]);
    with_contexts(
        [&first],
        cached(async {
            assert!(
                pbac.allows(&reader, "posts.edit", Some(own.clone()))
                    .await?
            );
            assert!(
                pbac.allows(&reader, "posts.edit", Some(Target::of(&post)))
                    .await?
            );
            let decisions = pbac
                .inspect_many(
                    &reader,
                    "posts.edit",
                    [own, another, explicit, unavailable.clone()],
                )
                .await?;
            assert_eq!(
                outcomes(&decisions),
                [Some(true), Some(false), Some(true), Some(false)]
            );
            assert_eq!(
                decisions[3].as_ref().map(Decision::reason),
                Some("pbac.context_resolution_failed")
            );
            assert_eq!(
                pbac.inspect(&reader, "posts.edit", Some(unavailable))
                    .await?
                    .as_ref()
                    .map(Decision::reason),
                Some("pbac.context_resolution_failed")
            );
            assert!(
                pbac.allows(&reader, "posts.edit", Some(Target::of(&post)))
                    .await?
            );
            Ok(())
        }),
    )
    .await
}

#[laravel::test(app = common::create)]
async fn draft_and_invalid_targets_never_match_specific_grants(
    app: Application,
) -> laravel::Result<()> {
    let (reader, _, post, _) = fixtures().await?;
    let pbac = app.resolve::<Pbac>().await;
    let role = Role::find_or_create("reader", Place::Global).await?;
    role.give_permission_to("specific", Some(&Target::of(&post)))
        .await?;
    role.give_permission_to("broad", None).await?;
    reader.assign_role(&role, Place::Global).await?;
    let targets = [
        Target::of(&post),
        Target::draft(&post),
        Target::new("post", format!("0{}", post.id)),
        Target::new("post", format!("{}extra", post.id)),
        Target::new("post", "9223372036854775808"),
        Target::new("post", ""),
    ];
    cached(async {
        let decisions = pbac
            .inspect_many(&reader, "specific", targets.clone())
            .await?;
        assert_eq!(
            outcomes(&decisions),
            [
                Some(true),
                Some(false),
                Some(false),
                Some(false),
                Some(false),
                Some(false)
            ]
        );
        for (target, expected) in targets.into_iter().zip(outcomes(&decisions)) {
            assert_eq!(
                pbac.inspect(&reader, "specific", Some(target.clone()))
                    .await?
                    .map(|decision| decision.allowed()),
                expected
            );
            assert!(pbac.allows(&reader, "broad", Some(target)).await?);
        }
        Ok(())
    })
    .await
}

#[laravel::test(app = common::create)]
async fn snapshots_keep_actor_and_target_identity_after_model_edits(
    app: Application,
) -> laravel::Result<()> {
    let (mut reader, another, mut post, other_post) = fixtures().await?;
    let pbac = app.resolve::<Pbac>().await;
    let role = Role::find_or_create("reader", Place::Global).await?;
    role.give_permission_to("read", Some(&Target::of(&post)))
        .await?;
    reader.assign_role(&role, Place::Global).await?;
    let actor = ActorSnapshot::of(&reader);
    let target = Target::of(&post);

    reader.id = another.id;
    post.id = other_post.id;
    assert!(!pbac.allows(&reader, "read", Some(target.clone())).await?);
    assert_eq!(
        outcomes(
            &pbac
                .inspect_many_snapshot(&actor, "read", [target.clone(), Target::of(&post)])
                .await?
        ),
        [Some(true), Some(false)]
    );
    assert!(
        pbac.inspect_snapshot(&actor, "read", Some(target))
            .await?
            .is_some_and(|decision| decision.allowed())
    );
    Ok(())
}

impl HasPbacActor for User {
    type Actor = User;

    async fn pbac_actor(&self) -> laravel::Result<User> {
        let id = self
            .name
            .parse::<i64>()
            .map_err(|_| std::io::Error::other("no mapped identity"))?;
        User::query()
            .find(id)
            .await?
            .ok_or_else(|| std::io::Error::other("missing actor").into())
    }
}

#[laravel::test(app = common::with_record_access)]
async fn login_mapping_covers_batches_and_discovery_and_is_retried(
    app: Application,
) -> laravel::Result<()> {
    let (reader, mut login, post, _) = fixtures().await?;
    let (_, scope, _) = contexts().await?;
    let pbac = app.resolve::<Pbac>().await;
    let role = Role::find_or_create("reader", Place::of(&scope)).await?;
    role.give_permission_to("read", None).await?;
    reader.assign_role(&role, Place::of(&scope)).await?;
    let login_role = Role::find_or_create("login", Place::Global).await?;
    login_role.give_permission_to("login.use", None).await?;
    login.assign_role(&login_role, Place::Global).await?;

    assert_eq!(
        pbac.inspect_login(&login, "read", None)
            .await?
            .as_ref()
            .map(Decision::reason),
        Some("pbac.actor_resolution_failed")
    );
    assert!(pbac.inspect_login(&login, "native", None).await?.is_none());
    assert!(
        pbac.role_contexts_login(&login, "organisation")
            .await
            .is_err()
    );
    assert!(
        pbac.permission_candidates_login(&login, "read", "organisation")
            .await
            .is_err()
    );

    login.name = reader.id.to_string();
    assert!(pbac.allows(&login, "login.use", None).await?);
    assert!(
        pbac.inspect_login(&login, "login.use", None)
            .await?
            .is_some_and(|decision| decision.denied())
    );
    assert_eq!(login.permission_names().await?, ["login.use"]);
    assert_eq!(
        pbac.role_contexts_login(&login, "organisation").await?,
        [Context::of(&scope)]
    );
    assert_eq!(
        pbac.permission_candidates_login(&login, "read", "organisation")
            .await?
            .contexts,
        [Context::of(&scope)]
    );
    let count = Arc::new(AtomicUsize::new(0));
    let reads = Arc::clone(&count);
    db::listen(move |info| {
        if info.read {
            reads.fetch_add(1, Ordering::Relaxed);
        }
    });
    let target = Target::of(&post);
    let decisions = with_contexts(
        [&scope],
        pbac.inspect_many_login(&login, "read", [target.clone(), target.clone()]),
    )
    .await?;
    assert_eq!(outcomes(&decisions), [Some(true), Some(true)]);
    // The permission, policy and grant reads plus one actor resolution and verification.
    assert_eq!(count.load(Ordering::Relaxed), 5);

    let warning = pbac
        .policies()
        .save(
            PolicySettings {
                name: "deny-abigail",
                applies_to: "users",
                all_permissions: true,
                permissions: &[],
                context: Some(Context::of(&scope)),
            },
            None,
        )
        .await?;
    login.name = "missing".to_owned();
    let matching = target.clone().in_contexts([&scope]);
    let decisions = pbac
        .inspect_many_login(&login, "native", [target, matching])
        .await?;
    assert!(decisions[0].is_none());
    assert_eq!(
        decisions[1].as_ref().map(Decision::reason),
        Some("pbac.actor_resolution_failed")
    );
    pbac.policies().set_enabled(&warning, false).await?;
    Ok(())
}

#[laravel::test(app = common::create)]
async fn malformed_role_and_target_pairs_cannot_grant_or_widen_candidates(
    app: Application,
) -> laravel::Result<()> {
    let (actor, _, post, _) = fixtures().await?;
    let pbac = app.resolve::<Pbac>().await;
    let role = Role::find_or_create("role", Place::Global).await?;
    role.give_permission_to("malformed-scope", None).await?;
    actor.assign_role(&role, Place::Global).await?;
    let normal = Role::find_or_create("normal", Place::Global).await?;
    normal.give_permission_to("malformed-target", None).await?;
    actor.assign_role(&normal, Place::Global).await?;
    statement("PRAGMA ignore_check_constraints = ON").await?;
    db::table("roles")
        .filter(col("id").eq(&role.id))
        .update(values! { context_id: "42" })
        .await?;
    db::table("role_has_permissions")
        .filter(col("role_id").eq(&normal.id))
        .update(values! { target_id: post.id })
        .await?;
    statement("PRAGMA ignore_check_constraints = OFF").await?;

    for ability in ["malformed-scope", "malformed-target"] {
        assert!(
            !pbac
                .allows(&actor, ability, Some(Target::of(&post)))
                .await?
        );
        assert_eq!(
            outcomes(
                &pbac
                    .inspect_many(&actor, ability, [Target::of(&post), Target::draft(&post)])
                    .await?
            ),
            [Some(false), Some(false)]
        );
        let candidates = pbac
            .permission_candidates(Some(&actor), ability, "post")
            .await?;
        assert!(candidates.managed);
        assert!(
            !candidates.global && candidates.contexts.is_empty() && candidates.targets.is_empty()
        );
    }
    assert!(actor.permission_names().await?.is_empty());
    Ok(())
}

#[laravel::test(app = common::create)]
async fn large_active_context_sets_find_the_last_scope_and_deduplicate_names(
    app: Application,
) -> laravel::Result<()> {
    let (actor, _, post, _) = fixtures().await?;
    let (scope, _, _) = contexts().await?;
    let pbac = app.resolve::<Pbac>().await;
    let active = (1000..2150)
        .map(|id| {
            let mut context = scope.clone();
            context.id = id;
            context
        })
        .collect::<Vec<_>>();
    let last = Place::of(active.last().expect("context"));
    let reader = Role::find_or_create("reader", last.clone()).await?;
    reader.give_permission_to("read", None).await?;
    actor.assign_role(&reader, last).await?;
    let global = Role::find_or_create("reader", Place::Global).await?;
    global.give_permission_to("read", None).await?;
    global.give_permission_to("z-last", None).await?;
    actor.assign_role(&global, Place::Global).await?;
    with_contexts(active.iter(), async {
        assert_eq!(actor.permission_names().await?, ["read", "z-last"]);
        let chosen = Target::of(&post).in_contexts([active.last().expect("context")]);
        let decision = pbac
            .inspect(&actor, "read", Some(chosen.clone()))
            .await?
            .expect("managed");
        assert_eq!(decision.trace().all()[0].context["context_id"], "2149");
        let denied = Target::of(&post).in_contexts([&scope]);
        let results = pbac.inspect_many(&actor, "read", [chosen, denied]).await?;
        assert_eq!(
            results[0].as_ref().expect("scoped").trace().all()[0].context["context_id"],
            "2149"
        );
        assert_eq!(
            results[1].as_ref().expect("global").trace().all()[0].context["context_id"],
            serde_json::Value::Null
        );
        Ok(())
    })
    .await
}

#[laravel::test(app = common::with_record_access)]
async fn differently_spelled_names_defer_and_cannot_replace_policy_links(
    app: Application,
) -> laravel::Result<()> {
    let (reader, other, mut post, _) = fixtures().await?;
    let role = Role::find_or_create("reader", Place::Global).await?;
    role.give_permission_to("Read", None).await?;
    reader.assign_role(&role, Place::Global).await?;
    statement("CREATE VIEW collated_permissions AS SELECT id, name COLLATE NOCASE AS name FROM permissions").await?;
    let configured = app.resolve::<Pbac>().await;
    let mut config = configured.config().clone();
    config.tables.permissions = "collated_permissions".to_owned();
    let pbac = Pbac::new(config, false);
    let save = |permissions| PolicySettings {
        name: "deny-abigail",
        applies_to: "users",
        all_permissions: false,
        permissions,
        context: None,
    };
    let id = pbac.policies().save(save(&["Read"]), None).await?;
    assert!(
        pbac.policies()
            .save(save(&["read"]), Some(&id))
            .await
            .is_err()
    );
    assert!(pbac.policies().save(save(&["read"]), None).await.is_err());
    assert_eq!(pbac.policies().entries().await?.len(), 1);
    post.user_id = other.id;
    let target = Target::of(&post);
    let decisions = pbac.inspect_many(&reader, "Read", [target.clone()]).await?;
    assert_eq!(
        decisions[0].as_ref().map(Decision::reason),
        Some("pbac.policy_denied")
    );
    cached(async {
        assert!(
            pbac.inspect(&reader, "read", Some(target.clone()))
                .await?
                .is_none()
        );
        assert!(
            pbac.inspect(&reader, "Read ", Some(target))
                .await?
                .is_none()
        );
        assert_eq!(reader.permission_names().await?, ["Read"]);
        Ok(())
    })
    .await
}

#[laravel::test(app = common::with_runtime_replica)]
async fn authorization_reads_writer_for_permissions_roles_and_batches(
    app: Application,
) -> laravel::Result<()> {
    app.command("migrate").await.assert_successful();
    let (reader, _, post, _) = fixtures().await?;
    let role = Role::find_or_create("reader", Place::Global).await?;
    role.give_permission_to("read", None).await?;
    reader.assign_role(&role, Place::Global).await?;
    let pbac = app.resolve::<Pbac>().await;
    assert!(pbac.allows(&reader, "read", None).await?);
    assert_eq!(
        outcomes(
            &pbac
                .inspect_many(&reader, "read", [Target::of(&post)])
                .await?
        ),
        [Some(true)]
    );
    assert_eq!(reader.permission_names().await?, ["read"]);
    Ok(())
}

#[laravel::test(app = common::with_named_runtime)]
async fn named_storage_keeps_foreign_actors_out_and_rollbacks_out_of_the_cache(
    app: Application,
) -> laravel::Result<()> {
    app.command("migrate --database=access")
        .await
        .assert_successful();
    let access = db::connection("access")?;
    assert!(access.schema().has_table("roles").await?);
    assert!(
        !db::default_connection()?
            .schema()
            .has_table("roles")
            .await?
    );

    let (foreign, _, record, _) = fixtures().await?;
    access
        .query("CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL)")
        .statement()
        .await?;
    let actor = db::using_connection("access", async {
        User::create()
            .id(foreign.id)
            .name("Named actor".to_owned())
            .await
    })
    .await?;
    let scope = Place::of(&record);
    let role = Role::find_or_create("reader", scope.clone()).await?;
    role.give_permission_to("read", Some(&Target::of(&record)))
        .await?;
    let pbac = app.resolve::<Pbac>().await;
    let check = || pbac.inspect(&actor, "read", Some(Target::of(&record)));

    with_contexts(
        [&record],
        cached(async {
            assert!(check().await?.is_some_and(|decision| decision.denied()));
            let rollback: laravel::Result<()> =
                access
                    .transaction(async |_| {
                        access.table("model_has_roles")
                .insert(values! { role_id: &role.id, model_type: "user", model_id: actor.id })
                .await?;
                        assert!(check().await?.is_some_and(|decision| decision.allowed()));
                        assert_eq!(
                            outcomes(
                                &pbac
                                    .inspect_many(&actor, "read", [Target::of(&record)])
                                    .await?
                            ),
                            [Some(true)]
                        );
                        Err(std::io::Error::other("roll back assignment").into())
                    })
                    .await;
            assert!(rollback.is_err());
            assert!(check().await?.is_some_and(|decision| decision.denied()));
            actor.assign_role(&role, scope.clone()).await?;
            assert!(check().await?.is_some_and(|decision| decision.allowed()));
            let denied = pbac
                .inspect(&foreign, "read", Some(Target::of(&record)))
                .await?;
            assert_eq!(
                denied.as_ref().map(Decision::reason),
                Some("pbac.connection_mismatch")
            );
            assert_eq!(
                outcomes(
                    &pbac
                        .inspect_many(&foreign, "read", [Target::of(&record)])
                        .await?
                ),
                [Some(false)]
            );
            assert!(pbac.inspect(&foreign, "native", None).await?.is_none());
            assert!(foreign.permission_names().await?.is_empty());
            assert!(pbac.role_contexts(&foreign, "post").await?.is_empty());
            assert!(
                pbac.permission_candidates(Some(&foreign), "read", "post")
                    .await?
                    .targets
                    .is_empty()
            );
            assert!(pbac.validate_holder_connection(&actor).is_ok());
            assert!(pbac.validate_holder_connection(&foreign).is_err());
            Ok(())
        }),
    )
    .await
}

#[laravel::test(app = common::with_uuid_targets)]
async fn textual_uuid_grants_match_their_stored_spelling(app: Application) -> laravel::Result<()> {
    let (actor, ..) = fixtures().await?;
    let pbac = app.resolve::<Pbac>().await;
    let role = Role::find_or_create("reader", Place::Global).await?;
    actor.assign_role(&role, Place::Global).await?;
    let key = "f47ac10b-58cc-4372-a567-0e02b2c3d479";
    let lower = Target::new("record", key);
    let upper = Target::new("record", key.to_ascii_uppercase());
    role.give_permission_to("read", Some(&lower)).await?;
    assert!(pbac.allows(&actor, "read", Some(lower.clone())).await?);
    assert!(!pbac.allows(&actor, "read", Some(upper.clone())).await?);
    assert_eq!(
        outcomes(
            &pbac
                .inspect_many(&actor, "read", [lower.clone(), upper.clone()])
                .await?
        ),
        [Some(true), Some(false)]
    );
    role.give_permission_to("read", Some(&upper)).await?;
    assert_eq!(
        outcomes(&pbac.inspect_many(&actor, "read", [lower, upper]).await?),
        [Some(true), Some(true)]
    );
    Ok(())
}

#[laravel::model::model(morph = "user")]
struct ExternalUser {
    id: String,
}

#[laravel::test(app = common::create)]
async fn holder_and_target_keys_are_checked_against_their_column_types(
    app: Application,
) -> laravel::Result<()> {
    let (actor, _, _, _) = fixtures().await?;
    let pbac = app.resolve::<Pbac>().await;
    let role = Role::find_or_create("reader", Place::Global).await?;
    actor.assign_role(&role, Place::Global).await?;
    let largest = Target::new("record", "9223372036854775807");
    role.give_permission_to("read", Some(&largest)).await?;
    assert!(pbac.allows(&actor, "read", Some(largest.clone())).await?);
    statement("CREATE TABLE external_users (id TEXT PRIMARY KEY)").await?;
    let canonical = ExternalUser::create().id(actor.id.to_string()).await?;
    let leading_zero = ExternalUser::create().id(format!("0{}", actor.id)).await?;
    assert!(
        pbac.allows(&canonical, "read", Some(largest.clone()))
            .await?
    );
    assert!(
        !pbac
            .allows(&leading_zero, "read", Some(largest.clone()))
            .await?
    );
    assert!(leading_zero.roles().await?.is_empty());
    assert!(!leading_zero.has_role(&role, Place::Global).await?);
    assert_eq!(
        outcomes(
            &pbac
                .inspect_many(
                    &canonical,
                    "read",
                    [
                        largest,
                        Target::new("record", "9223372036854775806"),
                        Target::new("record", "9223372036854775808"),
                    ]
                )
                .await?
        ),
        [Some(true), Some(false), Some(false)]
    );
    Ok(())
}

#[laravel::test(app = common::with_record_access)]
async fn inherited_holder_reads_chunk_large_sets_and_drop_quietly_deleted_holders(
    app: Application,
) -> laravel::Result<()> {
    let (actor, _, post, _) = fixtures().await?;
    let (scope, _, _) = contexts().await?;
    let pbac = app.resolve::<Pbac>().await;
    let role = Role::find_or_create("reader", Place::of(&scope)).await?;
    role.give_permission_to("read", None).await?;
    statement(
        "WITH RECURSIVE seq(id) AS (SELECT 10 UNION ALL SELECT id+1 FROM seq WHERE id < 1010)
         INSERT INTO organisations(id, name) SELECT id, 'Holder' FROM seq",
    )
    .await?;
    statement(
        "INSERT INTO roles(name, context_type, context_id)
         SELECT 'member', 'organisation', id FROM organisations WHERE id >= 10",
    )
    .await?;
    db::default_connection()?
        .query(
            "INSERT INTO model_has_roles(role_id, model_type, model_id)
         SELECT id, 'user', ? FROM roles WHERE name = 'member'",
        )
        .bind(actor.id)
        .statement()
        .await?;
    db::default_connection()?
        .query(
            "INSERT INTO model_has_roles(role_id, model_type, model_id)
         SELECT ?, 'organisation', id FROM organisations WHERE id >= 10",
        )
        .bind(&role.id)
        .statement()
        .await?;

    let count = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&count);
    db::listen(move |info| {
        if info.read
            && info.sql.contains(" as ")
            && info.sql.contains("holder")
            && info.sql.contains("organisations")
        {
            observed.fetch_add(1, Ordering::Relaxed);
        }
    });
    with_contexts(
        [&scope],
        cached(async {
            assert_eq!(
                outcomes(
                    &pbac
                        .inspect_many(&actor, "read", [Target::of(&post), Target::of(&post)])
                        .await?
                ),
                [Some(true), Some(true)]
            );
            assert_eq!(count.load(Ordering::Relaxed), 2);
            assert!(pbac.allows(&actor, "read", None).await?);
            db::table("organisations")
                .filter(col("id").ge(10))
                .delete()
                .await?;
            assert!(!pbac.allows(&actor, "read", None).await?);
            assert!(actor.permission_names().await?.is_empty());
            Ok(())
        }),
    )
    .await
}
