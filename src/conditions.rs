use std::any::Any;
use std::collections::BTreeMap;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use crate::{Context, PbacError, Permission};

/// The values passed to a role permission condition.
pub struct ConditionInput<'a> {
    /// The model making the check. Downcast it to the application type the condition expects.
    pub actor: &'a (dyn Any + Send + Sync),
    pub permission: &'a Permission,
    /// All active contexts, even those outside the record's named contexts.
    pub contexts: &'a [Context],
    /// The model passed to the check with its attributes as supplied by the caller.
    pub record: &'a (dyn Any + Send + Sync),
}

/// A condition's async result. Only `Ok(true)` allows the grant.
pub type ConditionFuture<'a> = Pin<Box<dyn Future<Output = laravel::Result<bool>> + Send + 'a>>;

type Callback = dyn for<'a> Fn(ConditionInput<'a>) -> ConditionFuture<'a> + Send + Sync;

/// The application callbacks that a stored condition name can refer to.
#[derive(Clone, Default)]
pub struct PermissionConditions {
    callbacks: BTreeMap<String, Arc<Callback>>,
}

impl PermissionConditions {
    /// Register a callback under a case-sensitive name. Repeating a name replaces its callback.
    ///
    /// # Errors
    ///
    /// Fails when `name` is empty.
    pub fn register(
        &mut self,
        name: impl Into<String>,
        callback: impl for<'a> Fn(ConditionInput<'a>) -> ConditionFuture<'a> + Send + Sync + 'static,
    ) -> Result<(), PbacError> {
        let name = name.into();
        if name.is_empty() {
            return Err(PbacError::InvalidConfig {
                setting: "conditions",
                reason: "a condition name must not be empty".to_owned(),
            });
        }
        self.callbacks.insert(name, Arc::new(callback));
        Ok(())
    }

    pub(crate) fn get(&self, name: &str) -> Option<&Callback> {
        self.callbacks.get(name).map(Arc::as_ref)
    }
}

impl fmt::Debug for PermissionConditions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_set().entries(self.callbacks.keys()).finish()
    }
}
