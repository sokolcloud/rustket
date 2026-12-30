//! Sending files (`Room.send_file`): the account's uploads, keyed by room and
//! thread, their queue (two run at once), their rows (`on_uploads`) and
//! their ends.
//!
//! The handler checks what it can without the disk and answers a refusal at
//! once; the file itself is looked at on a blocking thread, whose result
//! comes back as [`UpDone::Checked`] and registers the upload. Each running
//! upload is a task of its own (`rooms.media`, then `rooms.mediaConfirm`)
//! that posts its progress and its end back; dropping an entry aborts its
//! task, so a cancel, a sign-out (the workspace replaced) and the actor's end
//! stop it.
//!
//! An upload that goes encrypted takes its room's key when it is accepted
//! ([`Entry::sealer`]) and holds it until it starts, so that a suspension
//! (which stops the keys' manager) does not take it away; the running
//! attempt owns it then. Whether it may go out is still decided at its start
//! ([`room_checks`]), and the key of its confirm once the file is at the
//! server ([`confirm_key`]). An upload that goes as it is asks twice more
//! whether it still may ([`goes_plain`]): before its first byte leaves and
//! before its confirm; where no live session keeps the room current, its task
//! reads the room from the server (`outgoing::plain_next`: a word of the last
//! seconds serves the first question, never the second).
//!
//! An upload whose confirm got no clear answer may be in the room
//! ([`Entry::maybe`]): its retry looks for the message first
//! (`rustket_core::posted_file`), as one of the two that run, whatever the
//! room says of files now; found, the upload ends as posted, else it waits
//! for its turn and the room is asked everything as at any start. That attempt
//! looks once more before its confirm (`Confirming`), and until its confirm
//! begins the message still ends it when it comes by itself ([`arrived`]).
//!
//! Nothing of the user's file (path, name, type, text, description) reaches
//! a log line, an error text or a `Debug` output.

use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::AtomicU64;

use futures::stream::BoxStream;
use rocketchat::rest::{Bytes, ProgressFn, UploadRequest, UploadSource};
use rustket_core::Workspace;
use rustket_core::e2e::UploadSealer;
use rustket_core::e2e::outgoing::{
    self, Blocked, PlainStep, RoomSaid, UploadMode, UploadRefusal, kept_key_serves, newer_key_known,
};
use rustket_core::files::{UploadBlock, direct_uploads_off, mime_for, upload_block};
use rustket_core::posted_file::{Confirming, PostedFile};

use super::super::cache::unsent::Cut;
use super::super::e2e::files::{
    ConfirmKey, EncryptFail, EncryptedUpload, upload as upload_encrypted,
};
use super::super::{lifecycle, session};
use super::*;
use crate::dto::account::AccountNotice;
use crate::dto::upload::{
    FailedUpload, FileOptions, FileToSend, UploadRow, UploadState, UploadsSummary,
};

/// Uploads of an account that run at once.
const MAX_RUNNING: usize = 2;

/// Uploads of an account that may be unfinished (waiting, running, failed).
const MAX_UNFINISHED: usize = 50;

/// The longest path and name taken (bytes); longer is `InvalidArgument`.
const MAX_INPUT: usize = 4 * 1024;

/// The longest upload id the facade makes (`upload-` and a number).
const MAX_UPLOAD_ID: usize = 32;

/// Bytes read from the file at a time (as the desktop's `file_stream`).
const CHUNK: usize = 64 * 1024;

/// Progress reaches the actor at most this often (and at the last byte).
const PROGRESS_EVERY: Duration = Duration::from_millis(200);

/// Upload ids, unique in the process.
static NEXT_UPLOAD: AtomicU64 = AtomicU64::new(1);

/// `Room.cancel_upload`, `retry_upload`, `discard_upload`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UploadOp {
    Cancel,
    Retry,
    Discard,
}

/// The account's uploads (`RoomsState::uploads`).
#[derive(Default)]
pub(in crate::account) struct Uploads {
    /// In queue order (a retried one goes last).
    entries: Vec<Entry>,
    /// `send_file` calls whose file is being looked at: they count against
    /// [`MAX_UNFINISHED`] until registered or refused.
    checking: usize,
    /// The suspensions so far: a file still being checked across a whole one
    /// is told by it ([`Checked::suspensions`]).
    suspensions: u64,
}

/// One upload. No `Debug`: it carries the user's file.
struct Entry {
    id: String,
    rid: String,
    tmid: Option<String>,
    path: PathBuf,
    name: String,
    mime: String,
    size: u64,
    text: Option<String>,
    description: Option<String>,
    sides: Option<(u32, u32)>,
    /// Grows with every start: a late result of an earlier run is ignored.
    attempt: u64,
    state: State,
    /// Accepted (or started once) encrypted: sent encrypted or failed at
    /// every start and retry, never as it is.
    sealed: bool,
    /// The room's key while the upload waits; none once it started or
    /// failed.
    sealer: Option<UploadSealer>,
    /// It failed because the question before readable text came up, and may go
    /// out readable: the yes starts it again ([`agreed`]).
    asks: bool,
    /// The person agreed that the file goes out readable although the room is
    /// encrypted ([`FileOptions::readable`], or the yes that started it again).
    readable: bool,
    /// The app was suspended since the upload was accepted or retried: the
    /// key it holds, or runs with, may stand in for the manager that stopped.
    suspended: bool,
    /// Of the attempt that runs or ran last.
    confirming: Option<Confirming>,
    /// Earlier attempts may have posted the file: its message is looked for
    /// before the file goes out again, and kept in mind once a look found none.
    maybe: Option<PostedFile>,
}

impl Entry {
    /// Its task looks for the message of an earlier attempt.
    fn looks(&self) -> bool {
        self.may_be_there() && matches!(self.state, State::Uploading { .. })
    }

    /// The next step is a look.
    fn may_be_there(&self) -> bool {
        self.maybe.as_ref().is_some_and(PostedFile::may_be_there)
    }

    /// No consent is missing: a sealed file is refused by its seal instead.
    fn may_go_readable(&self) -> bool {
        self.readable || self.sealed
    }
}

enum State {
    Waiting,
    Uploading { sent: u64, _task: Task },
    Failed(ErrorInfo),
}

/// A running upload's task, aborted when dropped.
struct Task(AbortHandle);

impl Drop for Task {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// A `send_file` whose file was looked at. No `Debug`.
pub(crate) struct Checked {
    rid: String,
    tmid: Option<String>,
    path: PathBuf,
    name: String,
    mime: String,
    text: Option<String>,
    description: Option<String>,
    sides: Option<(u32, u32)>,
    reply: Reply<String>,
    /// The file's size, or `None` when it is no regular file the app can
    /// read.
    size: Option<u64>,
    readable: bool,
    /// Accepted for encryption: the room's key, and the entry is sealed from
    /// its registration.
    sealer: Option<UploadSealer>,
    /// [`Uploads::suspensions`] when the file was accepted.
    suspensions: u64,
}

/// Why an upload's task ended without a message.
pub(crate) enum Fail {
    /// The file could not be opened or read.
    File,
    Rc(rocketchat::Error),
    /// The facade's own error (an encrypted upload's storage or encryption).
    Error(FfiError),
    /// The look found no message: the file goes out again.
    NotThere,
}

impl From<rocketchat::Error> for Fail {
    fn from(e: rocketchat::Error) -> Self {
        Self::Rc(e)
    }
}

/// How a file goes out of a room now.
enum UploadHow {
    Plain,
    Encrypt(E2eManager),
    /// Encrypted with the key the waiting upload took: no manager runs that
    /// could give the room's current one ([`kept_key_serves`]).
    Kept,
}

/// Results of upload work (`RoomDone::Upload`).
pub(crate) enum UpDone {
    Checked {
        epoch: u64,
        checked: Box<Checked>,
    },
    Progress {
        epoch: u64,
        id: String,
        attempt: u64,
        sent: u64,
    },
    /// An encrypted upload's file is at the server: `reply` gets the key of
    /// its confirm. `held` is the key it began with.
    Uploaded {
        epoch: u64,
        id: String,
        attempt: u64,
        held: UploadSealer,
        reply: oneshot::Sender<Result<UploadSealer, FfiError>>,
    },
    /// An upload that goes as it is is about to send its file, or to confirm
    /// it (`step`): `reply` says whether it may. `said`: what the server said
    /// of the room, once the upload read it ([`PlainNext::ReadRoom`]).
    AsksPlain {
        epoch: u64,
        id: String,
        attempt: u64,
        step: PlainStep,
        said: Option<RoomSaid>,
        reply: oneshot::Sender<Result<PlainNext, FfiError>>,
    },
    Ended {
        epoch: u64,
        id: String,
        attempt: u64,
        result: Box<Result<Message, Fail>>,
    },
}

/// What an upload that goes as it is does next.
pub(crate) enum PlainNext {
    Go,
    /// The room may have changed unseen: the upload reads it over this client
    /// and asks again with what the server says.
    ReadRoom(RestClient),
}

fn refused(refusal: Refusal) -> FfiError {
    FfiError::Refused { refusal }
}

fn unknown_upload() -> FfiError {
    FfiError::invalid_argument("no upload of this room or thread has this id")
}

fn unreadable() -> FfiError {
    FfiError::invalid_argument("the file cannot be read")
}

// --- send_file --------------------------------------------------------------

/// `Room.send_file` on `handle`: the checks without the disk, then the file
/// is looked at on a blocking thread ([`checked`] registers it).
pub(super) fn send_file(
    actor: &mut Actor,
    handle: u64,
    file: FileToSend,
    options: FileOptions,
    reply: Reply<String>,
) {
    match prepare(actor, handle, file, &options) {
        Ok(p) => {
            actor.rooms.uploads.checking += 1;
            let suspensions = actor.rooms.uploads.suspensions;
            let (tx, epoch) = (actor.done_tx.clone(), actor.epoch);
            tokio::spawn(async move {
                let path = p.path.clone();
                let size = tokio::task::spawn_blocking(move || file_size(&path))
                    .await
                    .ok()
                    .flatten();
                let checked = Box::new(Checked {
                    rid: p.rid,
                    tmid: p.tmid,
                    path: p.path,
                    name: p.name,
                    mime: p.mime,
                    text: p.text,
                    description: p.description,
                    sides: p.sides,
                    reply,
                    size,
                    readable: options.readable,
                    sealer: p.sealer,
                    suspensions,
                });
                let _ = tx.send(Done::Room(RoomDone::Upload(UpDone::Checked {
                    epoch,
                    checked,
                })));
            });
        }
        Err(e) => answer(actor, reply, Err(e)),
    }
}

/// What a `send_file` that passed the checks sends.
struct Prepared {
    rid: String,
    tmid: Option<String>,
    path: PathBuf,
    name: String,
    mime: String,
    text: Option<String>,
    description: Option<String>,
    /// A picture's ([`FileToSend::sides`]).
    sides: Option<(u32, u32)>,
    /// The room's key, when the decision as the file was accepted was to
    /// encrypt it.
    sealer: Option<UploadSealer>,
}

fn prepare(
    actor: &Actor,
    handle: u64,
    file: FileToSend,
    options: &FileOptions,
) -> Result<Prepared, FfiError> {
    let (rid, kind) = handle_of(actor, handle)?;
    if !actor.is_signed_in() {
        return Err(FfiError::NotSignedIn);
    }
    if file.path.is_empty() || file.path.len() > MAX_INPUT {
        return Err(FfiError::invalid_argument(
            "the path is empty or longer than 4 KiB",
        ));
    }
    if !Path::new(&file.path).is_absolute() {
        return Err(FfiError::invalid_argument("the path is not absolute"));
    }
    if file.name.len() > MAX_INPUT {
        return Err(FfiError::invalid_argument("the name is longer than 4 KiB"));
    }
    let tmid = kind.tmid().map(str::to_owned);
    let sealer = sealer(
        &room_checks(actor, &rid, tmid.as_deref(), None, options.readable)?,
        &rid,
    )?;
    let (text, description) = texts(actor, options)?;
    let u = &actor.rooms.uploads;
    if u.entries.len() + u.checking >= MAX_UNFINISHED {
        return Err(refused(Refusal::TooManyUploads));
    }
    asset_client(actor)?;
    let sides = file.sides();
    let path = PathBuf::from(file.path);
    let raw = match file.name.trim() {
        "" => path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
        n => n.to_owned(),
    };
    let name = super::super::download::clean_name(&raw);
    let mime = file
        .mime
        .as_deref()
        .and_then(crate::dto::attachment::clean_mime)
        .unwrap_or_else(|| mime_for(&name).to_owned());
    Ok(Prepared {
        rid,
        tmid,
        path,
        name,
        mime,
        text,
        description,
        sides,
        sealer,
    })
}

/// The room's current key for an upload that goes out by `how`: `None` for a
/// plain one.
fn sealer(how: &UploadHow, rid: &str) -> Result<Option<UploadSealer>, FfiError> {
    match how {
        UploadHow::Encrypt(mgr) => mgr
            .upload_sealer(rid)
            .map(Some)
            .map_err(|_| FfiError::EncryptionRequired),
        UploadHow::Plain | UploadHow::Kept => Ok(None),
    }
}

/// The room's refusals of a file, as of a text (`send`), plus uploads off,
/// and how the file goes out: the core's upload mode under the facade's
/// send mode (`dto::encryption::upload_mode`), read when the file is
/// accepted, at each start and at each retry. The stricter decision wins:
/// an entry accepted (or once started) encrypted is sealed and never goes
/// out as it is; one accepted plain goes encrypted when its start finds the
/// room asking for it. `kept`: the key a waiting upload holds at its start;
/// it stands in for a manager that does not run, never for the decision.
/// `readable`: the person agreed that this file goes out as it is where the
/// room encrypts (`UploadMode::Readable`); without it such a file is refused.
fn room_checks(
    actor: &Actor,
    rid: &str,
    tmid: Option<&str>,
    kept: Option<&UploadSealer>,
    readable: bool,
) -> Result<UploadHow, FfiError> {
    if let Some(tmid) = tmid {
        threads::accepts_reply(actor, rid, tmid)?;
    }
    room_writable(actor, rid)?;
    let mode = crate::dto::encryption::upload_mode(&actor.ws, rid);
    by_mode(actor, rid, mode, kept, readable)
}

/// [`room_checks`] by `mode`, the one look at how the room takes files: the
/// keys' manager changes beside the actor, so a second look could tell
/// another moment.
fn by_mode(
    actor: &Actor,
    rid: &str,
    mode: UploadMode,
    kept: Option<&UploadSealer>,
    readable: bool,
) -> Result<UploadHow, FfiError> {
    let unasked = matches!(mode, UploadMode::Readable) && !readable;
    let how = match mode {
        UploadMode::Plain | UploadMode::Readable => UploadHow::Plain,
        UploadMode::Encrypt(m) => UploadHow::Encrypt(m),
        UploadMode::Refused(UploadRefusal::FilesMustBeEncrypted) => {
            return Err(refused(Refusal::FilesMustBeEncrypted));
        }
        UploadMode::Refused(UploadRefusal::Blocked(Blocked::NoKey))
            if kept.is_some_and(|key| kept_key_serves(&actor.ws, rid, key)) =>
        {
            UploadHow::Kept
        }
        UploadMode::Refused(UploadRefusal::Blocked(_)) => {
            return Err(FfiError::EncryptionRequired);
        }
    };
    if !actor.ws.settings().file_upload_enabled() || direct_uploads_off(&actor.ws, rid) {
        return Err(refused(Refusal::UploadsOff));
    }
    if unasked {
        return Err(refused(Refusal::EncryptionChanged));
    }
    Ok(how)
}

/// The message and the description as they go out: the message with the
/// rules of `send` (trimmed, a code block closed, no command, the limit),
/// the description trimmed and within the limit (the server's
/// `error-message-size-exceeded`).
fn texts(
    actor: &Actor,
    options: &FileOptions,
) -> Result<(Option<String>, Option<String>), FfiError> {
    let max = actor.ws.settings().max_message_size();
    let too_long = |max: usize| FfiError::MessageTooLong {
        max: u32::try_from(max).unwrap_or(u32::MAX),
    };
    let text = match options.text.as_deref() {
        Some(raw) if !compose::typed(raw).is_empty() => {
            Some(compose::message_text(raw, &[], max).map_err(|r| match r {
                compose::Refused::Command => command_refused(),
                compose::Refused::TooLong { max } => too_long(max),
                compose::Refused::Empty => FfiError::internal("an empty text after a check"),
            })?)
        }
        _ => None,
    };
    let description = match options.description.as_deref().map(str::trim) {
        Some(d) if !d.is_empty() => {
            if compose::too_long(d, max) {
                return Err(too_long(max));
            }
            if compose::too_many_bytes(d) {
                return Err(too_long(compose::MAX_TEXT_UNITS));
            }
            Some(d.to_owned())
        }
        _ => None,
    };
    Ok((text, description))
}

/// The size of the regular file at `path` the app can read; `None`
/// otherwise. Looked at before it is opened: opening a pipe would wait.
fn file_size(path: &Path) -> Option<u64> {
    if !std::fs::metadata(path).ok()?.is_file() {
        return None;
    }
    let f = std::fs::File::open(path).ok()?;
    let meta = f.metadata().ok()?;
    meta.is_file().then_some(meta.len())
}

/// The file of a `send_file` was looked at: refused by its size or type,
/// or registered (the row published before the caller's answer).
fn checked(actor: &mut Actor, epoch: u64, c: Checked) {
    if epoch != actor.epoch {
        // Signed out meanwhile (`clear` forgot the count).
        let _ = c.reply.send(Err(FfiError::NotSignedIn));
        return;
    }
    let uploads = &mut actor.rooms.uploads;
    uploads.checking = uploads.checking.saturating_sub(1);
    let Checked {
        rid,
        tmid,
        path,
        name,
        mime,
        text,
        description,
        sides,
        reply,
        size,
        readable,
        sealer,
        suspensions,
    } = c;
    let Some(size) = size else {
        answer(actor, reply, Err(unreadable()));
        return;
    };
    if let Some(block) = upload_block(actor.ws.settings(), &mime, size) {
        let refusal = match block {
            UploadBlock::Disabled => Refusal::UploadsOff,
            UploadBlock::Empty => Refusal::FileEmpty,
            UploadBlock::TooLarge { .. } => Refusal::FileTooLarge,
            UploadBlock::TypeNotAllowed => Refusal::FileTypeNotAllowed,
        };
        answer(actor, reply, Err(refused(refusal)));
        return;
    }
    let id = format!(
        "upload-{}",
        NEXT_UPLOAD.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    );
    let suspended =
        lifecycle::is_suspended(actor) || suspensions != actor.rooms.uploads.suspensions;
    actor.rooms.uploads.entries.push(Entry {
        id: id.clone(),
        rid,
        tmid,
        path,
        name,
        mime,
        size,
        text,
        description,
        sides,
        attempt: 0,
        state: State::Waiting,
        sealed: sealer.is_some(),
        sealer,
        asks: false,
        readable,
        suspended,
        confirming: None,
        maybe: None,
    });
    pump(actor);
    answer(actor, reply, Ok(id));
}

// --- cancel, retry, discard -------------------------------------------------

/// `cancel_upload`, `retry_upload`, `discard_upload` on `handle`.
pub(super) fn op(actor: &mut Actor, handle: u64, id: &str, op: UploadOp, reply: Reply<()>) {
    let r = match handle_of(actor, handle) {
        Ok((rid, kind)) => run_op(actor, &rid, kind.tmid(), id, op),
        Err(e) => Err(e),
    };
    answer(actor, reply, r);
}

fn run_op(
    actor: &mut Actor,
    rid: &str,
    tmid: Option<&str>,
    id: &str,
    op: UploadOp,
) -> Result<(), FfiError> {
    let at = (id.len() <= MAX_UPLOAD_ID)
        .then(|| {
            actor
                .rooms
                .uploads
                .entries
                .iter()
                .position(|e| e.id == id && e.rid == rid && e.tmid.as_deref() == tmid)
        })
        .flatten();
    let failed =
        at.is_some_and(|i| matches!(actor.rooms.uploads.entries[i].state, State::Failed(_)));
    match (op, at) {
        (UploadOp::Discard, Some(i)) if failed => {
            actor.rooms.uploads.entries.remove(i);
            Ok(())
        }
        (UploadOp::Discard, _) => Ok(()),
        (UploadOp::Cancel, Some(i)) => {
            // Dropping the entry aborts its task.
            actor.rooms.uploads.entries.remove(i);
            pump(actor);
            Ok(())
        }
        (UploadOp::Retry, Some(i)) => {
            if !failed {
                // Waiting or running already.
                return Ok(());
            }
            if !actor.is_signed_in() {
                return Err(FfiError::NotSignedIn);
            }
            // The look comes before every question of the room; the start
            // asks them.
            let looks = actor.rooms.uploads.entries[i].may_be_there();
            let readable = actor.rooms.uploads.entries[i].may_go_readable();
            let checked = if looks {
                Ok(None)
            } else {
                room_checks(actor, rid, tmid, None, readable).and_then(|how| sealer(&how, rid))
            };
            let sealer = match checked {
                Ok(sealer) => sealer,
                Err(e) => return Err(refuse_retry(actor, i, e)),
            };
            if sealer.is_none() && !looks && actor.rooms.uploads.entries[i].sealed {
                // As `retry_send`: sealed, and the room would take it plain.
                return Err(refuse_retry(actor, i, FfiError::EncryptionRequired));
            }
            asset_client(actor)?;
            let mut e = actor.rooms.uploads.entries.remove(i);
            e.state = State::Waiting;
            e.asks = false;
            e.sealer = sealer;
            e.suspended = lifecycle::is_suspended(actor);
            actor.rooms.uploads.entries.push(e);
            pump(actor);
            Ok(())
        }
        (_, None) => Err(unknown_upload()),
    }
}

// --- running ----------------------------------------------------------------

/// Starts waiting uploads, in order, while fewer than [`MAX_RUNNING`] run.
/// Each is checked again first, as `send_file` checked it: a room that
/// refuses it now fails it with that error.
fn pump(actor: &mut Actor) {
    loop {
        let entries = &actor.rooms.uploads.entries;
        let running = entries
            .iter()
            .filter(|e| matches!(e.state, State::Uploading { .. }))
            .count();
        if running >= MAX_RUNNING {
            return;
        }
        let Some(i) = entries
            .iter()
            .position(|e| matches!(e.state, State::Waiting))
        else {
            return;
        };
        let (rid, tmid) = (entries[i].rid.clone(), entries[i].tmid.clone());
        if actor.ws.room(&rid).is_none() {
            // The room left the account: nobody lists the upload.
            actor.rooms.uploads.entries.remove(i);
            continue;
        }
        if entries[i].may_be_there() {
            match asset_client(actor) {
                Ok(rest) => {
                    if lifecycle::is_suspended(actor) {
                        session::renew_rest(actor);
                    }
                    look(actor, i, rest);
                }
                Err(e) => fail(actor, i, ErrorInfo::from(&e)),
            }
            continue;
        }
        let held = entries[i].sealer.as_ref().filter(|_| entries[i].suspended);
        let readable = entries[i].may_go_readable();
        let checked = room_checks(actor, &rid, tmid.as_deref(), held, readable)
            .and_then(|how| Ok((sealer(&how, &rid)?, how, asset_client(actor)?)));
        match checked {
            // Accepted or started encrypted: never as it is, also where the
            // server now keeps files unencrypted, the key is not usable here
            // with unencrypted messages allowed, or the room is no longer
            // encrypted.
            Ok((_, UploadHow::Plain, _)) if actor.rooms.uploads.entries[i].sealed => {
                fail(actor, i, ErrorInfo::from(&FfiError::EncryptionRequired));
            }
            // The manager has not heard yet of the reset the workspace knows.
            Ok((Some(key), ..)) if newer_key_known(&actor.ws, &rid, &key) => {
                fail(actor, i, ErrorInfo::from(&FfiError::EncryptionRequired));
            }
            Ok((fresh, how, rest)) => {
                if lifecycle::is_suspended(actor) {
                    // The network may have changed unseen since.
                    session::renew_rest(actor);
                }
                // The room's newest key, else the one it took.
                let kept = actor.rooms.uploads.entries[i].sealer.take();
                match how {
                    UploadHow::Plain => start(actor, i, rest),
                    UploadHow::Encrypt(_) | UploadHow::Kept => match fresh.or(kept) {
                        Some(sealer) => start_encrypted(actor, i, rest, sealer),
                        None => fail(actor, i, ErrorInfo::from(&FfiError::EncryptionRequired)),
                    },
                }
            }
            Err(e) => fail(actor, i, ErrorInfo::from(&e)),
        }
    }
}

/// After a batch: the uploads of rooms the account no longer has (left,
/// removed from it, deleted) stop and go; they no longer count against
/// [`MAX_UNFINISHED`]. Dropping an entry aborts its task. Before the rooms
/// end, which empties their lists: the summary goes first.
pub(super) fn rooms_gone(actor: &mut Actor) {
    let ws = &actor.ws;
    let before = actor.rooms.uploads.entries.len();
    actor
        .rooms
        .uploads
        .entries
        .retain(|e| ws.room(&e.rid).is_some());
    if actor.rooms.uploads.entries.len() != before {
        pump(actor);
        summarize(actor);
    }
}

/// The uploads whose message came by itself, by the stream or a resync, end as
/// posted; one that runs again only as long as its new confirm has not begun.
pub(super) fn arrived(actor: &mut Actor) {
    let ws = &actor.ws;
    let there = |e: &Entry| {
        e.maybe.as_ref().is_some_and(|m| m.is_held(ws))
            && match (&e.state, &e.confirming) {
                (State::Uploading { .. }, Some(c)) if !e.looks() => c.ends(),
                _ => true,
            }
    };
    let before = actor.rooms.uploads.entries.len();
    actor.rooms.uploads.entries.retain(|e| !there(e));
    if actor.rooms.uploads.entries.len() != before {
        pump(actor);
        summarize(actor);
    }
}

/// Looks for the message of upload `i` in a task of its own.
fn look(actor: &mut Actor, i: usize, rest: RestClient) {
    let (tx, epoch) = (actor.done_tx.clone(), actor.epoch);
    let e = &mut actor.rooms.uploads.entries[i];
    let Some(file) = e.maybe.clone() else {
        return;
    };
    e.attempt += 1;
    let work = async move { file.look(&rest).await?.ok_or(Fail::NotThere) };
    e.state = State::Uploading {
        sent: 0,
        _task: spawn(tx, epoch, e.id.clone(), e.attempt, work),
    };
}

/// Runs upload `i` in a task of its own.
fn start(actor: &mut Actor, i: usize, rest: RestClient) {
    let (tx, epoch) = (actor.done_tx.clone(), actor.epoch);
    let e = &mut actor.rooms.uploads.entries[i];
    let confirming = Confirming::new(&actor.ws, &e.rid, e.tmid.as_deref(), e.maybe.clone());
    e.confirming = Some(confirming.clone());
    e.attempt += 1;
    let attempt = e.attempt;
    let id = e.id.clone();
    let rid = e.rid.clone();
    let mut req = UploadRequest::new(e.name.clone(), e.mime.clone(), Vec::<u8>::new());
    req.description = e.description.clone();
    req.msg = e.text.clone();
    req.tmid = e.tmid.clone();
    req.progress = Some(progress(tx.clone(), epoch, id.clone(), attempt));
    let path = e.path.clone();
    let ask = {
        let (tx, id) = (tx.clone(), id.clone());
        move |step| ask_plain(tx.clone(), epoch, rid.clone(), id.clone(), attempt, step)
    };
    e.state = State::Uploading {
        sent: 0,
        _task: spawn(
            tx,
            epoch,
            id,
            attempt,
            run(rest, path, req, ask, confirming),
        ),
    };
}

/// Runs upload `i` encrypted (`e2e::files::upload`) in a task of its own;
/// the entry is sealed: a retry encrypts it again, never sends it as it is.
fn start_encrypted(actor: &mut Actor, i: usize, rest: RestClient, sealer: UploadSealer) {
    let Some(dir) =
        actor.with_app(|app| super::super::download::account_dir(&app.cache_dir, &actor.sid))
    else {
        return fail(actor, i, ErrorInfo::from(&FfiError::AccountStopped));
    };
    let gate = actor.shared.downloads.gate();
    let (tx, epoch) = (actor.done_tx.clone(), actor.epoch);
    let e = &mut actor.rooms.uploads.entries[i];
    let confirming = Confirming::new(&actor.ws, &e.rid, e.tmid.as_deref(), e.maybe.clone());
    e.confirming = Some(confirming.clone());
    e.attempt += 1;
    e.sealed = true;
    let attempt = e.attempt;
    let id = e.id.clone();
    let job = EncryptedUpload {
        sealer,
        confirm_key: ask_confirm_key(tx.clone(), epoch, id.clone(), attempt),
        confirming,
        rest,
        rid: e.rid.clone(),
        tmid: e.tmid.clone(),
        path: e.path.clone(),
        name: e.name.clone(),
        mime: e.mime.clone(),
        caption: e.text.clone(),
        alt: e.description.clone(),
        sides: e.sides,
        progress: progress(tx.clone(), epoch, id.clone(), attempt),
        dir,
        gate,
    };
    let work = async move {
        upload_encrypted(job).await.map_err(|f| match f {
            EncryptFail::File => Fail::File,
            EncryptFail::Error(e) => Fail::Error(e),
            EncryptFail::Rc(e) => Fail::Rc(e),
        })
    };
    e.state = State::Uploading {
        sent: 0,
        _task: spawn(tx, epoch, id, attempt, work),
    };
}

/// Asks the actor for the key of an upload's confirm ([`confirm_key`]).
fn ask_confirm_key(
    tx: tokio::sync::mpsc::UnboundedSender<Done>,
    epoch: u64,
    id: String,
    attempt: u64,
) -> ConfirmKey {
    Box::new(move |held| {
        Box::pin(async move {
            let (reply, answer) = oneshot::channel();
            let _ = tx.send(Done::Room(RoomDone::Upload(UpDone::Uploaded {
                epoch,
                id,
                attempt,
                held,
                reply,
            })));
            answer.await.unwrap_or(Err(FfiError::AccountStopped))
        })
    })
}

/// The key under which running upload `i` confirms its file
/// (`outgoing::confirm_key`).
fn confirm_key(actor: &Actor, i: usize, held: UploadSealer) -> Result<UploadSealer, FfiError> {
    let e = &actor.rooms.uploads.entries[i];
    outgoing::confirm_key(&actor.ws, &e.rid, held, e.suspended).ok_or(FfiError::EncryptionRequired)
}

/// Asks the actor whether an upload that goes as it is may take its next step
/// ([`goes_plain`]), reading its room from the server when told to. A read the
/// server limits waits here, in the upload's own task, and asks the actor again
/// meanwhile (`outgoing::ask_plain`); a room that cannot be read fails the
/// upload as a failed confirm does.
async fn ask_plain(
    tx: tokio::sync::mpsc::UnboundedSender<Done>,
    epoch: u64,
    rid: String,
    id: String,
    attempt: u64,
    step: PlainStep,
) -> Result<(), Fail> {
    let ask = |said| {
        let (reply, answer) = oneshot::channel();
        let _ = tx.send(Done::Room(RoomDone::Upload(UpDone::AsksPlain {
            epoch,
            id: id.clone(),
            attempt,
            step,
            said,
            reply,
        })));
        async {
            let next = answer.await.unwrap_or(Err(FfiError::AccountStopped));
            match next.map_err(Fail::Error)? {
                PlainNext::Go => Ok(None),
                PlainNext::ReadRoom(rest) => Ok(Some(rest)),
            }
        }
    };
    let rid = &rid;
    let read = |rest: RestClient| async move { rest.rooms_info(rid).await };
    outgoing::ask_plain(ask, read).await
}

/// Whether running upload `i`, which goes as it is, may send its file, or
/// confirm it (`outgoing::plain_next`), else the refusal its start would
/// give now. A room that encrypts files by now refuses too: a retry sends it
/// encrypted.
/// Without a session that keeps the room current (suspended, reconnecting, not
/// caught up yet) a yes waits for the room as the server has it; what that
/// says (`said`) serves these questions only, the workspace learns the room by
/// its next sync. `is_catching_up` waits for more than the core's
/// `rooms_are_live`: also after a stream went down that brings no room.
fn goes_plain(
    actor: &mut Actor,
    i: usize,
    step: PlainStep,
    said: Option<RoomSaid>,
) -> Result<PlainNext, FfiError> {
    let live = actor.ws.rooms_are_live() && !is_catching_up(actor);
    let e = &actor.rooms.uploads.entries[i];
    let mode = crate::dto::encryption::upload_mode(&actor.ws, &e.rid);
    match outgoing::plain_next(&mut actor.ws, &e.rid, &mode, e.readable, step, said, live) {
        Some(outgoing::PlainNext::Go) => return Ok(PlainNext::Go),
        Some(outgoing::PlainNext::ReadRoom) => {
            return asset_client(actor).map(PlainNext::ReadRoom);
        }
        None => {}
    }
    Err(match mode {
        UploadMode::Plain | UploadMode::Readable | UploadMode::Encrypt(_) => {
            refused(Refusal::EncryptionChanged)
        }
        UploadMode::Refused(UploadRefusal::FilesMustBeEncrypted) => {
            refused(Refusal::FilesMustBeEncrypted)
        }
        UploadMode::Refused(UploadRefusal::Blocked(_)) => FfiError::EncryptionRequired,
    })
}

/// Runs `work` in the upload's task and posts its end, also after a panic:
/// a row whose end never came would count as active for ever.
fn spawn(
    tx: tokio::sync::mpsc::UnboundedSender<Done>,
    epoch: u64,
    id: String,
    attempt: u64,
    work: impl Future<Output = Result<Message, Fail>> + Send + 'static,
) -> Task {
    use futures::FutureExt as _;
    let task = tokio::spawn(async move {
        let result = AssertUnwindSafe(work)
            .catch_unwind()
            .await
            .unwrap_or_else(|_| Err(Fail::Error(FfiError::internal("the upload panicked"))));
        let _ = tx.send(Done::Room(RoomDone::Upload(UpDone::Ended {
            epoch,
            id,
            attempt,
            result: Box::new(result),
        })));
    });
    Task(task.abort_handle())
}

/// Sends the file and confirms it ([`Confirming::send_plain_file`]). `ask`, whether it may
/// go as it is, is asked before each of the two.
async fn run<F: Future<Output = Result<(), Fail>>>(
    rest: RestClient,
    path: PathBuf,
    mut req: UploadRequest,
    ask: impl Fn(PlainStep) -> F,
    confirming: Confirming,
) -> Result<Message, Fail> {
    ask(PlainStep::Leaves).await?;
    // Looked at again before it is opened (a start comes later than the
    // check, a retry reads the path again): opening a pipe would wait.
    if !tokio::fs::metadata(&path)
        .await
        .map_err(|_| Fail::File)?
        .is_file()
    {
        return Err(Fail::File);
    }
    let file = tokio::fs::File::open(&path).await.map_err(|_| Fail::File)?;
    let meta = file.metadata().await.map_err(|_| Fail::File)?;
    if !meta.is_file() {
        return Err(Fail::File);
    }
    let len = meta.len();
    req.source = UploadSource::Stream {
        stream: file_stream(file, len),
        len,
    };
    confirming
        .send_plain_file(&rest, req, ask(PlainStep::Confirm))
        .await
}

/// The first `len` bytes of `file` in chunks of [`CHUNK`].
fn file_stream(file: tokio::fs::File, len: u64) -> BoxStream<'static, std::io::Result<Bytes>> {
    use futures::StreamExt as _;
    use tokio::io::AsyncReadExt as _;
    futures::stream::unfold(Some(file.take(len)), |state| async move {
        let mut f = state?;
        let mut buf = vec![0u8; CHUNK];
        match f.read(&mut buf).await {
            Ok(0) => None,
            Ok(n) => {
                buf.truncate(n);
                Some((Ok(Bytes::from(buf)), Some(f)))
            }
            Err(e) => Some((Err(e), None)),
        }
    })
    .boxed()
}

/// Posts the bytes sent when they reach another whole percent, at most
/// every [`PROGRESS_EVERY`], and at the last byte.
fn progress(
    tx: tokio::sync::mpsc::UnboundedSender<Done>,
    epoch: u64,
    id: String,
    attempt: u64,
) -> ProgressFn {
    // The last percent posted and when.
    let last: Mutex<(Option<u64>, Option<Instant>)> = Mutex::new((None, None));
    Arc::new(move |sent: u64, total: u64| {
        let pct = (sent.saturating_mul(100)).checked_div(total).unwrap_or(100);
        let now = Instant::now();
        {
            let mut l = last
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let due = sent >= total
                || l.1
                    .is_none_or(|at| now.duration_since(at) >= PROGRESS_EVERY);
            if l.0 == Some(pct) || !due {
                return;
            }
            *l = (Some(pct), Some(now));
        }
        let _ = tx.send(Done::Room(RoomDone::Upload(UpDone::Progress {
            epoch,
            id: id.clone(),
            attempt,
            sent,
        })));
    })
}

/// Upload `i` failed: it stays `Failed` without a key, is counted in the
/// summary, and with no handle of its room or thread open the account raises
/// `UploadFailed`.
fn fail(actor: &mut Actor, i: usize, error: ErrorInfo) {
    tracing::warn!(server = %actor.sid, kind = ?error.kind, "uploading a file failed");
    let asks = asks(actor, i, &error);
    let e = &mut actor.rooms.uploads.entries[i];
    e.state = State::Failed(error);
    e.sealer = None;
    e.asks = asks;
    let (rid, tmid) = (e.rid.clone(), e.tmid.clone());
    let last = FailedUpload {
        rid: rid.clone(),
        tmid: tmid.clone(),
    };
    actor.shared.edit_uploads(|s| {
        s.failures += 1;
        s.last_failure = Some(last);
    });
    if !shown(actor, &rid, tmid.as_deref()) {
        actor
            .shared
            .notice(AccountNotice::UploadFailed { rid, tmid });
    }
}

/// The room refused a retry of failed upload `i`: the row says that refusal
/// instead of its old failure (published before the caller's answer). No
/// `UploadFailed` again: the row was failed already.
fn refuse_retry(actor: &mut Actor, i: usize, error: FfiError) -> FfiError {
    let info = ErrorInfo::from(&error);
    tracing::debug!(server = %actor.sid, kind = ?info.kind, "a retry of an upload was refused");
    let asks = asks(actor, i, &info);
    let e = &mut actor.rooms.uploads.entries[i];
    e.state = State::Failed(info);
    e.asks = asks;
    error
}

/// Whether it is the open question of its room that stops upload `i` with
/// `error`: one accepted as it is, never encrypted, and no other failure.
fn asks(actor: &Actor, i: usize, error: &ErrorInfo) -> bool {
    let e = &actor.rooms.uploads.entries[i];
    !e.sealed
        && error.kind == crate::ErrorKind::EncryptionRequired
        && crate::dto::encryption::question(&actor.ws, &e.rid).is_some()
}

/// The person agreed to readable text in `rid`: its uploads that the question
/// stopped wait for their turn again. Where the room still encrypts (the yes to
/// a missing key) it is their yes too; one to a switched-off encryption ends
/// when that is back. A sealed one stays as it is.
pub(super) fn agreed(actor: &mut Actor, rid: &str) {
    let readable = outgoing::file_goes_readable(&actor.ws, rid);
    for e in &mut actor.rooms.uploads.entries {
        if e.rid == rid && e.asks && !e.sealed && matches!(e.state, State::Failed(_)) {
            e.state = State::Waiting;
            e.asks = false;
            e.readable |= readable;
        }
    }
    pump(actor);
}

/// Whether a handle of room `rid` (of its thread `tmid`) is open.
fn shown(actor: &Actor, rid: &str, tmid: Option<&str>) -> bool {
    let Some(room) = actor.rooms.rooms.get(rid) else {
        return false;
    };
    match tmid {
        None => !room.handles.is_empty(),
        Some(t) => room.threads.get(t).is_some_and(|t| !t.handles.is_empty()),
    }
}

/// The task of upload `i` ended in `f`.
fn failed(actor: &mut Actor, i: usize, f: &Fail) {
    let (ws, e) = (&actor.ws, &mut actor.rooms.uploads.entries[i]);
    let (error, rc) = match f {
        Fail::NotThere => {
            e.maybe = e.maybe.take().map(PostedFile::not_found);
            e.state = State::Waiting;
            return;
        }
        Fail::File => (ErrorInfo::from(&unreadable()), None),
        Fail::Rc(e) => (ErrorInfo::from(&FfiError::of_action(e)), Some(e)),
        Fail::Error(e) => (ErrorInfo::from(e), None),
    };
    // A look that failed leaves open what it was to find out.
    if !e.looks() {
        e.maybe = e.confirming.as_ref().and_then(|c| c.left_open(rc));
    }
    if e.maybe.as_ref().is_some_and(|m| m.is_held(ws)) {
        // The stream brought the message before its answer was lost.
        actor.rooms.uploads.entries.remove(i);
    } else {
        fail(actor, i, error);
    }
}

pub(super) fn done(actor: &mut Actor, done: UpDone) {
    match done {
        UpDone::Checked { epoch, checked: c } => checked(actor, epoch, *c),
        UpDone::Progress {
            epoch,
            id,
            attempt,
            sent,
        } => {
            if epoch != actor.epoch {
                return;
            }
            if let Some(e) = actor
                .rooms
                .uploads
                .entries
                .iter_mut()
                .find(|e| e.id == id && e.attempt == attempt)
                && let State::Uploading { sent: s, .. } = &mut e.state
            {
                *s = sent.min(e.size);
            }
        }
        UpDone::Uploaded {
            epoch,
            id,
            attempt,
            held,
            reply,
        } => {
            // Without its entry the upload was stopped: no answer. The batch may
            // hold the message of an earlier attempt.
            arrived(actor);
            if epoch == actor.epoch
                && let Some(i) = actor
                    .rooms
                    .uploads
                    .entries
                    .iter()
                    .position(|e| e.id == id && e.attempt == attempt)
            {
                let _ = reply.send(confirm_key(actor, i, held));
            }
        }
        UpDone::AsksPlain {
            epoch,
            id,
            attempt,
            step,
            said,
            reply,
        } => {
            // As above.
            arrived(actor);
            if epoch == actor.epoch
                && let Some(i) = actor
                    .rooms
                    .uploads
                    .entries
                    .iter()
                    .position(|e| e.id == id && e.attempt == attempt)
            {
                let _ = reply.send(goes_plain(actor, i, step, said));
            }
        }
        UpDone::Ended {
            epoch,
            id,
            attempt,
            result,
        } => {
            if epoch != actor.epoch {
                return;
            }
            let at = actor.rooms.uploads.entries.iter().position(|e| {
                e.id == id && e.attempt == attempt && matches!(e.state, State::Uploading { .. })
            });
            match *result {
                Ok(m) => {
                    if let Some(i) = at {
                        actor.rooms.uploads.entries.remove(i);
                    }
                    // Also for an upload cancelled once the server had it:
                    // the message exists. The stream's copy of it is the
                    // same message (same id): it shows once.
                    actor.ws.apply_message(m);
                }
                Err(f) => {
                    if let Some(i) = at {
                        failed(actor, i, &f);
                    }
                }
            }
            pump(actor);
        }
    }
}

// --- the lists --------------------------------------------------------------

/// The rows of room `rid` (of its thread `tmid`). One that the question
/// stopped says so only while the question is open.
fn rows(ws: &Workspace, uploads: &Uploads, rid: &str, tmid: Option<&str>) -> Vec<UploadRow> {
    uploads
        .entries
        .iter()
        .filter(|e| e.rid == rid && e.tmid.as_deref() == tmid)
        .map(|e| UploadRow {
            id: e.id.clone(),
            name: e.name.clone(),
            size: e.size,
            sent: match &e.state {
                State::Uploading { sent, .. } => *sent,
                _ => 0,
            },
            state: match &e.state {
                State::Waiting => UploadState::Waiting,
                State::Uploading { .. } => UploadState::Uploading,
                State::Failed(error) => UploadState::Failed {
                    error: error.clone(),
                },
            },
            asks: e.asks && crate::dto::encryption::question(ws, rid).is_some(),
            maybe_sent: e.may_be_there() && matches!(e.state, State::Failed(_)),
        })
        .collect()
}

/// Puts each open handle's list into its slot when it changed (a handle
/// that has none gets its first, empty or not), the summary before them.
pub(super) fn publish(actor: &mut Actor) {
    summarize(actor);
    let rs = &actor.rooms;
    for (rid, room) in &rs.rooms {
        if !room.handles.is_empty() {
            let list = rows(&actor.ws, &rs.uploads, rid, None);
            for h in room.handles.values() {
                h.shared.uploads.put_changed(list.clone());
            }
        }
        for (tmid, t) in &room.threads {
            if t.handles.is_empty() {
                continue;
            }
            let list = rows(&actor.ws, &rs.uploads, rid, Some(tmid));
            for h in t.handles.values() {
                h.shared.uploads.put_changed(list.clone());
            }
        }
    }
}

/// The uploads that would go with the process now, for a host that keeps what
/// is unsent. A sealed one gives no name.
pub(super) fn unfinished(uploads: &Uploads) -> impl Iterator<Item = Cut> + '_ {
    uploads.entries.iter().map(|e| Cut {
        rid: e.rid.clone(),
        tmid: e.tmid.clone(),
        file: (!e.sealed).then(|| e.name.clone()),
    })
}

/// The workspace is replaced (sign-in, sign-out, a session the server
/// ended) or the actor ends: every upload stops, its key goes, and the lists
/// empty. Checks in flight are answered `NotSignedIn` when they come back
/// (the epoch moved).
pub(super) fn clear(actor: &mut Actor) {
    actor.rooms.uploads = Uploads::default();
    actor.shared.edit_uploads(|s| {
        s.stop();
        // A place of the workspace that goes.
        s.last_failure = None;
    });
}

// --- the background -----------------------------------------------------------

/// The app is about to be suspended, the keys' manager still runs: each
/// waiting upload (one that looks for its message too) whose room encrypts
/// files now takes the room's current key, for a start while suspended, and is
/// sealed: decided encrypted, it never goes out as it is, whatever the room
/// allows later.
pub(super) fn suspending(actor: &mut Actor) {
    actor.rooms.uploads.suspensions += 1;
    let ws = &actor.ws;
    for e in &mut actor.rooms.uploads.entries {
        e.suspended = true;
        if (matches!(e.state, State::Waiting) || e.looks())
            && let UploadMode::Encrypt(mgr) = crate::dto::encryption::upload_mode(ws, &e.rid)
            && let Ok(key) = mgr.upload_sealer(&e.rid)
        {
            e.sealer = Some(key);
            e.sealed = true;
        }
    }
}

/// Puts the counts of the unfinished uploads into the account's summary and
/// returns how many there are. Called before the rows ([`publish`]) and
/// before a state (`Actor::publish_state`) are published: the summary is
/// never behind either.
pub(super) fn summarize(actor: &Actor) -> u32 {
    let u = &actor.rooms.uploads;
    let (mut active, mut sent, mut total) = (u.checking, 0u64, 0u64);
    for e in &u.entries {
        let done = match &e.state {
            State::Waiting => 0,
            State::Uploading { sent, .. } => *sent,
            State::Failed(_) => continue,
        };
        active += 1;
        sent = sent.saturating_add(done);
        total = total.saturating_add(e.size);
    }
    let active = u32::try_from(active).unwrap_or(u32::MAX);
    actor.shared.edit_uploads(|s| {
        s.active = active;
        s.sent = sent;
        s.total = total;
    });
    active
}

/// `Account.cancel_uploads`: the waiting and the running uploads go in one
/// step, so that no waiting one starts in the place of a stopped one.
/// Dropping an entry aborts its task.
pub(super) fn cancel_all(actor: &mut Actor, reply: Reply<()>) {
    actor
        .rooms
        .uploads
        .entries
        .retain(|e| matches!(e.state, State::Failed(_)));
    answer(actor, reply, Ok(()));
}

#[uniffi::export]
impl Account {
    /// The account's unfinished uploads in numbers, for a host that keeps
    /// its process running while files are sent. Returns at once; may be
    /// asked every second. `active` 0 is there before a state with
    /// `uploads_active` 0 is published. It names no file.
    pub fn uploads_summary(&self) -> UploadsSummary {
        self.shared.uploads_summary()
    }

    /// Stops and removes every waiting and running upload of the account
    /// (a message the server had already made of one may still appear).
    /// Failed ones stay, and so does a file `Room.send_file` is still
    /// looking at (it takes milliseconds). Answers once the lists and the
    /// state are published; `Ok` when there was nothing to stop.
    pub async fn cancel_uploads(&self) -> Result<(), FfiError> {
        self.ask(|reply| Cmd::Room(RoomCmd::CancelUploads { reply }))
            .await
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use std::sync::MutexGuard;

    use rocketchat::e2e::{EncryptedContent, RoomKey, UserPublicKey};
    use rocketchat::models::{Room as RcRoom, RoomType, Setting, Subscription};
    use rustket_core::secrets::{MemoryStore, SecretStore as _};
    use rustket_core::workspace::Change;

    use super::*;
    use crate::account::actor::tests::{app, bare_actor, done_within, next_done};
    use crate::account::lifecycle::tests::tell;

    const RID: &str = "r1";
    const HOLD: Duration = Duration::from_secs(10);

    /// A request: the number of its connection, its path and its body.
    type Got = (usize, String, Vec<u8>);

    /// A server that keeps its connections open: it takes files and confirms
    /// them, says whether the room is encrypted (`room`; refuses to without
    /// it), and gives the keys of `keys`.
    #[derive(Clone)]
    struct Server {
        url: String,
        got: Arc<Mutex<Vec<Got>>>,
        room: Arc<Mutex<Option<bool>>>,
    }

    impl Server {
        fn start(keys: String) -> Self {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
            let got = Arc::new(Mutex::new(Vec::new()));
            let log = got.clone();
            let room = Arc::new(Mutex::new(None));
            let says = room.clone();
            std::thread::spawn(move || {
                for (n, stream) in listener.incoming().enumerate() {
                    let (stream, log, keys) = (stream.unwrap(), log.clone(), keys.clone());
                    let says = says.clone();
                    std::thread::spawn(move || serve(n, stream, &log, &says, &keys));
                }
            });
            Self { url, got, room }
        }

        fn got(&self) -> MutexGuard<'_, Vec<Got>> {
            self.got.lock().unwrap()
        }

        fn to(&self, step: &str) -> Vec<Got> {
            let all = self.got();
            all.iter().filter(|g| g.1.contains(step)).cloned().collect()
        }
    }

    fn serve(
        n: usize,
        mut stream: std::net::TcpStream,
        log: &Mutex<Vec<Got>>,
        room: &Mutex<Option<bool>>,
        keys: &str,
    ) {
        use std::io::{Read as _, Write as _};
        let (mut got, mut buf) = (Vec::new(), [0; 4096]);
        loop {
            let head = got.windows(4).position(|w: &[u8]| w == b"\r\n\r\n");
            if let Some(end) = head {
                let head = String::from_utf8_lossy(&got[..end]).to_ascii_lowercase();
                let len: usize = head
                    .split("content-length:")
                    .nth(1)
                    .map_or(0, |v| v.lines().next().unwrap().trim().parse().unwrap());
                if got.len() >= end + 4 + len {
                    let body = got[end + 4..end + 4 + len].to_vec();
                    got.drain(..end + 4 + len);
                    let path = head.split(' ').nth(1).unwrap().to_owned();
                    let mut status = "200 OK";
                    let answer = if path.contains("rooms.info") {
                        match *room.lock().unwrap() {
                            Some(encrypted) => serde_json::json!({"success": true,
                                "room": {"_id": RID, "t": "p", "encrypted": encrypted}}),
                            None => {
                                status = "400 Bad Request";
                                serde_json::json!({"success": false, "error": "not-allowed",
                                    "errorType": "Not Allowed"})
                            }
                        }
                        .to_string()
                    } else if path.contains("rooms.mediaconfirm") {
                        serde_json::json!({"success": true, "message": {
                            "_id": "m1", "rid": RID, "msg": "", "ts": "2026-01-01T00:00:00.000Z",
                            "u": {"_id": "u1", "username": "ann"}}})
                        .to_string()
                    } else if path.contains("rooms.media") {
                        r#"{"success":true,"file":{"_id":"f1","url":"/file-upload/f1/x"}}"#.into()
                    } else {
                        keys.to_owned()
                    };
                    log.lock().unwrap().push((n, path, body));
                    let _ = write!(
                        stream,
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{answer}",
                        answer.len()
                    );
                    continue;
                }
            }
            match stream.read(&mut buf) {
                Ok(0) | Err(_) => return,
                Ok(n) => got.extend_from_slice(&buf[..n]),
            }
        }
    }

    fn fixture() -> serde_json::Value {
        let path = format!(
            "{}/../rocketchat/tests/fixtures/e2e/keychain_pwdv2web.json",
            env!("CARGO_MANIFEST_DIR")
        );
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    fn encrypted_room(kid: &str) -> RcRoom {
        RcRoom {
            id: RID.into(),
            t: RoomType::Private,
            encrypted: Some(true),
            e2e_key_id: Some(kid.into()),
            ..Default::default()
        }
    }

    /// A signed-in actor whose room `r1` is encrypted under `key`, with its
    /// keys' manager ready, and handle 1 on the room.
    struct Ready {
        rk: Arc<crate::Rustket>,
        app: Arc<crate::AppShared>,
        actor: Actor,
        server: Server,
        key: RoomKey,
        mgr: E2eManager,
        public: UserPublicKey,
    }

    fn ready() -> Ready {
        let kc = fixture();
        let server = Server::start(
            serde_json::json!({"public_key": kc["public_key"], "private_key": kc["persisted"],
                "success": true})
            .to_string(),
        );
        let (rk, app, _listener) = app();
        let sid = rustket_core::ServerId("s1".into());
        let (mut actor, _cmd_tx) = bare_actor(&app, sid.clone(), &server.url);
        let rest = RestClient::new(
            ServerUrl::parse(&server.url).unwrap(),
            &rustket_core::session::tls_for(&[]).unwrap(),
        )
        .unwrap();
        let credentials = rocketchat::Credentials::new("u1", "token-1");
        rest.set_credentials(Some(credentials.clone()));
        actor.credentials = Some(credentials);
        actor.phase = crate::dto::account::AccountPhase::SignedIn;
        actor.rest = Some(rest.clone());
        actor.ws.apply_connection(ConnectionState::Connected);
        set(&mut actor, "E2E_Enable", true);
        let store = Arc::new(MemoryStore::new());
        store
            .set(
                &rustket_core::e2e::private_key_secret(&sid, "u1"),
                kc["private_key"].as_str().unwrap(),
            )
            .unwrap();
        let mgr = E2eManager::new(
            rest,
            store,
            &sid,
            "u1",
            rustket_core::e2e::E2eSettings {
                enabled: true,
                ..Default::default()
            },
            rustket_core::e2e::E2eConfig {
                auto_distribution: false,
                ..Default::default()
            },
        );
        let public = UserPublicKey::from_jwk_str(kc["public_key"].as_str().unwrap()).unwrap();
        let key = RoomKey::generate();
        runtime::runtime().unwrap().block_on(mgr.start()).unwrap();
        actor.ws.apply_subscription(
            Change::Inserted,
            Subscription {
                id: "sub1".into(),
                rid: RID.into(),
                t: RoomType::Private,
                open: true,
                ..Default::default()
            },
        );
        actor.ws.set_e2e(Some(mgr.clone()));
        let mut r = Ready {
            rk,
            app,
            actor,
            server,
            key: key.clone(),
            mgr,
            public,
        };
        r.give_key(&key);
        r.actor.rooms.handles.insert(1, HandleOf::Room(RID.into()));
        r
    }

    fn set(actor: &mut Actor, id: &str, value: bool) {
        actor.ws.apply_setting(
            Change::Updated,
            Setting {
                id: id.into(),
                value: serde_json::json!(value),
                ..Default::default()
            },
        );
    }

    impl Ready {
        /// The room has `key` now, for the workspace and the manager.
        fn give_key(&mut self, key: &RoomKey) {
            let room = encrypted_room(&key.kid);
            self.actor.ws.apply_room(Change::Updated, room.clone());
            let sub = Subscription {
                id: "sub1".into(),
                rid: RID.into(),
                t: RoomType::Private,
                e2e_key: Some(key.wrap_for(&self.public).unwrap()),
                ..Default::default()
            };
            runtime::runtime().unwrap().block_on(async {
                self.mgr.update_room(&room).await;
                self.mgr.update_subscription(&sub).await;
            });
            assert!(self.mgr.can_encrypt(RID));
        }

        fn suspend(&mut self) {
            tell(&mut self.actor, &self.app, true);
            assert!(lifecycle::is_suspended(&self.actor));
            // The bare actor's manager is not the one of a session's worker,
            // which is what stops it.
            self.mgr.stop();
            self.actor.ws.set_e2e(None);
        }

        fn entry(&self, file: &Path, sealer: Option<UploadSealer>) -> Entry {
            Entry {
                id: "upload-x".into(),
                rid: RID.into(),
                tmid: None,
                path: file.to_owned(),
                name: "secret-name.txt".into(),
                mime: "text/plain".into(),
                size: file_size(file).unwrap(),
                text: None,
                description: None,
                sides: None,
                attempt: 0,
                state: State::Waiting,
                sealed: sealer.is_some(),
                sealer,
                suspended: lifecycle::is_suspended(&self.actor),
                asks: false,
                readable: false,
                confirming: None,
                maybe: None,
            }
        }

        fn only(&self) -> &Entry {
            let entries = &self.actor.rooms.uploads.entries;
            assert_eq!(entries.len(), 1);
            &entries[0]
        }

        /// Why the only upload failed; `None` when it did not.
        fn failure(&self) -> Option<crate::ErrorKind> {
            match &self.only().state {
                State::Failed(error) => Some(error.kind.clone()),
                _ => None,
            }
        }

        /// The results of the actor's work, applied, up to the answer that
        /// lets the only upload send its file.
        fn until_the_file_goes(&mut self) {
            loop {
                if let Done::Room(RoomDone::Upload(d)) = next_done(&mut self.actor) {
                    let asked = matches!(d, UpDone::AsksPlain { .. });
                    done(&mut self.actor, d);
                    if asked {
                        return;
                    }
                }
            }
        }

        /// The next result of the actor's work, applied, up to the end of an
        /// upload.
        fn until_the_end(&mut self) {
            loop {
                if let Done::Room(RoomDone::Upload(d)) = next_done(&mut self.actor) {
                    let end = matches!(d, UpDone::Ended { .. });
                    done(&mut self.actor, d);
                    if end {
                        return;
                    }
                }
            }
        }
    }

    /// A host's file in a directory of its own, both removed at the end.
    struct HostFile(PathBuf);

    impl std::ops::Deref for HostFile {
        type Target = Path;
        fn deref(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for HostFile {
        fn drop(&mut self) {
            if let Some(dir) = self.0.parent() {
                let _ = std::fs::remove_dir_all(dir);
            }
        }
    }

    fn host_file(name: &str, bytes: &[u8]) -> HostFile {
        let dir = std::env::temp_dir().join(format!(
            "rustket-uploads-{}-{}",
            std::process::id(),
            NEXT_UPLOAD.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(name);
        std::fs::write(&p, bytes).unwrap();
        HostFile(p)
    }

    fn opens(key: &RoomKey, sealer: &UploadSealer) -> bool {
        let sealed = sealer
            .encrypt_value(&serde_json::json!({"a": "b"}))
            .unwrap();
        let env = EncryptedContent::from_value(&sealed).unwrap();
        key.decrypt_json(&env).is_ok_and(|v| v["a"] == "b")
    }

    /// A file still being checked when the app is suspended takes no manager
    /// any more, but it took the room's key when it was accepted: it is
    /// registered, its caller gets the id, and it arrives encrypted. Seen
    /// red with the key asked for at the start alone (`EncryptionRequired`).
    #[test]
    fn a_file_being_checked_at_the_suspension_arrives_encrypted() {
        let mut r = ready();
        let _rt = runtime::runtime().unwrap().enter();
        let path = host_file("c.txt", b"hedgewick-checked");
        let (reply, mut answer) = oneshot::channel();
        send_file(
            &mut r.actor,
            1,
            FileToSend {
                path: path.to_string_lossy().into_owned(),
                name: "secret-name.txt".into(),
                mime: None,
                width: None,
                height: None,
            },
            FileOptions {
                text: Some("hedgewick text".into()),
                ..Default::default()
            },
            reply,
        );
        assert_eq!(r.actor.rooms.uploads.checking, 1);
        assert_eq!(summarize(&r.actor), 1, "a file being checked counts");
        r.suspend();
        assert_eq!(r.actor.rooms.uploads.checking, 1, "checked too early");
        let Done::Room(RoomDone::Upload(d @ UpDone::Checked { .. })) = next_done(&mut r.actor)
        else {
            panic!("not the check");
        };
        done(&mut r.actor, d);
        assert!(matches!(r.only().state, State::Uploading { .. }));
        assert!(r.only().sealed && r.only().sealer.is_none());
        flush(&mut r.actor);
        assert!(answer.try_recv().unwrap().is_ok());
        r.until_the_end();
        assert!(r.actor.rooms.uploads.entries.is_empty());
        assert_eq!(summarize(&r.actor), 0);
        let confirm = r.server.to("rooms.mediaconfirm");
        assert_eq!(confirm.len(), 1);
        let body: serde_json::Value = serde_json::from_slice(&confirm[0].2).unwrap();
        assert_eq!(body["t"], "e2e");
        let env = EncryptedContent::from_value(&body["content"]).unwrap();
        assert_eq!(r.key.decrypt_json(&env).unwrap()["msg"], "hedgewick text");
        for (_, path, body) in r.server.got().iter() {
            let body = String::from_utf8_lossy(body);
            for word in ["hedgewick", "secret-name"] {
                assert!(!path.contains(word) && !body.contains(word), "{word}");
            }
        }
        drop(r.rk);
    }

    /// A file still being checked across a whole suspension: the keys load
    /// again when it is registered, and the key it was accepted with serves.
    #[test]
    fn a_file_being_checked_across_a_suspension_arrives_encrypted() {
        let mut r = ready();
        let _rt = runtime::runtime().unwrap().enter();
        let path = host_file("a.txt", b"hedgewick-across");
        let (reply, mut answer) = oneshot::channel();
        let file = FileToSend {
            path: path.to_string_lossy().into_owned(),
            name: "secret-name.txt".into(),
            mime: None,
            width: None,
            height: None,
        };
        send_file(&mut r.actor, 1, file, FileOptions::default(), reply);
        r.suspend();
        tell(&mut r.actor, &r.app, false);
        assert!(!lifecycle::is_suspended(&r.actor));
        assert_eq!(r.actor.rooms.uploads.checking, 1, "checked too early");
        loop {
            if let Done::Room(RoomDone::Upload(d @ UpDone::Checked { .. })) =
                next_done(&mut r.actor)
            {
                done(&mut r.actor, d);
                break;
            }
        }
        assert_eq!(r.failure(), None);
        flush(&mut r.actor);
        assert!(answer.try_recv().unwrap().is_ok());
        r.until_the_end();
        let confirm = r.server.to("rooms.mediaconfirm");
        assert_eq!(confirm.len(), 1);
        let body: serde_json::Value = serde_json::from_slice(&confirm[0].2).unwrap();
        assert_eq!(body["t"], "e2e");
        drop(r.rk);
    }

    /// The key a waiting upload took goes with its start and with its
    /// failure at the start; a refused retry leaves none, a running upload's
    /// failure either.
    #[test]
    fn a_failed_upload_keeps_no_key() {
        let mut r = ready();
        let _rt = runtime::runtime().unwrap().enter();
        let path = host_file("k.txt", b"hedgewick");
        // At its start.
        let e = r.entry(&path, Some(r.mgr.upload_sealer(RID).unwrap()));
        r.actor.rooms.uploads.entries.push(e);
        set(&mut r.actor, "FileUpload_Enabled", false);
        pump(&mut r.actor);
        assert!(matches!(r.only().state, State::Failed(_)));
        assert!(r.only().sealer.is_none() && r.only().sealed);
        // A refused retry.
        let retry = |r: &mut Ready| run_op(&mut r.actor, RID, None, "upload-x", UploadOp::Retry);
        assert!(retry(&mut r).is_err());
        assert!(r.only().sealer.is_none());
        // While it runs: the file is gone when its task looks at it.
        set(&mut r.actor, "FileUpload_Enabled", true);
        std::fs::remove_file(&*path).unwrap();
        assert_eq!(retry(&mut r), Ok(()));
        assert!(matches!(r.only().state, State::Uploading { .. }));
        assert!(r.only().sealer.is_none(), "kept beside the attempt's");
        r.until_the_end();
        assert!(matches!(r.only().state, State::Failed(_)));
        assert!(r.only().sealer.is_none());
        let s = r.actor.shared.uploads_summary();
        assert_eq!(s.failures, 2, "a refused retry counted");
        drop(r.rk);
    }

    /// The room's key was reset while a file waited: the suspension gives
    /// the file the new key, and once the workspace names a key it did not
    /// take, it fails and nothing is sent. Seen red without `suspending`
    /// (the old key), and with `kept_key_serves` blind to the room's key id.
    #[test]
    fn a_waiting_file_never_starts_under_a_key_known_to_be_old() {
        let mut r = ready();
        let _rt = runtime::runtime().unwrap().enter();
        let path = host_file("o.txt", b"hedgewick");
        let old = r.key.clone();
        let e = r.entry(&path, Some(r.mgr.upload_sealer(RID).unwrap()));
        r.actor.rooms.uploads.entries.push(e);
        let new = RoomKey::generate();
        r.give_key(&new);
        r.suspend();
        let sealer = r.only().sealer.as_ref().unwrap();
        assert!(opens(&new, sealer) && !opens(&old, sealer));
        // Reset again; known from a delta before the keys are back.
        let another = RoomKey::generate();
        r.actor
            .ws
            .apply_room(Change::Updated, encrypted_room(&another.kid));
        pump(&mut r.actor);
        let State::Failed(error) = &r.only().state else {
            panic!("started");
        };
        assert_eq!(error.kind, crate::ErrorKind::EncryptionRequired);
        assert!(r.only().sealer.is_none());
        assert!(r.server.to("rooms.media").is_empty());
        drop(r.rk);
    }

    /// A file accepted plain that took the room's key at a suspension is
    /// sealed: back in the foreground, where the room's key was reset and
    /// unencrypted messages are allowed, it fails and is not sent as it is.
    #[test]
    fn a_plain_file_given_a_key_at_the_suspension_is_sealed() {
        let mut r = ready();
        let _rt = runtime::runtime().unwrap().enter();
        set(&mut r.actor, "E2E_Allow_Unencrypted_Messages", true);
        let path = host_file("s.txt", b"hedgewick");
        let e = r.entry(&path, None);
        assert!(!e.sealed);
        r.actor.rooms.uploads.entries.push(e);
        r.suspend();
        assert!(r.only().sealed && r.only().sealer.is_some());
        tell(&mut r.actor, &r.app, false);
        let room = encrypted_room(&RoomKey::generate().kid);
        r.actor.ws.apply_room(Change::Updated, room.clone());
        // The next manager: ready, and without a key for the room.
        runtime::runtime().unwrap().block_on(async {
            r.mgr.start().await.unwrap();
            r.mgr.update_room(&room).await;
        });
        r.actor.ws.set_e2e(Some(r.mgr.clone()));
        let why = rustket_core::e2e::memory::Why::NoKey;
        assert!(r.actor.ws.agree_to_readable(RID, why));
        assert!(matches!(
            crate::dto::encryption::upload_mode(&r.actor.ws, RID),
            UploadMode::Readable
        ));
        pump(&mut r.actor);
        assert_eq!(r.failure(), Some(crate::ErrorKind::EncryptionRequired));
        assert!(r.server.to("rooms.media").is_empty());
        drop(r.rk);
    }

    /// The workspace knows of a reset of the room's key and the manager has
    /// not heard of it yet: a waiting file does not start under the key the
    /// manager still gives.
    #[test]
    fn a_start_refuses_the_managers_key_known_to_be_old() {
        let mut r = ready();
        let _rt = runtime::runtime().unwrap().enter();
        let path = host_file("m.txt", b"hedgewick");
        let e = r.entry(&path, Some(r.mgr.upload_sealer(RID).unwrap()));
        r.actor.rooms.uploads.entries.push(e);
        let room = encrypted_room(&RoomKey::generate().kid);
        r.actor.ws.apply_room(Change::Updated, room);
        assert!(r.mgr.can_encrypt(RID), "the manager heard of it");
        pump(&mut r.actor);
        assert_eq!(r.failure(), Some(crate::ErrorKind::EncryptionRequired));
        assert!(r.server.to("rooms.media").is_empty());
        drop(r.rk);
    }

    /// The room encrypts again and the manager has not heard of it yet: a
    /// file accepted while it did not, whose turn comes in that moment, is
    /// refused and nothing of it is sent. Once the manager knows, a retry goes
    /// by what the room does with files: refused where they would go out
    /// readable, encrypted where they are.
    #[test]
    fn a_start_before_the_manager_knows_the_room_encrypts_sends_nothing() {
        use crate::ErrorKind as K;
        for files_encrypted in [false, true] {
            let mut r = ready();
            let _rt = runtime::runtime().unwrap().enter();
            let path = host_file("b.txt", b"hedgewick");
            set(&mut r.actor, "E2E_Allow_Unencrypted_Messages", true);
            set(&mut r.actor, "E2E_Enable_Encrypt_Files", files_encrypted);
            let key = r.key.clone();
            let mut off = encrypted_room(&key.kid);
            off.encrypted = Some(false);
            // The workspace has heard of both changes, the manager of one.
            let mgr = r.mgr.clone();
            runtime::runtime().unwrap().block_on(mgr.update_room(&off));
            assert!(!r.mgr.can_encrypt(RID));
            let e = r.entry(&path, None);
            r.actor.rooms.uploads.entries.push(e);
            pump(&mut r.actor);
            assert_eq!(r.failure(), Some(K::EncryptionRequired));
            assert!(!r.only().asks);

            r.give_key(&key);
            let retry = run_op(&mut r.actor, RID, None, "upload-x", UploadOp::Retry);
            if files_encrypted {
                assert_eq!(retry, Ok(()));
                r.until_the_end();
                assert!(r.actor.rooms.uploads.entries.is_empty());
                assert_eq!(r.server.to("rooms.mediaconfirm").len(), 1);
            } else {
                assert_eq!(retry, Err(refused(Refusal::EncryptionChanged)));
                assert!(r.server.to("rooms.media").is_empty());
            }
            for (_, path, body) in r.server.got().iter() {
                let body = String::from_utf8_lossy(body);
                assert!(!path.contains("hedgewick") && !body.contains("hedgewick"));
            }
            drop(r.rk);
        }
    }

    /// How a file goes out is one look at the keys' manager: one that would go
    /// readable unasked is refused also when the manager changes before the
    /// refusal is made. Seen red with a second look for it: the file was let
    /// out as it is.
    #[test]
    fn a_manager_that_changes_meanwhile_lets_no_file_out() {
        let mut r = ready();
        set(&mut r.actor, "E2E_Allow_Unencrypted_Messages", true);
        set(&mut r.actor, "E2E_Enable_Encrypt_Files", false);
        let taken = || crate::dto::encryption::upload_mode(&r.actor.ws, RID);
        let (unasked, agreed) = (taken(), taken());
        let mut off = encrypted_room(&r.key.kid);
        off.encrypted = Some(false);
        let mgr = r.mgr.clone();
        runtime::runtime().unwrap().block_on(mgr.update_room(&off));
        assert!(!r.mgr.can_encrypt(RID));
        assert_eq!(
            by_mode(&r.actor, RID, unasked, None, false).err(),
            Some(refused(Refusal::EncryptionChanged))
        );
        let how = by_mode(&r.actor, RID, agreed, None, true);
        assert!(matches!(how, Ok(UploadHow::Plain)));
        drop(r.rk);
    }

    /// The key a waiting file holds stands in for the manager only after a
    /// suspension: without a manager in the foreground it fails.
    #[test]
    fn a_held_key_serves_only_after_a_suspension() {
        for suspended in [false, true] {
            let mut r = ready();
            let _rt = runtime::runtime().unwrap().enter();
            let path = host_file("h.txt", b"hedgewick");
            let mut e = r.entry(&path, Some(r.mgr.upload_sealer(RID).unwrap()));
            e.suspended = suspended;
            r.actor.rooms.uploads.entries.push(e);
            r.actor.ws.set_e2e(None);
            pump(&mut r.actor);
            let want = (!suspended).then_some(crate::ErrorKind::EncryptionRequired);
            assert_eq!(r.failure(), want);
            drop(r.rk);
        }
    }

    /// What happens to an encrypted upload between its file's arrival at the
    /// server and its confirm decides the confirm's key, for the metadata and
    /// the message alike: the newest one, the one it began with after a
    /// suspension alone, and none (nothing is posted) in a room or on a
    /// server that no longer encrypts, under a key known to be old, and
    /// without a manager in the foreground.
    #[test]
    fn the_confirm_goes_out_under_the_key_of_its_moment() {
        #[derive(Debug, Clone, Copy, PartialEq)]
        enum Then {
            Nothing,
            Reset,
            ResetUnheard,
            Suspended,
            SuspendedAndReset,
            Resumed,
            ResumedAndReset,
            RoomPlain,
            Off,
            Left,
            NoManager,
        }
        #[derive(Debug, PartialEq)]
        enum Under {
            Began,
            New,
            Failed,
            Gone,
        }
        use Then as T;
        for (then, want) in [
            (T::Nothing, Under::Began),
            (T::Reset, Under::New),
            (T::ResetUnheard, Under::Failed),
            (T::Suspended, Under::Began),
            (T::SuspendedAndReset, Under::Failed),
            (T::Resumed, Under::Began),
            (T::ResumedAndReset, Under::New),
            (T::RoomPlain, Under::Failed),
            (T::Off, Under::Failed),
            (T::Left, Under::Gone),
            (T::NoManager, Under::Failed),
        ] {
            let mut r = ready();
            let _rt = runtime::runtime().unwrap().enter();
            let path = host_file("w.txt", b"hedgewick");
            let mut e = r.entry(&path, Some(r.mgr.upload_sealer(RID).unwrap()));
            e.text = Some("the text".into());
            r.actor.rooms.uploads.entries.push(e);
            pump(&mut r.actor);
            let uploaded = loop {
                if let Done::Room(RoomDone::Upload(d)) = next_done(&mut r.actor) {
                    if matches!(d, UpDone::Uploaded { .. }) {
                        break d;
                    }
                    assert!(!matches!(d, UpDone::Ended { .. }), "{then:?}");
                    done(&mut r.actor, d);
                }
            };
            let (began, new) = (r.key.clone(), RoomKey::generate());
            match then {
                T::Nothing => {}
                T::Reset => r.give_key(&new),
                T::ResetUnheard => {
                    r.actor
                        .ws
                        .apply_room(Change::Updated, encrypted_room(&new.kid));
                }
                T::Suspended => r.suspend(),
                T::SuspendedAndReset => {
                    r.suspend();
                    r.actor
                        .ws
                        .apply_room(Change::Updated, encrypted_room(&new.kid));
                }
                T::Resumed | T::ResumedAndReset => {
                    r.suspend();
                    tell(&mut r.actor, &r.app, false);
                    let mgr = r.mgr.clone();
                    runtime::runtime().unwrap().block_on(mgr.start()).unwrap();
                    r.give_key(if then == T::Resumed { &began } else { &new });
                    r.actor.ws.set_e2e(Some(mgr));
                }
                T::RoomPlain => {
                    let mut room = encrypted_room(&began.kid);
                    room.encrypted = Some(false);
                    r.actor.ws.apply_room(Change::Updated, room);
                }
                T::Off => set(&mut r.actor, "E2E_Enable", false),
                T::Left => {
                    r.actor.ws.apply_subscription(
                        Change::Removed,
                        Subscription {
                            id: "sub1".into(),
                            rid: RID.into(),
                            ..Default::default()
                        },
                    );
                    rooms_gone(&mut r.actor);
                }
                T::NoManager => r.actor.ws.set_e2e(None),
            }
            done(&mut r.actor, uploaded);
            if want == Under::Gone {
                assert!(r.actor.rooms.uploads.entries.is_empty());
                // The stopped attempt may still end, for no row.
                if let Some(Done::Room(RoomDone::Upload(d))) =
                    done_within(&mut r.actor, Duration::from_millis(100))
                {
                    assert!(matches!(&d, UpDone::Ended { result, .. } if result.is_err()));
                    done(&mut r.actor, d);
                    assert!(r.actor.rooms.uploads.entries.is_empty());
                }
            } else {
                r.until_the_end();
            }
            let confirms = r.server.to("rooms.mediaconfirm");
            let key = match want {
                Under::Began => &began,
                Under::New => &new,
                Under::Failed => {
                    let kind = Some(crate::ErrorKind::EncryptionRequired);
                    assert_eq!(r.failure(), kind, "{then:?}");
                    assert!(confirms.is_empty(), "{then:?}");
                    continue;
                }
                Under::Gone => {
                    assert!(confirms.is_empty(), "{then:?}");
                    continue;
                }
            };
            assert!(r.actor.rooms.uploads.entries.is_empty(), "{then:?}");
            assert_eq!(confirms.len(), 1, "{then:?}");
            let body: serde_json::Value = serde_json::from_slice(&confirms[0].2).unwrap();
            assert_eq!(body["t"], "e2e");
            for (field, name, value) in [
                ("content", "msg", "the text"),
                ("fileContent", "name", "secret-name.txt"),
            ] {
                let env = EncryptedContent::from_value(&body[field]).unwrap();
                let open = key.decrypt_json(&env);
                assert!(open.is_ok_and(|v| v[name] == value), "{then:?} {field}");
            }
        }
    }

    /// The account's actor panics with an upload under way: the state it
    /// leaves counts none, so no host stays awake for it.
    #[test]
    fn a_panicked_actor_leaves_no_active_upload() {
        let mut r = ready();
        let _rt = runtime::runtime().unwrap().enter();
        let path = host_file("q.txt", b"hedgewick");
        let e = r.entry(&path, None);
        r.actor.rooms.uploads.entries.push(e);
        r.actor.publish_state();
        let shared = r.actor.shared.clone();
        assert_eq!(shared.state.get().unwrap().uploads_active, 1);
        drop(r.actor);
        assert!(shared.mark_stopped(0));
        assert_eq!(shared.state.get().unwrap().uploads_active, 0);
        assert_eq!(shared.uploads_summary().active, 0);
        drop(r.rk);
    }

    /// The uploads of a room that went leave the summary before the room's
    /// handles hear of it.
    #[test]
    fn a_gone_rooms_uploads_leave_the_summary_first() {
        let mut r = ready();
        let _rt = runtime::runtime().unwrap().enter();
        let path = host_file("g.txt", b"hedgewick");
        let e = r.entry(&path, None);
        r.actor.rooms.uploads.entries.push(e);
        assert_eq!(summarize(&r.actor), 1);
        r.actor.ws.apply_subscription(
            Change::Removed,
            Subscription {
                id: "sub1".into(),
                rid: RID.into(),
                ..Default::default()
            },
        );
        rooms_gone(&mut r.actor);
        assert_eq!(r.actor.shared.uploads_summary().active, 0);
        drop(r.rk);
    }

    /// The room changes while a file that goes as it is is on its way: once the
    /// file is at the server nothing readable is confirmed that its start
    /// would refuse by now, and a retry sends it encrypted. A yes to this file
    /// holds, over a suspension too.
    #[test]
    fn a_plain_file_asks_again_before_its_confirm() {
        use crate::ErrorKind as K;
        use rustket_core::e2e::memory::Why;
        #[derive(Debug, Clone, Copy, PartialEq)]
        enum Then {
            Nothing,
            Encrypts,
            WithoutFiles,
            Suspended,
        }
        let allow = |r: &mut Ready| {
            set(&mut r.actor, "E2E_Allow_Unencrypted_Messages", true);
            set(&mut r.actor, "E2E_Enable_Encrypt_Files", false);
        };
        let running = |r: &mut Ready, path: &Path, readable: bool| {
            let mut e = r.entry(path, None);
            e.text = Some("hedgewick text".into());
            e.readable = readable;
            r.actor.rooms.uploads.entries.push(e);
            pump(&mut r.actor);
            assert!(matches!(r.only().state, State::Uploading { .. }));
            r.until_the_file_goes();
        };
        let changed = K::Refused {
            refusal: Refusal::EncryptionChanged,
        };
        for (then, want) in [
            (Then::Nothing, None),
            (Then::Encrypts, Some(changed.clone())),
            (Then::WithoutFiles, Some(changed)),
        ] {
            let mut r = ready();
            let _rt = runtime::runtime().unwrap().enter();
            let path = host_file("p.txt", b"plain bytes");
            let key = r.key.clone();
            // Encryption is off in the room and the person agreed to that.
            let mut off = encrypted_room(&key.kid);
            off.encrypted = Some(false);
            r.actor.ws.apply_room(Change::Updated, off);
            assert!(r.actor.ws.agree_to_readable(RID, Why::RoomOff));
            running(&mut r, &path, false);
            if then != Then::Nothing {
                r.give_key(&key);
            }
            if then == Then::WithoutFiles {
                allow(&mut r);
            }
            r.until_the_end();
            assert_eq!(r.server.to("rooms.media/").len(), 1, "{then:?}");
            let confirms = r.server.to("rooms.mediaconfirm");
            let Some(want) = want else {
                assert_eq!(confirms.len(), 1);
                assert!(String::from_utf8_lossy(&confirms[0].2).contains("hedgewick text"));
                drop(r.rk);
                continue;
            };
            assert_eq!(r.failure(), Some(want), "{then:?}");
            assert!(confirms.is_empty(), "{then:?}");
            if then == Then::Encrypts {
                run_op(&mut r.actor, RID, None, "upload-x", UploadOp::Retry).unwrap();
                r.until_the_end();
                assert!(r.actor.rooms.uploads.entries.is_empty());
                let confirms = r.server.to("rooms.mediaconfirm");
                assert_eq!(confirms.len(), 1);
                let body: serde_json::Value = serde_json::from_slice(&confirms[0].2).unwrap();
                assert_eq!(body["t"], "e2e");
                assert!(!body.to_string().contains("hedgewick"));
            }
            drop(r.rk);
        }
        for then in [Then::Nothing, Then::Suspended] {
            let mut r = ready();
            let _rt = runtime::runtime().unwrap().enter();
            let path = host_file("y.txt", b"plain bytes");
            allow(&mut r);
            running(&mut r, &path, true);
            if then == Then::Suspended {
                r.suspend();
                *r.server.room.lock().unwrap() = Some(true);
            }
            r.until_the_end();
            assert!(r.actor.rooms.uploads.entries.is_empty(), "{then:?}");
            assert_eq!(r.server.to("rooms.mediaconfirm").len(), 1, "{then:?}");
            drop(r.rk);
        }
    }

    /// While no live session keeps the room current, a file that went as it is
    /// is confirmed by the room as the server has it: not where that is
    /// encrypted by now, nor where it cannot be read (a retry can still send
    /// it). The room the account knows is never overruled towards readable, and
    /// a live session asks nothing. Seen red without the read and without
    /// `is_catching_up`.
    #[test]
    fn a_plain_file_is_confirmed_by_the_room_of_the_server_without_a_session() {
        use crate::ErrorKind as K;
        use rustket_core::e2e::memory::Why;
        #[derive(Debug, Clone, Copy, PartialEq)]
        enum Link {
            Live,
            Suspended,
            Reconnecting,
            CatchingUp,
            /// Suspended after the account learnt that the room encrypts.
            Known,
        }
        const NO_FILE: Option<K> = Some(K::Refused {
            refusal: Refusal::EncryptionChanged,
        });
        let server_error = Some(ErrorInfo::from(&FfiError::of_action(
            &rocketchat::Error::Api {
                status: 400,
                error: Some("not-allowed".into()),
                error_type: Some("Not Allowed".into()),
                message: None,
                details: None,
            },
        )))
        .map(|e| e.kind);
        for (link, room, reads, want) in [
            (Link::Live, Some(true), 0, None),
            (Link::Suspended, Some(true), 1, NO_FILE),
            (Link::Suspended, Some(false), 1, None),
            (Link::Suspended, None, 1, server_error),
            (Link::Reconnecting, Some(true), 1, NO_FILE),
            (Link::Reconnecting, Some(false), 1, None),
            (Link::CatchingUp, Some(true), 1, NO_FILE),
            (Link::CatchingUp, Some(false), 1, None),
            (Link::Known, Some(false), 0, Some(K::EncryptionRequired)),
        ] {
            let case = format!("{link:?} {room:?}");
            let mut r = ready();
            let _rt = runtime::runtime().unwrap().enter();
            let path = host_file("s.txt", b"plain bytes");
            let key = r.key.clone();
            set(&mut r.actor, "E2E_Allow_Unencrypted_Messages", true);
            let mut off = encrypted_room(&key.kid);
            off.encrypted = Some(false);
            r.actor.ws.apply_room(Change::Updated, off);
            assert!(r.actor.ws.agree_to_readable(RID, Why::RoomOff));
            let mut e = r.entry(&path, None);
            e.text = Some("hedgewick text".into());
            r.actor.rooms.uploads.entries.push(e);
            pump(&mut r.actor);
            assert!(matches!(r.only().state, State::Uploading { .. }));
            r.until_the_file_goes();
            *r.server.room.lock().unwrap() = room;
            match link {
                Link::Live => {}
                Link::Suspended => r.suspend(),
                Link::Reconnecting => {
                    let state = ConnectionState::Reconnecting {
                        attempt: 1,
                        reason: None,
                    };
                    r.actor.ws.apply_connection(state);
                }
                Link::CatchingUp => start_catch_up(&mut r.actor),
                Link::Known => {
                    r.give_key(&key);
                    r.suspend();
                }
            }
            r.until_the_end();
            assert_eq!(r.server.to("rooms.info").len(), reads, "{case}");
            let confirms = r.server.to("rooms.mediaconfirm").len();
            assert_eq!(confirms, usize::from(want.is_none()), "{case}");
            if want.is_none() {
                assert!(r.actor.rooms.uploads.entries.is_empty(), "{case}");
            } else {
                assert_eq!(r.failure(), want, "{case}");
                for (_, path, body) in r.server.got().iter() {
                    let body = String::from_utf8_lossy(body);
                    assert!(!path.contains("hedgewick") && !body.contains("hedgewick"));
                }
            }
            if room.is_none() {
                *r.server.room.lock().unwrap() = Some(false);
                run_op(&mut r.actor, RID, None, "upload-x", UploadOp::Retry).unwrap();
                r.until_the_end();
                assert!(r.actor.rooms.uploads.entries.is_empty(), "{case}");
                assert_eq!(r.server.to("rooms.mediaconfirm").len(), 1);
            }
            drop(r.rk);
        }
    }

    /// A file that goes as it is and gets its turn while no live session keeps
    /// the room current leaves the device only by the room as the server has
    /// it: nothing of one that is encrypted there by now (which a retry soon
    /// after takes from the first answer) or cannot be read, at a retry
    /// neither, unless the person agreed to this file. A live session reads
    /// nothing. Seen red without the question before the file.
    #[test]
    fn a_plain_file_is_sent_by_the_room_of_the_server_without_a_session() {
        use crate::ErrorKind as K;
        use rustket_core::e2e::memory::Why;
        #[derive(Debug, Clone, Copy, PartialEq)]
        enum Link {
            Live,
            Suspended,
            Reconnecting,
            CatchingUp,
        }
        let cut = |r: &mut Ready, link: Link| match link {
            Link::Live => {}
            Link::Suspended => r.suspend(),
            Link::Reconnecting => {
                let state = ConnectionState::Reconnecting {
                    attempt: 1,
                    reason: None,
                };
                r.actor.ws.apply_connection(state);
            }
            Link::CatchingUp => start_catch_up(&mut r.actor),
        };
        let steps = |r: &Ready| {
            let got = r.server.got();
            let step = |g: &Got| {
                ["rooms.info", "rooms.media/", "rooms.mediaconfirm"]
                    .into_iter()
                    .find(|s| g.1.contains(s))
            };
            got.iter().filter_map(step).collect::<Vec<_>>()
        };
        const INFO: &str = "rooms.info";
        const SENT: [&str; 4] = [INFO, "rooms.media/", INFO, "rooms.mediaconfirm"];
        let changed = K::Refused {
            refusal: Refusal::EncryptionChanged,
        };
        for link in [
            Link::Live,
            Link::Suspended,
            Link::Reconnecting,
            Link::CatchingUp,
        ] {
            for room in [Some(true), Some(false), None] {
                let case = format!("{link:?} {room:?}");
                let mut r = ready();
                let _rt = runtime::runtime().unwrap().enter();
                let path = host_file("s.txt", b"hedgewick bytes");
                set(&mut r.actor, "E2E_Allow_Unencrypted_Messages", true);
                let mut off = encrypted_room(&r.key.kid);
                off.encrypted = Some(false);
                r.actor.ws.apply_room(Change::Updated, off);
                assert!(r.actor.ws.agree_to_readable(RID, Why::RoomOff));
                cut(&mut r, link);
                *r.server.room.lock().unwrap() = room;
                r.server.got().clear();
                let e = r.entry(&path, None);
                r.actor.rooms.uploads.entries.push(e);
                pump(&mut r.actor);
                r.until_the_end();
                if link == Link::Live {
                    assert_eq!(steps(&r), [SENT[1], SENT[3]], "{case}");
                    drop(r.rk);
                    continue;
                }
                if room != Some(false) {
                    for tries in 1..=2 {
                        let reads = if room.is_some() { 1 } else { tries };
                        assert_eq!(steps(&r), vec![INFO; reads], "{case}");
                        let why = r.failure().unwrap();
                        assert_eq!(why == changed, room.is_some(), "{case}: {why:?}");
                        for (_, path, body) in r.server.got().iter() {
                            let body = String::from_utf8_lossy(body);
                            for word in ["hedgewick", "secret-name"] {
                                assert!(!path.contains(word) && !body.contains(word));
                            }
                        }
                        if tries == 2 {
                            if room.is_some() {
                                break;
                            }
                            *r.server.room.lock().unwrap() = Some(false);
                            r.server.got().clear();
                        }
                        run_op(&mut r.actor, RID, None, "upload-x", UploadOp::Retry).unwrap();
                        r.until_the_end();
                    }
                }
                if room == Some(true) {
                    drop(r.rk);
                    continue;
                }
                assert!(r.actor.rooms.uploads.entries.is_empty(), "{case}");
                assert_eq!(steps(&r), SENT, "{case}");
                drop(r.rk);
            }
            // Agreed to: it goes readable into the encrypted room.
            let mut r = ready();
            let _rt = runtime::runtime().unwrap().enter();
            let path = host_file("y.txt", b"plain bytes");
            set(&mut r.actor, "E2E_Allow_Unencrypted_Messages", true);
            set(&mut r.actor, "E2E_Enable_Encrypt_Files", false);
            if link != Link::Suspended {
                cut(&mut r, link);
            }
            *r.server.room.lock().unwrap() = Some(true);
            let mut e = r.entry(&path, None);
            e.readable = true;
            r.actor.rooms.uploads.entries.push(e);
            pump(&mut r.actor);
            if link == Link::Suspended {
                // Its turn came just before; the question comes after.
                cut(&mut r, link);
            }
            r.until_the_end();
            assert!(r.actor.rooms.uploads.entries.is_empty(), "{link:?}");
            assert_eq!(r.server.to("rooms.mediaconfirm").len(), 1, "{link:?}");
            drop(r.rk);
        }
    }

    /// What the server said of a room without a session answers the next files
    /// of that room for 10 s, "encrypted" too, and never a confirm, another
    /// room's file or a file of the next session. Seen red without the kept
    /// word, and with a confirm that takes it.
    #[test]
    fn the_servers_word_serves_the_next_file_and_no_confirm() {
        const LEAVES: PlainStep = PlainStep::Leaves;
        const CONFIRM: PlainStep = PlainStep::Confirm;
        for encrypted in [false, true] {
            let mut r = ready();
            let path = host_file("w.txt", b"plain bytes");
            {
                let _rt = runtime::runtime().unwrap().enter();
                set(&mut r.actor, "E2E_Allow_Unencrypted_Messages", true);
                let mut off = encrypted_room(&r.key.kid);
                off.encrypted = Some(false);
                r.actor.ws.apply_room(Change::Updated, off.clone());
                off.id = "r2".into();
                r.actor.ws.apply_room(Change::Updated, off);
                let why = rustket_core::e2e::memory::Why::RoomOff;
                assert!(r.actor.ws.agree_to_readable(RID, why));
                r.suspend();
            }
            let e = r.entry(&path, None);
            r.actor.rooms.uploads.entries.push(e);
            let mut other = r.entry(&path, None);
            other.rid = "r2".into();
            r.actor.rooms.uploads.entries.push(other);
            let actor = &mut r.actor;
            let secs = Duration::from_secs;
            let said = async || {
                let room = RcRoom {
                    encrypted: Some(encrypted),
                    ..Default::default()
                };
                let read = RoomSaid::read(std::future::ready(Ok(room))).await;
                Some(read.unwrap())
            };
            let reads = |r| matches!(r, Ok(PlainNext::ReadRoom(_)));
            let by_word = |r: Result<PlainNext, FfiError>| match r {
                Ok(PlainNext::Go) => !encrypted,
                Ok(PlainNext::ReadRoom(_)) => false,
                Err(e) => encrypted && e == refused(Refusal::EncryptionChanged),
            };
            tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .start_paused(true)
                .build()
                .unwrap()
                .block_on(async {
                    assert!(reads(goes_plain(actor, 0, LEAVES, None)));
                    let word = said().await;
                    assert!(by_word(goes_plain(actor, 0, CONFIRM, word)));
                    assert!(by_word(goes_plain(actor, 0, LEAVES, None)));
                    assert!(reads(goes_plain(actor, 1, LEAVES, None)), "another room");
                    tokio::time::advance(secs(9)).await;
                    assert!(by_word(goes_plain(actor, 0, LEAVES, None)), "at 9 s");
                    assert!(reads(goes_plain(actor, 0, CONFIRM, None)));
                    tokio::time::advance(secs(2)).await;
                    assert!(reads(goes_plain(actor, 0, LEAVES, None)), "at 11 s");
                    let word = said().await;
                    assert!(by_word(goes_plain(actor, 0, LEAVES, word)));
                    assert!(by_word(goes_plain(actor, 0, LEAVES, None)));
                    tokio::time::advance(secs(1)).await;
                    let ready = rocketchat::SessionEvent::Ready { me: Box::default() };
                    rustket_core::session::apply_event(&mut actor.ws, &ready);
                    let again = goes_plain(actor, 0, LEAVES, None);
                    assert!(reads(again), "a new session");
                });
            drop(r.rk);
        }
    }

    /// A start while suspended uses no connection of before: the network may
    /// have changed unseen. Seen red without `renew_rest` in `pump`.
    #[test]
    fn a_suspended_start_takes_a_new_connection() {
        let mut r = ready();
        let _rt = runtime::runtime().unwrap().enter();
        let path = host_file("n.txt", b"hedgewick");
        let rest = r.actor.rest.clone().unwrap();
        // Until an upload takes the connection of the one before: it is in
        // the pool of the client files go over.
        let request = || {
            let rest = rest.clone();
            let (tx, rx) = std::sync::mpsc::channel();
            tokio::spawn(async move {
                let req = UploadRequest::new("a", "text/plain", b"a".to_vec());
                let _ = tx.send(rest.upload_file(RID, req).await.is_ok());
            });
            assert!(rx.recv_timeout(HOLD).unwrap());
            r.server.got().last().unwrap().0
        };
        let end = Instant::now() + HOLD;
        let mut last = request();
        loop {
            let n = request();
            if n == last {
                break;
            }
            assert!(Instant::now() < end, "no connection is used again");
            last = n;
        }
        let highest = r.server.got().iter().map(|g| g.0).max().unwrap();
        let before = r.server.to("rooms.media/").len();
        let sealer = r.mgr.upload_sealer(RID).unwrap();
        r.suspend();
        let e = r.entry(&path, Some(sealer));
        r.actor.rooms.uploads.entries.push(e);
        pump(&mut r.actor);
        r.until_the_end();
        let media = r.server.to("rooms.media/");
        assert_eq!(media.len(), before + 1);
        assert!(media[before].0 > highest, "over a connection of before");
        drop(r.rk);
    }

    /// An upload whose task panics fails like any other: its row does not
    /// stay active for ever. Seen red with the task posting its end only
    /// after its work.
    #[test]
    fn a_panicked_upload_ends() {
        let mut r = ready();
        let _rt = runtime::runtime().unwrap().enter();
        let path = host_file("p.txt", b"hedgewick");
        let mut e = r.entry(&path, None);
        e.attempt = 1;
        e.state = State::Uploading {
            sent: 0,
            _task: spawn(
                r.actor.done_tx.clone(),
                r.actor.epoch,
                e.id.clone(),
                1,
                async { panic!("a test's panic") },
            ),
        };
        r.actor.rooms.uploads.entries.push(e);
        assert_eq!(summarize(&r.actor), 1);
        r.until_the_end();
        let State::Failed(error) = &r.only().state else {
            panic!("still active");
        };
        assert_eq!(error.kind, crate::ErrorKind::Internal);
        assert_eq!(summarize(&r.actor), 0);
        drop(r.rk);
    }

    /// `cancel_uploads` with a file being checked, a waiting, a running and
    /// a failed one: the running and the waiting go together with their
    /// key, nothing starts in their place, the failed one stays, and the
    /// file being checked is registered after it.
    #[test]
    fn cancel_all_leaves_the_failed_and_the_checked() {
        let mut r = ready();
        let _rt = runtime::runtime().unwrap().enter();
        let path = host_file("a.txt", b"hedgewick");
        for (id, state) in [
            ("failed", State::Failed(ErrorInfo::from(&unreadable()))),
            (
                "running",
                State::Uploading {
                    sent: 3,
                    _task: Task(tokio::spawn(std::future::pending::<()>()).abort_handle()),
                },
            ),
            ("waiting", State::Waiting),
        ] {
            let mut e = r.entry(&path, None);
            e.id = id.into();
            e.state = state;
            r.actor.rooms.uploads.entries.push(e);
        }
        r.actor.rooms.uploads.checking = 1;
        assert_eq!(summarize(&r.actor), 3);
        let s = r.actor.shared.uploads_summary();
        assert_eq!((s.active, s.sent, s.total), (3, 3, 18));
        let (reply, mut answer) = oneshot::channel();
        cancel_all(&mut r.actor, reply);
        assert!(answer.try_recv().is_err(), "answered before the publish");
        assert_eq!(r.only().id, "failed");
        assert_eq!(summarize(&r.actor), 1);
        assert!(done_within(&mut r.actor, Duration::from_millis(100)).is_none());
        flush(&mut r.actor);
        assert_eq!(answer.try_recv().unwrap(), Ok(()));
        // The actor's end.
        let shared = r.actor.shared.clone();
        drop(r.actor);
        assert_eq!(shared.uploads_summary().active, 0);
        drop(r.rk);
    }
}
