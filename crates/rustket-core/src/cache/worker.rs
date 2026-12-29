//! The cache worker: one thread per open cache owns the [`CacheDb`]; the UI
//! sends it batches (fire and forget, coalesced while it is busy) and awaits
//! reads through oneshot channels. Damage any step meets moves the file aside
//! and starts a new one ([`Worker::recover`]); the check of the whole file
//! runs beside the worker (`cache::check`).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Weak, mpsc};
use std::time::{Duration, Instant};

use rocketchat::models::Message;
use tokio::sync::oneshot;

use super::check::{Checks, Found, Running};
use super::db::{destroy, is_corruption};
use super::{
    Batch, CacheDb, CacheError, CachedDraft, CachedState, CachedTimeline, OpenReport, OutboxEntry,
    Result, TimelineKey,
};

enum Cmd {
    Write(Box<Batch>),
    Timeline(TimelineKey, oneshot::Sender<Option<CachedTimeline>>),
    Search(Box<SearchReq>, oneshot::Sender<Vec<Message>>),
    Clear(oneshot::Sender<Result<()>>),
    Size(oneshot::Sender<u64>),
    /// Answered once everything sent before it is written.
    Flush(mpsc::Sender<()>),
    /// The same, for a waiter that must not block.
    Flushed(oneshot::Sender<()>),
    /// Whether the outbox holds the message with this id.
    HoldsUnsent(String, oneshot::Sender<bool>),
    /// The ids of the outbox's messages.
    UnsentIds(oneshot::Sender<HashSet<String>>),
    Destroy(oneshot::Sender<std::io::Result<()>>),
    /// The check of this number ended by itself.
    Checked(u64, Found),
}

/// A search of the cached messages ([`CacheDb::search`]).
struct SearchReq {
    matcher: crate::search::LocalMatcher,
    rooms: Option<HashSet<String>>,
    limit: usize,
    /// Its number: a later search replaces it ([`CacheHandle::search`]).
    seq: u64,
}

/// A cache running on its worker thread. Cloning shares the worker; it
/// stops when the last handle is dropped.
#[derive(Clone)]
pub struct CacheHandle {
    /// The handles alone keep the worker running: a check holds it weakly.
    tx: Arc<mpsc::Sender<Cmd>>,
    dir: PathBuf,
    /// A write failed (its batch was dropped) since the last
    /// [`Self::take_write_failed`].
    write_failed: Arc<AtomicBool>,
    /// The number of the latest search: older ones still queued or
    /// running stop and find nothing.
    search_seq: Arc<AtomicU64>,
}

impl std::fmt::Debug for CacheHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CacheHandle")
            .field("dir", &self.dir)
            .finish_non_exhaustive()
    }
}

/// What opening a cache found.
#[derive(Debug, Clone)]
pub struct Opened {
    pub handle: CacheHandle,
    pub state: CachedState,
    pub outbox: Vec<OutboxEntry>,
    /// The stored composer drafts.
    pub drafts: Vec<CachedDraft>,
    /// Uploads interrupted when the app quit last time (reported once).
    pub interrupted_uploads: Vec<String>,
    /// The timeline asked for with the open (the room shown first).
    pub preloaded: Option<CachedTimeline>,
    pub report: OpenReport,
}

impl CacheHandle {
    /// Opens the cache of `user_id` in `dir` on a new worker thread and
    /// reads what the first frame needs.
    pub async fn open(
        dir: PathBuf,
        user_id: String,
        preload: Option<TimelineKey>,
    ) -> Result<Opened> {
        Self::open_with(dir, user_id, preload, Checks::default()).await
    }

    pub(super) async fn open_with(
        dir: PathBuf,
        user_id: String,
        preload: Option<TimelineKey>,
        checks: Checks,
    ) -> Result<Opened> {
        let (reply, opened) = oneshot::channel();
        std::thread::Builder::new()
            .name("rustket-cache".into())
            .spawn(move || run(dir, user_id, preload, checks, reply))?;
        opened.await.map_err(|_| CacheError::Closed)?
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Whether a write failed since the last call: what it held has to be
    /// written again.
    pub fn take_write_failed(&self) -> bool {
        self.write_failed.swap(false, Ordering::AcqRel)
    }

    /// Makes the handle report a failed write, as if a batch was dropped
    /// (tests of the rewrite that follows).
    #[cfg(test)]
    pub(crate) fn fail_write(&self) {
        self.write_failed.store(true, Ordering::Release);
    }

    /// Queues a batch (empty batches are dropped).
    pub fn write(&self, batch: Batch) {
        if !batch.is_empty() {
            let _ = self.tx.send(Cmd::Write(Box::new(batch)));
        }
    }

    /// The cached messages of a timeline. The read (which stamps the
    /// timeline as used, a write) is queued by the call itself, before the
    /// future is polled: a [`Self::flush_blocking`] after the call covers it.
    pub fn timeline(
        &self,
        key: TimelineKey,
    ) -> impl Future<Output = Option<CachedTimeline>> + Send + use<> {
        let (reply, rx) = oneshot::channel();
        let sent = self.tx.send(Cmd::Timeline(key, reply)).is_ok();
        async move {
            if !sent {
                return None;
            }
            rx.await.ok().flatten()
        }
    }

    /// Cached messages matching `matcher` (see [`CacheDb::search`]); empty
    /// when the cache is unavailable or a later search replaced this one
    /// (one search at a time: each query edit starts a new one).
    pub async fn search(
        &self,
        matcher: crate::search::LocalMatcher,
        rooms: Option<HashSet<String>>,
        limit: usize,
    ) -> Vec<Message> {
        let (reply, rx) = oneshot::channel();
        let seq = self.search_seq.fetch_add(1, Ordering::AcqRel) + 1;
        let req = Box::new(SearchReq {
            matcher,
            rooms,
            limit,
            seq,
        });
        if self.tx.send(Cmd::Search(req, reply)).is_err() {
            return Vec::new();
        }
        rx.await.unwrap_or_default()
    }

    /// Drops every cached document and message (the outbox stays).
    pub async fn clear(&self) -> Result<()> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .send(Cmd::Clear(reply))
            .map_err(|_| CacheError::Closed)?;
        rx.await.map_err(|_| CacheError::Closed)?
    }

    /// Bytes on disk.
    pub async fn size(&self) -> u64 {
        let (reply, rx) = oneshot::channel();
        if self.tx.send(Cmd::Size(reply)).is_err() {
            return 0;
        }
        rx.await.unwrap_or(0)
    }

    /// Blocks until everything queued so far is written, at most `timeout`
    /// (quitting, a suspension). A running check of the file is given up, so
    /// that nothing reads it afterwards. Returns whether it finished.
    pub fn flush_blocking(&self, timeout: Duration) -> bool {
        let (reply, rx) = mpsc::channel();
        if self.tx.send(Cmd::Flush(reply)).is_err() {
            return false;
        }
        rx.recv_timeout(timeout).is_ok()
    }

    /// Ends once everything queued before the call was written, or failed to
    /// be; the call itself queues it.
    pub fn flushed(&self) -> impl Future<Output = ()> + Send + use<> {
        let (reply, rx) = oneshot::channel();
        let _ = self.tx.send(Cmd::Flushed(reply));
        async move {
            let _ = rx.await;
        }
    }

    /// Whether message `id` stands in the file's outbox, after everything
    /// queued before the call; the call itself queues the question. Read back
    /// from the file: a write that failed says nothing here.
    pub fn holds_unsent(&self, id: String) -> impl Future<Output = bool> + Send + use<> {
        let (reply, rx) = oneshot::channel();
        let _ = self.tx.send(Cmd::HoldsUnsent(id, reply));
        async move { rx.await.unwrap_or(false) }
    }

    /// The ids of the messages in the file's outbox, asked as
    /// [`Self::holds_unsent`]; none when it cannot be read.
    pub fn unsent_ids(&self) -> impl Future<Output = HashSet<String>> + Send + use<> {
        let (reply, rx) = oneshot::channel();
        let _ = self.tx.send(Cmd::UnsentIds(reply));
        async move { rx.await.unwrap_or_default() }
    }

    /// Stops the worker after the queued writes and deletes the cache
    /// directory (logout, server removal). Other clones stop working.
    pub async fn destroy(self) -> std::io::Result<()> {
        let (reply, rx) = oneshot::channel();
        if self.tx.send(Cmd::Destroy(reply)).is_err() {
            let dir = self.dir.clone();
            return tokio::task::spawn_blocking(move || destroy(&dir))
                .await
                .unwrap_or_else(|e| Err(std::io::Error::other(e)));
        }
        rx.await
            .unwrap_or_else(|_| Err(std::io::Error::other("cache worker stopped")))
    }
}

/// What [`open_db`] reads besides the database itself.
struct Loaded {
    state: CachedState,
    outbox: Vec<OutboxEntry>,
    drafts: Vec<CachedDraft>,
    preloaded: Option<CachedTimeline>,
    interrupted_uploads: Vec<String>,
}

fn load(db: &mut CacheDb, preload: Option<&TimelineKey>) -> Result<Loaded> {
    Ok(Loaded {
        state: db.load_state()?,
        outbox: db.load_outbox()?,
        drafts: db.load_drafts()?,
        preloaded: match preload {
            Some(k) => db.load_timeline(k)?,
            None => None,
        },
        // Last: the read takes them out of the file.
        interrupted_uploads: db.take_interrupted_uploads()?,
    })
}

fn open_db(
    dir: &Path,
    user_id: &str,
    preload: Option<TimelineKey>,
) -> Result<(CacheDb, Loaded, OpenReport)> {
    let (mut db, mut report) = CacheDb::open(dir, user_id)?;
    match load(&mut db, preload.as_ref()) {
        Err(e) if is_corruption(&e) && !report.damaged => {
            tracing::warn!(error = %e, "offline cache damaged; starting a new one");
            drop(db);
            let (mut db, aside) = CacheDb::replace(dir, user_id)?;
            report.moved_aside = Some(aside);
            report.damaged = true;
            let loaded = load(&mut db, preload.as_ref())?;
            Ok((db, loaded, report))
        }
        Err(e) => Err(e),
        Ok(loaded) => Ok((db, loaded, report)),
    }
}

/// The worker's state after the open.
struct Worker {
    /// The running check and its number. Before `db`: it is stopped first.
    check: Option<(u64, Running)>,
    /// `None`: the database broke and no other could be used; writes are
    /// dropped, reads find nothing.
    db: Option<CacheDb>,
    dir: PathBuf,
    user_id: String,
    /// When a damaged file was last moved aside in this start.
    replaced: Option<Instant>,
    write_failed: Arc<AtomicBool>,
    tx: Weak<mpsc::Sender<Cmd>>,
    checks: Checks,
    /// When the next check starts.
    check_at: Option<Instant>,
    /// Checks started.
    started: u64,
    /// A check could not be done: none is tried again in this start.
    check_failed: bool,
}

impl Worker {
    /// Ends the check, whatever it does, and takes back a planned one. Its
    /// connection is closed when this returns; the next write of live data
    /// plans another.
    fn stop_check(&mut self) {
        self.check = None;
        self.check_at = None;
    }

    /// Plans a check when one is due.
    fn plan_check(&mut self) {
        if self.check.is_none()
            && self.check_at.is_none()
            && !self.check_failed
            && self.db.as_ref().is_some_and(|d| d.check_due(now_ms()))
        {
            self.check_at = Some(Instant::now() + self.checks.delay);
        }
    }

    fn start_check(&mut self) {
        self.check_at = None;
        let Some(db) = &self.db else { return };
        self.started += 1;
        let (number, tx) = (self.started, self.tx.clone());
        let report = move |found| {
            if let Some(tx) = tx.upgrade() {
                let _ = tx.send(Cmd::Checked(number, found));
            }
        };
        match Running::start(db.path(), &self.checks, report) {
            Ok(running) => self.check = Some((number, running)),
            Err(e) => self.no_check(&e),
        }
    }

    fn no_check(&mut self, e: &CacheError) {
        tracing::warn!(error = %e, "offline cache not checked");
        self.check_failed = true;
    }

    /// The result of check `number`; one that was stopped meanwhile says
    /// nothing about the present file.
    fn checked(&mut self, number: u64, found: Found) {
        if self.check.as_ref().is_none_or(|(n, _)| *n != number) {
            return;
        }
        self.check = None;
        match found {
            Found::Sound => {
                self.on_db("check", |d| d.checked(now_ms()));
            }
            Found::Damaged(e) => self.recover(&e),
            Found::Failed(e) => self.no_check(&e),
        }
    }

    /// Runs a step on the database; `None` when it failed, or without one.
    fn on_db<T>(&mut self, step: &str, f: impl FnOnce(&mut CacheDb) -> Result<T>) -> Option<T> {
        match f(self.db.as_mut()?) {
            Ok(v) => Some(v),
            Err(e) => {
                tracing::warn!(step, error = %e, "offline cache step failed");
                if is_corruption(&e) {
                    self.recover(&e);
                }
                None
            }
        }
    }

    /// The database is damaged: it is moved aside and a fresh one started, with
    /// what the person typed taken over; what the app holds is written again
    /// ([`CacheHandle::take_write_failed`]). Damage again within a day
    /// ([`Checks::replace_every`]) leaves no cache until the next start.
    fn recover(&mut self, e: &CacheError) {
        self.stop_check();
        // The old connection is closed first.
        drop(self.db.take());
        let every = self.checks.replace_every;
        if self.replaced.is_some_and(|at| at.elapsed() < every) {
            tracing::warn!(error = %e, "offline cache damaged again; none until the next start");
            return;
        }
        self.replaced = Some(Instant::now());
        tracing::warn!(error = %e, "offline cache damaged; starting a new one");
        self.db = CacheDb::replace(&self.dir, &self.user_id)
            .inspect_err(|e| tracing::warn!(error = %e, "offline cache lost"))
            .ok()
            .map(|(fresh, _)| fresh);
        if self.db.is_some() {
            self.write_failed.store(true, Ordering::Release);
        }
    }

    fn write(&mut self, batch: Batch) {
        let Some(db) = self.db.as_mut() else { return };
        if db.will_scrub(&batch) {
            // A reader keeps the journal from being emptied.
            self.check = None;
        }
        let Err(e) = db.write_ref(&batch) else {
            if batch.has_live_data() {
                self.plan_check();
            }
            return;
        };
        tracing::warn!(error = %e, "offline cache write failed");
        if is_corruption(&e) {
            // Tells the app that the write failed.
            self.recover(&e);
            // The app may end before it writes again: what is unsent is newer
            // here than what was taken over.
            let unsent = Batch {
                outbox: batch.outbox,
                drafts: batch.drafts,
                interrupted_uploads: batch.interrupted_uploads,
                scrub: batch.scrub,
                ..Default::default()
            };
            self.on_db("write", |d| d.write(unsent));
        } else {
            self.write_failed.store(true, Ordering::Release);
        }
    }

    fn clear(&mut self) -> Result<()> {
        // It rewrites the whole file.
        self.stop_check();
        let Some(db) = self.db.as_mut() else {
            return Err(CacheError::Closed);
        };
        match db.clear() {
            Err(e) if is_corruption(&e) => {
                self.recover(&e);
                self.db.as_mut().map_or(Err(e), CacheDb::clear)
            }
            r => r,
        }
    }
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn run(
    dir: PathBuf,
    user_id: String,
    preload: Option<TimelineKey>,
    checks: Checks,
    reply: oneshot::Sender<Result<Opened>>,
) {
    let (db, loaded, report) = match open_db(&dir, &user_id, preload) {
        Ok(v) => v,
        Err(e) => {
            let _ = reply.send(Err(e));
            return;
        }
    };
    let (tx, rx) = mpsc::channel();
    let tx = Arc::new(tx);
    let write_failed = Arc::new(AtomicBool::new(false));
    let search_seq = Arc::new(AtomicU64::new(0));
    let mut w = Worker {
        check: None,
        db: Some(db),
        dir: dir.clone(),
        user_id,
        replaced: report.damaged.then(Instant::now),
        write_failed: write_failed.clone(),
        tx: Arc::downgrade(&tx),
        checks,
        check_at: None,
        started: 0,
        check_failed: false,
    };
    let opened = Opened {
        handle: CacheHandle {
            tx,
            dir,
            write_failed,
            search_seq: search_seq.clone(),
        },
        state: loaded.state,
        outbox: loaded.outbox,
        drafts: loaded.drafts,
        interrupted_uploads: loaded.interrupted_uploads,
        preloaded: loaded.preloaded,
        report,
    };
    if reply.send(Ok(opened)).is_err() {
        return;
    }
    let mut next: Option<Cmd> = None;
    loop {
        let cmd = match (next.take(), w.check_at) {
            (Some(c), _) => c,
            (None, None) => match rx.recv() {
                Ok(c) => c,
                Err(_) => break,
            },
            (None, Some(at)) => match rx.recv_timeout(at.saturating_duration_since(Instant::now()))
            {
                Ok(c) => c,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    w.start_check();
                    continue;
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            },
        };
        match cmd {
            Cmd::Write(b) => {
                // Coalesce what queued up meanwhile; other commands keep
                // their order.
                let mut batch = *b;
                while let Ok(c) = rx.try_recv() {
                    match c {
                        Cmd::Write(more) => batch.merge(*more),
                        other => {
                            next = Some(other);
                            break;
                        }
                    }
                }
                w.write(batch);
            }
            Cmd::Timeline(key, reply) => {
                let t = w.on_db("read", |d| d.load_timeline(&key)).flatten();
                let _ = reply.send(t);
            }
            Cmd::Search(req, reply) => {
                let cancelled = || search_seq.load(Ordering::Acquire) != req.seq;
                if cancelled() {
                    let _ = reply.send(Vec::new());
                    continue;
                }
                let found = w.on_db("search", |d| {
                    d.search(&req.matcher, req.rooms.as_ref(), req.limit, &cancelled)
                });
                let _ = reply.send(found.unwrap_or_default());
            }
            Cmd::Clear(reply) => {
                let _ = reply.send(w.clear());
            }
            Cmd::Size(reply) => {
                let _ = reply.send(w.db.as_ref().map_or(0, CacheDb::disk_size));
            }
            Cmd::Flush(reply) => {
                w.stop_check();
                let _ = reply.send(());
            }
            Cmd::Flushed(reply) => {
                let _ = reply.send(());
            }
            Cmd::HoldsUnsent(id, reply) => {
                let there = w.on_db("outbox", |d| d.holds_unsent(&id));
                let _ = reply.send(there == Some(true));
            }
            Cmd::UnsentIds(reply) => {
                let ids = w.on_db("outbox", |d| d.unsent_ids());
                let _ = reply.send(ids.unwrap_or_default());
            }
            Cmd::Destroy(reply) => {
                w.stop_check();
                drop(w.db.take());
                let _ = reply.send(destroy(&w.dir));
                return;
            }
            Cmd::Checked(number, found) => w.checked(number, found),
        }
    }
}
