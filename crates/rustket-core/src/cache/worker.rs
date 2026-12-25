//! The cache worker: one thread per open cache owns the [`CacheDb`]; the UI
//! sends it batches (fire and forget, coalesced while it is busy) and awaits
//! reads through oneshot channels.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use rocketchat::models::Message;
use tokio::sync::oneshot;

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
    Destroy(oneshot::Sender<std::io::Result<()>>),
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
    tx: mpsc::Sender<Cmd>,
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
        let (reply, opened) = oneshot::channel();
        std::thread::Builder::new()
            .name("rustket-cache".into())
            .spawn(move || run(dir, user_id, preload, reply))?;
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
    /// (quitting). Returns whether it finished.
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
type Loaded = (
    CachedState,
    Vec<OutboxEntry>,
    Vec<CachedDraft>,
    Vec<String>,
    Option<CachedTimeline>,
    OpenReport,
);

fn open_db(dir: &Path, user_id: &str, preload: Option<TimelineKey>) -> Result<(CacheDb, Loaded)> {
    let (mut db, report) = CacheDb::open(dir, user_id)?;
    let state = db.load_state()?;
    let outbox = db.load_outbox()?;
    let drafts = db.load_drafts()?;
    let uploads = db.take_interrupted_uploads()?;
    let preloaded = match preload {
        Some(k) => db.load_timeline(&k)?,
        None => None,
    };
    Ok((db, (state, outbox, drafts, uploads, preloaded, report)))
}

fn run(
    dir: PathBuf,
    user_id: String,
    preload: Option<TimelineKey>,
    reply: oneshot::Sender<Result<Opened>>,
) {
    let (db, (state, outbox, drafts, interrupted_uploads, preloaded, report)) =
        match open_db(&dir, &user_id, preload) {
            Ok(v) => v,
            Err(e) => {
                let _ = reply.send(Err(e));
                return;
            }
        };
    let (tx, rx) = mpsc::channel();
    let write_failed = Arc::new(AtomicBool::new(false));
    let search_seq = Arc::new(AtomicU64::new(0));
    let opened = Opened {
        handle: CacheHandle {
            tx,
            dir: dir.clone(),
            write_failed: write_failed.clone(),
            search_seq: search_seq.clone(),
        },
        state,
        outbox,
        drafts,
        interrupted_uploads,
        preloaded,
        report,
    };
    if reply.send(Ok(opened)).is_err() {
        return;
    }
    // `None`: the database broke and could not be opened again; writes are
    // dropped, reads find nothing.
    let mut db = Some(db);
    let mut next: Option<Cmd> = None;
    loop {
        let cmd = match next.take() {
            Some(c) => c,
            None => match rx.recv() {
                Ok(c) => c,
                Err(_) => break,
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
                let Some(d) = db.as_mut() else {
                    write_failed.store(true, Ordering::Release);
                    continue;
                };
                if let Err(e) = d.write(batch) {
                    tracing::warn!(error = %e, "offline cache write failed");
                    write_failed.store(true, Ordering::Release);
                    if is_corruption(&e) {
                        // A database that broke while running starts over;
                        // the old connection is closed first.
                        drop(db.take());
                        db = CacheDb::open(&dir, &user_id)
                            .inspect_err(|e| tracing::warn!(error = %e, "offline cache lost"))
                            .ok()
                            .map(|(fresh, _)| fresh);
                    }
                }
            }
            Cmd::Timeline(key, reply) => {
                let t = db.as_mut().and_then(|d| {
                    d.load_timeline(&key)
                        .inspect_err(|e| tracing::warn!(error = %e, "offline cache read failed"))
                        .ok()
                        .flatten()
                });
                let _ = reply.send(t);
            }
            Cmd::Search(req, reply) => {
                let cancelled = || search_seq.load(Ordering::Acquire) != req.seq;
                if cancelled() {
                    let _ = reply.send(Vec::new());
                    continue;
                }
                let found = db.as_ref().map_or_else(Vec::new, |d| {
                    d.search(&req.matcher, req.rooms.as_ref(), req.limit, &cancelled)
                        .inspect_err(|e| tracing::warn!(error = %e, "offline cache search failed"))
                        .unwrap_or_default()
                });
                let _ = reply.send(found);
            }
            Cmd::Clear(reply) => {
                let _ = reply.send(match db.as_mut() {
                    Some(d) => d.clear(),
                    None => Err(CacheError::Closed),
                });
            }
            Cmd::Size(reply) => {
                let _ = reply.send(db.as_ref().map_or(0, CacheDb::disk_size));
            }
            Cmd::Flush(reply) => {
                let _ = reply.send(());
            }
            Cmd::Flushed(reply) => {
                let _ = reply.send(());
            }
            Cmd::Destroy(reply) => {
                drop(db);
                let _ = reply.send(destroy(&dir));
                return;
            }
        }
    }
}
