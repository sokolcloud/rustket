//! One account's offline-cache rules (moved from the desktop's cache glue):
//! when the cache is opened, what a pass writes, which opened timelines ask
//! for their cached rows, what an open that arrives late or for another
//! account does, and what a close, a quit or a sign-out writes or deletes.
//!
//! The caller owns the IO: it runs [`CacheHandle::open`] for a
//! [`Pass::Open`], [`CacheHandle::timeline`] for each [`SeedAsk`] and
//! [`PurgeJob::run`] in tasks of its own, and gives the results back
//! ([`AccountCache::opened`], [`apply_seed`]). Nothing here waits:
//! [`AccountCache::write`] only queues on the worker thread.
//!
//! - Writing: only data the server delivered in this session ([`live`]) is
//!   written: documents of changed areas, room entries of changed rooms and
//!   the newest messages of loaded timelines (by instance and version). The
//!   sidebar's thread data and Later's are written at most every
//!   [`THREADS_WRITE_INTERVAL`] (right away with a full write); a cache opened
//!   after the initial load, or cleared, or whose write failed, is written in
//!   full at the next pass.
//! - A pass reads the workspace's pending changes: it runs before the caller
//!   takes them (`Workspace::take_changes`).
//! - No open of a cache directory starts while a deletion of it may still
//!   run, or while an open that was in flight when it was purged has not
//!   come back; that late open is never installed and is deleted again (the
//!   purge's own deletion runs while it is in flight). One open per
//!   directory in flight is assumed: a state that is dropped (closed) while
//!   its open is in flight and opened again before that open came back
//!   starts a second one, which this does not cover. [`PurgedDirs`] records
//!   the directories busy with a deletion. The caller runs every
//!   [`PurgeJob`] and reports its end with [`PurgedDirs::deleted`], and
//!   gives every open's result to [`AccountCache::opened`] (or
//!   [`PurgedDirs::stale_open`]). A directory whose deletion or late open
//!   never reports has no cache for the rest of the run.
//! - Purge (or close) the state in the same step in which its account signs
//!   out: an open that arrives stale while the state still waits for it
//!   leaves the state waiting, and a purge after that awaits a late open
//!   that already came (the directory stays busy for the run).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rocketchat::models::{Message as RcMessage, Permission, Setting};

use super::drafts::DraftsState;
use super::{
    Batch, CacheHandle, CachedDraft, CachedLater, CachedLaterScan, CachedState, CachedThreads,
    CachedTimeline, FLUSH_BYTES_PER_TIMELINE, MESSAGES_PER_TIMELINE, Opened, OutboxEntry,
    TimelineKey, server_dir,
};
use crate::timeline::Timeline;
use crate::workspace::{Changes, ConnectionState};
use crate::{Dirty, ServerId, Workspace};

/// Minimum time between two writes of the sidebar's thread data (it changes
/// with every thread parent update; quitting writes it too), and of Later's.
pub const THREADS_WRITE_INTERVAL: Duration = Duration::from_secs(60);

/// A timeline instance (see `Timeline::epoch`).
pub type Epoch = (u64, u64);

/// Makes the sidebar's thread data for a write (the host's thread loader).
pub type ThreadsProducer<'a> = &'a dyn Fn(&Workspace) -> CachedThreads;

/// Data in the workspace came from the server in this session.
pub fn live(ws: &Workspace) -> bool {
    ws.last_sync().is_some() && !ws.from_cache()
}

/// One account's cache state between passes. `Default`: nothing open.
#[derive(Debug, Default)]
pub struct AccountCache {
    handle: Option<CacheHandle>,
    /// Account the open cache belongs to.
    user: Option<String>,
    /// Account whose cache is being opened.
    opening: Option<String>,
    /// Opening failed for this account (not retried before
    /// [`Self::try_again`]).
    failed_for: Option<String>,
    /// When the shown cache was written (Unix ms).
    saved_at: Option<i64>,
    /// Write every document and loaded timeline at the next chance (the
    /// cache was opened after the initial load, or cleared).
    needs_full: bool,
    /// Timeline epoch and version last written.
    captured: HashMap<TimelineKey, (Epoch, u64)>,
    /// Cached messages are wanted while connected too
    /// ([`Self::seed_while_connected`]).
    seed_connected: bool,
    /// Cached messages asked for, per timeline epoch; an entry goes with its
    /// timeline.
    seed_asked: HashSet<(TimelineKey, Epoch)>,
    /// The `THREAD_INDEX` revision last written.
    threads_rev: Option<u64>,
    /// When the thread data was last written.
    threads_written: Option<Instant>,
    /// The `LATER` revision last written.
    later_rev: Option<u64>,
    /// When the Later data was last written.
    later_written: Option<Instant>,
    /// Later's messages as last written ([`later_key`]):
    /// later writes carry only the ones that changed.
    later_keys: HashMap<String, u64>,
    /// The composer drafts (`cache::drafts`).
    pub(super) drafts: DraftsState,
}

/// What a pass ([`AccountCache::pass`]) asks the caller to do.
#[derive(Debug)]
pub enum Pass {
    /// Signed out (no user): nothing.
    SignedOut,
    /// The cache is being opened for this user, or its directory is busy
    /// with a deletion ([`PurgedDirs::busy`]): nothing yet.
    Opening,
    /// Opening failed for this user: no cache in this run, unless the caller
    /// asks for another try ([`AccountCache::try_again`]).
    Failed,
    /// Open it: run `CacheHandle::open(dir, user, preload)` off the handler
    /// and give the result to [`AccountCache::opened`]. Everything the state
    /// held was dropped (another account, or the first pass).
    Open(OpenRequest),
    /// Open: collect ([`AccountCache::collect`]), write, ask for seeds.
    /// `rewrote`: a write had failed, everything is written again (the
    /// caller resets what it keeps beside, e.g. its outbox signature).
    Ready { rewrote: bool },
}

/// The open a [`Pass::Open`] asks for.
#[derive(Debug)]
pub struct OpenRequest {
    pub dir: PathBuf,
    pub user: String,
    pub preload: Option<TimelineKey>,
}

/// A timeline whose cached rows are wanted ([`CacheHandle::timeline`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeedAsk {
    pub key: TimelineKey,
    pub epoch: Epoch,
}

/// Cache directories busy with a deletion: from the purge (or the start of
/// a deletion the caller runs itself, [`Self::deleting`]) until every
/// deletion reported back ([`Self::deleted`]) and, when the directory was
/// purged while its open was in flight, until that late open arrived and
/// its own deletion reported back. No open of a busy directory starts
/// ([`AccountCache::pass`]): no open starts while a deletion may still run
/// or while a purged open has not come back, and that late open is never
/// installed but deleted again (the purge's own deletion runs while it is
/// in flight). It outlives the [`AccountCache`] a purge consumes.
#[derive(Debug, Default)]
pub struct PurgedDirs(HashMap<PathBuf, Busy>);

/// Why a directory is busy.
#[derive(Debug, Default)]
struct Busy {
    /// Deletions that have not reported back.
    deletions: u32,
    /// Purged while its open was in flight: that open is still to arrive.
    late_open: bool,
}

impl PurgedDirs {
    /// Whether `dir` is busy with a deletion: no open of it starts.
    pub fn busy(&self, dir: &Path) -> bool {
        self.0.contains_key(dir)
    }

    /// Whether no directory is busy.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// A deletion of `dir` the caller runs itself starts; it reports its
    /// end with [`Self::deleted`]. Never for a directory whose cache is open
    /// or being opened.
    pub fn deleting(&mut self, dir: PathBuf) {
        let b = self.0.entry(dir).or_default();
        b.deletions = b.deletions.saturating_add(1);
    }

    /// One deletion of `dir` ended (successfully or not). The directory is
    /// free once no deletion is left and no late open is awaited. Nothing
    /// for a directory that is not busy.
    pub fn deleted(&mut self, dir: &Path) {
        let Some(b) = self.0.get_mut(dir) else {
            return;
        };
        b.deletions = b.deletions.saturating_sub(1);
        if b.deletions == 0 && !b.late_open {
            self.0.remove(dir);
        }
    }

    /// The deletion of `dir`, whose cache is neither open nor being opened;
    /// `None` when one runs already.
    pub fn purge_closed(&mut self, dir: PathBuf) -> Option<PurgeJob> {
        if self.busy(&dir) {
            return None;
        }
        self.deleting(dir.clone());
        Some(PurgeJob { handle: None, dir })
    }

    /// An open that is not for the current account (signed out, removed,
    /// another account meanwhile). When `dir` (the account's cache
    /// directory, `None` when caching is off) awaits its late open, this is
    /// it: the directory is deleted again (the open may have recreated it),
    /// with the handle when it opened, on a blocking thread when it failed.
    /// Otherwise the handle is dropped.
    pub fn stale_open(
        &mut self,
        dir: Option<&Path>,
        result: Result<Opened, String>,
    ) -> Option<PurgeJob> {
        let dir = dir?;
        let b = self.0.get_mut(dir).filter(|b| b.late_open)?;
        b.late_open = false;
        b.deletions = b.deletions.saturating_add(1);
        Some(PurgeJob {
            handle: result.ok().map(|o| o.handle),
            dir: dir.to_owned(),
        })
    }
}

/// What [`AccountCache::opened`] decided. No `Debug`: it holds the outbox's
/// texts.
#[must_use = "a stale outcome may carry a deletion to run"]
pub enum OpenOutcome {
    /// Not for the current account: run `destroy` if there is one (its
    /// directory was purged while it was opening) and report it
    /// ([`PurgedDirs::deleted`]).
    Stale { destroy: Option<PurgeJob> },
    /// Opening failed (the caller logs the text); not tried again by itself.
    Failed(String),
    /// Installed.
    Ready(Box<Restored>),
}

/// What an installed open hands back to the caller. No `Debug`: it holds
/// message texts.
pub struct Restored {
    /// The cached workspace was applied (`Workspace::apply_cached`).
    pub shown: bool,
    /// The queued messages the cache held. The caller restores its outbox
    /// from them after `opened` returned, so after the cached workspace was
    /// applied.
    pub outbox: Vec<OutboxEntry>,
    /// The stored composer drafts, for a host that keeps them
    /// ([`AccountCache::restore_drafts`]).
    pub drafts: Vec<CachedDraft>,
    pub interrupted_uploads: Vec<String>,
    pub preloaded: Option<CachedTimeline>,
    /// An unusable database was moved aside to this path (for a log line).
    pub moved_aside: Option<PathBuf>,
}

/// Deleting an account's cache (logout, rejected token, removal, a late
/// open of a purged directory). Its directory is busy ([`PurgedDirs`]) until
/// the caller runs it and reports the end with [`PurgedDirs::deleted`].
#[derive(Debug)]
#[must_use = "its directory stays busy until it is run and reported"]
pub struct PurgeJob {
    handle: Option<CacheHandle>,
    dir: PathBuf,
}

impl PurgeJob {
    /// Stops the worker after its queued writes and deletes the directory
    /// (or deletes it on a blocking thread when nothing is open). Returns
    /// the directory, to report with [`PurgedDirs::deleted`] whatever the
    /// result. Run it to completion in a task of its own: a dropped run
    /// reports nothing and must not be reported (the deletion may go on),
    /// and the directory stays busy.
    pub async fn run(self) -> (PathBuf, std::io::Result<()>) {
        let PurgeJob { handle, dir } = self;
        let r = match handle {
            Some(h) => h.destroy().await,
            None => {
                let d = dir.clone();
                tokio::task::spawn_blocking(move || super::destroy(&d))
                    .await
                    .unwrap_or_else(|e| Err(std::io::Error::other(e)))
            }
        };
        (dir, r)
    }
}

impl AccountCache {
    /// First step of a pass, before the workspace's changes are taken.
    /// `base`: the cache base directory (caching off is the caller's
    /// branch); `user`: the signed-in user id; `preload`: the room read with
    /// the open. A user other than the open or opening one drops the whole
    /// state and asks to open, unless the account's directory is busy with a
    /// deletion (`purged`): then [`Pass::Opening`] and the state is left as
    /// it is.
    pub fn pass(
        &mut self,
        base: &Path,
        sid: &ServerId,
        user: Option<&str>,
        preload: Option<&str>,
        purged: &PurgedDirs,
    ) -> Pass {
        let Some(user) = user else {
            return Pass::SignedOut;
        };
        if self.user.as_deref() != Some(user) {
            if self.opening.as_deref() == Some(user) {
                return Pass::Opening;
            }
            if self.failed_for.as_deref() == Some(user) {
                return Pass::Failed;
            }
            let dir = server_dir(base, sid);
            if purged.busy(&dir) {
                return Pass::Opening;
            }
            *self = AccountCache {
                opening: Some(user.to_owned()),
                seed_connected: self.seed_connected,
                ..Default::default()
            };
            return Pass::Open(OpenRequest {
                dir,
                user: user.to_owned(),
                preload: preload.map(TimelineKey::room),
            });
        }
        // `user` is set only together with the handle.
        let Some(handle) = &self.handle else {
            return Pass::Opening;
        };
        let rewrote = handle.take_write_failed();
        if rewrote {
            // A dropped batch: everything is written again.
            self.rewrite_all();
        }
        Pass::Ready { rewrote }
    }

    /// What changed since the last write, once the workspace is [`live`]
    /// (empty otherwise): documents, timelines, the thread data (only with
    /// a `threads` producer) and Later's. Reads the workspace's pending
    /// changes: call it before they are taken.
    pub fn collect(
        &mut self,
        ws: &Workspace,
        now: Instant,
        threads: Option<ThreadsProducer<'_>>,
    ) -> Batch {
        let mut batch = Batch::default();
        if live(ws) {
            let full = std::mem::take(&mut self.needs_full);
            collect_documents(ws, full, &mut batch);
            collect_timelines(ws, self, full, &mut batch);
            if let Some(threads) = threads {
                collect_threads(ws, self, threads, full, now, &mut batch);
            }
            collect_later(ws, self, full, now, &mut batch);
        }
        batch
    }

    /// Queues `batch` on the open cache (empty batches are dropped).
    pub fn write(&self, batch: Batch) {
        if let Some(h) = &self.handle {
            h.write(batch);
        }
    }

    /// Whether opened timelines want their cached messages while the server is
    /// connected too, to show them until the first page is there (off by
    /// default). A host that turns it on reads nothing, and says nothing is
    /// read, from rows its server has not confirmed (`Timeline::has_seeded`).
    pub fn seed_while_connected(&mut self, on: bool) {
        self.seed_connected = on;
    }

    /// While the server is not reachable (or the cache is shown), and with
    /// [`Self::seed_while_connected`] also while it is, timelines
    /// opened without their first page (in the pending changes, not seeded)
    /// want their cached messages, each instance once. While connected only
    /// those of rooms the user is a member of. Call it before the changes are
    /// taken.
    pub fn seeds_wanted(&mut self, ws: &Workspace) -> Vec<SeedAsk> {
        self.seed_asked
            .retain(|(key, epoch)| epoch_of(ws, key) == Some(*epoch));
        let offline = ws.from_cache() || *ws.connection() != ConnectionState::Connected;
        if !offline && !self.seed_connected {
            return Vec::new();
        }
        let ch = ws.pending_changes();
        let mut wanted: Vec<(TimelineKey, Epoch)> = Vec::new();
        let unloaded = |t: &Timeline| {
            let member = offline || ws.subscription(t.rid()).is_some();
            member && !t.pagination.loaded && !t.has_seeded()
        };
        for rid in &ch.timelines {
            if let Some(t) = ws.timeline(rid).filter(|t| unloaded(t)) {
                wanted.push((TimelineKey::room(rid.as_str()), t.epoch()));
            }
        }
        for tmid in &ch.threads {
            if let Some(t) = ws.thread(tmid).filter(|t| unloaded(t)) {
                wanted.push((TimelineKey::thread(t.rid(), tmid.as_str()), t.epoch()));
            }
        }
        let mut asks = Vec::new();
        for (key, epoch) in wanted {
            if !self.seed_asked.insert((key.clone(), epoch)) {
                continue;
            }
            asks.push(SeedAsk { key, epoch });
        }
        asks
    }

    /// The result of the open [`Pass::Open`] asked for `user`: every open's
    /// result comes here (or to [`PurgedDirs::stale_open`]). `signed_in`:
    /// the account's user id now; `dir`: its cache directory (`None` when
    /// caching is off). Not current (the state is not opening for `user`, or
    /// `user` is not signed in): [`PurgedDirs::stale_open`]. Otherwise a
    /// failure is remembered; a success is installed, written in full at
    /// the next live pass, and its cached state is applied to `ws` when it
    /// holds anything.
    pub fn opened(
        &mut self,
        ws: &mut Workspace,
        user: String,
        signed_in: Option<&str>,
        result: Result<Opened, String>,
        dir: Option<&Path>,
        purged: &mut PurgedDirs,
    ) -> OpenOutcome {
        if !self.open_is_current(&user, signed_in) {
            return OpenOutcome::Stale {
                destroy: purged.stale_open(dir, result),
            };
        }
        self.install(ws, user, result)
    }

    /// Whether the result of an open for `user` is current: the state is
    /// opening for `user` and `user` is the account's user now
    /// (`signed_in`). A result that is not current goes to
    /// [`PurgedDirs::stale_open`].
    pub fn open_is_current(&self, user: &str, signed_in: Option<&str>) -> bool {
        self.opening.as_deref() == Some(user) && signed_in == Some(user)
    }

    /// [`Self::opened`]'s current branch, for a caller that keeps the
    /// [`PurgedDirs`] behind a lock it must not hold while the cached state
    /// is applied: call it only after [`Self::open_is_current`] answered
    /// true for the same result (and give a result that is not current to
    /// [`PurgedDirs::stale_open`]). A failure is remembered; a success is
    /// installed, written in full at the next live pass, and its cached
    /// state is applied to `ws` when it holds anything.
    pub fn install(
        &mut self,
        ws: &mut Workspace,
        user: String,
        result: Result<Opened, String>,
    ) -> OpenOutcome {
        self.opening = None;
        let o = match result {
            Ok(o) => o,
            Err(e) => {
                self.failed_for = Some(user);
                return OpenOutcome::Failed(e);
            }
        };
        let Opened {
            handle,
            state,
            outbox,
            drafts,
            interrupted_uploads,
            preloaded,
            report,
        } = o;
        self.handle = Some(handle);
        self.user = Some(user);
        self.needs_full = true;
        self.saved_at = state.saved_at;
        let shown = !state.is_empty() && ws.apply_cached(state);
        OpenOutcome::Ready(Box::new(Restored {
            shown,
            outbox,
            drafts,
            interrupted_uploads,
            preloaded,
            moved_aside: report.moved_aside,
        }))
    }

    /// What a close, a suspension or a quit writes: the latest thread data
    /// (with a producer) and Later's, once live (data kept current live is
    /// current now).
    pub fn final_batch(ws: &Workspace, threads: Option<ThreadsProducer<'_>>) -> Batch {
        let threads = threads.and_then(|f| live(ws).then(|| f(ws)));
        let later = live(ws).then(|| cached_later(ws));
        Batch {
            threads,
            later,
            ..Default::default()
        }
    }

    /// Closes without deleting: [`Self::final_batch`] is queued, and the
    /// worker stops after its queued writes once the last handle is
    /// dropped.
    pub fn close(self, ws: &Workspace, threads: Option<ThreadsProducer<'_>>) {
        if let Some(h) = &self.handle {
            h.write(Self::final_batch(ws, threads));
        }
    }

    /// The deletion of the account's cache in `dir`: `dir` is busy in
    /// `purged` until the job reported back and, when its open is still in
    /// flight, until that late open arrived and was deleted too. Purge (or
    /// close) the state in the same step in which its account signs out: an
    /// open that arrives stale while the state still waits for it leaves the
    /// state waiting, and a purge after that awaits a late open that already
    /// came (the directory stays busy for the run).
    pub fn into_purge(self, dir: PathBuf, purged: &mut PurgedDirs) -> PurgeJob {
        purged.deleting(dir.clone());
        if self.handle.is_none()
            && self.opening.is_some()
            && let Some(b) = purged.0.get_mut(&dir)
        {
            b.late_open = true;
        }
        PurgeJob {
            handle: self.handle,
            dir,
        }
    }

    /// The next pass writes everything shown, as if nothing was written.
    pub fn rewrite_all(&mut self) {
        self.captured.clear();
        self.needs_full = true;
        self.later_keys.clear();
        self.drafts.rewrite();
    }

    /// The open cache (searches read it).
    pub fn handle(&self) -> Option<&CacheHandle> {
        self.handle.as_ref()
    }

    pub fn is_open(&self) -> bool {
        self.handle.is_some()
    }

    /// Whether the cache is being opened for an account.
    pub fn is_opening(&self) -> bool {
        self.opening.is_some()
    }

    /// Whether opening failed for the account.
    pub fn open_failed(&self) -> bool {
        self.failed_for.is_some()
    }

    /// The next pass opens again after a failure. What it finds then comes as
    /// late as from a slow open.
    pub fn try_again(&mut self) {
        self.failed_for = None;
    }

    /// When the shown cache was written (Unix ms).
    pub fn saved_at(&self) -> Option<i64> {
        self.saved_at
    }
}

/// The epoch of the open timeline `key`.
fn epoch_of(ws: &Workspace, key: &TimelineKey) -> Option<Epoch> {
    match &key.tmid {
        None => ws.timeline(&key.rid).map(Timeline::epoch),
        Some(tmid) => ws.thread(tmid).map(Timeline::epoch),
    }
}

/// Seeds the timeline of `ask` with its cached rows if it is still the
/// instance they were asked for. Returns whether it was.
pub fn apply_seed(ws: &mut Workspace, ask: &SeedAsk, rows: CachedTimeline) -> bool {
    let key = &ask.key;
    if epoch_of(ws, key) == Some(ask.epoch) {
        let CachedTimeline {
            parent, messages, ..
        } = rows;
        ws.seed_cached_messages(&key.rid, key.tmid.as_deref(), parent, messages);
        return true;
    }
    false
}

/// The sidebar's thread data (once the workspace is live) when it changed,
/// at most every [`THREADS_WRITE_INTERVAL`] (right away with a full write).
/// Changes are seen by revision: they may be marked after this pass took
/// the workspace's pending changes (the thread config is applied later).
fn collect_threads(
    ws: &Workspace,
    cache: &mut AccountCache,
    threads: ThreadsProducer<'_>,
    full: bool,
    now: Instant,
    batch: &mut Batch,
) {
    if !live(ws) {
        return;
    }
    let rev = ws.revision(Dirty::THREAD_INDEX);
    let changed = cache.threads_rev != Some(rev);
    let due = cache
        .threads_written
        .is_none_or(|t| now.duration_since(t) >= THREADS_WRITE_INTERVAL);
    if !full && !(changed && due) {
        return;
    }
    cache.threads_rev = Some(rev);
    cache.threads_written = Some(now);
    batch.threads = Some(threads(ws));
}

/// The Later view's data ([`cached_later`]) once the workspace is live,
/// when it changed, at most every [`THREADS_WRITE_INTERVAL`] (right away
/// with a full write).
fn collect_later(
    ws: &Workspace,
    cache: &mut AccountCache,
    full: bool,
    now: Instant,
    batch: &mut Batch,
) {
    if !live(ws) {
        return;
    }
    let rev = ws.revision(Dirty::LATER);
    let changed = cache.later_rev != Some(rev);
    let due = cache
        .later_written
        .is_none_or(|t| now.duration_since(t) >= THREADS_WRITE_INTERVAL);
    if !full && !(changed && due) {
        return;
    }
    cache.later_rev = Some(rev);
    cache.later_written = Some(now);
    batch.later = Some(later_write(ws, &mut cache.later_keys, full));
}

/// A hash of everything of `m` a Later write keeps that changes: a write
/// carries the messages whose hash changed.
fn later_key(m: &rocketchat::models::Message) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    m.id.hash(&mut h);
    m.updated_at.map(|d| d.timestamp_millis()).hash(&mut h);
    m.msg.hash(&mut h);
    m.e2e.hash(&mut h);
    m.tcount.hash(&mut h);
    m.tlm.map(|d| d.timestamp_millis()).hash(&mut h);
    m.dcount.hash(&mut h);
    m.pinned.hash(&mut h);
    m.starred.as_ref().map(Vec::len).hash(&mut h);
    m.temp.hash(&mut h);
    if let Some(r) = &m.reactions {
        for (k, v) in r {
            k.hash(&mut h);
            v.usernames.hash(&mut h);
        }
    }
    m.replies.hash(&mut h);
    h.finish()
}

/// The Later write: everything (`full`, or nothing written yet), else
/// the messages that changed since the last write and the ones gone.
fn later_write(ws: &Workspace, written: &mut HashMap<String, u64>, full: bool) -> CachedLater {
    let idx = ws.later_index();
    let keys: HashMap<String, u64> = idx
        .starred()
        .chain(idx.copies())
        .map(|m| (m.id.clone(), later_key(m)))
        .collect();
    if full || written.is_empty() {
        *written = keys;
        return cached_later(ws);
    }
    let mut l = cached_later_scans(ws);
    l.delta = true;
    l.messages = idx
        .starred()
        .chain(idx.copies())
        .filter(|m| written.get(&m.id) != keys.get(&m.id))
        .cloned()
        .collect();
    l.removed = written
        .keys()
        .filter(|id| !keys.contains_key(*id))
        .cloned()
        .collect();
    *written = keys;
    l
}

/// The rooms' Later scans, no messages. A room with a starred message
/// dropped for the index's byte budget is written as never scanned: the
/// stand-ins are not stored, so after a restart that room is scanned again
/// at once (which rebuilds them) and none of its Later entries reads as an
/// orphan before that.
fn cached_later_scans(ws: &Workspace) -> CachedLater {
    let idx = ws.later_index();
    let dropped: HashSet<&str> = idx.dropped().map(|(_, d)| d.rid.as_str()).collect();
    CachedLater {
        scans: idx
            .scans()
            .map(|(rid, s)| {
                let kept = !dropped.contains(rid);
                CachedLaterScan {
                    rid: rid.to_owned(),
                    scanned_at: s.scanned_at.filter(|_| kept),
                    scanned_lm: s.lm.filter(|_| kept),
                }
            })
            .collect(),
        ..Default::default()
    }
}

/// What the Later index holds: starred messages, reminder copies and the
/// rooms' scans (messages pass `sanitize` when written).
pub fn cached_later(ws: &Workspace) -> CachedLater {
    let idx = ws.later_index();
    CachedLater {
        messages: idx.starred().chain(idx.copies()).cloned().collect(),
        ..cached_later_scans(ws)
    }
}

fn full_state(ws: &Workspace) -> CachedState {
    CachedState {
        me: ws.me().cloned(),
        server_info: ws.server_info().cloned(),
        settings: settings(ws),
        permissions: permissions(ws),
        roles: ws.roles().values().cloned().collect(),
        subscriptions: ws.rooms().values().filter_map(|e| e.sub.clone()).collect(),
        rooms: ws
            .rooms()
            .values()
            .filter(|e| e.sub.is_some())
            .filter_map(|e| e.room.clone())
            .collect(),
        custom_emoji: ws.emoji().custom().cloned().collect(),
        custom_statuses: ws.custom_statuses().cloned().collect(),
        saved_at: None,
        // Written separately (`collect_threads`, `collect_later`).
        threads: Default::default(),
        later: Default::default(),
        // Written beside it (`collect_documents`): a full write of the
        // documents leaves the stored copies alone.
        service_copies: Vec::new(),
    }
}

fn permissions(ws: &Workspace) -> Vec<Permission> {
    ws.permissions()
        .iter()
        .map(|(id, roles)| Permission {
            id: id.clone(),
            roles: roles.clone(),
            updated_at: None,
        })
        .collect()
}

/// Documents of the changed areas (all of them after an initial load).
fn collect_documents(ws: &Workspace, full: bool, batch: &mut Batch) {
    let ch: &Changes = ws.pending_changes();
    // The service copies go with the room rows that changed them (one
    // batch, one transaction); a full write carries them too.
    if full || ch.areas.contains(Dirty::SERVICE) {
        batch.service_copies = Some(
            ws.service_copies()
                .map(|(rid, f)| (rid.to_owned(), f.clone()))
                .collect(),
        );
    }
    if full || ch.areas.contains(Dirty::ALL) {
        batch.full = Some(Box::new(full_state(ws)));
        return;
    }
    let a = ch.areas;
    if a.contains(Dirty::ME) {
        batch.me = ws.me().cloned();
    }
    if a.contains(Dirty::SERVER_INFO) {
        batch.server_info = ws.server_info().cloned();
    }
    if a.contains(Dirty::SETTINGS) {
        batch.settings = Some(settings(ws));
    }
    if a.contains(Dirty::PERMISSIONS) {
        batch.permissions = Some(permissions(ws));
    }
    if a.contains(Dirty::ROLES) {
        batch.roles = Some(ws.roles().values().cloned().collect());
    }
    if a.contains(Dirty::EMOJI) {
        batch.custom_emoji = Some(ws.emoji().custom().cloned().collect());
    }
    if a.contains(Dirty::CUSTOM_STATUSES) {
        batch.custom_statuses = Some(ws.custom_statuses().cloned().collect());
    }
    if a.contains(Dirty::ROOMS) {
        for rid in &ch.rooms {
            // Previewed rooms (no subscription) are not kept.
            let entry = ws.room(rid).filter(|e| e.sub.is_some());
            batch.rooms.push((
                rid.clone(),
                entry.and_then(|e| e.sub.clone()),
                entry.and_then(|e| e.room.clone()),
            ));
        }
    }
}

/// Public settings only: the workspace never takes private ones
/// (`Workspace::apply_setting_event`).
fn settings(ws: &Workspace) -> Vec<Setting> {
    ws.settings()
        .iter()
        .map(|(id, value)| Setting {
            id: id.to_owned(),
            value: value.clone(),
            ..Default::default()
        })
        .collect()
}

/// The newest messages of a loaded timeline (oldest first): at most
/// [`MESSAGES_PER_TIMELINE`] and [`FLUSH_BYTES_PER_TIMELINE`], at least one.
pub fn newest(t: &Timeline) -> Vec<RcMessage> {
    let mut bytes = 0;
    let mut out: Vec<RcMessage> = t
        .iter()
        .rev()
        .filter(|i| !i.is_pending())
        .take(MESSAGES_PER_TIMELINE)
        .take_while(|i| {
            let first = bytes == 0;
            bytes += i.message.held_bytes();
            first || bytes <= FLUSH_BYTES_PER_TIMELINE
        })
        .map(|i| i.message.clone())
        .collect();
    out.reverse();
    out
}

/// Loaded timelines of joined rooms that changed since they were last
/// written.
fn collect_timelines(ws: &Workspace, cache: &mut AccountCache, full: bool, batch: &mut Batch) {
    let ch = ws.pending_changes();
    let joined = |rid: &str| ws.room(rid).is_some_and(|e| e.sub.is_some());
    let rooms: Vec<String> = if full {
        ws.rooms_with_timelines().into_iter().collect()
    } else {
        ch.timelines.iter().cloned().collect()
    };
    for rid in rooms {
        let Some(t) = ws.timeline(&rid) else { continue };
        if !t.pagination.loaded || !joined(&rid) {
            continue;
        }
        let key = TimelineKey::room(rid.as_str());
        let sig = (t.epoch(), t.version());
        if cache.captured.get(&key) == Some(&sig) {
            continue;
        }
        cache.captured.insert(key.clone(), sig);
        batch.timelines.push(CachedTimeline {
            key,
            parent: None,
            messages: newest(t),
        });
    }
    for tmid in &ch.threads {
        let Some(t) = ws.thread(tmid) else { continue };
        if !t.pagination.loaded || !joined(t.rid()) {
            continue;
        }
        let key = TimelineKey::thread(t.rid(), tmid.as_str());
        let sig = (t.epoch(), t.version());
        if cache.captured.get(&key) == Some(&sig) {
            continue;
        }
        cache.captured.insert(key.clone(), sig);
        batch.timelines.push(CachedTimeline {
            key,
            parent: t.parent().cloned(),
            messages: newest(t),
        });
    }
}

#[cfg(test)]
#[path = "account_tests.rs"]
mod tests;
