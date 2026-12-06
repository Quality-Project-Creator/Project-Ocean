//! File write lock manager.
//!
//! Hands out exclusive write leases over sets of paths so two sub-agents never
//! write to overlapping paths at once. Paths are compared lexically (no
//! filesystem access): two paths conflict when one is a prefix of the other
//! component-wise, i.e. the same file or a file inside a locked directory, so
//! `src/foo` and `src/foobar` do not conflict.
//!
//! Waiters queue in arrival order and are granted all of their paths at once,
//! which makes overlapping requests impossible to deadlock and impossible to
//! grant partially. Every state change notifies the queued waiters; they
//! re-check and only the eligible ones proceed.

use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{bail, Result};
use chrono::{DateTime, Utc};
use serde::Serialize;
use tokio::sync::Notify;
use uuid::Uuid;

/// One held lease, as reported by [`FileLockManager::snapshot`].
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct LeaseInfo {
    pub task_id: Uuid,
    /// Normalised paths the lease covers.
    pub paths: Vec<PathBuf>,
    pub acquired_at: DateTime<Utc>,
}

#[derive(Debug)]
struct Held {
    id: u64,
    task_id: Uuid,
    paths: Vec<PathBuf>,
    acquired_at: DateTime<Utc>,
    expires_at: Option<Instant>,
}

#[derive(Debug)]
struct Waiter {
    id: u64,
    paths: Vec<PathBuf>,
    notify: Arc<Notify>,
}

#[derive(Debug, Default)]
struct Inner {
    next_id: u64,
    held: Vec<Held>,
    queue: Vec<Waiter>,
}

impl Inner {
    fn next_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    /// `upto` is how many queued waiters count as earlier than the request.
    fn grantable(&self, wanted: &[PathBuf], upto: usize) -> bool {
        !self.held.iter().any(|held| overlaps(&held.paths, wanted))
            && !self.queue[..upto]
                .iter()
                .any(|waiter| overlaps(&waiter.paths, wanted))
    }

    fn grant(
        &mut self,
        task_id: Uuid,
        paths: Vec<PathBuf>,
        ttl: Option<Duration>,
        waiter_id: Option<u64>,
    ) -> u64 {
        let id = self.next_id();
        self.held.push(Held {
            id,
            task_id,
            paths,
            acquired_at: Utc::now(),
            expires_at: ttl.map(|ttl| Instant::now() + ttl),
        });
        if let Some(waiter_id) = waiter_id {
            self.queue.retain(|waiter| waiter.id != waiter_id);
        }
        id
    }

    fn release(&mut self, lease_id: u64) {
        self.held.retain(|held| held.id != lease_id);
        self.notify_waiters();
    }

    fn notify_waiters(&self) {
        for waiter in &self.queue {
            waiter.notify.notify_one();
        }
    }
}

/// Exclusive write leases over sets of paths. Cheap to clone, shareable
/// between tasks.
#[derive(Clone, Debug)]
pub struct FileLockManager {
    inner: Arc<Mutex<Inner>>,
}

impl Default for FileLockManager {
    fn default() -> Self {
        Self::new()
    }
}

impl FileLockManager {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(Inner::default())),
        }
    }

    /// Wait until every path in `paths` is free, then take all of them at once.
    /// An empty `paths` slice locks nothing.
    pub async fn acquire(&self, task_id: Uuid, paths: &[PathBuf]) -> Result<WriteLease> {
        self.wait_for(task_id, paths, None).await
    }

    /// Non-blocking [`acquire`](Self::acquire): `None` when a held lease or an
    /// earlier waiter overlaps any of `paths`.
    pub fn try_acquire(&self, task_id: Uuid, paths: &[PathBuf]) -> Option<WriteLease> {
        let wanted = wanted_paths(paths).ok()?;
        let mut inner = lock(&self.inner);
        if !inner.grantable(&wanted, inner.queue.len()) {
            return None;
        }
        let id = inner.grant(task_id, wanted.clone(), None, None);
        Some(WriteLease {
            inner: Arc::clone(&self.inner),
            id,
            task_id,
            paths: wanted,
        })
    }

    /// [`acquire`](Self::acquire) that gives up after `timeout`.
    pub async fn acquire_timeout(
        &self,
        task_id: Uuid,
        paths: &[PathBuf],
        timeout: Duration,
    ) -> Result<WriteLease> {
        let requested = display(paths);
        tokio::time::timeout(timeout, self.wait_for(task_id, paths, None))
            .await
            .map_err(|_| {
                anyhow::anyhow!(
                    "timed out after {timeout:?} waiting for write locks on {requested}"
                )
            })?
    }

    /// [`acquire`](Self::acquire) whose lease expires after `ttl`; the paths
    /// stay locked until [`reap_expired`](Self::reap_expired) runs.
    pub async fn acquire_with_ttl(
        &self,
        task_id: Uuid,
        paths: &[PathBuf],
        ttl: Duration,
    ) -> Result<WriteLease> {
        self.wait_for(task_id, paths, Some(ttl)).await
    }

    /// Release every lease whose TTL has passed and report the task ids that
    /// lost them.
    pub fn reap_expired(&self) -> Vec<Uuid> {
        let now = Instant::now();
        let mut inner = lock(&self.inner);
        let mut expired = Vec::new();
        inner.held.retain(|held| match held.expires_at {
            Some(at) if at <= now => {
                expired.push(held.task_id);
                false
            }
            _ => true,
        });
        if !expired.is_empty() {
            inner.notify_waiters();
        }
        expired
    }

    /// Every lease currently held, in acquisition order.
    pub fn snapshot(&self) -> Vec<LeaseInfo> {
        let inner = lock(&self.inner);
        inner
            .held
            .iter()
            .map(|held| LeaseInfo {
                task_id: held.task_id,
                paths: held.paths.clone(),
                acquired_at: held.acquired_at,
            })
            .collect()
    }

    /// Release every lease held by `task_id`, whatever still owns the handles.
    /// For a task that failed or was cancelled.
    pub fn release_task(&self, task_id: Uuid) {
        let mut inner = lock(&self.inner);
        inner.held.retain(|held| held.task_id != task_id);
        inner.notify_waiters();
    }

    async fn wait_for(
        &self,
        task_id: Uuid,
        paths: &[PathBuf],
        ttl: Option<Duration>,
    ) -> Result<WriteLease> {
        let wanted = wanted_paths(paths)?;
        let notify = Arc::new(Notify::new());
        let waiter_id = {
            let mut inner = lock(&self.inner);
            let id = inner.next_id();
            inner.queue.push(Waiter {
                id,
                paths: wanted.clone(),
                notify: Arc::clone(&notify),
            });
            id
        };
        // Leaves the queue on every exit path, so a timed-out or cancelled
        // waiter cannot keep blocking the ones behind it.
        let _guard = WaiterGuard {
            inner: Arc::clone(&self.inner),
            waiter_id,
        };
        loop {
            let notified = notify.notified();
            {
                let mut inner = lock(&self.inner);
                let upto = inner
                    .queue
                    .iter()
                    .position(|waiter| waiter.id == waiter_id)
                    .unwrap_or(inner.queue.len());
                if inner.grantable(&wanted, upto) {
                    let id = inner.grant(task_id, wanted.clone(), ttl, Some(waiter_id));
                    return Ok(WriteLease {
                        inner: Arc::clone(&self.inner),
                        id,
                        task_id,
                        paths: wanted,
                    });
                }
            }
            notified.await;
        }
    }
}

/// Exclusive write access to a set of paths. Releases on drop; hold it for as
/// long as the writes last, across awaits included.
pub struct WriteLease {
    inner: Arc<Mutex<Inner>>,
    id: u64,
    task_id: Uuid,
    paths: Vec<PathBuf>,
}

impl std::fmt::Debug for WriteLease {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WriteLease")
            .field("id", &self.id)
            .field("task_id", &self.task_id)
            .field("paths", &self.paths)
            .finish()
    }
}

impl WriteLease {
    pub fn task_id(&self) -> Uuid {
        self.task_id
    }

    /// Normalised paths this lease covers.
    pub fn paths(&self) -> &[PathBuf] {
        &self.paths
    }

    /// Release now; dropping the lease does the same.
    pub fn release(self) {}
}

impl Drop for WriteLease {
    fn drop(&mut self) {
        lock(&self.inner).release(self.id);
    }
}

struct WaiterGuard {
    inner: Arc<Mutex<Inner>>,
    waiter_id: u64,
}

impl Drop for WaiterGuard {
    fn drop(&mut self) {
        let mut inner = lock(&self.inner);
        let queued = inner.queue.len();
        inner.queue.retain(|waiter| waiter.id != self.waiter_id);
        if inner.queue.len() != queued {
            inner.notify_waiters();
        }
    }
}

fn lock(inner: &Mutex<Inner>) -> MutexGuard<'_, Inner> {
    inner.lock().unwrap_or_else(PoisonError::into_inner)
}

fn wanted_paths(paths: &[PathBuf]) -> Result<Vec<PathBuf>> {
    let wanted: Vec<PathBuf> = paths.iter().map(|path| normalise(path)).collect();
    if let Some(index) = wanted.iter().position(|path| path.as_os_str().is_empty()) {
        bail!(
            "write path `{}` normalises to an empty path; pass a file or directory inside the project",
            paths[index].display()
        );
    }
    Ok(wanted)
}

/// Lexical normalisation: drop `.`, resolve `..` where possible, drop trailing
/// separators. The filesystem is never touched.
fn normalise(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => match out.components().next_back() {
                Some(Component::Normal(_)) => {
                    out.pop();
                }
                _ => out.push(".."),
            },
            _ => out.push(component.as_os_str()),
        }
    }
    out
}

fn overlaps(left: &[PathBuf], right: &[PathBuf]) -> bool {
    left.iter().any(|a| right.iter().any(|b| conflicts(a, b)))
}

/// Equal paths, or one is a parent directory of the other, compared
/// component-wise so `src/foo` does not conflict with `src/foobar`.
fn conflicts(a: &Path, b: &Path) -> bool {
    let mut left = a.components();
    let mut right = b.components();
    loop {
        match (left.next(), right.next()) {
            (Some(x), Some(y)) if x == y => {}
            (Some(_), Some(_)) => return false,
            _ => return true,
        }
    }
}

fn display(paths: &[PathBuf]) -> String {
    paths
        .iter()
        .map(|path| path.display().to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::mpsc;

    const SETTLE: Duration = Duration::from_millis(20);

    #[test]
    fn normalise_resolves_dot_segments_without_the_filesystem() {
        assert_eq!(normalise(Path::new("a/./b")), PathBuf::from("a/b"));
        assert_eq!(normalise(Path::new("a/x/../b")), PathBuf::from("a/b"));
        assert_eq!(normalise(Path::new("src/")), PathBuf::from("src"));
        assert_eq!(normalise(Path::new("../a")), PathBuf::from("../a"));
        assert_eq!(normalise(Path::new("a/../..")), PathBuf::from(".."));
        assert_eq!(normalise(Path::new("/a/../b")), PathBuf::from("/b"));
    }

    #[test]
    fn manager_and_lease_are_send_sync_and_static() {
        fn assert_send_sync<T: Send + Sync + 'static>() {}
        assert_send_sync::<FileLockManager>();
        assert_send_sync::<WriteLease>();
    }

    #[tokio::test]
    async fn same_file_conflict_serves_waiters_in_arrival_order() {
        let manager = FileLockManager::new();
        let first = Uuid::new_v4();
        let second = Uuid::new_v4();
        let third = Uuid::new_v4();
        let path = [PathBuf::from("src/lib.rs")];

        let held = manager.acquire(first, &path).await.unwrap();

        let (tx, mut rx) = mpsc::unbounded_channel();
        for id in [second, third] {
            let manager = manager.clone();
            let tx = tx.clone();
            let path = path.clone();
            tokio::spawn(async move {
                let lease = manager.acquire(id, &path).await.unwrap();
                tx.send(id).unwrap();
                lease.release();
            });
            tokio::time::sleep(SETTLE).await;
        }

        assert!(
            rx.try_recv().is_err(),
            "nothing may run while the path is held"
        );
        held.release();

        assert_eq!(rx.recv().await, Some(second));
        assert_eq!(rx.recv().await, Some(third));
    }

    #[tokio::test]
    async fn disjoint_paths_are_granted_concurrently() {
        let manager = FileLockManager::new();
        let a = manager
            .try_acquire(Uuid::new_v4(), &[PathBuf::from("src/a.rs")])
            .unwrap();
        let b = manager
            .try_acquire(Uuid::new_v4(), &[PathBuf::from("src/b.rs")])
            .unwrap();

        assert_eq!(manager.snapshot().len(), 2);
        drop(a);
        drop(b);
        assert!(manager.snapshot().is_empty());
    }

    #[tokio::test]
    async fn releasing_wakes_a_waiter() {
        let manager = FileLockManager::new();
        let held = manager
            .acquire(Uuid::new_v4(), &[PathBuf::from("docs/readme.md")])
            .await
            .unwrap();

        let waiter = {
            let manager = manager.clone();
            tokio::spawn(async move {
                manager
                    .acquire(Uuid::new_v4(), &[PathBuf::from("docs/readme.md")])
                    .await
                    .unwrap()
            })
        };
        tokio::time::sleep(SETTLE).await;
        assert!(
            !waiter.is_finished(),
            "the waiter must block while the path is held"
        );

        held.release();
        let lease = tokio::time::timeout(Duration::from_millis(500), waiter)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(lease.paths(), &[PathBuf::from("docs/readme.md")]);
    }

    #[tokio::test]
    async fn parent_directory_overlaps_but_sibling_prefix_does_not() {
        let manager = FileLockManager::new();
        let file = manager
            .try_acquire(Uuid::new_v4(), &[PathBuf::from("src/foo")])
            .unwrap();

        assert!(manager
            .try_acquire(Uuid::new_v4(), &[PathBuf::from("src")])
            .is_none());
        assert!(manager
            .try_acquire(Uuid::new_v4(), &[PathBuf::from("src/foo/bar.rs")])
            .is_none());
        assert!(manager
            .try_acquire(Uuid::new_v4(), &[PathBuf::from("src/foobar")])
            .is_some());
        drop(file);

        let directory = manager
            .try_acquire(Uuid::new_v4(), &[PathBuf::from("src")])
            .unwrap();
        assert!(manager
            .try_acquire(Uuid::new_v4(), &[PathBuf::from("src/foo")])
            .is_none());
        assert!(manager
            .try_acquire(Uuid::new_v4(), &[PathBuf::from("srcx")])
            .is_some());
        drop(directory);
    }

    #[tokio::test]
    async fn equivalent_spellings_of_one_path_conflict() {
        let manager = FileLockManager::new();
        let _held = manager
            .try_acquire(Uuid::new_v4(), &[PathBuf::from("a/b")])
            .unwrap();

        for spelling in ["a/./b", "a/x/../b", "a/b/", "a//b", "./a/b"] {
            assert!(
                manager
                    .try_acquire(Uuid::new_v4(), &[PathBuf::from(spelling)])
                    .is_none(),
                "{spelling} must conflict with a/b"
            );
        }
        assert!(manager
            .try_acquire(Uuid::new_v4(), &[PathBuf::from("a/bc")])
            .is_some());
    }

    #[tokio::test]
    async fn a_later_request_cannot_barge_ahead_of_an_earlier_waiter() {
        let manager = FileLockManager::new();
        let blocker = manager
            .acquire(Uuid::new_v4(), &[PathBuf::from("src/b.rs")])
            .await
            .unwrap();

        // Waits for both files while only src/b.rs is taken.
        let waiter = {
            let manager = manager.clone();
            tokio::spawn(async move {
                manager
                    .acquire(
                        Uuid::new_v4(),
                        &[PathBuf::from("src/a.rs"), PathBuf::from("src/b.rs")],
                    )
                    .await
                    .unwrap()
            })
        };
        tokio::time::sleep(SETTLE).await;

        assert!(
            manager
                .try_acquire(Uuid::new_v4(), &[PathBuf::from("src/a.rs")])
                .is_none(),
            "src/a.rs is free but the queued waiter asked for it first"
        );

        blocker.release();
        let lease = tokio::time::timeout(Duration::from_millis(500), waiter)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(lease.paths().len(), 2);
    }

    #[tokio::test]
    async fn overlapping_multi_path_requests_are_granted_atomically() {
        let manager = FileLockManager::new();
        let blocker = manager
            .acquire(Uuid::new_v4(), &[PathBuf::from("x")])
            .await
            .unwrap();

        let first = {
            let manager = manager.clone();
            tokio::spawn(async move {
                manager
                    .acquire(Uuid::new_v4(), &[PathBuf::from("x"), PathBuf::from("y")])
                    .await
                    .unwrap()
            })
        };
        tokio::time::sleep(SETTLE).await;
        let second = {
            let manager = manager.clone();
            tokio::spawn(async move {
                manager
                    .acquire(Uuid::new_v4(), &[PathBuf::from("y"), PathBuf::from("z")])
                    .await
                    .unwrap()
            })
        };
        tokio::time::sleep(SETTLE).await;
        assert_eq!(manager.snapshot().len(), 1);

        blocker.release();
        let held = tokio::time::timeout(Duration::from_millis(500), first)
            .await
            .unwrap()
            .unwrap();
        tokio::time::sleep(SETTLE).await;
        assert!(
            !second.is_finished(),
            "y is held, so the second request waits"
        );
        assert_eq!(manager.snapshot().len(), 1, "no partial grant");

        drop(held);
        let other = tokio::time::timeout(Duration::from_millis(500), second)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(other.paths().len(), 2);
    }

    #[tokio::test]
    async fn acquire_timeout_errors_while_the_path_is_held() {
        let manager = FileLockManager::new();
        let held = manager
            .acquire(Uuid::new_v4(), &[PathBuf::from("src/main.rs")])
            .await
            .unwrap();

        let err = manager
            .acquire_timeout(
                Uuid::new_v4(),
                &[PathBuf::from("src/main.rs")],
                Duration::from_millis(50),
            )
            .await
            .unwrap_err();
        let message = format!("{err:#}");
        assert!(message.contains("src/main.rs"), "{message}");
        assert_eq!(manager.snapshot().len(), 1, "the holder keeps its lease");

        held.release();
        assert!(manager
            .try_acquire(Uuid::new_v4(), &[PathBuf::from("src/main.rs")])
            .is_some());
    }

    #[tokio::test]
    async fn a_waiter_that_times_out_stops_blocking_later_requests() {
        let manager = FileLockManager::new();
        let holder = manager
            .acquire(Uuid::new_v4(), &[PathBuf::from("src/b.rs")])
            .await
            .unwrap();

        let err = manager
            .acquire_timeout(
                Uuid::new_v4(),
                &[PathBuf::from("src/a.rs"), PathBuf::from("src/b.rs")],
                Duration::from_millis(50),
            )
            .await
            .unwrap_err();
        assert!(format!("{err:#}").contains("src/a.rs"));

        assert!(
            manager
                .try_acquire(Uuid::new_v4(), &[PathBuf::from("src/a.rs")])
                .is_some(),
            "only the departed waiter was holding src/a.rs back"
        );
        drop(holder);
    }

    #[tokio::test]
    async fn reaping_an_expired_lease_frees_the_path() {
        let manager = FileLockManager::new();
        let task = Uuid::new_v4();
        let lease = manager
            .acquire_with_ttl(
                task,
                &[PathBuf::from("src/a.rs")],
                Duration::from_millis(40),
            )
            .await
            .unwrap();

        assert!(manager.reap_expired().is_empty());
        assert!(manager
            .try_acquire(Uuid::new_v4(), &[PathBuf::from("src/a.rs")])
            .is_none());

        tokio::time::sleep(Duration::from_millis(60)).await;
        assert_eq!(manager.reap_expired(), vec![task]);

        let next = manager
            .try_acquire(Uuid::new_v4(), &[PathBuf::from("src/a.rs")])
            .expect("the path is free once the expired lease is reaped");
        drop(lease);
        let held = manager.snapshot();
        assert_eq!(
            held.len(),
            1,
            "dropping a reaped lease must not take the new one"
        );
        assert_eq!(held[0].task_id, next.task_id());
    }

    #[tokio::test]
    async fn release_task_frees_every_lease_of_that_task() {
        let manager = FileLockManager::new();
        let task = Uuid::new_v4();
        let other = Uuid::new_v4();
        let _one = manager
            .acquire(task, &[PathBuf::from("src/a.rs")])
            .await
            .unwrap();
        let _two = manager
            .acquire(task, &[PathBuf::from("src/b.rs")])
            .await
            .unwrap();
        let _three = manager
            .acquire(other, &[PathBuf::from("src/c.rs")])
            .await
            .unwrap();

        assert!(manager
            .try_acquire(Uuid::new_v4(), &[PathBuf::from("src/b.rs")])
            .is_none());

        manager.release_task(task);

        assert!(manager
            .try_acquire(Uuid::new_v4(), &[PathBuf::from("src/b.rs")])
            .is_some());
        let tasks: Vec<Uuid> = manager.snapshot().iter().map(|l| l.task_id).collect();
        assert_eq!(tasks, vec![other]);
    }

    #[tokio::test]
    async fn snapshot_reports_held_leases() {
        let manager = FileLockManager::new();
        let task = Uuid::new_v4();
        let before = Utc::now();
        let lease = manager
            .acquire(task, &[PathBuf::from("src/./a.rs"), PathBuf::from("docs/")])
            .await
            .unwrap();

        let snapshot = manager.snapshot();
        assert_eq!(snapshot.len(), 1);
        assert_eq!(snapshot[0].task_id, task);
        assert_eq!(
            snapshot[0].paths,
            vec![PathBuf::from("src/a.rs"), PathBuf::from("docs")]
        );
        assert!(snapshot[0].acquired_at >= before);
        assert_eq!(lease.task_id(), task);
        assert_eq!(lease.paths(), snapshot[0].paths.as_slice());

        lease.release();
        assert!(manager.snapshot().is_empty());
    }

    #[tokio::test]
    async fn a_path_that_normalises_to_nothing_is_rejected() {
        let manager = FileLockManager::new();
        assert!(manager
            .acquire(Uuid::new_v4(), &[PathBuf::from(".")])
            .await
            .is_err());
        assert!(manager
            .try_acquire(Uuid::new_v4(), &[PathBuf::from("")])
            .is_none());
        assert!(manager.snapshot().is_empty());
    }
}
