use laravel::db::{self, Builder, col};

use crate::config::PbacConfig;
use crate::key::Key;
use crate::models::Role;
use crate::organisation::current_organisation;
use crate::target::Target;

/// `table AS alias`, for a configured table name.
fn aliased(table: &str, alias: &str) -> String {
    format!("{table} as {alias}")
}

/// `actor`'s role assignments joined to their roles.
fn assigned_roles(actor: &Target, config: &PbacConfig) -> Builder {
    let columns = &config.columns;
    db::table(aliased(&config.tables.model_has_roles, "model_roles"))
        .join(
            aliased(&config.tables.roles, "roles"),
            col(format!("model_roles.{}", columns.role_pivot_key)).eq(col("roles.id")),
        )
        .filter(
            col("model_roles.model_type").eq(actor.morph())
                & col(format!("model_roles.{}", columns.model_morph_key)).eq(actor.key()),
        )
}

/// [`assigned_roles`], limited to the roles that apply in the current organisation: global roles,
/// plus the active organisation's roles.
fn actor_roles(actor: &Target, config: &PbacConfig) -> Builder {
    let columns = &config.columns;
    let query = assigned_roles(actor, config);
    if !config.organisation_enabled {
        return query;
    }

    let organisation = col(format!("roles.{}", columns.organisation_foreign_key));
    let global = organisation.clone().is_null();
    match current_organisation() {
        Some(current) => {
            query.filter(global | organisation.eq(current.bind(config.keys.organisation)))
        }
        None => query.filter(global),
    }
}

/// [`actor_roles`] joined to the grants of those roles.
fn actor_grants(actor: &Target, config: &PbacConfig) -> Builder {
    actor_roles(actor, config).join(
        aliased(&config.tables.role_has_permissions, "role_permissions"),
        col("roles.id").eq(col(format!(
            "role_permissions.{}",
            config.columns.role_pivot_key
        ))),
    )
}

fn untargeted(config: &PbacConfig) -> db::Condition {
    col("role_permissions.target_type").is_null()
        & col(format!(
            "role_permissions.{}",
            config.columns.target_morph_key
        ))
        .is_null()
}

/// Whether one of `actor`'s roles grants `permission` for every model or for `target`.
pub(crate) async fn actor_has_permission(
    actor: &Target,
    permission: &Key,
    target: Option<&Target>,
    config: &PbacConfig,
) -> laravel::Result<bool> {
    let matching = match target {
        None => untargeted(config),
        Some(target) => {
            untargeted(config)
                | (col("role_permissions.target_type").eq(target.morph())
                    & col(format!(
                        "role_permissions.{}",
                        config.columns.target_morph_key
                    ))
                    .eq(target.key()))
        }
    };

    actor_grants(actor, config)
        .filter(
            col(format!(
                "role_permissions.{}",
                config.columns.permission_pivot_key
            ))
            .eq(permission.bind(config.keys.primary)),
        )
        .filter(matching)
        .exists()
        .await
}

/// The names of the permissions `actor`'s roles grant for every model, sorted.
pub(crate) async fn untargeted_permission_names(
    actor: &Target,
    config: &PbacConfig,
) -> laravel::Result<Vec<String>> {
    actor_grants(actor, config)
        .join(
            aliased(&config.tables.permissions, "permissions"),
            col(format!(
                "role_permissions.{}",
                config.columns.permission_pivot_key
            ))
            .eq(col("permissions.id")),
        )
        .filter(untargeted(config))
        .filter(col("permissions.name").ne(""))
        .select(["permissions.name"])
        .distinct()
        .order_by("permissions.name")
        .pluck("permissions.name")
        .await
}

/// Every role assigned to `actor`, in any organisation, ordered by name.
pub(crate) async fn actor_role_list(
    actor: &Target,
    config: &PbacConfig,
) -> laravel::Result<Vec<Role>> {
    let query = assigned_roles(actor, config).order_by("roles.name");
    let query = if config.organisation_enabled {
        query.select((
            "roles.id",
            col(format!("roles.{}", config.columns.organisation_foreign_key))
                .alias("organisation_id"),
            "roles.name",
        ))
    } else {
        query.select(["roles.id", "roles.name"])
    };
    query.get().await
}
