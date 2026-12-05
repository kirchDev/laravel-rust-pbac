use std::fmt;

use laravel::db::{Expr, IntoExpr};
use laravel::model::Model;

use crate::config::KeyType;
use crate::key::Key;

/// A model as PBAC stores it: its morph type and its key.
///
/// The morph type is Laravel for Rust's `Meta::morph`: the struct name in snake case unless
/// `#[model(morph = "..")]` sets one.
#[derive(Clone, Debug)]
pub struct Target {
    morph: String,
    key: Expr,
    display: String,
}

impl Target {
    /// Identify `model` by its morph type and key.
    pub fn of<M: Model>(model: &M) -> Self {
        let key = M::META.key.get(model);
        Self {
            morph: M::META.morph.to_owned(),
            key: key.clone().into_expr(),
            display: key.to_string(),
        }
    }

    /// Identify a model by a morph type and key alone, such as one typed on the command line.
    pub fn new(morph: impl Into<String>, key: impl IntoExpr + fmt::Display) -> Self {
        let display = key.to_string();
        Self {
            morph: morph.into(),
            key: key.into_expr(),
            display,
        }
    }

    pub(crate) fn from_key(morph: impl Into<String>, key: &Key, kind: KeyType) -> Self {
        Self {
            morph: morph.into(),
            key: key.bind(kind).into_expr(),
            display: key.to_string(),
        }
    }

    #[must_use]
    pub fn morph(&self) -> &str {
        &self.morph
    }

    pub(crate) fn key(&self) -> Expr {
        self.key.clone()
    }
}

impl fmt::Display for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.morph, self.display)
    }
}
