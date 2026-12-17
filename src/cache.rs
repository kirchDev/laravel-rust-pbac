use std::cell::RefCell;
use std::collections::HashMap;
use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use laravel::db::Connection;
use laravel::http::{Next, Request, Response, middleware};
use tokio::sync::OnceCell;

use crate::config::PbacConfig;
use crate::decision::Decision;
use crate::models::Permission;
use crate::policy_store::StoredPolicy;

#[derive(Default)]
struct Cache {
    generation: u64,
    connections: Vec<(Connection, ConnectionCache)>,
}

type EntryList = Arc<[StoredPolicy]>;
type EntryCell = Arc<OnceCell<EntryList>>;

#[derive(Default)]
struct ConnectionCache {
    permissions: HashMap<String, HashMap<String, Option<Permission>>>,
    decisions: HashMap<String, Option<Decision>>,
    policy_entries: HashMap<[String; 3], EntryCell>,
}

impl Cache {
    fn for_connection(&mut self, connection: &Connection) -> &mut ConnectionCache {
        // Handles to one connection borrow the same configuration. A connection replaced under
        // the same name must not inherit the previous database's authorization data.
        let index = self
            .connections
            .iter()
            .position(|(known, _)| std::ptr::eq(known.configuration(), connection.configuration()))
            .unwrap_or_else(|| {
                self.connections
                    .push((connection.clone(), ConnectionCache::default()));
                self.connections.len() - 1
            });
        &mut self.connections[index].1
    }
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

/// Run `future` with its own role decision, permission and policy entry cache.
///
/// The provider's middleware wraps every request in one. Wrap a queued job or a command in it too
/// when it checks many abilities. Outside a cache, and inside a database transaction, every check
/// queries the database.
pub async fn cached<F: Future>(future: F) -> F::Output {
    CACHE.scope(RefCell::default(), future).await
}

/// Forget everything the current cache holds. Every write to roles, permissions, grants or
/// assignments or policy entries calls it, so a check after a write sees the change.
pub fn forget_cached() {
    let _ = CACHE.try_with(|cache| {
        let mut cache = cache.borrow_mut();
        cache.generation += 1;
        cache.connections.clear();
    });
}

pub(crate) fn generation() -> Option<u64> {
    CACHE.try_with(|cache| cache.borrow().generation).ok()
}

async fn with_cache<T>(
    connection: &Connection,
    generation: Option<u64>,
    use_cache: impl FnOnce(&mut ConnectionCache) -> T,
) -> Option<T> {
    if CACHE.try_with(|_| ()).is_err() || in_transaction().await {
        return None;
    }
    CACHE
        .try_with(|cache| {
            let mut cache = cache.borrow_mut();
            // A write can invalidate the cache while the read awaits the database.
            generation
                .is_none_or(|generation| generation == cache.generation)
                .then(|| use_cache(cache.for_connection(connection)))
        })
        .ok()
        .flatten()
}

pub(crate) async fn permission(
    connection: &Connection,
    table: &str,
    name: &str,
) -> Option<Option<Permission>> {
    with_cache(connection, None, |cache| {
        cache.permissions.get(table)?.get(name).cloned()
    })
    .await
    .flatten()
}

pub(crate) async fn remember_permission(
    connection: &Connection,
    table: &str,
    name: &str,
    permission: Option<&Permission>,
    generation: Option<u64>,
) {
    with_cache(connection, generation, |cache| {
        cache
            .permissions
            .entry(table.to_owned())
            .or_default()
            .insert(name.to_owned(), permission.cloned());
    })
    .await;
}

pub(crate) async fn decision(connection: &Connection, key: &str) -> Option<Option<Decision>> {
    with_cache(connection, None, |cache| cache.decisions.get(key).cloned())
        .await
        .flatten()
}

pub(crate) async fn remember_decision(
    connection: &Connection,
    key: String,
    decision: Option<&Decision>,
    generation: Option<u64>,
) {
    with_cache(connection, generation, |cache| {
        cache.decisions.insert(key, decision.cloned())
    })
    .await;
}

pub(crate) async fn policy_entries(
    connection: &Connection,
    config: &PbacConfig,
) -> Option<EntryCell> {
    with_cache(connection, None, |cache| {
        let tables = [
            config.tables.policies.clone(),
            config.tables.policy_has_permissions.clone(),
            config.columns.permission_pivot_key.clone(),
        ];
        Arc::clone(cache.policy_entries.entry(tables).or_default())
    })
    .await
}

/// Gives each request its own cache. [`PbacServiceProvider`](crate::PbacServiceProvider) adds it
/// to every route.
#[middleware]
pub async fn cache_per_request(request: Request, next: Next) -> Response {
    cached(next.run(request)).await
}
