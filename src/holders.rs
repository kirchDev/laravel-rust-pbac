use std::collections::HashMap;

use laravel::db::{self, col};
use laravel::event::{Dispatcher, Event};
use laravel::model::{Deleted, Model};

use crate::config::KeyType;
use crate::context::Context;
use crate::has_roles::cleanup_model;
use crate::key::Key;
use crate::models::settings;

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
    pub key: Key,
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

    pub(crate) async fn is_live(
        &self,
        holder: &Holder,
        key_type: KeyType,
    ) -> laravel::Result<bool> {
        let Some(model) = self.models.get(holder.morph.as_str()) else {
            return Ok(false);
        };
        let connection = match model.connection {
            Some(connection) => db::connection(connection)?,
            None => db::default_connection()?,
        };
        let key_column = format!("holder.{}", model.key);
        // A read replica can still have the row after the model was deleted.
        let key = connection
            .table(format!("{} as holder", model.table))
            .use_write_connection()
            .filter(col(&key_column).eq(holder.key.bind(key_type)))
            .filter(
                model
                    .soft_delete_column
                    .map(|column| col(format!("holder.{column}")).is_null()),
            )
            .value::<Key>(key_column)
            .await?;
        // A host table may use a collation that equates different spellings of a key.
        Ok(key.is_some_and(|key| key.to_string() == holder.key.to_string()))
    }
}

fn listen_for_deletion<M: Model>(events: &mut Dispatcher) {
    events.listen_at_dispatch(deleted::<M>);
}

async fn deleted<M: Model>(event: Event<Deleted<M>>) -> laravel::Result<()> {
    cleanup_model(&Context::of(&event.model), &settings()).await
}
