use std::collections::{BTreeMap, HashMap, HashSet};

use laravel::db::{self, AssertSqlSafe, Connection, IntoExpr, col};
use laravel::event::{Dispatcher, Event};
use laravel::model::{Deleted, Model};

use crate::config::KeyType;
use crate::context::Context;
use crate::has_roles::cleanup_model;
use crate::key::morph_key;
use crate::models::settings;
use crate::query::{BINDING_BUDGET, text_key};
use crate::target::Target;

/// Model types eligible for role inheritance and automatic access cleanup on deletion.
#[derive(Clone, Debug, Default)]
pub struct HolderModels {
    models: HashMap<&'static str, HolderModel>,
}

#[derive(Clone, Debug)]
struct HolderModel {
    connection: Option<&'static str>,
    table: &'static str,
    key: &'static str,
    soft_delete_column: Option<&'static str>,
    listen_for_deletion: fn(&mut Dispatcher),
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) struct Holder {
    pub morph: String,
    pub key: String,
}

impl HolderModels {
    /// Register a model by its morph type. Pass the column that marks a soft delete, or
    /// `None` if a row in the model's table always counts as live.
    pub fn register<M: Model>(&mut self, soft_delete_column: Option<&'static str>) {
        self.models.insert(
            M::META.morph,
            HolderModel {
                connection: M::META.connection,
                table: M::META.table,
                key: M::META.key.name(),
                soft_delete_column,
                listen_for_deletion: listen_for_deletion::<M>,
            },
        );
    }

    pub(crate) fn listen_for_deletions(&self, events: &mut Dispatcher) {
        for model in self.models.values() {
            (model.listen_for_deletion)(events);
        }
    }

    pub(crate) fn morphs(&self, connection: &Connection) -> Vec<&'static str> {
        self.models
            .iter()
            .filter(|(_, model)| {
                model
                    .connection
                    .is_none_or(|name| name == connection.name())
            })
            .map(|(&morph, _)| morph)
            .collect()
    }

    pub(crate) async fn live(
        &self,
        connection: &Connection,
        holders: &HashSet<Holder>,
        kind: KeyType,
    ) -> laravel::Result<HashSet<Holder>> {
        let mut by_type = BTreeMap::<&str, Vec<&str>>::new();
        for holder in holders {
            by_type.entry(&holder.morph).or_default().push(&holder.key);
        }
        let mut live = HashSet::new();
        for (morph, keys) in by_type {
            let Some(model) = self.models.get(morph) else {
                continue;
            };
            if model
                .connection
                .is_some_and(|name| name != connection.name())
            {
                continue;
            }
            // The host model can store its key with a different type from the pivot.
            let cast = text_key(connection.driver(), "holder", model.key);
            let expression = db::raw!(AssertSqlSafe(cast)).into_expr();
            let query = connection
                .table(format!("{} as holder", model.table))
                .use_write_connection()
                .filter(
                    model
                        .soft_delete_column
                        .map(|column| col(format!("holder.{column}")).is_null()),
                );
            for chunk in keys.chunks(BINDING_BUDGET) {
                let found = query
                    .clone()
                    .filter(expression.clone().is_in(chunk.to_vec()))
                    .pluck::<String>(expression.clone())
                    .await?;
                for key in found {
                    if morph_key(&key, kind, connection.driver()).is_some()
                        && chunk.contains(&key.as_str())
                    {
                        live.insert(Holder {
                            morph: morph.to_owned(),
                            key,
                        });
                    }
                }
            }
        }
        Ok(live)
    }
}

fn listen_for_deletion<M: Model>(events: &mut Dispatcher) {
    events.listen_at_dispatch(deleted::<M>);
}

async fn deleted<M: Model>(event: Event<Deleted<M>>) -> laravel::Result<()> {
    let config = settings();
    if Target::identity_of(&event.model).matches_connection(&config.connection()?) {
        cleanup_model(&Context::of(&event.model), &config).await?;
    }
    Ok(())
}
