use std::any::Any;
use std::fmt;
use std::sync::Arc;

use laravel::db::{self, Connection, Driver, Value};
use laravel::model::Model;

use crate::config::KeyType;
use crate::context::Context;
use crate::key::morph_key;

/// A model's identity and, when supplied, its data for policies and conditions.
///
/// The morph type is Laravel for Rust's `Meta::morph`: the struct name in snake case unless
/// `#[model(morph = "..")]` sets one.
#[derive(Clone)]
pub struct Target {
    morph: String,
    display: String,
    connection: Option<String>,
    model_identity: bool,
    identified: bool,
    contexts: Option<Vec<Context>>,
    context_failed: bool,
    model: Option<Arc<dyn Any + Send + Sync>>,
    attributes: Attributes,
}

impl Target {
    /// Identify `model` and capture its data for policies and conditions.
    pub fn of<M: Model>(model: &M) -> Self {
        let mut target = Self::identity_of(model);
        target.model = Some(Arc::new(model.clone()));
        target.attributes = attributes(model);
        target
    }

    /// Capture a draft's data for policies and conditions. Its key cannot match a targeted grant.
    pub fn draft<M: Model>(model: &M) -> Self {
        let mut target = Self::of(model);
        target.identified = false;
        target
    }

    pub(crate) fn identity_of<M: Model>(model: &M) -> Self {
        let mut target = Self::new(M::META.morph, M::META.key.get(model));
        target.connection = model
            .__connection()
            .name()
            .or(M::META.connection)
            .map(str::to_owned);
        target.model_identity = true;
        target
    }

    /// Identify a model by a morph type and key alone, such as one typed on the command line.
    pub fn new(morph: impl Into<String>, key: impl fmt::Display) -> Self {
        let display = key.to_string();
        Self {
            morph: morph.into(),
            identified: !display.is_empty(),
            display,
            connection: None,
            model_identity: false,
            contexts: None,
            context_failed: false,
            model: None,
            attributes: Vec::new(),
        }
    }

    pub(crate) fn matches_connection(&self, connection: &Connection) -> bool {
        match self.connection.as_deref() {
            Some(name) => name == connection.name(),
            None => {
                !self.model_identity || db::manager().default_connection_name() == connection.name()
            }
        }
    }

    /// Name the contexts the record belongs to. A role with a context then counts for the record
    /// only while its context is active and among these; global roles count as before. An empty
    /// list leaves only the global roles.
    ///
    /// With no explicit list, active contexts of a different morph count. An active context
    /// of the record's own morph counts when its ID also matches the record.
    #[must_use]
    pub fn in_contexts(mut self, contexts: impl IntoIterator<Item = impl Into<Context>>) -> Self {
        let mut contexts: Vec<_> = contexts.into_iter().map(Into::into).collect();
        contexts.sort_unstable();
        contexts.dedup();
        self.contexts = Some(contexts);
        self.context_failed = false;
        self
    }

    /// Name the record's contexts with a fallible resolver. Absent entries are ignored.
    /// A failed resolution is recorded for the authorization check, including inside a batch.
    #[must_use]
    pub fn with_contexts_from<I, C>(mut self, resolve: impl FnOnce() -> laravel::Result<I>) -> Self
    where
        I: IntoIterator<Item = C>,
        C: Into<Option<Context>>,
    {
        match resolve() {
            Ok(contexts) => self.in_contexts(contexts.into_iter().filter_map(Into::into)),
            Err(_) => {
                self.contexts = None;
                self.context_failed = true;
                self
            }
        }
    }

    pub(crate) const fn context_failed(&self) -> bool {
        self.context_failed
    }

    /// The contexts the record names, `None` when it names none.
    #[must_use]
    pub fn contexts(&self) -> Option<&[Context]> {
        self.contexts.as_deref()
    }

    #[must_use]
    pub fn morph(&self) -> &str {
        &self.morph
    }

    pub(crate) fn morph_key(&self, kind: KeyType, driver: Driver) -> Option<Value<'static>> {
        self.identified
            .then(|| morph_key(self.id(), kind, driver))
            .flatten()
    }

    pub(crate) fn identity(&self) -> Option<(&str, &str)> {
        self.identified.then_some((self.morph(), self.id()))
    }

    /// The key as a string.
    pub fn id(&self) -> &str {
        &self.display
    }

    /// A column value captured by [`Target::of`]. Identity-only targets have no attributes.
    #[must_use]
    pub fn attribute(&self, name: &str) -> Option<&Value<'static>> {
        attribute(&self.attributes, name)
    }

    pub(crate) fn model(&self) -> Option<&(dyn Any + Send + Sync)> {
        self.model.as_deref()
    }

    /// The model data captured by [`Target::of`] or [`Target::draft`].
    pub fn record<M: Model>(&self) -> Option<&M> {
        self.model()?.downcast_ref()
    }
}

impl fmt::Debug for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Target")
            .field("morph", &self.morph)
            .field("identified", &self.identified)
            .field("display", &self.display)
            .field("contexts", &self.contexts)
            .finish()
    }
}

pub(crate) type Attributes = Vec<(&'static str, Value<'static>)>;

pub(crate) fn attributes<M: Model>(model: &M) -> Attributes {
    M::META
        .columns
        .iter()
        .map(|column| (column.name, (column.value)(model).into_owned()))
        .collect()
}

pub(crate) fn attribute<'a>(attributes: &'a Attributes, name: &str) -> Option<&'a Value<'static>> {
    attributes
        .iter()
        .find(|(column, _)| *column == name)
        .map(|(_, value)| value)
}

impl fmt::Display for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.morph, self.display)
    }
}
