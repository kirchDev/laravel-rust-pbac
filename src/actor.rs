use std::future::Future;

use laravel::model::Model;

use crate::Target;

/// Resolve a login to the model that holds its PBAC roles.
///
/// Call the login methods on [`Pbac`](crate::Pbac) from the application's authorization policy.
/// The mapping is evaluated once per call, even for an entire batch.
pub trait HasPbacActor: Model {
    type Actor: Model;

    fn pbac_actor(&self) -> impl Future<Output = laravel::Result<Self::Actor>> + Send;
}

/// The actor's identity and model data at the time of capture.
///
/// Capture a loaded model before editing its key. Laravel's model API exposes the current key.
#[derive(Clone, Debug)]
pub struct ActorSnapshot(pub(crate) Target);

impl ActorSnapshot {
    pub fn of<M: Model>(model: &M) -> Self {
        Self(Target::of(model))
    }
}
