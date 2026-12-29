use std::collections::{BTreeMap, btree_map::Entry};
use std::fmt;
use std::future::Future;

use laravel::db::Value;
use laravel::model::Model;
use laravel::str::Ulid;

use crate::error::PbacError;
use crate::target::{Attributes, Target, attribute, attributes};

/// The model a role belongs to: an organisation, a team, a project.
///
/// A context is stored as the model's morph type and its key as a string, whatever the key's
/// type, and both are compared exactly. The morph type is Laravel for Rust's `Meta::morph`: the
/// struct name in snake case unless `#[model(morph = "..")]` sets one.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Context {
    morph: String,
    id: String,
}

impl Context {
    /// The context `model` is.
    pub fn of<M: Model>(model: &M) -> Self {
        Self {
            morph: M::META.morph.to_owned(),
            id: M::META.key.get(model).to_string(),
        }
    }

    /// A context by morph type and key alone, such as one typed on the command line.
    pub fn new(morph: impl Into<String>, id: impl fmt::Display) -> Self {
        Self {
            morph: morph.into(),
            id: id.to_string(),
        }
    }

    #[must_use]
    pub fn morph(&self) -> &str {
        &self.morph
    }

    /// The model's key as a string.
    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Whether this is the model `morph` and `id` name, reading a ULID by value: its uppercase and
    /// lowercase spellings are one key.
    pub(crate) fn same_model(&self, morph: &str, id: &str) -> bool {
        self.morph == morph
            && (self.id == id
                || (self.id.len() == 26
                    && self.id.eq_ignore_ascii_case(id)
                    && self.id.parse::<Ulid>().is_ok()))
    }
}

impl fmt::Display for Context {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.morph, self.id)
    }
}

impl<M: Model> From<&M> for Context {
    fn from(model: &M) -> Self {
        Self::of(model)
    }
}

/// A model passed to [`with_contexts`]: its [`Context`] and the column values it was passed with.
///
/// Models of different types go into one call through [`ActiveContext::of`]:
/// `with_contexts([ActiveContext::of(&organisation), ActiveContext::of(&team)], ..)`.
#[derive(Clone, Debug)]
pub struct ActiveContext {
    context: Context,
    columns: Attributes,
}

impl ActiveContext {
    pub fn of<M: Model>(model: &M) -> Self {
        Self {
            context: Context::of(model),
            columns: attributes(model),
        }
    }

    #[must_use]
    pub const fn context(&self) -> &Context {
        &self.context
    }

    /// A column value of the model passed to [`with_contexts`].
    #[must_use]
    pub fn attribute(&self, name: &str) -> Option<&Value<'static>> {
        attribute(&self.columns, name)
    }
}

impl<M: Model> From<&M> for ActiveContext {
    fn from(model: &M) -> Self {
        Self::of(model)
    }
}

tokio::task_local! {
    static CONTEXTS: Vec<ActiveContext>;
}

/// The contexts whose roles apply to the current task, sorted, each once.
///
/// The set only exists inside [`with_contexts`], so it ends with the future it wraps and can't
/// carry over into another request. Outside, it is empty and only global roles apply.
#[must_use]
pub fn active_contexts() -> Vec<Context> {
    CONTEXTS
        .try_with(|active| active.iter().map(|entry| entry.context.clone()).collect())
        .unwrap_or_default()
}

pub(crate) fn active_context_values() -> Vec<ActiveContext> {
    CONTEXTS.try_with(Clone::clone).unwrap_or_default()
}

/// Run `future` with `contexts` active: a role of any of them applies, and so does every global
/// role. Inside another call, the outer set applies again once `future` is done.
///
/// The order of `contexts` makes no difference, and a model passed twice counts once.
///
/// # Errors
///
/// Fails before `future` runs when two entries are the same model with different column
/// values; the set that was active stays active. Otherwise returns what `future` returns.
pub async fn with_contexts<T, F>(
    contexts: impl IntoIterator<Item = impl Into<ActiveContext>>,
    future: F,
) -> laravel::Result<T>
where
    F: Future<Output = laravel::Result<T>>,
{
    let mut active: BTreeMap<Context, ActiveContext> = BTreeMap::new();
    for entry in contexts {
        let entry = entry.into();
        match active.entry(entry.context.clone()) {
            Entry::Occupied(known) if known.get().columns != entry.columns => {
                return Err(PbacError::ConflictingContexts {
                    context: entry.context.to_string(),
                }
                .into());
            }
            Entry::Occupied(_) => {}
            Entry::Vacant(slot) => {
                slot.insert(entry);
            }
        }
    }
    CONTEXTS.scope(active.into_values().collect(), future).await
}

/// Run `future` with no active context, so only global roles apply.
pub async fn without_contexts<F: Future>(future: F) -> F::Output {
    CONTEXTS.scope(Vec::new(), future).await
}

/// The contexts a check counts: every active one when the record names none, else those the
/// record names that are active too.
pub(crate) fn effective(record: Option<&[Context]>) -> Vec<Context> {
    let active = active_contexts();
    match record {
        None => active,
        Some(named) => active
            .into_iter()
            .filter(|context| named.contains(context))
            .collect(),
    }
}

pub(crate) fn effective_for(target: Option<&Target>, active: &[Context]) -> Vec<Context> {
    let named = target.and_then(Target::contexts);
    let identity = target.and_then(Target::identity);
    active
        .iter()
        .filter(|context| match named {
            Some(named) => named.binary_search(context).is_ok(),
            None => {
                identity.is_none_or(|(morph, id)| context.morph() != morph || context.id() == id)
            }
        })
        .cloned()
        .collect()
}

/// Where a role call looks for its role and changes assignments: among the global roles, or among
/// the roles of one context.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    /// The one active context. Fails when none or several are active.
    Active,
    /// The global roles.
    Global,
    /// The roles of this context, whether it is active or not.
    Context(Context),
}

impl Place {
    /// The roles of the context `model` is.
    pub fn of<M: Model>(model: &M) -> Self {
        Self::Context(Context::of(model))
    }

    /// The context the place stands for, `None` for the global roles.
    pub(crate) fn resolve(self) -> Result<Option<Context>, PbacError> {
        match self {
            Self::Global => Ok(None),
            Self::Context(context) => Ok(Some(context)),
            Self::Active => {
                let mut active = active_contexts();
                match active.len() {
                    0 => Err(PbacError::NoActiveContext),
                    1 => Ok(active.pop()),
                    _ => Err(PbacError::SeveralActiveContexts),
                }
            }
        }
    }
}

impl From<Context> for Place {
    fn from(context: Context) -> Self {
        Self::Context(context)
    }
}

impl From<&Context> for Place {
    fn from(context: &Context) -> Self {
        Self::Context(context.clone())
    }
}

impl From<Option<Context>> for Place {
    fn from(context: Option<Context>) -> Self {
        context.map_or(Self::Global, Self::Context)
    }
}

/// How a place reads in a message: `global`, or the context as `type:id`.
pub(crate) fn describe(context: Option<&Context>) -> String {
    context.map_or_else(|| "global".to_owned(), ToString::to_string)
}
