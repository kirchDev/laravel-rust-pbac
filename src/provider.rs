use laravel::config::{Config, Env};
use laravel::container::Registrar;
use laravel::foundation::ServiceProvider;

use crate::cache::cache_per_request;
use crate::config::PbacConfig;
use crate::console::{AssignRole, RevokeRole};
use crate::pbac::Pbac;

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
        config.set(PbacConfig::from_env(env));
    }

    fn register(&self, app: &mut Registrar) {
        app.migrations()
            .add(laravel::db::migrations!("database/migrations"));
        app.commands().add::<AssignRole>().add::<RevokeRole>();
        app.middleware().append(cache_per_request);
        app.singleton(
            |app| async move { Ok(Pbac::new(app.config().section::<PbacConfig>().clone())) },
        );
    }
}
