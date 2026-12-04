use std::collections::HashSet;

use laravel::config::{Config, Env};
use laravel::container::{Container, Registrar};
use laravel::foundation::ServiceProvider;

use crate::cache::cache_per_request;
use crate::config::PbacConfig;
use crate::console::{AssignRole, RevokeRole};
use crate::error::PbacError;
use crate::pbac::Pbac;

laravel::db::migrations!(fn migrations = "database/migrations");

/// Registers the PBAC config, migrations, commands, the per-request cache and the [`Pbac`]
/// service.
///
/// ```ignore
/// Application::configure().with_providers(|providers| {
///     providers.add(laravel_pbac::PbacServiceProvider);
/// });
/// ```
pub struct PbacServiceProvider;

impl ServiceProvider for PbacServiceProvider {
    fn config(&self, config: &mut Config, env: &Env) {
        config.discover(env!("CARGO_CRATE_NAME"), env);
    }

    fn register(&self, app: &mut Registrar) {
        app.migrations().add(migrations());
        app.commands().add::<AssignRole>().add::<RevokeRole>();
        app.middleware().append(cache_per_request);
        app.singleton(async |app| {
            let config = app.config();
            let production = config.app.env.is_production() && !config.app.debug;
            Ok(Pbac::new(
                config.section::<PbacConfig>().clone(),
                production,
            ))
        });
    }

    /// Rejects table and column names that would break the migrations or the queries, before the
    /// first request rather than on it.
    async fn boot(&self, app: &Container) -> laravel::Result<()> {
        let config = app.config().section::<PbacConfig>();
        for (setting, name) in config.identifiers() {
            let valid = !name.is_empty()
                && name
                    .chars()
                    .all(|character| character.is_ascii_alphanumeric() || character == '_');
            if !valid {
                return Err(PbacError::InvalidConfig {
                    setting,
                    reason: format!(
                        "`{name}` must be a non-empty name of letters, digits and underscores"
                    ),
                }
                .into());
            }
        }

        let tables = config.identifiers()[..4]
            .iter()
            .map(|(_, name)| *name)
            .collect::<HashSet<_>>();
        if tables.len() < 4 {
            return Err(PbacError::InvalidConfig {
                setting: "tables",
                reason: "every table needs a name of its own".to_owned(),
            }
            .into());
        }
        Ok(())
    }
}
