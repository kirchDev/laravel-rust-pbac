mod common;

use common::{User, contexts, fixtures, statement};
use laravel::config::database::{ConnectionConfig, Endpoint};
use laravel::db::{self, Connection, Values, col};
use laravel::model::model;
use laravel::testing::prelude::*;
use laravel_pbac::{
    AccessPolicy, Context, HasRoles, Key, KeyType, Pbac, PbacError, Permission, Place,
    PolicySettings, Role, Target,
};

#[model]
struct StringHolder {
    id: String,
}

#[model(connection = "access", morph = "user")]
struct NamedHolder {
    id: i64,
}

fn with_named_access_connection() -> Application {
    common::changing(
        common::unmigrated().with_config(|config, _| {
            let mut connection =
                ConnectionConfig::new("sqlite::memory:").initialize("PRAGMA foreign_keys = ON");
            connection.max_connections = 1;
            connection.idle_timeout = None;
            connection.max_lifetime = None;
            config.database.add_connection("access", connection);
        }),
        |config| {
            config.connection = Some("access".to_owned());
            config.holder_models.register::<User>(None);
            config
                .policies
                .insert("allow".to_owned(), AccessPolicy::new(|_| Ok(Some(true))));
        },
    )
    .create()
}

async fn named_holder(app: &Application) -> laravel::Result<(Connection, NamedHolder)> {
    app.command("migrate --database=access")
        .await
        .assert_successful();
    let access = db::connection("access")?;
    access
        .query("CREATE TABLE named_holders (id INTEGER PRIMARY KEY)")
        .statement()
        .await?;
    let holder = NamedHolder::create().id(1).await?;
    Ok((access, holder))
}

#[laravel::test(app = with_named_access_connection)]
async fn scoped_role_rollout_joins_the_callers_named_transaction(
    app: Application,
) -> laravel::Result<()> {
    let (access, holder) = named_holder(&app).await?;
    let (other, ..) = fixtures().await?;
    let (organisation, ..) = contexts().await?;
    let place = Place::of(&organisation);

    let rolled_back = access
        .transaction(async |_| {
            let role = Role::find_or_create("reviewer", place.clone()).await?;
            role.give_permission_to("reports.review", None).await?;
            holder.assign_role(&role, place.clone()).await?;
            assert!(role.has_permission_to("reports.review", None).await?);
            assert!(access.table("model_has_roles").exists().await?);
            assert!(matches!(
                other
                    .assign_role(&role, place.clone())
                    .await
                    .unwrap_err()
                    .downcast_ref(),
                Some(PbacError::HolderConnectionMismatch { .. })
            ));
            Err::<(), _>(PbacError::PolicyConfirmationRequired.into())
        })
        .await;
    assert!(rolled_back.unwrap_err().is::<PbacError>());
    assert!(Role::find_by_name("reviewer", place).await?.is_none());
    assert!(Permission::find_by_name("reports.review").await?.is_none());
    assert!(!access.table("model_has_roles").exists().await?);
    assert!(!access.table("pbac_assignment_locks").exists().await?);
    Ok(())
}

#[laravel::test(app = with_named_access_connection)]
async fn foreign_deletion_preserves_pbac_records_with_the_same_identity(
    app: Application,
) -> laravel::Result<()> {
    let (access, holder) = named_holder(&app).await?;
    let (foreign, ..) = fixtures().await?;
    let target = Target::of(&holder);
    let context = Context::of(&holder);
    assert_eq!(Context::of(&foreign), context);
    let role = Role::find_or_create("reviewer", &context).await?;
    let global = Role::find_or_create("reader", Place::Global).await?;
    global
        .give_permission_to("reports.read", Some(&target))
        .await?;
    holder.assign_role(&global, Place::Global).await?;
    let pbac = app.resolve::<Pbac>().await;
    pbac.policies()
        .save(
            PolicySettings {
                name: "allow",
                applies_to: "users",
                all_permissions: true,
                permissions: &[],
                context: Some(context),
            },
            None,
        )
        .await?;

    let check_pbac = async || {
        assert_eq!(Role::find(&role.id).await?, Some(role.clone()));
        assert!(access.table("model_has_roles").exists().await?);
        assert!(access.table("pbac_assignment_locks").exists().await?);
        assert!(
            global
                .has_permission_to("reports.read", Some(&target))
                .await?
        );
        assert_eq!(pbac.policies().entries().await?.len(), 1);
        Ok::<(), laravel::Error>(())
    };

    let rolled_back = db::transaction(async |_| {
        foreign.clone().delete().await?;
        assert!(User::find(foreign.id).await?.is_none());
        check_pbac().await?;
        Err::<(), _>(PbacError::PolicyConfirmationRequired.into())
    })
    .await;
    assert!(rolled_back.unwrap_err().is::<PbacError>());
    assert!(User::find(foreign.id).await?.is_some());
    check_pbac().await?;

    foreign.delete().await?;
    check_pbac().await?;
    Ok(())
}

fn with_read_replica() -> Application {
    common::configure()
        .with_config(|config, _| {
            let mut primary = ConnectionConfig::new("sqlite::memory:")
                .read(Endpoint::new("sqlite::memory:"))
                .initialize("PRAGMA foreign_keys = ON");
            primary.max_connections = 1;
            primary.idle_timeout = None;
            primary.max_lifetime = None;
            primary.sticky = false;
            config.database.add_connection("primary", primary);
        })
        .create()
}

fn with_uuid_primary_keys() -> Application {
    common::configure_with(|config| config.keys.primary = KeyType::Uuid).create()
}

#[laravel::test(app = with_uuid_primary_keys)]
async fn writes_use_the_exact_spelling_of_textual_primary_keys() -> laravel::Result<()> {
    let (holder, ..) = fixtures().await?;
    let lower = "f47ac10b-58cc-4372-a567-0e02b2c3d479";
    let upper = lower.to_uppercase();
    for (id, name) in [(lower, "lower"), (&upper, "upper")] {
        for table in ["roles", "permissions"] {
            db::table(table)
                .insert(Values::new().set("id", id).set("name", name))
                .await?;
        }
    }

    let lower_role = Role::global("lower").await?;
    let upper_role = Role::global("upper").await?;
    assert_eq!(upper_role.id.to_string(), upper);
    upper_role.give_permission_to("upper", None).await?;
    assert!(upper_role.has_permission_to("upper", None).await?);
    assert!(!upper_role.has_permission_to("lower", None).await?);
    assert!(!lower_role.has_permission_to("upper", None).await?);
    holder.assign_role(&upper_role, Place::Global).await?;
    holder.assign_role(&lower_role, Place::Global).await?;
    holder.remove_role(&upper_role, Place::Global).await?;
    assert_eq!(holder.roles().await?, [lower_role]);
    upper_role.revoke_permission_to("upper", None).await?;
    assert!(!upper_role.has_permission_to("upper", None).await?);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn role_objects_cannot_mutate_another_connections_role_with_the_same_id(
    app: Application,
) -> laravel::Result<()> {
    let (holder, ..) = fixtures().await?;
    let local = Role::find_or_create("reader", Place::Global).await?;
    local.give_permission_to("reports.read", None).await?;
    holder.assign_role(&local, Place::Global).await?;

    let config = db::default_connection()?.configuration().clone();
    db::manager().add_connection("secondary", config.clone());
    app.command("migrate --database=secondary")
        .await
        .assert_successful();
    let foreign =
        db::using_connection("secondary", Role::find_or_create("reader", Place::Global)).await?;
    assert_eq!(local.id, foreign.id);
    for rejected in [
        holder.assign_role(&foreign, Place::Global).await,
        holder.remove_role(&foreign, Place::Global).await,
        holder.sync_roles([&foreign], Place::Global).await,
        foreign.give_permission_to("reports.write", None).await,
        foreign.revoke_permission_to("reports.read", None).await,
    ] {
        assert!(matches!(
            rejected.unwrap_err().downcast_ref(),
            Some(PbacError::RoleConnectionMismatch { .. })
        ));
    }
    assert!(!holder.has_role(&foreign, Place::Global).await?);
    assert!(!foreign.has_permission_to("reports.read", None).await?);
    assert!(Permission::find_by_name("reports.write").await?.is_none());
    assert!(local.has_permission_to("reports.read", None).await?);
    let listed = holder.roles().await?;
    assert_eq!(listed, [local]);
    assert!(holder.has_role(&listed[0], Place::Global).await?);

    db::manager().add_connection("secondary", config);
    app.command("migrate --database=secondary")
        .await
        .assert_successful();
    db::using_connection("secondary", async {
        let replacement = Role::find_or_create("reader", Place::Global).await?;
        assert_eq!(replacement.id, foreign.id);
        assert!(matches!(
            foreign
                .give_permission_to("reports.write", None)
                .await
                .unwrap_err()
                .downcast_ref(),
            Some(PbacError::RoleConnectionMismatch { .. })
        ));
        assert!(Permission::find_by_name("reports.write").await?.is_none());
        Ok::<(), laravel::Error>(())
    })
    .await?;
    Ok(())
}

#[laravel::test(app = with_read_replica)]
async fn role_lookups_and_grant_checks_use_the_writer() -> laravel::Result<()> {
    let role = Role::find_or_create("reader", Place::Global).await?;
    assert_eq!(Role::find(&role.id).await?, Some(role.clone()));
    assert_eq!(Role::global("reader").await?, role);
    assert!(!role.has_permission_to("reports.read", None).await?);
    role.give_permission_to("reports.read", None).await?;
    assert!(role.has_permission_to("reports.read", None).await?);
    role.revoke_permission_to("reports.read", None).await?;
    assert!(!role.has_permission_to("reports.read", None).await?);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn role_and_permission_names_are_exact_under_a_case_insensitive_collation()
-> laravel::Result<()> {
    statement("DROP TABLE permissions").await?;
    statement(
        concat!(
            "CREATE TABLE permissions (id INTEGER PRIMARY KEY, name TEXT NOT NULL COLLATE NOCASE UNIQUE, ",
            "created_at TEXT, updated_at TEXT)"
        ),
    )
    .await?;
    statement("DROP TABLE roles").await?;
    statement(concat!(
        "CREATE TABLE roles (id INTEGER PRIMARY KEY, name TEXT NOT NULL COLLATE NOCASE UNIQUE, ",
        "context_type TEXT, context_id TEXT, created_at TEXT, updated_at TEXT)"
    ))
    .await?;

    let (holder, ..) = fixtures().await?;
    let role = Role::find_or_create("reader", Place::Global).await?;
    role.give_permission_to("reports.read", None).await?;
    holder.assign_role(&role, Place::Global).await?;

    assert!(Permission::find_by_name("Reports.Read").await?.is_none());
    assert!(!role.has_permission_to("Reports.Read", None).await?);
    assert!(!role.has_permission_to("missing", None).await?);
    role.revoke_permission_to("Reports.Read", None).await?;
    role.revoke_permission_to("missing", None).await?;
    assert!(role.has_permission_to("reports.read", None).await?);
    assert_eq!(db::table("permissions").count().await?, 1);
    assert!(db::is_unique_violation(
        &Permission::find_or_create("Reports.Read")
            .await
            .unwrap_err()
    ));

    assert!(Role::find_by_name("Reader", Place::Global).await?.is_none());
    assert!(!holder.has_role("Reader", Place::Global).await?);
    assert!(holder.remove_role("Reader", Place::Global).await.is_err());
    assert!(holder.has_role("reader", Place::Global).await?);
    assert!(db::is_unique_violation(
        &Role::find_or_create("Reader", Place::Global)
            .await
            .unwrap_err()
    ));
    assert!(
        Role::find(&Key::from(format!("0{}", role.id)))
            .await?
            .is_none()
    );
    let mut alias = role.clone();
    alias.id = Key::from(format!("0{}", role.id));
    assert!(!alias.has_permission_to("reports.read", None).await?);
    assert!(
        alias
            .revoke_permission_to("reports.read", None)
            .await
            .is_err()
    );
    assert!(
        alias
            .give_permission_to("never-created", None)
            .await
            .is_err()
    );
    assert!(Permission::find_by_name("never-created").await?.is_none());
    assert!(role.has_permission_to("reports.read", None).await?);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn invalid_keys_leave_permissions_assignments_and_locks_unchanged() -> laravel::Result<()> {
    let (holder, ..) = fixtures().await?;
    let role = Role::find_or_create("reader", Place::Global).await?;
    let exact = Target::new("post", holder.id);
    role.give_permission_to("reports.read", Some(&exact))
        .await?;

    for alias in [
        format!("0{}", holder.id),
        format!("+{}", holder.id),
        format!("{}.0", holder.id),
        format!("{} ", holder.id),
        (i64::MAX as u64 + 1).to_string(),
    ] {
        let alias = Target::new("post", alias);
        let invalid = role
            .give_permission_to("never-created", Some(&alias))
            .await
            .unwrap_err();
        assert!(matches!(
            invalid.downcast_ref(),
            Some(PbacError::InvalidTargetKey { .. })
        ));
        assert!(!role.has_permission_to("reports.read", Some(&alias)).await?);
        assert!(
            role.revoke_permission_to("reports.read", Some(&alias))
                .await
                .is_err()
        );
    }
    assert!(Permission::find_by_name("never-created").await?.is_none());
    assert!(role.has_permission_to("reports.read", Some(&exact)).await?);

    statement("CREATE TABLE string_holders (id TEXT PRIMARY KEY)").await?;
    let invalid = StringHolder::create().id(format!("0{}", holder.id)).await?;
    for rejected in [
        invalid.assign_role("missing", Place::Global).await,
        invalid.remove_role(&role, Place::Global).await,
        invalid.sync_roles(Vec::<&str>::new(), Place::Global).await,
    ] {
        assert!(matches!(
            rejected.unwrap_err().downcast_ref(),
            Some(PbacError::InvalidHolderKey { .. })
        ));
    }
    assert!(!db::table("pbac_assignment_locks").exists().await?);
    assert!(!db::table("model_has_roles").exists().await?);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_failed_grant_insert_rolls_back_the_new_permission() -> laravel::Result<()> {
    let role = Role::find_or_create("reader", Place::Global).await?;
    statement(concat!(
        "CREATE TRIGGER reject_grant BEFORE INSERT ON role_has_permissions ",
        "BEGIN SELECT RAISE(ABORT, 'grant rejected'); END"
    ))
    .await?;

    assert!(role.give_permission_to("reports.read", None).await.is_err());
    assert!(Permission::find_by_name("reports.read").await?.is_none());
    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_deleted_typed_holder_cannot_receive_an_assignment() -> laravel::Result<()> {
    let (holder, ..) = fixtures().await?;
    let role = Role::find_or_create("reader", Place::Global).await?;
    holder.clone().delete().await?;

    let error = holder.assign_role(&role, Place::Global).await.unwrap_err();
    assert!(matches!(
        error.downcast_ref(),
        Some(PbacError::HolderNotFound { .. })
    ));
    assert!(!db::table("model_has_roles").exists().await?);
    assert!(!db::table("pbac_assignment_locks").exists().await?);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn role_commands_require_exact_holder_and_context_identifiers(
    app: Application,
) -> laravel::Result<()> {
    let (holder, ..) = fixtures().await?;
    let (context, ..) = contexts().await?;
    let role = Role::find_or_create("reader", Place::of(&context)).await?;
    holder.assign_role(&role, Place::of(&context)).await?;

    app.command(&format!(
        "pbac:role:revoke 0{} reader --context-type=organisation --context-id={}",
        holder.id, context.id
    ))
    .await
    .assert_failed()
    .assert_error_output_contains("Invalid PBAC holder key");
    app.command(&format!(
        "pbac:role:revoke {} reader --context-type=organisation --context-id=0{}",
        holder.id, context.id
    ))
    .await
    .assert_failed()
    .assert_error_output_contains("not found");
    assert!(holder.has_role(&role, Place::of(&context)).await?);
    Ok(())
}

fn with_target_cleanup() -> Application {
    common::configure_with(|config| config.holder_models.register::<User>(None)).create()
}

#[laravel::test(app = with_target_cleanup)]
async fn target_cleanup_rolls_back_and_revokes_grants_for_only_the_exact_identity(
    app: Application,
) -> laravel::Result<()> {
    let (user, other, ..) = fixtures().await?;
    let role = Role::find_or_create("reader", Place::Global).await?;
    let target = Target::of(&user);
    let same_id = Target::new("post", user.id);
    let other_target = Target::of(&other);
    for grant in [None, Some(&target), Some(&same_id), Some(&other_target)] {
        role.give_permission_to("records.read", grant).await?;
    }

    let rolled_back = db::transaction(async |_| {
        user.clone().delete().await?;
        assert!(
            !role
                .has_permission_to("records.read", Some(&target))
                .await?
        );
        Err::<(), _>(PbacError::PolicyConfirmationRequired.into())
    })
    .await;
    assert!(rolled_back.unwrap_err().is::<PbacError>());
    assert!(
        role.has_permission_to("records.read", Some(&target))
            .await?
    );
    let pbac = app.resolve::<laravel_pbac::Pbac>().await;
    for alias in [
        format!("0{}", user.id),
        format!("+{}", user.id),
        format!("{}.0", user.id),
    ] {
        pbac.cleanup_model("user", alias).await?;
    }
    assert!(
        role.has_permission_to("records.read", Some(&target))
            .await?
    );

    user.clone().delete().await?;
    let replacement = User::create()
        .id(user.id)
        .name("Replacement".to_owned())
        .await?;
    assert!(
        !role
            .has_permission_to("records.read", Some(&Target::of(&replacement)))
            .await?
    );
    for surviving in [None, Some(&same_id), Some(&other_target)] {
        assert!(role.has_permission_to("records.read", surviving).await?);
    }
    assert_eq!(
        db::table("role_has_permissions")
            .filter(col("target_type").eq("user"))
            .count()
            .await?,
        1
    );
    Ok(())
}
