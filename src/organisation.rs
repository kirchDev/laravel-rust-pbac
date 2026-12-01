use std::future::Future;

use crate::key::Key;

tokio::task_local! {
    static ORGANISATION: Option<Key>;
}

/// The organisation whose roles apply to the current task, if any.
///
/// The value only exists inside [`with_organisation`], so it ends with the future it wraps and
/// can't carry over into another request.
#[must_use]
pub fn current_organisation() -> Option<Key> {
    ORGANISATION.try_with(Clone::clone).ok().flatten()
}

/// Run `future` with `organisation` as the active organisation. Global roles apply as well.
pub async fn with_organisation<F: Future>(organisation: impl Into<Key>, future: F) -> F::Output {
    ORGANISATION.scope(Some(organisation.into()), future).await
}

/// Run `future` with no active organisation, so only global roles apply.
pub async fn without_organisation<F: Future>(future: F) -> F::Output {
    ORGANISATION.scope(None, future).await
}
