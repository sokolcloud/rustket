//! The offline cache of an account (the core's `rustket_core::cache::account`
//! rules): opened when a user is signed in, written after every batch once
//! the workspace is live, deleted at every sign-out, at the sign-in of
//! another user and at the removal of its server; at the start an account
//! without a saved user deletes its leftovers (`restore::start`) and the
//! directories of removed servers go ([`sweep`]). While the saved data is
//! shown (before the first load of the sign-in) the state says so
//! (`AccountSnapshot::saved_data`). The directories are opened and deleted
//! only here. A suspension queues the last batch and hands the open cache
//! to `suspend`, which waits for its flush ([`suspended`]); the actor's
//! shutdown closes it ([`close`]). Once a suspension is answered
//! (`lifecycle::at_rest`) no pass opens, writes or reads the cache until the
//! resume: what the passes would have written and asked for is held
//! ([`CacheState::held`]) and goes out with the first pass after it. Only what
//! is unsent is still written then, for a host that keeps it and asks for that
//! ([`unsent`]).
//!
//! Nothing here waits in the actor: the open, the wait for a busy directory
//! and every deletion run in tasks of their own and post back (`Done::Cache`)
//! or report to [`OfflineShared`]. An open's result is never dropped: the
//! actor gives it to the core, the drain of an ended actor
//! (`login::revoke_queued`) or the open task itself (when both are gone)
//! hands it to [`OfflineShared::stale`].

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use rustket_core::ServerId;
use rustket_core::cache::account::AccountCache;
use rustket_core::cache::account::{
    OpenOutcome, OpenRequest, Pass, PurgeJob, PurgedDirs, SeedAsk, apply_seed,
};
use rustket_core::cache::{Batch, CacheHandle, CachedTimeline, Opened, server_dir};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;

pub(crate) mod unsent;

use super::actor::{Actor, Done};
use super::lifecycle;
use crate::dto::account::SavedData;
use crate::{AppShared, runtime};

/// How long a sign-out or a removal waits for the saved data to be deleted
/// (as the downloads, `download::SETTLE`).
const SETTLE: Duration = Duration::from_secs(10);

/// The first hold of the writes after a failed write.
const HOLD_FIRST: Duration = Duration::from_secs(10);
/// The longest hold.
const HOLD_MAX: Duration = Duration::from_secs(5 * 60);

/// The offline caches of all accounts: an account's directory is
/// `server_dir(base, sid)`, unique per server entry (a server added again
/// gets a new id).
pub(crate) struct OfflineShared {
    /// `<data_dir>/offline`.
    pub(crate) base: PathBuf,
    /// Directories busy with a deletion (the core's rule: no open of a busy
    /// directory). A leaf lock, held only for the map's own short
    /// operations (`pass`'s busy check, `into_purge`, `stale_open`,
    /// `deleting`, `deleted`, `busy`, `is_empty`): nothing else is taken while it is
    /// held, and nothing under it awaits, logs, calls the host or drops a
    /// foreign object. A saved state is applied without it
    /// (`AccountCache::install`).
    purged: Mutex<PurgedDirs>,
    /// Grows after every reported deletion ([`Self::wait_free`]).
    freed: watch::Sender<u64>,
}

impl OfflineShared {
    pub(crate) fn new(base: PathBuf) -> Arc<Self> {
        Arc::new(Self {
            base,
            purged: Mutex::default(),
            freed: watch::Sender::new(0),
        })
    }

    /// The cache directory of server `sid`.
    pub(crate) fn dir(&self, sid: &ServerId) -> PathBuf {
        server_dir(&self.base, sid)
    }

    /// The busy directories (a leaf lock, see the field).
    pub(crate) fn lock(&self) -> MutexGuard<'_, PurgedDirs> {
        self.purged.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// One deletion of `dir` ended (whatever its result): reported to the
    /// core's busy list, then the waiters wake.
    pub(crate) fn deleted(&self, dir: &Path) {
        self.lock().deleted(dir);
        self.freed.send_modify(|n| *n = n.wrapping_add(1));
    }

    /// Runs `job` to completion in a task of its own on the facade runtime
    /// (callers include `Drop`, outside the runtime) and reports its end.
    /// `None` without a runtime: the directory then stays busy.
    pub(crate) fn spawn_delete(
        self: &Arc<Self>,
        job: PurgeJob,
        sid: &ServerId,
    ) -> Option<JoinHandle<()>> {
        let rt = runtime::runtime().ok()?;
        let (offline, sid) = (self.clone(), sid.clone());
        Some(rt.spawn(async move {
            let (dir, r) = job.run().await;
            if let Err(e) = r {
                tracing::warn!(server = %sid, error = %e, "cannot delete the offline data");
            }
            offline.deleted(&dir);
        }))
    }

    /// Returns once `dir` is not busy with a deletion.
    pub(crate) async fn wait_free(&self, dir: &Path) {
        self.wait_until(|purged| !purged.busy(dir)).await;
    }

    /// Returns once no directory is busy with a deletion, a removed server's
    /// included. A deletion first writes what its cache had queued.
    pub(crate) async fn wait_all_free(&self) {
        self.wait_until(PurgedDirs::is_empty).await;
    }

    /// Returns once `free` holds for the busy directories. Subscribes before
    /// it checks, so that a deletion reported in between still wakes it.
    async fn wait_until(&self, free: impl Fn(&PurgedDirs) -> bool) {
        let mut rx = self.freed.subscribe();
        loop {
            if free(&self.lock()) {
                return;
            }
            // The sender lives as long as `self`.
            if rx.changed().await.is_err() {
                return;
            }
        }
    }

    /// An open nobody installs (its actor ended, or it came for a directory
    /// purged meanwhile): deleted again when its directory awaits it.
    pub(crate) fn stale(
        self: &Arc<Self>,
        dir: &Path,
        result: Result<Opened, String>,
        sid: &ServerId,
    ) {
        let job = self.lock().stale_open(Some(dir), result);
        if let Some(job) = job {
            self.spawn_delete(job, sid);
        }
    }
}

/// For the facade's own tests (Rust only, not exported to the apps).
impl crate::Rustket {
    /// Keeps the saved data of `server_id` from being opened (its directory
    /// counts as busy) until [`Self::release_saved_data_for_tests`]. Before
    /// `start`, which may open it.
    #[doc(hidden)]
    pub fn hold_saved_data_for_tests(&self, server_id: &str) {
        let offline = &self.shared.offline;
        let dir = offline.dir(&ServerId(server_id.to_owned()));
        offline.lock().deleting(dir);
    }

    #[doc(hidden)]
    pub fn release_saved_data_for_tests(&self, server_id: &str) {
        let offline = &self.shared.offline;
        offline.deleted(&offline.dir(&ServerId(server_id.to_owned())));
    }
}

/// Holds the writes after a failed write (a full disk): no collect and no
/// write for 10 s, doubling while writes keep failing, at most 5 min.
/// Nothing is lost: the core writes everything again after a failure.
#[derive(Debug, Default)]
pub(super) struct WriteHold {
    /// The current step; `None` when no failure is remembered.
    step: Option<Duration>,
    /// When the current hold ends.
    until: Option<Instant>,
}

impl WriteHold {
    /// A pass that found the cache open, at `now`: `rewrote` when it found a
    /// failed write. Returns whether the pass may collect and write.
    pub(super) fn after_pass(&mut self, rewrote: bool, now: Instant) -> bool {
        if rewrote {
            self.failed(now);
        } else {
            self.ok(now);
        }
        self.may_write(now)
    }

    /// A pass found a failed write: the hold starts, or doubles.
    pub(super) fn failed(&mut self, now: Instant) {
        let step = self
            .step
            .map_or(HOLD_FIRST, |s| s.saturating_mul(2).min(HOLD_MAX));
        self.step = Some(step);
        self.until = Some(now + step);
    }

    /// Whether a pass at `now` may collect and write.
    pub(super) fn may_write(&self, now: Instant) -> bool {
        self.until.is_none_or(|until| now >= until)
    }

    /// A pass found no failure: the step is forgotten a full step after the
    /// hold ended (the write after it had that long to fail).
    pub(super) fn ok(&mut self, now: Instant) {
        if let (Some(step), Some(until)) = (self.step, self.until)
            && now >= until + step
        {
            *self = Self::default();
        }
    }
}

/// The account's cache state (a field of the actor).
#[derive(Default)]
pub(super) struct CacheState {
    cache: AccountCache,
    /// A task waits for the account's directory to become free.
    waiting: bool,
    /// An open's task runs. It outlives a purge of `cache`, whose directory
    /// it may still make again.
    in_flight: bool,
    hold: WriteHold,
    /// Collected while the account is at rest, for the first pass after it.
    held: Batch,
    /// Saved rows wanted while at rest, asked for by that pass.
    held_asks: Vec<SeedAsk>,
    /// Deleted at the resume ([`purge_unasked`]).
    purge_due: Option<AccountCache>,
    /// Closed by the actor's shutdown: no pass opens or writes again.
    closed: bool,
    pub(super) unsent: unsent::UnsentState,
}

impl CacheState {
    /// When the shown saved data was written.
    fn saved_at(&self) -> Option<i64> {
        self.cache.saved_at()
    }
}

/// Results of the cache's spawned work. No `Debug`: `Opened` holds the
/// saved messages.
pub(crate) enum CacheDone {
    /// The open a pass asked for, for `user` in `dir`.
    Opened {
        user: String,
        dir: PathBuf,
        /// Boxed: an `Opened` is large.
        result: Box<Result<Opened, String>>,
    },
    /// The saved rows of a timeline opened before its first page
    /// ([`seeds`]); `None` when the cache has none or could not read them.
    Seed {
        ask: SeedAsk,
        /// Boxed: saved rows are large.
        rows: Option<Box<CachedTimeline>>,
    },
    /// The account's directory is free: the next pass may open.
    Free,
}

fn spawn<F>(fut: F)
where
    F: Future<Output = ()> + Send + 'static,
{
    if let Ok(rt) = runtime::runtime() {
        rt.spawn(fut);
    }
}

/// The resume: saved data that could not be opened (a full disk) is tried once
/// more, by the pass of this batch.
pub(super) fn try_again(actor: &mut Actor) {
    if actor.cache.cache.open_failed() {
        actor.cache.cache.try_again();
        unsent::unsettled(actor);
    }
}

/// The first step of `after_batch`, before the workspace's changes are
/// taken: opens the cache of the signed-in user, waits for a busy
/// directory, or writes what changed and asks for saved rows ([`seeds`]).
/// At rest it opens nothing and only collects.
pub(super) fn pass(actor: &mut Actor) {
    pass_with(actor, true);
}

/// [`pass`]; `seeds`: also ask for saved rows (not at the shutdown).
fn pass_with(actor: &mut Actor, seeds_too: bool) {
    pass_files(actor, seeds_too);
    unsent::after_pass(actor);
}

fn pass_files(actor: &mut Actor, seeds_too: bool) {
    // The one gate of the account's cache files while suspended.
    let at_rest = lifecycle::at_rest(actor);
    if !at_rest && let Some(cache) = actor.cache.purge_due.take() {
        delete(actor, cache);
    }
    if actor.cache.closed || (at_rest && !is_open(actor)) || super::kept::is_reading(actor) {
        return;
    }
    let user = actor.credentials.as_ref().map(|c| c.user_id.clone());
    let offline = actor.offline.clone();
    let (pass, busy) = {
        let purged = offline.lock();
        let pass =
            actor
                .cache
                .cache
                .pass(&offline.base, &actor.sid, user.as_deref(), None, &purged);
        let busy = matches!(pass, Pass::Opening) && purged.busy(&offline.dir(&actor.sid));
        (pass, busy)
    };
    match pass {
        Pass::SignedOut | Pass::Failed => {}
        Pass::Opening => {
            if busy && !actor.cache.waiting {
                actor.cache.waiting = true;
                wait_free(actor);
            }
        }
        Pass::Open(req) => open(actor, req),
        Pass::Ready { rewrote } => {
            let now = Instant::now();
            let may_write = actor.cache.hold.after_pass(rewrote, now);
            if may_write {
                let batch = actor.cache.cache.collect(&actor.ws, now, None);
                hold(actor, batch);
                if !at_rest {
                    let batch = std::mem::take(&mut actor.cache.held);
                    actor.cache.cache.write(batch);
                }
            }
            unsent::pass(actor, rewrote, may_write);
            // Also while a failed write holds the writes.
            if seeds_too {
                seeds(actor, at_rest);
            }
        }
    }
}

/// Adds `batch` to what the next pass that may write does write.
fn hold(actor: &mut Actor, batch: Batch) {
    let held = &mut actor.cache.held;
    if held.is_empty() {
        *held = batch;
    } else {
        held.merge(batch);
    }
}

/// Timelines opened without their first page while the saved data is shown
/// or the account is not connected (the core's `seeds_wanted`, each
/// instance once) get their saved rows: read in a task, posted back as
/// `Seed` and applied by [`done`] only to the instance they were asked for.
/// At rest the asks are held.
fn seeds(actor: &mut Actor, at_rest: bool) {
    let wanted = actor.cache.cache.seeds_wanted(&actor.ws);
    actor.cache.held_asks.extend(wanted);
    if at_rest || actor.cache.held_asks.is_empty() {
        return;
    }
    let Some(handle) = actor.cache.cache.handle() else {
        return;
    };
    for ask in std::mem::take(&mut actor.cache.held_asks) {
        let tx = actor.done_tx.clone();
        // Queued here: the flush of a suspension covers it.
        let read = handle.timeline(ask.key.clone());
        spawn(async move {
            let rows = read.await.map(Box::new);
            // A dropped actor drops it.
            let _ = tx.send(Done::Cache(CacheDone::Seed { ask, rows }));
        });
    }
}

/// Waits for the account's directory to become free, then posts `Free`;
/// ends with the actor.
fn wait_free(actor: &Actor) {
    let (offline, tx) = (actor.offline.clone(), actor.done_tx.clone());
    let dir = offline.dir(&actor.sid);
    spawn(async move {
        tokio::select! {
            () = offline.wait_free(&dir) => {
                let _ = tx.send(Done::Cache(CacheDone::Free));
            }
            () = tx.closed() => {}
        }
    });
}

/// Opens the cache a pass asked for, in a task of its own.
fn open(actor: &mut Actor, req: OpenRequest) {
    actor.cache.in_flight = true;
    let (offline, tx, sid) = (
        actor.offline.clone(),
        actor.done_tx.clone(),
        actor.sid.clone(),
    );
    spawn(async move {
        let OpenRequest { dir, user, preload } = req;
        let result = CacheHandle::open(dir.clone(), user.clone(), preload)
            .await
            .map_err(|e| e.to_string());
        post_opened(&tx, &offline, &sid, user, dir, result);
    });
}

/// Posts an open's result to the actor; when the actor and its drain are
/// gone, the open is stale and handled here.
fn post_opened(
    tx: &mpsc::UnboundedSender<Done>,
    offline: &Arc<OfflineShared>,
    sid: &ServerId,
    user: String,
    dir: PathBuf,
    result: Result<Opened, String>,
) {
    let done = Done::Cache(CacheDone::Opened {
        user,
        dir,
        result: Box::new(result),
    });
    if let Err(mpsc::error::SendError(Done::Cache(CacheDone::Opened { dir, result, .. }))) =
        tx.send(done)
    {
        offline.stale(&dir, *result, sid);
    }
}

pub(super) fn done(actor: &mut Actor, done: CacheDone) {
    match done {
        CacheDone::Opened { user, dir, result } => {
            actor.cache.in_flight = false;
            opened(actor, user, &dir, *result);
        }
        // Applied only to the timeline instance it was asked for (a late
        // one, of an earlier sign-in or a reset timeline, is dropped), and
        // only before its first page (`Timeline::seed_cached`).
        CacheDone::Seed { ask, rows } => {
            if let Some(rows) = rows {
                apply_seed(&mut actor.ws, &ask, *rows);
            }
        }
        // The pass of this batch opens.
        CacheDone::Free => actor.cache.waiting = false,
    }
}

/// An open's result: installed (its saved state shown), failed (no cache until
/// the next resume, [`try_again`]) or stale (deleted again when its directory
/// was purged).
fn opened(actor: &mut Actor, user: String, dir: &Path, result: Result<Opened, String>) {
    let signed_in = actor.credentials.as_ref().map(|c| c.user_id.clone());
    let offline = actor.offline.clone();
    if !actor
        .cache
        .cache
        .open_is_current(&user, signed_in.as_deref())
    {
        unsent::late(actor, &user, &result);
        // Deleted again when its directory awaits it, else dropped (a std
        // channel, not a foreign object).
        offline.stale(dir, result, &actor.sid);
        return;
    }
    unsent::settled(actor);
    // No lock held: applying the saved state may log.
    match actor.cache.cache.install(&mut actor.ws, user, result) {
        // `install` never answers it.
        OpenOutcome::Stale { destroy } => {
            if let Some(job) = destroy {
                offline.spawn_delete(job, &actor.sid);
            }
        }
        OpenOutcome::Failed(e) => {
            tracing::warn!(server = %actor.sid, error = %e, "offline data unavailable");
        }
        OpenOutcome::Ready(r) => {
            if r.moved_aside.is_some() {
                tracing::warn!(server = %actor.sid, "unusable offline data moved aside");
            }
            tracing::debug!(server = %actor.sid, shown = r.shown, "offline data opened");
            // Nothing on mobile asks for a preload.
            unsent::restore(actor, r.outbox, r.drafts, &r.interrupted_uploads);
            super::session::user_came(actor);
            super::rooms::send_early(actor);
        }
    }
}

/// Whether the account's cache is open.
pub(super) fn is_open(actor: &Actor) -> bool {
    actor.cache.cache.is_open()
}

/// Whether an open of the account's cache is in flight, also one purged
/// meanwhile (not a wait for a busy directory).
pub(super) fn is_opening(actor: &Actor) -> bool {
    actor.cache.in_flight
}

/// The suspension, at the end of a batch whose pass queued what it
/// collected: queues the last batch (Later's data) on the open cache and
/// returns a clone of its handle, for `suspend` to flush off the actor. At
/// rest already (an earlier suspension was answered) nothing is queued.
pub(super) fn suspended(actor: &mut Actor) -> Option<CacheHandle> {
    let handle = actor.cache.cache.handle()?.clone();
    if !lifecycle::at_rest(actor) {
        // Also while a failed write holds the pass's writes.
        unsent::write(actor);
        handle.write(AccountCache::final_batch(&actor.ws, None));
        unsent::rests_soon(actor, &handle);
    }
    Some(handle)
}

/// The actor's shutdown: what this batch changed is queued (the pass of an
/// open cache, which asks for no saved rows), then the last batch, and the
/// cache closes (its thread writes its queue and stops). No pass opens,
/// writes or reads afterwards. At rest only what is unsent is written, for a
/// host that asks for that.
pub(super) fn close(actor: &mut Actor) {
    unsent::write(actor);
    if lifecycle::at_rest(actor) {
        actor.cache.closed = true;
        actor.cache.cache = AccountCache::default();
        return;
    }
    if actor.cache.cache.is_open() {
        pass_with(actor, false);
    }
    actor.cache.closed = true;
    std::mem::take(&mut actor.cache.cache).close(&actor.ws, None);
}

/// The account signs out or is removed: its cache state goes and its
/// directory is deleted (busy until that is reported). Returns the
/// directory, for [`settled`]. Call it in the same step as the sign-out.
pub(super) fn purge(actor: &mut Actor) -> PathBuf {
    let cache = drop_state(actor);
    delete(actor, cache)
}

/// [`purge`] at an end that may come at any time (the server's, another user's
/// sign-in, the late answer to a reset of the keys or to the account's
/// deletion): for a host whose unsent work rests with the app
/// (`KeepUnsent.while_suspended`) the files go at the resume, and [`settled`]
/// does not wait for them. A process that ends before leaves them to the next
/// start, which finds no saved user or another one.
pub(super) fn purge_unasked(actor: &mut Actor) -> PathBuf {
    // An open still running reports to a directory that is being deleted.
    if unsent::rests(actor) && unsent::wanted(actor).any() && !actor.cache.in_flight {
        actor.cache.purge_due = Some(drop_state(actor));
        actor.offline.dir(&actor.sid)
    } else {
        purge(actor)
    }
}

/// Takes the account's cache out of its state, or the one still to be deleted
/// (nothing was opened since).
fn drop_state(actor: &mut Actor) -> AccountCache {
    let c = &mut actor.cache;
    c.hold = WriteHold::default();
    c.held = Batch::default();
    c.held_asks.clear();
    c.unsent.purged();
    let open = std::mem::take(&mut c.cache);
    let gone = c.purge_due.take().unwrap_or(open);
    unsent::forget_read(actor);
    gone
}

fn delete(actor: &Actor, cache: AccountCache) -> PathBuf {
    let offline = actor.offline.clone();
    let dir = offline.dir(&actor.sid);
    let job = cache.into_purge(dir.clone(), &mut offline.lock());
    offline.spawn_delete(job, &actor.sid);
    dir
}

/// Waits (at most [`SETTLE`]) until `dir` is no longer busy: its deletion,
/// and a late open's, reported.
pub(super) async fn settled(offline: &OfflineShared, dir: &Path) {
    let _ = tokio::time::timeout(SETTLE, offline.wait_free(dir)).await;
}

/// `remove_server`: waits for a deletion in flight, then deletes the
/// directory itself (an account whose actor stopped never purged it); both
/// within one [`SETTLE`]. When the bound passes the files may still be
/// there: a deletion still running goes on, and the next start's sweep
/// removes what is left. A directory still busy is left to its deletion.
pub(super) async fn removed(offline: &Arc<OfflineShared>, sid: &ServerId) {
    let deadline = tokio::time::Instant::now() + SETTLE;
    let dir = offline.dir(sid);
    let _ = tokio::time::timeout_at(deadline, offline.wait_free(&dir)).await;
    {
        let mut purged = offline.lock();
        if purged.busy(&dir) {
            return;
        }
        purged.deleting(dir.clone());
    }
    let (o, sid) = (offline.clone(), sid.clone());
    let Ok(rt) = runtime::runtime() else {
        return;
    };
    // A task of its own: it reports even when this caller stops waiting.
    let task = rt.spawn(async move {
        let d = dir.clone();
        let r = tokio::task::spawn_blocking(move || rustket_core::cache::destroy(&d))
            .await
            .unwrap_or_else(|e| Err(std::io::Error::other(e)));
        if let Err(e) = r {
            tracing::warn!(server = %sid, error = %e, "cannot delete the offline data");
        }
        o.deleted(&dir);
    });
    let _ = tokio::time::timeout_at(deadline, task).await;
}

/// The start's sweep (once per `Rustket`): deletes the directories under the
/// base that belong to no configured server (their server was removed while
/// a deletion could not finish). Lists the base first and reads the
/// configured servers after it, so that a server added meanwhile is either
/// not listed or kept. A directory busy with a deletion is left to it.
pub(crate) fn sweep(app: &Arc<AppShared>) -> Option<JoinHandle<()>> {
    let offline = app.offline.clone();
    let app = Arc::downgrade(app);
    let rt = runtime::runtime().ok()?;
    Some(rt.spawn(async move {
        let base = offline.base.clone();
        let Ok(Ok(listed)) = tokio::task::spawn_blocking(move || directories(&base)).await else {
            return;
        };
        if listed.is_empty() {
            return;
        }
        // Nothing is deleted once the `Rustket` is gone or its config
        // cannot be read.
        let Some(configured) = app.upgrade().and_then(|app| {
            app.config
                .read(|c| {
                    c.servers
                        .iter()
                        .map(|s| offline.dir(&s.id))
                        .collect::<HashSet<PathBuf>>()
                })
                .ok()
        }) else {
            return;
        };
        for dir in listed {
            if configured.contains(&dir) {
                continue;
            }
            {
                let mut purged = offline.lock();
                if purged.busy(&dir) {
                    continue;
                }
                purged.deleting(dir.clone());
            }
            let d = dir.clone();
            let r = tokio::task::spawn_blocking(move || rustket_core::cache::destroy(&d))
                .await
                .unwrap_or_else(|e| Err(std::io::Error::other(e)));
            if let Err(e) = r {
                tracing::warn!(error = %e, "cannot delete the offline data of a removed server");
            }
            offline.deleted(&dir);
        }
    }))
}

/// The directories directly under `base` (none when it is missing).
fn directories(base: &Path) -> std::io::Result<Vec<PathBuf>> {
    let read = match std::fs::read_dir(base) {
        Ok(r) => r,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    Ok(read
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.path())
        .collect())
}

/// `AccountSnapshot::saved_data`: set while the workspace shows saved data.
pub(super) fn saved_data(actor: &Actor) -> Option<SavedData> {
    actor.ws.from_cache().then(|| SavedData {
        at_ms: actor.cache.saved_at(),
    })
}

#[cfg(test)]
#[path = "cache_tests.rs"]
pub(super) mod tests;
