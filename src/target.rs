use std::fmt;

use laravel::db::{Expr, IntoExpr, Value};
use laravel::model::Model;

use crate::config::KeyType;
use crate::context::Context;
use crate::key::Key;

/// A model as PBAC stores it: its morph type and its key.
///
/// The morph type is Laravel for Rust's `Meta::morph`: the struct name in snake case unless
/// `#[model(morph = "..")]` sets one.
#[derive(Clone)]
pub struct Target {
    morph: String,
    key: Expr,
    display: String,
    contexts: Option<Vec<Context>>,
    attributes: Attributes,
}

impl fmt::Debug for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Target")
            .field("morph", &self.morph)
            .field("id", &self.display)
            .field("contexts", &self.contexts)
            .finish_non_exhaustive()
    }
}

impl Target {
    /// Identify `model` by its morph type and key.
    pub fn of<M: Model>(model: &M) -> Self {
        let key = M::META.key.get(model);
        Self {
            morph: M::META.morph.to_owned(),
            key: key.clone().into_expr(),
            display: key.to_string(),
            contexts: None,
            attributes: attributes(model),
        }
    }

    /// Identify a model by a morph type and key alone, such as one typed on the command line.
    pub fn new(morph: impl Into<String>, key: impl IntoExpr + fmt::Display) -> Self {
        let display = key.to_string();
        Self {
            morph: morph.into(),
            key: key.into_expr(),
            display,
            contexts: None,
            attributes: Vec::new(),
        }
    }

    pub(crate) fn from_key(morph: impl Into<String>, key: &Key, kind: KeyType) -> Self {
        Self {
            morph: morph.into(),
            key: key.bind(kind).into_expr(),
            display: key.to_string(),
            contexts: None,
            attributes: Vec::new(),
        }
    }

    /// Name the contexts the record belongs to. A role with a context then counts for the record
    /// only while its context is active and among these; global roles count as before. An empty
    /// list leaves only the global roles.
    ///
    /// A target that names no contexts belongs to every active one.
    #[must_use]
    pub fn in_contexts(mut self, contexts: impl IntoIterator<Item = impl Into<Context>>) -> Self {
        self.contexts = Some(contexts.into_iter().map(Into::into).collect());
        self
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

    pub(crate) fn key(&self) -> Expr {
        self.key.clone()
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
