//! `Account.download`: a file of the server written into the host's cache
//! directory, at `<cache_dir>/downloads/<account>/<key>/<file name>`.
//!
//! - `<account>` is the account's server id when it is 1 to 64 ASCII
//!   letters and digits (the ids the core makes), else `x` and the hex of
//!   its SHA-256 (65 characters: never an id kept as it is).
//! - `<file name>` is the name the host gave, else the address's last path
//!   segment, cleaned and cut to 240 bytes by the core's `safe_file_name`
//!   (which keeps the extension).
//! - `<key>` is the hex of SHA-256 over the signed-in user's id (its length
//!   first), the address (credentials removed, an encrypted file's mark
//!   replaced by its `FileRegistry::disk_id`), a zero byte and the file
//!   name: one user's file is never another's key, also when a removal
//!   failed.
//! - Beside the file, `.type` holds its type as the first answer gave it;
//!   while a transfer runs, its part files start with `.part-`. Neither can
//!   be a file name: `safe_file_name` strips leading dots.
//!
//! A download is a read: it runs in `runtime::run`, so a Kotlin cancellation
//! aborts it, and every way out but success removes its part file (a guard
//! that removes on drop, made on the blocking thread that creates the file,
//! so that a caller gone meanwhile drops it with the task's output). It is
//! stopped by a sign-out or the end of the actor through the account's cut
//! ([`Downloads::stop`]), which it checks against the one it was granted
//! with.
//!
//! The account's download gate (an async semaphore of [`GATE`] permits)
//! orders the disk work: a download holds one shared permit from its start
//! until its file is in place (network included), and each of its blocking
//! file steps holds it too until the step has finished, also when the call
//! was cancelled meanwhile; the removal of the directory at a sign-out and
//! the start's sweep take all permits and then do only file work (the sweep
//! also reads the config). Lock order: the gate is taken with no other lock
//! of the facade held (never `secret_writes`, never a synchronous lock). A
//! sign-out first moves the cut, so the downloads holding a permit end at
//! once and let the removal in; the removal's wait is queued before the
//! handler that started it returns, so a download that asks afterwards
//! waits behind it (the semaphore is fair) and then sees the new cut. A
//! login of another user than the saved one removes the directory the same
//! way.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant, SystemTime};

use futures::StreamExt as _;
use rocketchat::RestClient;
use rustket_core::ServerId;
use sha2::{Digest as _, Sha256};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, oneshot, watch};
use tokio::task::JoinHandle;

use super::actor::{Actor, Cmd};
use super::e2e::files as e2e_files;
use super::rooms::{RoomCmd, asset_client, asset_error, asset_type, asset_url};
use super::{Account, AccountShared};
use crate::error::Refusal;
use crate::notify::{NotifyHandle, ObserverCell, Slot};
use crate::{AppShared, FfiError, runtime};

/// Downloads of one account that transfer at once; more wait their turn.
const MAX_RUNNING: usize = 4;
/// The permits of an account's download gate: one per download on the disk,
/// all of them for a removal or the sweep.
const GATE: u32 = 1 << 20;
/// A longer `name` is refused before anything reads it.
const MAX_NAME_INPUT: usize = 4 * 1024;
/// The least time between two progress reports.
const PROGRESS_EVERY: Duration = Duration::from_millis(100);
/// Files not used for this long are removed by the start's sweep.
const TTL: Duration = Duration::from_secs(24 * 3600);
/// How long a sign-out's caller waits for the removal of the downloads.
const SETTLE: Duration = Duration::from_secs(10);
/// The directory under `HostDirs.cache_dir`.
const DIR: &str = "downloads";
/// The file beside a download that holds its type.
const TYPE_FILE: &str = ".type";
/// The start of a part file's name.
const PART_PREFIX: &str = ".part-";
/// The most bytes of a type file read.
const MAX_TYPE_FILE: u64 = 1024;

/// A downloaded file in the host's cache directory (`Account.download`).
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct DownloadedFile {
    /// The absolute path of the file, inside `HostDirs.cache_dir`. Open it
    /// for reading, or copy it to share or save it; never write to it. The
    /// facade removes it at a sign-out and, when not used for 24 hours, at
    /// a later start.
    pub path: String,
    /// The server's `Content-Type`, cleaned (lower case, no parameters), as
    /// `Asset.content_type`; `None` when it sent none or an unusable one.
    /// Choose the viewer or decoder by it, never by the file name's
    /// extension, and never hand an SVG to a decoder that renders it.
    pub content_type: Option<String>,
    /// The file's size in bytes.
    pub size: u64,
}

/// The path is the user's: never in a `Debug` output.
impl std::fmt::Debug for DownloadedFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DownloadedFile")
            .field("content_type", &self.content_type)
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

/// The progress of one transfer (`Account.download`). Implemented by the
/// host; called on the Rust thread `rustket-cb`, one call at a time, never
/// on the UI thread.
#[uniffi::export(foreign)]
pub trait TransferListener: Send + Sync {
    /// `done` bytes of `total` (the server's `Content-Length`, `None`
    /// without one). Coalesced: a slow listener gets the newest count only.
    /// An error stops the transfer, and the call answers `Cancelled` (how a
    /// Swift host cancels).
    fn on_progress(&self, done: u64, total: Option<u64>) -> Result<(), FfiError>;
}

/// What stopped the downloads of an account.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stop {
    /// Nothing yet.
    Nothing,
    /// A sign-out (by the user, the server or a removal): `NotSignedIn`.
    SignedOut,
    /// The actor ended: `AccountStopped`.
    AccountStopped,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Cut {
    /// Grows with every stop.
    n: u64,
    why: Stop,
}

impl Cut {
    fn error(self) -> FfiError {
        match self.why {
            Stop::SignedOut => FfiError::NotSignedIn,
            Stop::AccountStopped | Stop::Nothing => FfiError::AccountStopped,
        }
    }
}

/// The downloads of one account (`AccountShared::downloads`); outlives its
/// actors.
pub(crate) struct Downloads {
    gate: Arc<Semaphore>,
    running: Arc<Semaphore>,
    cut: watch::Sender<Cut>,
}

impl Downloads {
    pub(crate) fn new() -> Self {
        Self {
            gate: Arc::new(Semaphore::new(GATE as usize)),
            running: Arc::new(Semaphore::new(MAX_RUNNING)),
            cut: watch::Sender::new(Cut {
                n: 0,
                why: Stop::Nothing,
            }),
        }
    }

    /// The account's download gate: also held by an encrypted upload for
    /// its temporary file (`e2e::files::upload`).
    pub(super) fn gate(&self) -> Arc<Semaphore> {
        self.gate.clone()
    }

    /// Stops every download granted until now: each ends with the error
    /// of `why` and removes its part file. No lock is held across it (the
    /// channel's own is a leaf).
    pub(crate) fn stop(&self, why: Stop) {
        self.cut.send_modify(|c| {
            c.n += 1;
            c.why = why;
        });
    }

    fn now(&self) -> u64 {
        self.cut.borrow().n
    }
}

/// What a download needs from the actor: the account's client and the cut
/// it was granted under.
pub(crate) struct Grant {
    rest: RestClient,
    /// The signed-in user's id (part of the key).
    uid: String,
    cut: u64,
}

/// `RoomCmd::Transfer`: the checks of `fetch_asset` (signed in, cleartext),
/// read in the actor, so that a sign-out handled after it moves the cut.
pub(super) fn grant(actor: &Actor) -> Result<Grant, FfiError> {
    let rest = asset_client(actor)?;
    Ok(Grant {
        rest,
        uid: actor
            .credentials
            .as_ref()
            .map(|c| c.user_id.clone())
            .unwrap_or_default(),
        cut: actor.shared.downloads.now(),
    })
}

/// A sign-out of the actor's account: its downloads stop and its download
/// directory is removed in a task of its own, which the handle tracks
/// (`None` once the `Rustket` is gone).
pub(super) fn signed_out(actor: &Actor) -> Option<JoinHandle<()>> {
    actor.shared.downloads.stop(Stop::SignedOut);
    let dir = actor.with_app(|app| account_dir(&app.cache_dir, &actor.sid))?;
    remove_dir(Some(actor.shared.downloads.gate.clone()), dir)
}

/// Waits (at most [`SETTLE`]) for a removal started by [`signed_out`].
pub(super) async fn settled(removal: Option<JoinHandle<()>>) {
    if let Some(h) = removal {
        let _ = tokio::time::timeout(SETTLE, h).await;
    }
}

/// `remove_server`: the downloads of the removed account stop (also when
/// its actor had stopped) and its directory is removed.
pub(super) async fn removed(app: &AppShared, sid: &ServerId, account: Option<&Account>) {
    let gate = account.map(|a| {
        a.shared.downloads.stop(Stop::SignedOut);
        a.shared.downloads.gate.clone()
    });
    settled(remove_dir(gate, account_dir(&app.cache_dir, sid))).await;
}

/// Removes `dir` in a spawned task, once it holds all of `gate`. The wait
/// for the gate is queued here, before this returns: a download asked for
/// after it (a sign-in and a download right after a sign-out) waits behind
/// the removal, since the semaphore is fair.
fn remove_dir(gate: Option<Arc<Semaphore>>, dir: PathBuf) -> Option<JoinHandle<()>> {
    let rt = runtime::runtime().ok()?;
    let queued = gate.map(|g| {
        // Unconstrained: a spent task budget would answer `Pending` without
        // queueing.
        let mut wait = Box::pin(tokio::task::unconstrained(g.acquire_many_owned(GATE)));
        // A first poll puts the wait in the semaphore's queue; the task
        // polls it on with its own waker.
        match wait.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(all) => Queued::Held(all.ok()),
            Poll::Pending => Queued::Waiting(wait),
        }
    });
    Some(rt.spawn(async move {
        let _all = match queued {
            Some(Queued::Held(all)) => all,
            Some(Queued::Waiting(wait)) => wait.await.ok(),
            None => None,
        };
        let _ = tokio::task::spawn_blocking(move || remove_tree(&dir)).await;
    }))
}

/// A removal's place at the gate: all of it, or its wait in the queue.
enum Queued<W> {
    Held(Option<OwnedSemaphorePermit>),
    Waiting(Pin<Box<W>>),
}

/// Removes `dir` and everything in it; tried again when an entry came in
/// meanwhile.
fn remove_tree(dir: &Path) {
    for _ in 0..3 {
        match std::fs::remove_dir_all(dir) {
            Err(e) if e.kind() != io::ErrorKind::NotFound && dir.exists() => {
                tracing::debug!(kind = ?e.kind(), "download directory: removal failed");
            }
            _ => return,
        }
    }
}

// --- names ----------------------------------------------------------------------

/// The directory of server `sid` in the downloads of `cache_dir`.
pub(super) fn account_dir(cache_dir: &Path, sid: &ServerId) -> PathBuf {
    cache_dir.join(DIR).join(account_dir_name(sid))
}

/// The id as it is when its alphabet is checked, else `x` and its hash (one
/// character longer than any id kept as it is, so the two never meet).
fn account_dir_name(sid: &ServerId) -> String {
    let id = sid.as_str();
    if (1..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric()) {
        id.to_owned()
    } else {
        format!("x{}", hex(&Sha256::digest(id.as_bytes())))
    }
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::with_capacity(64), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// The name the file is written under: `name`, else the address's last path
/// segment, percent-decoded; cleaned and cut by the core's
/// `safe_file_name`.
fn file_name(name: Option<&str>, url: &str) -> String {
    let segment;
    let raw = match name.map(str::trim).filter(|n| !n.is_empty()) {
        Some(n) => n,
        None => {
            segment = last_segment(url);
            &segment
        }
    };
    rustket_core::files::safe_file_name(raw)
}

/// The name a file is sent with (an upload, an avatar): the core's
/// `clean_file_name`, which keeps what only a disk would refuse.
pub(super) fn clean_name(raw: &str) -> String {
    rustket_core::files::clean_file_name(raw)
}

fn last_segment(url: &str) -> String {
    let Ok(u) = url::Url::parse(url) else {
        return String::new();
    };
    let last = u
        .path_segments()
        .and_then(|mut s| s.next_back())
        .unwrap_or_default();
    // A segment longer than any name kept is cut before it is decoded.
    let last = crate::dto::text::cut_at(last, MAX_NAME_INPUT);
    percent_encoding::percent_decode_str(last)
        .decode_utf8_lossy()
        .into_owned()
}

/// The hex of SHA-256 over the user's id (its length first: a server's id
/// may hold any character), the cleaned address, a zero byte (in neither an
/// address nor a cleaned name) and the name.
fn key(uid: &str, url: &str, name: &str) -> String {
    let mut h = Sha256::new();
    h.update((uid.len() as u64).to_le_bytes());
    h.update(uid.as_bytes());
    h.update(url.as_bytes());
    h.update([0u8]);
    h.update(name.as_bytes());
    hex(&h.finalize())
}

// --- the disk ---------------------------------------------------------------------

/// A disk failure as the host sees it: its kind, never the path or the
/// system's text.
pub(super) fn storage(e: &io::Error) -> FfiError {
    use crate::error::StorageFailure as F;
    use io::ErrorKind as K;
    let failure = match e.kind() {
        K::StorageFull | K::QuotaExceeded => F::Full,
        K::PermissionDenied | K::ReadOnlyFilesystem => F::Denied,
        _ => F::Other,
    };
    tracing::debug!(kind = ?e.kind(), "download: file error");
    FfiError::Storage { failure }
}

/// The permit of a download at the gate, shared with its blocking steps.
pub(super) type Held = Arc<OwnedSemaphorePermit>;

/// Runs `f` on a blocking thread, holding the download's permit until `f`
/// has returned: also when the caller is gone meanwhile (a Kotlin
/// cancellation), a removal never runs beside it.
pub(super) async fn blocking<T: Send + 'static>(
    held: &Held,
    f: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> Result<T, FfiError> {
    let held = held.clone();
    tokio::task::spawn_blocking(move || {
        let _held = held;
        f()
    })
    .await
    .map_err(|_| FfiError::internal("a file task failed"))?
    .map_err(|e| storage(&e))
}

/// Creates `dir` and the directories above it up to `cache_dir` (0700
/// where the platform has modes).
pub(super) fn create_private_dir(dir: &Path) -> io::Result<()> {
    let mut b = std::fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.create(dir)
}

/// A new file in `dir` named [`PART_PREFIX`], a random part and `suffix`,
/// created exclusively (0600 where the platform has modes).
pub(super) fn create_part(dir: &Path, suffix: &str) -> io::Result<(PathBuf, std::fs::File)> {
    use std::hash::{BuildHasher as _, Hasher as _};
    let mut last = None;
    for _ in 0..8 {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u128(
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos()),
        );
        let path = dir.join(format!("{PART_PREFIX}{:016x}{suffix}", h.finish()));
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
        match opts.open(&path) {
            Ok(f) => return Ok((path, f)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => last = Some(e),
            Err(e) => return Err(e),
        }
    }
    Err(last.unwrap_or_else(|| io::Error::other("no free part name")))
}

/// The file `name` in `dir` with its type, when both are there; its
/// modification time is set to now (the sweep keeps what is used).
fn cached(dir: &Path, name: &str) -> io::Result<Option<(u64, Option<String>)>> {
    let file = dir.join(name);
    let meta = match std::fs::symlink_metadata(&file) {
        Ok(m) if m.is_file() => m,
        Ok(_) => return Ok(None),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let mut raw = String::new();
    match std::fs::File::open(dir.join(TYPE_FILE)) {
        Ok(f) => {
            if f.take(MAX_TYPE_FILE).read_to_string(&mut raw).is_err() {
                return Ok(None);
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    }
    // Best effort: a file that cannot be touched is still the answer.
    let _ = std::fs::OpenOptions::new()
        .write(true)
        .open(&file)
        .and_then(|f| f.set_modified(SystemTime::now()));
    Ok(Some((meta.len(), asset_type(&raw))))
}

/// Removes the part files it holds when dropped: every way out of a
/// transfer but its success.
struct PartGuard(Vec<PathBuf>);

impl Drop for PartGuard {
    fn drop(&mut self) {
        for p in self.0.drain(..) {
            let _ = std::fs::remove_file(p);
        }
    }
}

// --- progress ---------------------------------------------------------------------

/// One progress report; `stop` is raised when the listener returns an error.
#[derive(Clone)]
struct Tick {
    done: u64,
    total: Option<u64>,
    stop: Arc<watch::Sender<bool>>,
}

type ProgressSlot = Slot<Tick, dyn TransferListener>;
type ListenerCell = ObserverCell<dyn TransferListener>;

/// The listener of one call, reached through a slot on the callback thread
/// (coalesced: a slow listener gets the newest count only and never slows
/// the transfer).
struct Progress {
    slot: Option<(Arc<ProgressSlot>, Arc<ListenerCell>)>,
    notify: NotifyHandle,
    stop: Arc<watch::Sender<bool>>,
    stopped: watch::Receiver<bool>,
    last: Option<Instant>,
}

impl Progress {
    fn new(notify: NotifyHandle, listener: Option<Arc<dyn TransferListener>>) -> Self {
        let stop = Arc::new(watch::Sender::new(false));
        let stopped = stop.subscribe();
        let slot = listener.map(|l| {
            let cell = ListenerCell::new();
            cell.set(Some(l));
            let slot = Slot::new(notify.clone(), cell.clone(), "on_progress", |o, t: Tick| {
                let r = o.on_progress(t.done, t.total);
                if r.is_err() {
                    t.stop.send_replace(true);
                }
                r
            });
            (slot, cell)
        });
        Self {
            slot,
            notify,
            stop,
            stopped,
            last: None,
        }
    }

    /// Reports `done` of `total`: at once when `now`, else at most every
    /// [`PROGRESS_EVERY`].
    fn report(&mut self, done: u64, total: Option<u64>, now: bool) {
        let Some((slot, _)) = &self.slot else {
            return;
        };
        if !now && self.last.is_some_and(|t| t.elapsed() < PROGRESS_EVERY) {
            return;
        }
        self.last = Some(Instant::now());
        slot.put(Tick {
            done,
            total,
            stop: self.stop.clone(),
        });
    }

    /// Waits until the reports put so far have been delivered.
    async fn delivered(&self) {
        if self.slot.is_none() {
            return;
        }
        let (tx, rx) = oneshot::channel();
        if self.notify.run(move || {
            let _ = tx.send(());
        }) {
            let _ = rx.await;
        }
    }

    /// Resolves once the listener returned an error.
    async fn refused(&mut self) {
        if self.slot.is_none() || self.stopped.wait_for(|s| *s).await.is_err() {
            std::future::pending::<()>().await;
        }
    }

    fn is_refused(&self) -> bool {
        *self.stopped.borrow()
    }
}

/// The listener is released on the callback thread, with no lock held (its
/// deinit or finalizer may call back in), and is not called after this.
impl Drop for Progress {
    fn drop(&mut self) {
        if let Some((_, cell)) = self.slot.take() {
            let listener = cell.take();
            self.notify.run(move || drop(listener));
        }
    }
}

// --- the transfer -----------------------------------------------------------------

/// One call of `Account.download`.
struct Job {
    shared: Arc<AccountShared>,
    rest: RestClient,
    /// The cut it was granted under.
    granted: u64,
    cut: watch::Receiver<Cut>,
    url: String,
    /// `<cache_dir>/downloads/<account>/<key>`.
    dir: PathBuf,
    name: String,
    max_bytes: Option<u64>,
    progress: Progress,
}

impl Job {
    /// The error of the newest cut, when it moved since the grant.
    fn moved(&self) -> Option<FfiError> {
        let c = *self.cut.borrow();
        (c.n != self.granted).then(|| c.error())
    }

    /// Runs `f` unless the cut moves first.
    async fn unless_cut<F: Future>(&mut self, f: F) -> Result<F::Output, FfiError> {
        let granted = self.granted;
        tokio::select! {
            biased;
            c = self.cut.wait_for(|c| c.n != granted) => {
                Err(c.map_or(FfiError::AccountStopped, |c| c.error()))
            }
            v = f => Ok(v),
        }
    }

    fn answer(&self, size: u64, content_type: Option<String>) -> DownloadedFile {
        DownloadedFile {
            path: self.dir.join(&self.name).to_string_lossy().into_owned(),
            content_type,
            size,
        }
    }

    async fn run(mut self) -> Result<DownloadedFile, FfiError> {
        let gate = self.shared.downloads.gate.clone();
        let entered = self.unless_cut(gate.acquire_owned()).await?;
        let entered: Held = Arc::new(entered.map_err(|_| FfiError::AccountStopped)?);
        if let Some(e) = self.moved() {
            return Err(e);
        }
        let file = match self.on_disk(&entered).await? {
            Some(file) => file,
            None => {
                let running = self.shared.downloads.running.clone();
                let turn = self.unless_cut(running.acquire_owned()).await?;
                let turn = turn.map_err(|_| FfiError::AccountStopped)?;
                // Another call may have written it while this one waited.
                let file = match self.on_disk(&entered).await? {
                    Some(file) => file,
                    None => self.transfer(&entered).await?,
                };
                drop(turn);
                file
            }
        };
        if let Some(e) = self.moved() {
            return Err(e);
        }
        drop(entered);
        // The last report, delivered before the answer, with no permit held
        // (a listener may call back into the facade, a sign-out included).
        self.progress.report(file.size, Some(file.size), true);
        self.progress.delivered().await;
        if let Some(e) = self.moved() {
            return Err(e);
        }
        if self.progress.is_refused() {
            return Err(FfiError::Cancelled);
        }
        Ok(file)
    }

    /// The file when a call wrote it before; `FileTooLarge` when it is
    /// larger than `max_bytes`.
    async fn on_disk(&self, held: &Held) -> Result<Option<DownloadedFile>, FfiError> {
        let (dir, name) = (self.dir.clone(), self.name.clone());
        let Some((size, content_type)) = blocking(held, move || cached(&dir, &name)).await? else {
            return Ok(None);
        };
        if self.max_bytes.is_some_and(|m| size > m) {
            return Err(too_large());
        }
        Ok(Some(self.answer(size, content_type)))
    }

    async fn transfer(&mut self, held: &Held) -> Result<DownloadedFile, FfiError> {
        // An encrypted file's key, before any request; its ciphertext is
        // decrypted as it arrives and its hash checked before the rename.
        let mut decrypt = e2e_files::decryptor(&self.shared, &self.url)?;
        let rest = self.rest.clone();
        let url = e2e_files::request_url(&self.url).to_owned();
        let dl = self
            .unless_cut(rest.download(&url))
            .await?
            .map_err(|e| asset_error(&e))?;
        let total = dl.content_length;
        if let (Some(max), Some(n)) = (self.max_bytes, total)
            && n > max
        {
            return Err(too_large());
        }
        let content_type = if decrypt.is_some() {
            e2e_files::decrypted_type(&self.shared, &self.url, Some(&self.name))
        } else {
            dl.content_type.as_deref().and_then(asset_type)
        };
        let dir = self.dir.clone();
        let (guard, part, file) = blocking(held, move || {
            create_private_dir(&dir)?;
            let (part, file) = create_part(&dir, "")?;
            // Made here: when the caller is gone, the task's output is
            // dropped, and the guard with it removes the file.
            Ok((PartGuard(vec![part.clone()]), part, file))
        })
        .await?;
        // Each write runs on a blocking thread holding the permit, and the
        // file comes back with it.
        let mut file = Some(file);
        self.progress.report(0, total, true);
        let mut stream = std::pin::pin!(dl.stream());
        let mut done = 0u64;
        let granted = self.granted;
        loop {
            let chunk = tokio::select! {
                biased;
                c = self.cut.wait_for(|c| c.n != granted) => {
                    return Err(c.map_or(FfiError::AccountStopped, |c| c.error()));
                }
                () = self.progress.refused() => return Err(FfiError::Cancelled),
                c = stream.next() => c,
            };
            let Some(chunk) = chunk else {
                break;
            };
            let chunk = chunk.map_err(|e| asset_error(&e))?;
            done += chunk.len() as u64;
            if self.max_bytes.is_some_and(|m| done > m) {
                return Err(too_large());
            }
            let Some(mut f) = file.take() else {
                return Err(FfiError::internal("a file task failed"));
            };
            let mut d = decrypt.take();
            let (f, d) = blocking(held, move || {
                match &mut d {
                    Some(d) => {
                        let mut plain = chunk.to_vec();
                        d.apply_in_place(&mut plain);
                        io::Write::write_all(&mut f, &plain)?;
                    }
                    None => io::Write::write_all(&mut f, &chunk)?,
                }
                Ok((f, d))
            })
            .await?;
            file = Some(f);
            decrypt = d;
            self.progress.report(done, total, false);
        }
        drop(file);
        if let Some(d) = decrypt
            && !d.finish()
        {
            // The guard removes the part file.
            return Err(FfiError::Refused {
                refusal: Refusal::FileHashMismatch,
            });
        }
        let dir = self.dir.clone();
        let name = self.name.clone();
        let kept = content_type.clone().unwrap_or_default();
        // The guard goes with the step: what it fails to rename is removed
        // there, also when the caller is gone.
        blocking(held, move || {
            let mut guard = guard;
            let (type_part, mut f) = create_part(&dir, TYPE_FILE)?;
            guard.0.push(type_part.clone());
            io::Write::write_all(&mut f, kept.as_bytes())?;
            drop(f);
            std::fs::rename(&type_part, dir.join(TYPE_FILE))?;
            std::fs::rename(&part, dir.join(&name))?;
            // Renamed: nothing of it is left to remove.
            guard.0.clear();
            Ok(())
        })
        .await?;
        Ok(self.answer(done, content_type))
    }
}

fn too_large() -> FfiError {
    FfiError::Refused {
        refusal: Refusal::FileTooLarge,
    }
}

// --- the start's sweep --------------------------------------------------------------

/// At `start`, on a blocking thread: removes from the download directory
/// the files not used for 24 hours, the part files left behind (older than
/// `since`, taken before the accounts started) and the directories of
/// accounts the config no longer has.
///
/// An account's directory is swept holding all of its gate, taken only
/// when free: an account with a download running is left for the next
/// start, so a download never waits for more than the sweep of its own
/// account's stale entries. The directory of an account started since
/// (none of the gates taken here) is left alone.
pub(crate) fn sweep(app: &Arc<AppShared>, since: SystemTime) {
    let root = app.cache_dir.join(DIR);
    let accounts: BTreeMap<String, Arc<Semaphore>> = app
        .account_handles()
        .iter()
        .map(|a| {
            (
                account_dir_name(&a.server_id),
                a.shared.downloads.gate.clone(),
            )
        })
        .collect();
    let app = Arc::downgrade(app);
    let Ok(rt) = runtime::runtime() else {
        return;
    };
    rt.spawn(async move {
        let list = root.clone();
        let Ok(Ok(found)) = tokio::task::spawn_blocking(move || entries(&list)).await else {
            return;
        };
        for (name, is_dir) in found {
            let path = root.join(&name);
            if !is_dir {
                let _ = tokio::task::spawn_blocking(move || std::fs::remove_file(path)).await;
                continue;
            }
            let gate = match accounts.get(&name) {
                Some(g) => match g.clone().try_acquire_many_owned(GATE) {
                    Ok(all) => Some(all),
                    // In use: swept at the next start.
                    Err(_) => continue,
                },
                None => None,
            };
            // Read again just before: a server added since `start` keeps
            // its directory.
            let known = configured(&app).is_some_and(|c| c.contains(&name));
            if known && gate.is_none() {
                // Its account started after the gates were taken: its
                // downloads do not wait for this sweep.
                continue;
            }
            let _ = tokio::task::spawn_blocking(move || {
                let _gate = gate;
                if known {
                    sweep_account(&path, SystemTime::now(), since);
                } else {
                    remove_tree(&path);
                }
            })
            .await;
        }
    });
}

/// The directory names of the configured servers; `None` once the
/// `Rustket` is gone (nothing is removed then).
fn configured(app: &std::sync::Weak<AppShared>) -> Option<BTreeSet<String>> {
    let app = app.upgrade()?;
    app.config
        .read(|c| c.servers.iter().map(|s| account_dir_name(&s.id)).collect())
        .ok()
}

/// The entries of `dir` (name, is a directory); none when it is missing.
fn entries(dir: &Path) -> io::Result<Vec<(String, bool)>> {
    let read = match std::fs::read_dir(dir) {
        Ok(r) => r,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    Ok(read
        .flatten()
        .map(|e| {
            let is_dir = e.file_type().is_ok_and(|t| t.is_dir());
            (e.file_name().to_string_lossy().into_owned(), is_dir)
        })
        .collect())
}

/// One account's directory: part files older than `since` go, and a key
/// directory whose file was not used for [`TTL`] (or that has none, and no
/// part file of `since` or later) goes whole.
fn sweep_account(dir: &Path, now: SystemTime, since: SystemTime) {
    let Ok(keys) = entries(dir) else {
        return;
    };
    for (key, is_dir) in keys {
        let path = dir.join(&key);
        if !is_dir {
            let _ = std::fs::remove_file(&path);
            continue;
        }
        let Ok(inside) = std::fs::read_dir(&path) else {
            continue;
        };
        let mut fresh = false;
        for e in inside.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with(PART_PREFIX) {
                let newer = e
                    .metadata()
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .is_some_and(|t| t >= since);
                if newer {
                    // Made since this process started: a download's.
                    fresh = true;
                } else {
                    let _ = std::fs::remove_file(e.path());
                }
            } else if name != TYPE_FILE
                && let Ok(meta) = e.metadata()
                && meta.is_file()
            {
                fresh |= meta
                    .modified()
                    .ok()
                    .and_then(|t| now.duration_since(t).ok())
                    .is_some_and(|age| age < TTL);
            }
        }
        if !fresh {
            remove_tree(&path);
        }
    }
}

// --- the exported call ---------------------------------------------------------------

#[uniffi::export]
impl Account {
    /// Downloads a file of this server (an attachment's `url` or
    /// `full_url`, any address `fetch_asset` takes) with the account's
    /// credentials into the host's cache directory and returns where it is.
    /// The address rule is `fetch_asset`'s: any other address is
    /// `InvalidArgument`, the `rc_*` parameters are removed first.
    ///
    /// `name` is the file's name (an attachment's `name`), else the
    /// address's last segment; it is cleaned (no separators, no dots at its
    /// ends, no control or bidi characters, nothing Windows reserves) and
    /// cut to 240 bytes keeping its extension. A `name` over 4 KiB is
    /// `InvalidArgument`. The same address and name answer from the disk
    /// without a request while the file is there.
    ///
    /// `max_bytes`: a larger file is `Refused { FileTooLarge }`, by its
    /// `Content-Length` before anything is read or once the body passes it.
    /// No other limit: a file may be as large as the server allows, and
    /// only a server that stops sending fails the call (`Timeout`, the limit
    /// between reads). At most four downloads of an account run at once;
    /// more wait their turn.
    ///
    /// `listener` gets `on_progress(0, total)` once the server answered,
    /// then at most one call per 100 ms (coalesced), and the final count
    /// before the call returns (also for a file from the disk); an error it
    /// returns stops the transfer with `Cancelled`. It is not called once
    /// the call returned successfully; after an error, a call already
    /// running on the callback thread may still end after it.
    ///
    /// An encrypted file's address (`Attachment.encrypted`, an encrypted
    /// `FileRow.url`) is decrypted as it arrives; its hash is checked before
    /// the file is put in place, and the type is the decrypted message's.
    /// Only the account that gave the address holds its key.
    ///
    /// Errors: `NotSignedIn` (also when the account signs out meanwhile),
    /// `AccountStopped`, `CleartextNotAllowed`, `InvalidArgument`,
    /// `Refused { FileTooLarge }`, `Refused { FileHashMismatch }` (nothing
    /// kept), `Refused { FileKeyMissing }` (an encrypted file's address
    /// whose key this account does not hold: no request; ask again from the
    /// message's current row), `Storage { failure }` (the device's
    /// storage), `Cancelled`, and those of `fetch_asset` (`Server` for a
    /// missing file, `Network`, `Timeout`, ...). No error names the address
    /// or the path. Cancelling the call (Kotlin) stops the transfer. Every
    /// way out but success leaves no part of the file behind.
    ///
    /// The file is removed at a sign-out (by the user, by the server, or
    /// `remove_server`), at a login of another user than the one the config
    /// saved, and at a later `start` when it was not used for 24 hours.
    pub async fn download(
        &self,
        url: String,
        name: Option<String>,
        max_bytes: Option<u64>,
        listener: Option<Arc<dyn TransferListener>>,
    ) -> Result<DownloadedFile, FfiError> {
        // Made first: on every way out the listener is released on the
        // callback thread.
        let progress = Progress::new(self.shared.notify_handle(), listener);
        if name.as_ref().is_some_and(|n| n.len() > MAX_NAME_INPUT) {
            return Err(FfiError::invalid_argument("the file name is too long"));
        }
        let account_dir = {
            let app = self.app.upgrade().ok_or(FfiError::AccountStopped)?;
            account_dir(&app.cache_dir, &self.server_id)
        };
        let (reply, rx) = oneshot::channel();
        self.send(Cmd::Room(RoomCmd::Transfer { reply }))?;
        let shared = self.shared.clone();
        runtime::run(async move {
            let grant = rx.await.map_err(|_| FfiError::AccountStopped)??;
            let url = asset_url(grant.rest.server(), &url)?;
            let name = file_name(name.as_deref(), &url);
            let address = e2e_files::disk_address(&shared, &url);
            let dir = account_dir.join(key(&grant.uid, &address, &name));
            let cut = shared.downloads.cut.subscribe();
            Job {
                rest: grant.rest,
                granted: grant.cut,
                cut,
                url,
                dir,
                name,
                max_bytes,
                progress,
                shared,
            }
            .run()
            .await
        })
        .await
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn account_dirs_cannot_leave_the_directory() {
        let id = |s: &str| account_dir_name(&ServerId(s.to_owned()));
        assert_eq!(id("Ab3dE6gH9jK2mN5pQ"), "Ab3dE6gH9jK2mN5pQ");
        for bad in ["", "..", "a/b", "a\\b", "a.b", "ä", &"a".repeat(65)] {
            let d = id(bad);
            assert_eq!(d.len(), 65, "{bad:?}");
            assert!(d.starts_with('x') && d[1..].bytes().all(|b| b.is_ascii_hexdigit()));
        }
        assert_ne!(id("a/b"), id("a\\b"));
    }

    #[test]
    fn names_are_cleaned_and_cut() {
        let url = "https://chat.example.com/file-upload/f1/R%C3%A9sum%C3%A9%20final.pdf";
        assert_eq!(file_name(None, url), "Résumé final.pdf");
        assert_eq!(file_name(Some("  "), url), "Résumé final.pdf");
        assert_eq!(file_name(Some("../../x/y.png"), url), "_.._x_y.png");
        assert_eq!(file_name(Some("a\u{202E}gpj.exe"), url), "agpj.exe");
        assert_eq!(
            file_name(None, "https://chat.example.com/avatar/"),
            "download"
        );
        // 300 Cyrillic letters: 600 bytes, cut to 240 with the extension.
        let long = format!("{}.txt", "ж".repeat(300));
        let cut = file_name(Some(&long), url);
        assert!(cut.len() <= 240, "{}", cut.len());
        assert!(cut.ends_with(".txt"));
        assert_eq!(cut, format!("{}.txt", "ж".repeat(118)));
        // An extension too long to keep is cut with the rest.
        let odd = format!("{}.{}", "a".repeat(250), "b".repeat(20));
        assert_eq!(file_name(Some(&odd), url), "a".repeat(240));
        // A name without an extension.
        assert_eq!(file_name(Some(&"é".repeat(150)), url), "é".repeat(120));
    }

    /// What a disk would refuse goes only from the name of a file written
    /// here, not from the name of one that is sent.
    #[test]
    fn sent_names_keep_their_characters() {
        let name = "Отчёт: 100% *?.docx";
        assert_eq!(clean_name(name), name);
        assert_eq!(file_name(Some(name), ""), "Отчёт_ 100_ __.docx");
        assert_eq!(clean_name("../a\u{202E}gpj.exe"), "_agpj.exe");
        let long = format!("{}.txt", "ж".repeat(300));
        assert_eq!(clean_name(&long), format!("{}.txt", "ж".repeat(196)));
    }

    #[test]
    fn keys_tell_names_and_addresses_apart() {
        let k = key("u1", "https://a/file-upload/1", "x.png");
        assert_eq!(k.len(), 64);
        assert_ne!(k, key("u1", "https://a/file-upload/1", "y.png"));
        assert_ne!(k, key("u1", "https://a/file-upload/2", "x.png"));
        // Another user, another key.
        assert_ne!(k, key("u2", "https://a/file-upload/1", "x.png"));
        // The zero byte and the id's length keep the parts apart.
        assert_ne!(key("u", "ab", "c"), key("u", "a", "bc"));
        assert_ne!(key("ua", "b", "c"), key("u", "ab", "c"));
    }

    #[test]
    fn disk_failures_keep_only_their_kind() {
        use crate::error::StorageFailure as F;
        let kind = |k: io::ErrorKind| match storage(&io::Error::new(k, "/secret/path")) {
            FfiError::Storage { failure } => failure,
            other => panic!("{other:?}"),
        };
        assert_eq!(kind(io::ErrorKind::StorageFull), F::Full);
        assert_eq!(kind(io::ErrorKind::QuotaExceeded), F::Full);
        assert_eq!(kind(io::ErrorKind::PermissionDenied), F::Denied);
        assert_eq!(kind(io::ErrorKind::ReadOnlyFilesystem), F::Denied);
        assert_eq!(kind(io::ErrorKind::Other), F::Other);
        let e = storage(&io::Error::other("/secret/path"));
        assert!(!format!("{e} {e:?}").contains("secret"));
    }

    #[test]
    fn downloaded_file_debug_hides_the_path() {
        let f = DownloadedFile {
            path: "/data/user/secret.pdf".into(),
            content_type: Some("application/pdf".into()),
            size: 3,
        };
        assert!(!format!("{f:?}").contains("secret"));
    }

    #[test]
    fn the_sweep_keeps_what_is_fresh() {
        let base = crate::test_dirs::base("download-sweep");
        let dir = base.join("acct");
        let now = SystemTime::now();
        let old = now - TTL - Duration::from_secs(60);
        let make = |key: &str, file: &str, at: SystemTime| {
            let d = dir.join(key);
            std::fs::create_dir_all(&d).unwrap();
            let p = d.join(file);
            std::fs::write(&p, b"x").unwrap();
            std::fs::File::options()
                .write(true)
                .open(&p)
                .unwrap()
                .set_modified(at)
                .unwrap();
        };
        make("fresh", "a.png", now);
        make("fresh", TYPE_FILE, old);
        make("fresh", ".part-1", old);
        make("stale", "b.png", old);
        make("stale", TYPE_FILE, now);
        make("stale", ".part-3", old);
        make("empty", TYPE_FILE, now);
        // A part file made since the start: a download runs.
        make("running", ".part-2", now);
        std::fs::write(dir.join("stray"), b"x").unwrap();
        sweep_account(&dir, now, now - Duration::from_secs(60));
        let mut left: Vec<_> = walk(&dir);
        left.sort();
        assert_eq!(left, ["fresh/.type", "fresh/a.png", "running/.part-2"]);
    }

    fn walk(dir: &Path) -> Vec<String> {
        let mut out = Vec::new();
        for (name, is_dir) in entries(dir).unwrap() {
            if is_dir {
                for inner in walk(&dir.join(&name)) {
                    out.push(format!("{name}/{inner}"));
                }
            } else {
                out.push(name);
            }
        }
        out
    }
}
