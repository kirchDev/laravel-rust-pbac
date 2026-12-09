use std::cell::RefCell;
use std::collections::HashMap;
use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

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

/// Whether the task is inside a database transaction. What a transaction reads may be rolled
/// back, so nothing read there is remembered, and what was remembered before is not what the
/// transaction sees.
///
/// The framework has no question for this, but it answers it: work registered to run after the
/// commit runs at once outside a transaction, and waits inside one.
async fn in_transaction() -> bool {
    let ran = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&ran);
    let registered = laravel::db::after_commit(move || async move {
        flag.store(true, Ordering::Relaxed);
        Ok(())
    })
    .await;
    registered.is_err() || !ran.load(Ordering::Relaxed)
}

/// Run `future` with its own decision and permission cache.
///
/// The provider's middleware wraps every request in one. Wrap a queued job or a command in it too
/// when it checks many abilities. Outside a cache, and inside a database transaction, every check
/// queries the database.
pub async fn cached<F: Future>(future: F) -> F::Output {
    CACHE.scope(RefCell::default(), future).await
}

/// Forget everything the current cache holds. Every write to roles, permissions, grants or
/// assignments calls it, so a check after a write never sees the state before it.
pub fn forget_cached() {
    let _ = CACHE.try_with(|cache| *cache.borrow_mut() = Cache::default());
}

pub(crate) async fn permission(name: &str) -> Option<Option<Permission>> {
    if in_transaction().await {
        return None;
    }
    CACHE
        .try_with(|cache| cache.borrow().permissions.get(name).cloned())
        .ok()
        .flatten()
}

pub(crate) async fn remember_permission(name: &str, permission: Option<&Permission>) {
    if in_transaction().await {
        return;
    }
    let _ = CACHE.try_with(|cache| {
        cache
            .borrow_mut()
            .permissions
            .insert(name.to_owned(), permission.cloned());
    });
}

pub(crate) async fn decision(key: &str) -> Option<Option<Decision>> {
    if in_transaction().await {
        return None;
    }
    CACHE
        .try_with(|cache| cache.borrow().decisions.get(key).cloned())
        .ok()
        .flatten()
}

pub(crate) async fn remember_decision(key: String, decision: Option<&Decision>) {
    if in_transaction().await {
        return;
    }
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
