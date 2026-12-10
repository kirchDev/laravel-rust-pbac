use laravel::db::{self, Builder, col};

use crate::config::PbacConfig;
use crate::context::Context;
use crate::key::Key;
use crate::models::{Role, in_context, role_columns};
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

/// [`assigned_roles`], limited to the roles that count in `contexts`: the global roles, plus the
/// roles of each of those contexts.
fn actor_roles(actor: &Target, contexts: &[Context], config: &PbacConfig) -> Builder {
    let counting = contexts
        .iter()
        .fold(in_context("roles", None), |counting, context| {
            counting | in_context("roles", Some(context))
        });
    assigned_roles(actor, config).filter(counting)
}

/// [`actor_roles`] joined to the grants of those roles.
fn actor_grants(actor: &Target, contexts: &[Context], config: &PbacConfig) -> Builder {
    actor_roles(actor, contexts, config).join(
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

/// The first role, by ascending key, through which `actor` is granted `permission` in `contexts`,
/// for every model or for `target`.
pub(crate) async fn granting_role(
    actor: &Target,
    permission: &Key,
    target: Option<&Target>,
    contexts: &[Context],
    config: &PbacConfig,
) -> laravel::Result<Option<Role>> {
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

    actor_grants(actor, contexts, config)
        .filter(
            col(format!(
                "role_permissions.{}",
                config.columns.permission_pivot_key
            ))
            .eq(permission.bind(config.keys.primary)),
        )
        .filter(matching)
        .select(role_columns("roles"))
        .order_by("roles.id")
        .first()
        .await
}

/// The names of the permissions `actor`'s roles grant for every model in `contexts`, sorted.
pub(crate) async fn untargeted_permission_names(
    actor: &Target,
    contexts: &[Context],
    config: &PbacConfig,
) -> laravel::Result<Vec<String>> {
    actor_grants(actor, contexts, config)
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

/// Every role assigned to `actor`, wherever it belongs, ordered by name and then by key.
pub(crate) async fn actor_role_list(
    actor: &Target,
    config: &PbacConfig,
) -> laravel::Result<Vec<Role>> {
    assigned_roles(actor, config)
        .select(role_columns("roles"))
        .distinct()
        .order_by("roles.name")
        .order_by("roles.id")
        .get()
        .await
}
