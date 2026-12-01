use std::cell::RefCell;
use std::collections::HashMap;
use std::future::Future;

use laravel::http::{Next, Request, Response, middleware};

use crate::decision::Decision;
use crate::models::Permission;

/// What one request has already looked up. A miss is cached as well: an ability with no
/// permission row is asked about on every policy check, and each would otherwise query again.
#[derive(Default)]
struct Cache {
    permissions: HashMap<String, Option<Permission>>,
    decisions: HashMap<String, Option<Decision>>,
}

tokio::task_local! {
    static CACHE: RefCell<Cache>;
}

/// Run `future` with its own decision and permission cache.
///
/// The provider's middleware wraps every request in one. Wrap a queued job or a command in it too
/// when it checks many abilities. Outside a cache, every check queries the database.
pub async fn cached<F: Future>(future: F) -> F::Output {
    CACHE.scope(RefCell::default(), future).await
}

/// Forget everything the current cache holds. Every write to roles, permissions, grants or
/// assignments calls it, so a check after a write never sees the state before it.
pub fn forget_cached() {
    let _ = CACHE.try_with(|cache| *cache.borrow_mut() = Cache::default());
}

pub(crate) fn permission(name: &str) -> Option<Option<Permission>> {
    CACHE
        .try_with(|cache| cache.borrow().permissions.get(name).cloned())
        .ok()
        .flatten()
}

pub(crate) fn remember_permission(name: &str, permission: Option<&Permission>) {
    let _ = CACHE.try_with(|cache| {
        cache
            .borrow_mut()
            .permissions
            .insert(name.to_owned(), permission.cloned());
    });
}

pub(crate) fn decision(key: &str) -> Option<Option<Decision>> {
    CACHE
        .try_with(|cache| cache.borrow().decisions.get(key).cloned())
        .ok()
        .flatten()
}

pub(crate) fn remember_decision(key: String, decision: Option<&Decision>) {
    let _ = CACHE.try_with(|cache| {
        cache.borrow_mut().decisions.insert(key, decision.cloned());
    });
}

/// Gives each request its own cache. [`PbacServiceProvider`](crate::PbacServiceProvider) adds it
/// to every route.
#[middleware]
pub async fn cache_per_request(request: Request, next: Next) -> Response {
    cached(next.run(request)).await
}
