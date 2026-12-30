//! File uploads of the composer: picking files (xdg portal through `rfd`),
//! drag and drop, clipboard images, the upload dialog (thumbnail, file name,
//! description, message), validation against the server settings, and
//! transfers with progress and cancel (`rooms.media` + `rooms.mediaConfirm`).
//! One whose confirm got no clear answer may be in the room: its retry looks
//! for the message first and once more before it confirms again, and a message
//! that comes by itself ends it until then (`rustket_core::posted_file`).
//! Strings: `locales/room_composer.yml` (`room_composer.upload.*`).

use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

use crate::e2e::outgoing::{PlainNext, PlainStep, RoomSaid};
use crate::i18n::t;
use futures::StreamExt;
use futures::channel::oneshot;
use futures::stream::BoxStream;
use iced::widget::{column, container, image, progress_bar, row, scrollable, text_input};
use iced::{Alignment, Element, Length, Task};
use rocketchat::RestClient;
use rocketchat::rest::{Bytes, ProgressFn, UploadRequest, UploadSource};
use rustket_core::e2e::E2eManager;
use rustket_core::files::mime_for;
use rustket_core::posted_file::{Confirming, PostedFile};
use rustket_core::settings::Settings;
use rustket_ui::theme::{SPACE_1, SPACE_2, SPACE_3, TEXT_CAPTION, TEXT_SMALL};
use rustket_ui::widget::{BannerKind, ellipsis, icon_button_with, text};
use rustket_ui::{Icon, icon, style};

use super::{Action, Effect, UpdateCtx};
use crate::error::{Failure, Res};

/// Thumbnails are decoded for images up to this size.
const THUMB_MAX_BYTES: u64 = 20 * 1024 * 1024;
const THUMB_PX: u32 = 320;
const CHUNK: usize = 64 * 1024;

#[derive(Debug, Clone)]
pub enum Source {
    Path(PathBuf),
    Bytes(Arc<Vec<u8>>),
}

/// A file waiting in the upload dialog.
#[derive(Debug, Clone)]
pub struct PendingFile {
    pub name: String,
    pub mime: String,
    pub size: u64,
    pub source: Source,
    pub thumb: Option<image::Handle>,
    /// Why it cannot be uploaded (localised).
    pub error: Option<String>,
}

/// The upload dialog: the first queued file is shown with editable fields.
#[derive(Debug)]
pub struct Dialog {
    pub queue: VecDeque<PendingFile>,
    pub name: String,
    pub description: String,
    pub message: String,
    /// The message notifies the whole room: waiting for the confirmation.
    pub confirm: Option<super::composer::broad::BroadConfirm>,
    /// The confirmation was given for the current file.
    broad_ok: bool,
    /// "Send unencrypted" was pressed for the current file.
    readable_ok: bool,
    broad_seq: u64,
    /// The current file is the one of this failed upload, whose line stays
    /// until the file goes out, the file as its last attempt found it, and
    /// what its attempts left open.
    failed: Option<(u64, Option<Stamp>, Option<PostedFile>)>,
}

impl Dialog {
    fn new(files: Vec<PendingFile>) -> Option<Self> {
        let mut d = Self {
            queue: files.into(),
            name: String::new(),
            description: String::new(),
            message: String::new(),
            confirm: None,
            broad_ok: false,
            readable_ok: false,
            broad_seq: 0,
            failed: None,
        };
        d.reset_fields();
        (!d.queue.is_empty()).then_some(d)
    }

    fn reset_fields(&mut self) {
        self.name = self
            .queue
            .front()
            .map(|f| f.name.clone())
            .unwrap_or_default();
        self.description.clear();
        self.message.clear();
        self.confirm = None;
        self.broad_ok = false;
        self.readable_ok = false;
        self.failed = None;
    }

    pub fn current(&self) -> Option<&PendingFile> {
        self.queue.front()
    }

    /// Drops the current file; `false` when none is left.
    fn advance(&mut self) -> bool {
        self.queue.pop_front();
        self.reset_fields();
        !self.queue.is_empty()
    }
}

/// A running upload (a snapshot of the registry entry).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transfer {
    pub id: u64,
    pub name: String,
    pub sent: u64,
    pub total: u64,
}

/// Bytes of failed uploads (pasted pictures) kept in memory at most, of all
/// accounts together.
const MAX_KEPT_BYTES: usize = 100 * 1024 * 1024;

/// Height of the lines of running and failed uploads; more of them scroll.
const MAX_STRIP_HEIGHT: f32 = 180.0;

/// Size and change time of a file on the disk.
type Stamp = (u64, Option<std::time::SystemTime>);

/// What an upload was started with (its name stands in the [`Transfer`]).
#[derive(Clone)]
struct Kept {
    file: PendingFile,
    description: Option<String>,
    /// As sent: mention groups expanded.
    message: Option<String>,
    /// "Send unencrypted" was pressed for it.
    readable: bool,
    /// An attempt was to go out encrypted: whatever the room is now, it goes
    /// out encrypted or not at all.
    sealed: bool,
    /// The file as an attempt found it on the disk.
    stamp: Option<Stamp>,
    /// Attempts may have posted it: the next one looks for its message first,
    /// unless a look found none since.
    posted: Option<PostedFile>,
    /// The pasted picture is not kept any more: only a look is left to do.
    no_picture: bool,
}

impl Kept {
    /// The next step is a look for the message.
    fn may_be_there(&self) -> bool {
        self.posted.as_ref().is_some_and(PostedFile::may_be_there)
    }

    fn can_retry(&self) -> bool {
        !self.no_picture || self.may_be_there()
    }

    /// What was typed with the file.
    fn texts(&self) -> Option<String> {
        let texts: Vec<&str> = [&self.message, &self.description]
            .into_iter()
            .flatten()
            .map(String::as_str)
            .collect();
        (!texts.is_empty()).then(|| texts.join("\n"))
    }
}

/// Why an upload failed.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Failed {
    why: String,
    /// The app was told ([`Message::Done`]).
    told: bool,
}

/// The line of a failed upload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailedLine {
    pub id: u64,
    pub name: String,
    pub reason: String,
    pub can_retry: bool,
    pub has_texts: bool,
}

struct Running {
    server: String,
    rid: String,
    tmid: Option<String>,
    transfer: Transfer,
    handle: iced::task::Handle,
    /// `None`: an upload of a test.
    kept: Option<Kept>,
    /// Of its attempt. `None`: an upload of a test.
    confirming: Option<Confirming>,
    /// The upload ended in this: kept until the person sends it again or
    /// drops it.
    failed: Option<Failed>,
}

/// Running and failed uploads of every composer by transfer id. Like the text outbox
/// they outlive the room and thread views: switching rooms does not cancel
/// an upload, a reopened composer shows its progress again, and a result
/// that arrives while the view is gone is reported by
/// [`orphan_result`]. The upload task itself removes its entry, or marks it
/// failed. In memory only: the texts may be ones of an encrypted room.
static RUNNING: LazyLock<Mutex<BTreeMap<u64, Running>>> =
    LazyLock::new(|| Mutex::new(BTreeMap::new()));

fn running() -> std::sync::MutexGuard<'static, BTreeMap<u64, Running>> {
    RUNNING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The failed and the running uploads of a composer (server, room, thread), of
/// one moment: one that fails meanwhile is not in both.
fn strip(server: &str, rid: &str, tmid: Option<&str>) -> (Vec<FailedLine>, Vec<Transfer>) {
    let (mut failed, mut transfers) = (Vec::new(), Vec::new());
    for r in running().values().filter(|r| r.is_of(server, rid, tmid)) {
        match r.failed_line() {
            Some(line) => failed.push(line),
            None => transfers.push(r.transfer.clone()),
        }
    }
    (failed, transfers)
}

#[cfg(test)]
pub fn transfers(server: &str, rid: &str, tmid: Option<&str>) -> Vec<Transfer> {
    strip(server, rid, tmid).1
}

#[cfg(test)]
pub fn failed(server: &str, rid: &str, tmid: Option<&str>) -> Vec<FailedLine> {
    strip(server, rid, tmid).0
}

impl Running {
    fn failed_line(&self) -> Option<FailedLine> {
        let f = self.failed.as_ref()?;
        let kept = self.kept.as_ref();
        let no_picture = kept.is_some_and(|k| k.no_picture);
        let mut reason = f.why.clone();
        let mut say = |s: std::borrow::Cow<'_, str>| {
            if !reason.is_empty() {
                reason.push(' ');
            }
            reason.push_str(&s);
        };
        let may_be_there = kept.is_some_and(Kept::may_be_there);
        if may_be_there {
            say(t!("room_composer.upload.maybe_there"));
        }
        // To add it again is the way only once the file is known not to be there.
        let dropped = t!("room_composer.upload.picture_dropped");
        if no_picture && !may_be_there && f.why != dropped {
            say(dropped);
        }
        Some(FailedLine {
            id: self.transfer.id,
            name: self.transfer.name.clone(),
            reason,
            can_retry: kept.is_none_or(Kept::can_retry),
            has_texts: kept.is_some_and(|k| k.texts().is_some()),
        })
    }

    fn is_of(&self, server: &str, rid: &str, tmid: Option<&str>) -> bool {
        self.server == server && self.rid == rid && self.tmid.as_deref() == tmid
    }

    /// An attempt may have posted it, and `ws` holds the message.
    fn is_held(&self, ws: &rustket_core::Workspace) -> bool {
        let posted = self.kept.as_ref().and_then(|k| k.posted.as_ref());
        posted.is_some_and(|p| p.is_held(ws))
    }

    /// Bytes this entry holds only to be sent again.
    fn kept_bytes(&self) -> usize {
        match (&self.failed, &self.kept) {
            (Some(_), Some(k)) => match &k.file.source {
                Source::Bytes(b) => b.len(),
                Source::Path(_) => 0,
            },
            _ => 0,
        }
    }
}

/// File names of every running or failed upload of `server`, to be shown
/// now. What is written down is [`running_names_for_disk`].
pub fn running_names(server: &str) -> Vec<String> {
    running()
        .values()
        .filter(|r| r.server == server)
        .map(|r| r.transfer.name.clone())
        .collect()
}

/// The running uploads of `server` as the next start reports them when the
/// app quits meanwhile (`crate::cache::on_quit`): by file name, and without it
/// where the room's plaintext is not written to disk.
pub fn running_names_for_disk(ws: &rustket_core::Workspace, server: &str) -> Vec<String> {
    running()
        .values()
        .filter(|r| r.server == server && r.failed.is_none())
        .map(|r| {
            if crate::cache::room_plaintext_on_disk(ws, &r.rid) == Some(true) {
                r.transfer.name.clone()
            } else {
                t!("room_composer.upload.nameless").into_owned()
            }
        })
        .collect()
}

/// Adds a running upload. Its handle is not aborted when the composer goes
/// away: only Cancel and [`cancel_server`] stop an upload.
fn register(
    server: &str,
    rid: &str,
    tmid: Option<&str>,
    transfer: Transfer,
    handle: iced::task::Handle,
    kept: Option<Kept>,
    confirming: Option<Confirming>,
) {
    running().insert(
        transfer.id,
        Running {
            server: server.to_owned(),
            rid: rid.to_owned(),
            tmid: tmid.map(str::to_owned),
            transfer,
            handle,
            kept,
            confirming,
            failed: None,
        },
    );
}

fn set_progress(id: u64, sent: u64, total: u64) {
    if let Some(r) = running().get_mut(&id) {
        r.transfer.sent = sent;
        r.transfer.total = total;
    }
}

/// Aborts every running upload of `server` and drops the failed ones (sign-out,
/// server removed): an upload must not keep posting with the credentials of a
/// session that is gone, and its result would be discarded anyway.
pub fn cancel_server(server: &str) {
    running().retain(|_, r| {
        if r.server == server {
            r.handle.abort();
        }
        r.server != server
    });
}

/// Registers a running upload of `server` named `name` that never ends on
/// its own (tests of the modules that cancel or report uploads).
#[cfg(test)]
pub(crate) fn register_pending(server: &str, name: &str) -> iced::task::Handle {
    register_pending_in(server, "R1", name)
}

#[cfg(test)]
pub(crate) fn register_pending_in(server: &str, rid: &str, name: &str) -> iced::task::Handle {
    let (_task, handle) =
        Task::<Message>::future(futures::future::pending::<Message>()).abortable();
    let id = NEXT_TRANSFER.fetch_add(1, Ordering::Relaxed);
    register(
        server,
        rid,
        None,
        Transfer {
            id,
            name: name.to_owned(),
            sent: 0,
            total: 1,
        },
        handle.clone(),
        None,
        None,
    );
    handle
}

/// A failed upload of a pasted file of room `rid` for tests.
#[cfg(test)]
pub(crate) fn register_failed(server: &str, rid: &str, name: &str, why: &str, message: &str) {
    let file = load_bytes(
        name.into(),
        "text/plain".into(),
        Arc::new(b"data".to_vec()),
        &Settings::default(),
    );
    let kept = Kept {
        file,
        description: None,
        message: (!message.is_empty()).then(|| message.to_owned()),
        readable: false,
        sealed: false,
        stamp: None,
        posted: None,
        no_picture: false,
    };
    let (_, handle) = Task::<()>::none().abortable();
    let transfer = Transfer {
        id: NEXT_TRANSFER.fetch_add(1, Ordering::Relaxed),
        name: name.into(),
        sent: 0,
        total: 4,
    };
    let id = transfer.id;
    register(server, rid, None, transfer, handle, Some(kept), None);
    fail(id, why.into(), None);
}

/// Drops the pasted picture of failed upload `id`, as too many of them do.
#[cfg(test)]
pub(crate) fn drop_picture(id: u64) {
    let mut one = BTreeMap::from_iter(running().remove_entry(&id));
    drop_oldest_bytes(&mut one, 0);
    running().append(&mut one);
}

/// Removes a finished or cancelled upload; its file name.
fn finish(id: u64) -> Option<String> {
    running().remove(&id).map(|r| r.transfer.name)
}

/// An upload failed: what it was started with is kept. `posted`: it may have
/// been posted all the same. Its file name.
fn fail(id: u64, why: String, posted: Option<PostedFile>) -> Option<String> {
    let mut all = running();
    let r = all.get_mut(&id)?;
    let name = r.transfer.name.clone();
    let Some(k) = &mut r.kept else {
        all.remove(&id);
        return Some(name);
    };
    k.file.thumb = None;
    k.posted = posted;
    r.failed = Some(Failed { why, told: false });
    drop_oldest_bytes(&mut all, MAX_KEPT_BYTES);
    Some(name)
}

/// The uploads of `server` whose message came by itself, by the stream or a
/// resync, end as posted; one that runs again only as long as its new confirm
/// has not begun, and one that failed only once that was told ([`done_effect`]
/// looks itself).
pub fn arrived(server: &str, ws: &rustket_core::Workspace) {
    running().retain(|_, r| {
        let there = r.server == server
            && r.is_held(ws)
            && match &r.failed {
                Some(f) => f.told,
                None => r.confirming.as_ref().is_none_or(Confirming::ends),
            };
        if there {
            r.handle.abort();
        }
        !there
    });
}

/// Drops the oldest pasted files of failed uploads until those left fit in
/// `max` bytes; their lines and texts stay.
fn drop_oldest_bytes(all: &mut BTreeMap<u64, Running>, max: usize) {
    let mut held: usize = all.values().map(Running::kept_bytes).sum();
    for r in all.values_mut() {
        if held <= max {
            return;
        }
        let bytes = r.kept_bytes();
        if bytes == 0 {
            continue;
        }
        if let Some(k) = &mut r.kept {
            k.no_picture = true;
            k.file.source = Source::Bytes(Arc::default());
            held -= bytes;
        }
    }
}

/// Takes a failed upload that can be sent again.
fn take_failed(id: u64) -> Option<Kept> {
    let mut all = running();
    all.get(&id)
        .filter(|r| r.failed.is_some() && r.kept.as_ref().is_some_and(Kept::can_retry))?;
    all.remove(&id)?.kept
}

/// The name and the parts of a failed upload, left where it is.
fn peek_failed(id: u64) -> Option<(String, Kept)> {
    let all = running();
    let r = all.get(&id).filter(|r| r.failed.is_some())?;
    Some((r.transfer.name.clone(), r.kept.clone()?))
}

/// The file of upload `id` as it is on the disk now: an error where it is
/// gone, or changed since an earlier attempt (the next one sends it as it is).
async fn check_on_disk(id: u64, path: &Path) -> rocketchat::Result<()> {
    let error =
        |text: std::borrow::Cow<'_, str>| Err(crate::e2e::outgoing::local_error(text.into_owned()));
    let Ok(meta) = tokio::fs::metadata(path).await else {
        return error(t!("room_composer.upload.file_gone"));
    };
    let now: Stamp = (meta.len(), meta.modified().ok());
    let mut all = running();
    let Some(k) = all.get_mut(&id).and_then(|r| r.kept.as_mut()) else {
        return Ok(());
    };
    let before = k.stamp.replace(now);
    k.file.size = now.0;
    if before.is_some_and(|b| b != now) {
        return error(t!("room_composer.upload.file_changed"));
    }
    Ok(())
}

/// The outcome of an upload whose composer is gone (room switched, thread
/// closed): the message is applied, a failure becomes a toast instead of
/// getting lost.
pub fn orphan_result(msg: Message, ws: &mut rustket_core::Workspace) -> Option<Effect> {
    match msg {
        Message::Done(id, name, r) => done_effect(id, name, r, ws),
        Message::AsksPlain(q) => {
            q.answer(ws);
            None
        }
        Message::AsksAgain(q) => {
            q.answer(ws);
            None
        }
        _ => None,
    }
}

/// The question of a transfer that goes as it is: may its file be sent, and
/// later be confirmed with its texts? Dropped unanswered, it may not.
#[derive(Clone)]
pub struct AskPlain {
    rid: String,
    /// The person agreed that this file goes out readable from an encrypted
    /// room.
    readable: bool,
    step: PlainStep,
    /// What the server said of the room, once it was read.
    said: Option<RoomSaid>,
    reply: Arc<Mutex<Option<PlainReply>>>,
}

/// Yes (or the room is to be read first), or why not.
type PlainReply = oneshot::Sender<Result<PlainNext, String>>;

impl std::fmt::Debug for AskPlain {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AskPlain").finish_non_exhaustive()
    }
}

impl AskPlain {
    /// Answers by the room as it is now, with why not.
    fn answer(&self, ws: &mut rustket_core::Workspace) {
        let reply = self
            .reply
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(reply) = reply {
            let _ = reply.send(crate::e2e::outgoing::goes_plain(
                ws,
                &self.rid,
                self.readable,
                self.step,
                self.said,
            ));
        }
    }
}

/// The question of a transfer that looked for the message of an earlier attempt
/// and found none: how does its room take the file now? Dropped unanswered, not
/// at all.
#[derive(Clone)]
pub struct AskAgain {
    id: u64,
    reply: Arc<Mutex<Option<oneshot::Sender<Way>>>>,
}

/// Encrypted by this manager, or as it is; or why it does not go.
type Way = Result<Option<E2eManager>, String>;

impl std::fmt::Debug for AskAgain {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AskAgain").finish_non_exhaustive()
    }
}

impl AskAgain {
    fn answer(&self, ws: &rustket_core::Workspace) {
        let mut all = running();
        let Some(r) = all.get_mut(&self.id) else {
            return;
        };
        let Some(k) = &mut r.kept else {
            return;
        };
        k.posted = k.posted.take().map(PostedFile::not_found);
        let way = way(ws, &r.rid, crate::e2e::outgoing::upload_mode(ws, &r.rid), k);
        k.sealed |= matches!(way, Ok(Some(_)));
        let reply = self
            .reply
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(reply) = reply {
            let _ = reply.send(way);
        }
    }
}

/// How the file of a failed upload goes to `rid`, which takes files by `mode`.
fn way(
    ws: &rustket_core::Workspace,
    rid: &str,
    mode: crate::e2e::outgoing::UploadMode,
    kept: &Kept,
) -> Way {
    use crate::e2e::outgoing::UploadMode;
    if !rustket_core::permissions::can_upload(ws, rid) {
        return Err(t!("room_composer.upload.disabled").into_owned());
    }
    if kept.no_picture {
        return Err(t!("room_composer.upload.picture_dropped").into_owned());
    }
    match mode {
        UploadMode::Refused(why) => Err(why),
        UploadMode::Plain | UploadMode::Readable if kept.sealed => {
            Err(t!("room_composer.upload.only_encrypted").into_owned())
        }
        // The next retry has the dialog ask.
        UploadMode::Readable if !kept.readable => {
            Err(t!("e2e.upload_encryption_changed").into_owned())
        }
        UploadMode::Encrypt(m) => Ok(Some(m)),
        UploadMode::Plain | UploadMode::Readable => Ok(None),
    }
}

fn done_effect(
    id: u64,
    name: String,
    r: Res<Box<rocketchat::models::Message>>,
    ws: &mut rustket_core::Workspace,
) -> Option<Effect> {
    match r {
        Ok(m) => {
            ws.apply_message(*m);
            None
        }
        // The stream brought the message before its answer was lost.
        Err(_) if running().get(&id).is_some_and(|r| r.is_held(ws)) => {
            finish(id);
            None
        }
        Err(e) => {
            if let Some(f) = running().get_mut(&id).and_then(|r| r.failed.as_mut()) {
                f.told = true;
            }
            Some(Effect::Toast(
                BannerKind::Error,
                t!("room_composer.upload.failed", name = name).into_owned(),
                e.user_text(),
            ))
        }
    }
}

#[derive(Debug, Default)]
pub struct Uploads {
    pub dialog: Option<Dialog>,
}

/// Transfer ids are unique per process: a transfer of a closed (and reopened)
/// composer can never be confused with a new one.
static NEXT_TRANSFER: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone)]
pub enum Message {
    /// Attach button: open the file chooser.
    Attach,
    /// Chosen or dropped paths.
    Paths(Vec<PathBuf>),
    /// Files read (metadata, thumbnails) and validated.
    Loaded(Vec<PendingFile>),
    /// Image bytes from the clipboard (PNG).
    ClipboardImage(Option<Arc<Vec<u8>>>),
    Name(String),
    Description(String),
    Text(String),
    /// Upload the current file of the dialog.
    Send,
    /// The same for a file that goes out readable from an encrypted room: the
    /// button beside the warning.
    SendReadable,
    /// The same button under the room's open question, for the reason it was
    /// shown with: the yes holds for the room.
    SendAgreed(rustket_core::e2e::memory::Why),
    /// The `@all`/`@here` confirmation of the message: upload anyway, or
    /// back to the dialog.
    BroadConfirmed,
    BroadCancelled,
    /// Members online for the `@here` confirmation (its `seq`).
    OnlineCount(u64, Res<u64>),
    /// Skip the current file.
    Skip,
    /// Close the dialog, dropping every queued file.
    Close,
    /// Progress of a transfer (the registry is updated by the upload).
    Progress(u64, u64, u64),
    /// A transfer that goes as it is is about to send its file, or to
    /// confirm it.
    AsksPlain(AskPlain),
    /// A transfer found no message of an earlier attempt and goes out again.
    AsksAgain(AskAgain),
    /// A transfer finished (id, file name, result).
    Done(u64, String, Res<Box<rocketchat::models::Message>>),
    Cancel(u64),
    /// Sends a failed upload again.
    Retry(u64),
    /// Drops a failed upload.
    Discard(u64),
    /// Copies what was typed with a failed upload.
    CopyTexts(u64),
}

impl Uploads {
    pub fn is_dialog_open(&self) -> bool {
        self.dialog.is_some()
    }

    /// What dismissing the dialog does: back from the confirmation, else
    /// close.
    pub fn dismiss(&self) -> Message {
        if self.dialog.as_ref().is_some_and(|d| d.confirm.is_some()) {
            Message::BroadCancelled
        } else {
            Message::Close
        }
    }

    pub fn update(
        &mut self,
        msg: Message,
        ctx: &mut UpdateCtx<'_>,
        tmid: Option<&str>,
    ) -> Action<Message> {
        match msg {
            Message::Attach => {
                if !rustket_core::permissions::can_upload(ctx.workspace, ctx.rid) {
                    return Action::effect(toast_error(
                        t!("room_composer.upload.disabled").into_owned(),
                    ));
                }
                Action::task(pick_files())
            }
            Message::Paths(paths) => {
                if paths.is_empty() {
                    return Action::none();
                }
                let settings = ctx.workspace.settings().clone();
                Action::task(Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || {
                            paths
                                .iter()
                                .filter_map(|p| load_path(p, &settings))
                                .collect::<Vec<_>>()
                        })
                        .await
                        .unwrap_or_default()
                    },
                    Message::Loaded,
                ))
            }
            Message::ClipboardImage(Some(bytes)) => {
                let settings = ctx.workspace.settings().clone();
                let name = format!(
                    "clipboard-{}.png",
                    chrono::Local::now().format("%Y%m%d-%H%M%S")
                );
                Action::task(Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || {
                            vec![load_bytes(name, "image/png".into(), bytes, &settings)]
                        })
                        .await
                        .unwrap_or_default()
                    },
                    Message::Loaded,
                ))
            }
            Message::ClipboardImage(None) => Action::none(),
            Message::Loaded(files) => {
                match &mut self.dialog {
                    Some(d) => d.queue.extend(files),
                    None => self.dialog = Dialog::new(files),
                }
                Action::none()
            }
            Message::Name(s) => {
                if let Some(d) = &mut self.dialog {
                    d.name = s;
                }
                Action::none()
            }
            Message::Description(s) => {
                if let Some(d) = &mut self.dialog {
                    d.description = s;
                }
                Action::none()
            }
            Message::Text(s) => {
                if let Some(d) = &mut self.dialog {
                    d.message = s;
                    // A changed message is checked again.
                    d.broad_ok = false;
                }
                Action::none()
            }
            Message::Skip => {
                if let Some(d) = &mut self.dialog
                    && !d.advance()
                {
                    self.dialog = None;
                }
                Action::none()
            }
            Message::Close => {
                self.dialog = None;
                Action::none()
            }
            Message::SendAgreed(why) => {
                if self.dialog.is_none() || !ctx.workspace.agree_to_readable(ctx.rid, why) {
                    return Action::none();
                }
                self.update(Message::SendReadable, ctx, tmid)
            }
            Message::SendReadable => {
                let Some(d) = &mut self.dialog else {
                    return Action::none();
                };
                d.readable_ok = true;
                self.update(Message::Send, ctx, tmid)
            }
            Message::Send => {
                let Some(d) = &mut self.dialog else {
                    return Action::none();
                };
                // One look for the whole step: the keys' manager changes
                // beside it.
                let mode = crate::e2e::outgoing::upload_mode(ctx.workspace, ctx.rid);
                // The dialog shows the warning and its button from now on.
                if !d.readable_ok && matches!(mode, crate::e2e::outgoing::UploadMode::Readable) {
                    return Action::none();
                }
                let Some(file) = d.current().cloned() else {
                    return Action::none();
                };
                if file.error.is_some() {
                    return Action::none();
                }
                // Mention groups expand first, as in the composer: the
                // `@all` check and the upload see the same text.
                let text = caption(ctx.workspace, ctx.server_id, ctx.rid, &d.message);
                // Both texts stay in the dialog. An encrypted upload's
                // caption must also fit once encrypted (the upload checks
                // the whole message again before the file goes out).
                if super::composer::text::too_many_bytes(&text)
                    || super::composer::text::too_many_bytes(d.description.trim())
                    || (matches!(mode, crate::e2e::outgoing::UploadMode::Encrypt(_))
                        && crate::e2e::outgoing::too_large(ctx.workspace, ctx.rid, &text))
                {
                    return Action::effect(super::composer::too_many_bytes());
                }
                if !d.broad_ok
                    && ctx.prefs.confirm_broad_mentions
                    && let Some(mut c) =
                        super::composer::broad::broad_check(ctx.workspace, ctx.rid, &text)
                {
                    d.broad_seq += 1;
                    c.seq = d.broad_seq;
                    let task = if c.here {
                        let (rid, seq) = (ctx.rid.to_owned(), c.seq);
                        ctx.rest_task(
                            move |rest| async move {
                                rest.room_member_total(&rid, &["online"]).await
                            },
                            move |r| Message::OnlineCount(seq, r),
                        )
                    } else {
                        Task::none()
                    };
                    d.confirm = Some(c);
                    return Action::task(task);
                }
                // Encrypted rooms: encrypted upload, or refused (§7.8).
                let e2e = match mode {
                    crate::e2e::outgoing::UploadMode::Refused(why) => {
                        return Action::effect(toast_error(why));
                    }
                    crate::e2e::outgoing::UploadMode::Encrypt(m) => Some(m),
                    crate::e2e::outgoing::UploadMode::Plain
                    | crate::e2e::outgoing::UploadMode::Readable => None,
                };
                // Keep the file (and the edited fields) when it cannot go out now.
                let Some(rest) = ctx.rest() else {
                    return Action::effect(toast_error(
                        t!("room_composer.upload.not_connected").into_owned(),
                    ));
                };
                let name = match d.name.trim() {
                    "" => file.name.clone(),
                    n => n.to_owned(),
                };
                let description = Some(d.description.trim().to_owned()).filter(|s| !s.is_empty());
                let message = Some(text).filter(|s| !s.is_empty());
                let readable = d.readable_ok;
                let (stamp, posted) = match d.failed.take() {
                    Some((id, stamp, posted)) => {
                        finish(id);
                        (stamp, posted)
                    }
                    None => (None, None),
                };
                if !d.advance() {
                    self.dialog = None;
                }
                let kept = Kept {
                    file,
                    description,
                    message,
                    readable,
                    sealed: false,
                    stamp,
                    posted,
                    no_picture: false,
                };
                Action::task(launch(ctx, tmid, rest, name, kept, e2e))
            }
            Message::Retry(id) => self.retry(id, ctx, tmid),
            Message::Discard(id) => {
                let mut all = running();
                if all.get(&id).is_some_and(|r| r.failed.is_some()) {
                    all.remove(&id);
                }
                Action::none()
            }
            Message::CopyTexts(id) => match peek_failed(id).and_then(|(_, k)| k.texts()) {
                Some(texts) => Action::task(iced::clipboard::write(texts)),
                None => Action::none(),
            },
            Message::BroadConfirmed => {
                let Some(d) = &mut self.dialog else {
                    return Action::none();
                };
                if d.confirm.take().is_none() {
                    return Action::none();
                }
                d.broad_ok = true;
                self.update(Message::Send, ctx, tmid)
            }
            Message::BroadCancelled => {
                if let Some(d) = &mut self.dialog {
                    d.confirm = None;
                }
                Action::none()
            }
            Message::OnlineCount(seq, r) => {
                match r {
                    Ok(n) => {
                        if let Some(c) = self
                            .dialog
                            .as_mut()
                            .and_then(|d| d.confirm.as_mut())
                            .filter(|c| c.seq == seq)
                        {
                            c.online = Some(n.saturating_sub(1));
                        }
                    }
                    Err(e) => tracing::debug!(error = %e, "online member count failed"),
                }
                Action::none()
            }
            // Only redraws: the upload keeps the registry up to date.
            Message::Progress(..) => Action::none(),
            Message::AsksPlain(q) => {
                q.answer(ctx.workspace);
                Action::none()
            }
            Message::AsksAgain(q) => {
                q.answer(ctx.workspace);
                Action::none()
            }
            Message::Done(id, name, result) => match done_effect(id, name, result, ctx.workspace) {
                Some(e) => Action::effect(e),
                None => Action::none(),
            },
            Message::Cancel(id) => {
                if let Some(r) = running().remove(&id) {
                    r.handle.abort();
                }
                Action::none()
            }
        }
    }

    /// A failed upload goes the way of a first one: whether and how its room
    /// takes it is asked anew. What was confirmed for its text (`@all`) and for
    /// itself ("Send unencrypted") holds; a file that would go out readable
    /// without that word is in the dialog again, under the warning. One that was
    /// to go out encrypted never goes out readable. Refused, or its dialog
    /// closed, it stays as it is. One that may have been posted is looked for
    /// first ([`AskAgain`]).
    fn retry(&mut self, id: u64, ctx: &mut UpdateCtx<'_>, tmid: Option<&str>) -> Action<Message> {
        use crate::e2e::outgoing::UploadMode;
        let Some((name, kept)) = peek_failed(id).filter(|(_, k)| k.can_retry()) else {
            return Action::none();
        };
        // Its message is looked for before any question of the room.
        let e2e = if kept.may_be_there() {
            None
        } else {
            let mode = crate::e2e::outgoing::upload_mode(ctx.workspace, ctx.rid);
            let text = kept.message.as_deref().unwrap_or_default();
            match &mode {
                // The dialog is not drawn where the composer is a notice.
                UploadMode::Readable
                    if !kept.readable
                        && !kept.sealed
                        && rustket_core::permissions::can_upload(ctx.workspace, ctx.rid) =>
                {
                    if self.dialog.is_none()
                        && let Some(mut d) = Dialog::new(vec![kept.file])
                    {
                        d.name = name;
                        d.description = kept.description.unwrap_or_default();
                        d.message = kept.message.unwrap_or_default();
                        d.broad_ok = true;
                        d.failed = Some((id, kept.stamp, kept.posted));
                        self.dialog = Some(d);
                    }
                    return Action::none();
                }
                UploadMode::Encrypt(_)
                    if crate::e2e::outgoing::too_large(ctx.workspace, ctx.rid, text) =>
                {
                    return Action::effect(super::composer::too_many_bytes());
                }
                _ => {}
            }
            match way(ctx.workspace, ctx.rid, mode, &kept) {
                Ok(e2e) => e2e,
                Err(why) => return Action::effect(toast_error(why)),
            }
        };
        let Some(rest) = ctx.rest() else {
            return Action::effect(toast_error(
                t!("room_composer.upload.not_connected").into_owned(),
            ));
        };
        if take_failed(id).is_none() {
            return Action::none();
        }
        Action::task(launch(ctx, tmid, rest, name, kept, e2e))
    }

    /// Progress rows of the running uploads of this composer, and the lines of
    /// the failed ones.
    pub fn transfers_view<'a>(
        &self,
        server: &str,
        rid: &str,
        tmid: Option<&str>,
    ) -> Option<Element<'a, Message>> {
        let (failed, transfers) = strip(server, rid, tmid);
        if transfers.is_empty() && failed.is_empty() {
            return None;
        }
        let failed = failed
            .into_iter()
            .map(|f| (f.id, failed_row(f, &rust_i18n::locale())));
        let rows = failed.chain(transfers.into_iter().map(|t| (t.id, transfer_row(t))));
        let list = rustket_ui::widget::keyed_list().spacing(SPACE_1);
        let rows = rows.fold(list, |list, (id, row)| list.push(id, row));
        // A whole folder may fail: the message field stays in sight.
        Some(
            container(scrollable(rows.width(Length::Fill)).height(Length::Shrink))
                .max_height(MAX_STRIP_HEIGHT)
                .into(),
        )
    }

    /// The upload dialog, while open. `seen`: [`crate::room::ViewCtx::uncovered`].
    pub fn dialog_view<'a>(
        &'a self,
        ws: &rustket_core::Workspace,
        rid: &str,
        seen: u64,
    ) -> Option<Element<'a, Message>> {
        let d = self.dialog.as_ref()?;
        if let Some(c) = &d.confirm {
            return Some(super::composer::broad::dialog(
                c,
                Message::BroadCancelled,
                Message::BroadConfirmed,
            ));
        }
        let file = d.current()?;
        // Said before the file goes out readable, with a button of its own.
        let question = crate::e2e::outgoing::open_question(ws, rid);
        let warning = match question {
            Some(why) => Some(crate::e2e::outgoing::ask_with_help(
                why,
                crate::e2e::outgoing::ask_help(ws, why),
                &rust_i18n::locale(),
            )),
            None => crate::e2e::outgoing::file_goes_readable(ws, rid)
                .then(|| t!("room_composer.upload.readable").into_owned()),
        };
        let send = file.error.is_none().then_some(Message::Send);
        let preview: Element<'a, Message> = match &file.thumb {
            Some(h) => container(image(h.clone()).height(Length::Fixed(180.0)))
                .center_x(Length::Fill)
                .into(),
            None => file_preview(&file.name, &file.mime),
        };
        let mut body = column![
            preview,
            text(t!(
                "room_composer.upload.size",
                size = human_size(file.size)
            ))
            .size(TEXT_CAPTION)
            .style(style::text_secondary),
            field(
                t!("room_composer.upload.file_name").into_owned(),
                text_input("", &d.name)
                    .on_input(Message::Name)
                    .style(style::text_input)
                    .padding([8, 10])
                    .into()
            ),
            field(
                t!("room_composer.upload.description").into_owned(),
                text_input(&t!("room_composer.upload.description_hint"), &d.description)
                    .on_input(Message::Description)
                    .style(style::text_input)
                    .padding([8, 10])
                    .into()
            ),
            field(
                t!("room_composer.upload.message").into_owned(),
                text_input(&t!("room_composer.upload.message_hint"), &d.message)
                    .on_input(Message::Text)
                    .style(style::text_input)
                    .padding([8, 10])
                    .into()
            ),
        ]
        .spacing(SPACE_3);
        if let Some(err) = &file.error {
            body = body.push(
                row![
                    icon(Icon::TriangleAlert)
                        .size(14.0)
                        .style(style::text_danger),
                    text(err.as_str())
                        .size(TEXT_SMALL)
                        .style(style::text_danger),
                ]
                .spacing(SPACE_2)
                .align_y(Alignment::Center),
            );
        }
        let readable = warning.is_some();
        if let Some(warning) = warning.filter(|_| file.error.is_none()) {
            body = body.push(
                row![
                    icon(Icon::LockOpen).size(14.0).style(style::text_danger),
                    text(warning)
                        .size(TEXT_SMALL)
                        .style(style::text_danger)
                        // Thai has no spaces to break at.
                        .wrapping(text::Wrapping::WordOrGlyph)
                        .width(Length::Fill),
                ]
                .spacing(SPACE_2)
                .align_y(Alignment::Center),
            );
        }
        let more = d.queue.len().saturating_sub(1);
        let title = if more > 0 {
            t!("room_composer.upload.title_more", count = more).into_owned()
        } else {
            t!("room_composer.upload.title").into_owned()
        };
        let mut actions: Vec<Element<'a, Message>> = Vec::new();
        if more > 0 {
            actions.push(action_button(
                t!("room_composer.upload.skip"),
                style::button_secondary,
                Some(Message::Skip),
            ));
        }
        actions.push(action_button(
            t!("room_composer.upload.cancel"),
            style::button_secondary,
            Some(Message::Close),
        ));
        // Enter does not press the button beside the warning.
        let enter = send.clone().filter(|_| !readable);
        actions.push(if readable {
            let send = send.map(|_| question.map_or(Message::SendReadable, Message::SendAgreed));
            // "Send" may have stood there when the room changed.
            rustket_ui::widget::settle(
                action_button(
                    t!("room_composer.upload.send_readable"),
                    style::button_danger,
                    send,
                ),
                (rid, question, seen),
            )
        } else {
            action_button(t!("room_composer.upload.send"), style::button_primary, send)
        });
        Some(rustket_ui::widget::enter_key(
            rustket_ui::widget::dialog(
                title,
                body,
                // On more than one line where they do not fit beside each other.
                vec![action_row(actions)],
                Some(Message::Close),
            ),
            enter,
        ))
    }
}

/// The dialog's buttons, on more than one line where they need it.
fn action_row(actions: Vec<Element<'_, Message>>) -> Element<'_, Message> {
    row(actions)
        .spacing(SPACE_2)
        .align_y(Alignment::Center)
        .wrap()
        .vertical_spacing(SPACE_2)
        .align_x(iced::alignment::Horizontal::Right)
        .into()
}

/// A button of the dialog: its label breaks in a narrow window, unlike that of
/// `primary_button` and its like.
fn action_button<'a>(
    label: impl Into<String>,
    look: fn(&iced::Theme, iced::widget::button::Status) -> iced::widget::button::Style,
    on_press: Option<Message>,
) -> Element<'a, Message> {
    let label = text(label.into())
        .font(rustket_ui::theme::font_medium())
        .wrapping(text::Wrapping::WordOrGlyph);
    let button = iced::widget::button(label)
        .padding([8, 12])
        .style(look)
        .on_press_maybe(on_press.clone());
    rustket_ui::widget::focus_ring(button, on_press).into()
}

fn field<'a>(label: String, input: Element<'a, Message>) -> Element<'a, Message> {
    column![
        text(label).size(TEXT_CAPTION).style(style::text_secondary),
        input
    ]
    .spacing(SPACE_1)
    .into()
}

/// The upload's message as sent: trimmed, mention groups expanded (the
/// dialog keeps what was typed).
pub(super) fn caption(
    ws: &rustket_core::Workspace,
    server: &rustket_core::ServerId,
    rid: &str,
    message: &str,
) -> String {
    let typed = message.trim();
    super::composer::expand_groups(ws, server, rid, typed)
        .map_or_else(|| typed.to_owned(), |e| e.text)
}

fn toast_error(body: String) -> Effect {
    Effect::Toast(
        BannerKind::Error,
        t!("room_composer.upload.error_title").into_owned(),
        body,
    )
}

/// Opens the system file chooser (xdg portal on Linux); never blocks.
fn pick_files() -> Task<Message> {
    let title = t!("room_composer.upload.choose").into_owned();
    Task::perform(
        async move {
            rfd::AsyncFileDialog::new()
                .set_title(title)
                .pick_files()
                .await
                .map(|files| files.iter().map(|f| f.path().to_path_buf()).collect())
                .unwrap_or_default()
        },
        Message::Paths,
    )
}

/// Files copied in a file manager (`Paths`) or an image as PNG
/// (`ClipboardImage(Some)`); `ClipboardImage(None)` when the clipboard holds
/// neither. Blocking work runs off the UI thread.
pub fn clipboard_contents() -> Task<Message> {
    Task::perform(
        async {
            tokio::task::spawn_blocking(|| {
                let mut cb = arboard::Clipboard::new().ok()?;
                if let Ok(files) = cb.get().file_list()
                    && !files.is_empty()
                {
                    return Some(Message::Paths(files));
                }
                let img = cb.get_image().ok()?;
                let rgba = ::image::RgbaImage::from_raw(
                    u32::try_from(img.width).ok()?,
                    u32::try_from(img.height).ok()?,
                    img.bytes.into_owned(),
                )?;
                let mut png = Vec::new();
                rgba.write_to(
                    &mut std::io::Cursor::new(&mut png),
                    ::image::ImageFormat::Png,
                )
                .ok()?;
                Some(Message::ClipboardImage(Some(Arc::new(png))))
            })
            .await
            .ok()
            .flatten()
            .unwrap_or(Message::ClipboardImage(None))
        },
        std::convert::identity,
    )
}

/// Why a file cannot be uploaded according to the server settings (the
/// core's `upload_block`), as the sentence the dialog shows.
pub fn validate(settings: &Settings, mime: &str, size: u64) -> Option<String> {
    use rustket_core::files::UploadBlock;
    Some(
        match rustket_core::files::upload_block(settings, mime, size)? {
            UploadBlock::Disabled => t!("room_composer.upload.disabled").into_owned(),
            UploadBlock::Empty => t!("room_composer.upload.empty").into_owned(),
            UploadBlock::TooLarge { max } => {
                t!("room_composer.upload.too_large", max = human_size(max)).into_owned()
            }
            UploadBlock::TypeNotAllowed => {
                t!("room_composer.upload.type_not_allowed", mime = mime).into_owned()
            }
        },
    )
}

fn load_path(path: &Path, settings: &Settings) -> Option<PendingFile> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let name = path.file_name()?.to_string_lossy().into_owned();
    let mime = mime_for(&name).to_owned();
    let size = meta.len();
    let thumb = (mime.starts_with("image/") && mime != "image/svg+xml" && size <= THUMB_MAX_BYTES)
        .then(|| std::fs::read(path).ok())
        .flatten()
        .and_then(|b| crate::images::decode(&b, THUMB_PX).ok())
        .map(|l| l.handle);
    Some(PendingFile {
        error: validate(settings, &mime, size),
        name,
        mime,
        size,
        source: Source::Path(path.to_owned()),
        thumb,
    })
}

pub(super) fn load_bytes(
    name: String,
    mime: String,
    bytes: Arc<Vec<u8>>,
    settings: &Settings,
) -> PendingFile {
    let size = bytes.len() as u64;
    let thumb = crate::images::decode(&bytes, THUMB_PX)
        .ok()
        .map(|l| l.handle);
    PendingFile {
        error: validate(settings, &mime, size),
        name,
        mime,
        size,
        source: Source::Bytes(bytes),
        thumb,
    }
}

/// Starts an upload and enters it among the running ones.
fn launch(
    ctx: &UpdateCtx<'_>,
    tmid: Option<&str>,
    rest: RestClient,
    name: String,
    mut kept: Kept,
    e2e: Option<E2eManager>,
) -> Task<Message> {
    kept.sealed |= e2e.is_some();
    let id = NEXT_TRANSFER.fetch_add(1, Ordering::Relaxed);
    let confirming = Confirming::new(ctx.workspace, ctx.rid, tmid, kept.posted.clone());
    let (task, handle) = start(
        id,
        rest,
        ctx.rid.to_owned(),
        tmid.map(str::to_owned),
        kept.file.clone(),
        name.clone(),
        kept.description.clone(),
        kept.message.clone(),
        e2e,
        kept.readable,
        confirming.clone(),
        kept.posted.clone().filter(PostedFile::may_be_there),
    )
    .abortable();
    let transfer = Transfer {
        id,
        name,
        sent: 0,
        total: kept.file.size,
    };
    // The task runs only once this update returns: registered before it can
    // finish (it removes itself).
    let server = ctx.server_id.as_str();
    let (kept, confirming) = (Some(kept), Some(confirming));
    register(server, ctx.rid, tmid, transfer, handle, kept, confirming);
    task
}

/// Runs one upload, reporting progress (whole percents) and the result.
/// `posted`: an earlier attempt may have posted the file. Its message is looked
/// for, and with it the upload has its result; else the room is asked how it
/// goes out ([`AskAgain`]).
#[allow(clippy::too_many_arguments)]
fn start(
    id: u64,
    rest: RestClient,
    rid: String,
    tmid: Option<String>,
    file: PendingFile,
    name: String,
    description: Option<String>,
    message: Option<String>,
    e2e: Option<E2eManager>,
    readable: bool,
    confirming: Confirming,
    posted: Option<PostedFile>,
) -> Task<Message> {
    let (tx, rx) = futures::channel::mpsc::unbounded::<(u64, u64)>();
    let last = Arc::new(AtomicU64::new(u64::MAX));
    let progress: ProgressFn = Arc::new(move |sent, total| {
        let pct = (sent * 100).checked_div(total).unwrap_or(100);
        if last.swap(pct, Ordering::Relaxed) != pct {
            set_progress(id, sent, total);
            let _ = tx.unbounded_send((sent, total));
        }
    });
    let (ask, asked) = futures::channel::mpsc::unbounded();
    let looks = rest.clone();
    let (asks_again, confirms) = (ask.clone(), confirming.clone());
    let upload = async move |e2e: Option<E2eManager>| {
        if let Source::Path(p) = &file.source {
            check_on_disk(id, p).await?;
        }
        if let Some(mgr) = e2e {
            let data = match &file.source {
                Source::Bytes(b) => b.as_ref().clone(),
                Source::Path(p) => tokio::fs::read(p).await?,
            };
            let caption = message.unwrap_or_default();
            return crate::e2e::outgoing::upload(
                mgr,
                rest,
                rid,
                tmid,
                name,
                file.mime.clone(),
                data,
                caption,
                description,
                Some(progress),
                &confirms,
            )
            .await;
        }
        // Before the file leaves, and again before its confirm.
        let may_go = |step| ask_plain(&ask, &rest, &rid, readable, step);
        may_go(PlainStep::Leaves).await?;
        let source = match &file.source {
            Source::Bytes(b) => UploadSource::Bytes(Bytes::from(b.as_ref().clone())),
            Source::Path(p) => {
                let f = tokio::fs::File::open(p).await?;
                let len = f.metadata().await?.len();
                UploadSource::Stream {
                    stream: file_stream(f),
                    len,
                }
            }
        };
        let mut req = UploadRequest::new(name, file.mime.clone(), Vec::<u8>::new());
        req.source = source;
        req.description = description;
        req.msg = message;
        req.tmid = tmid;
        req.progress = Some(progress);
        confirms
            .send_plain_file(&rest, req, may_go(PlainStep::Confirm))
            .await
    };
    let transfer = async move {
        let mut e2e = e2e;
        if let Some(file) = posted {
            match file.look(&looks).await {
                Ok(Some(there)) => return Ok(there),
                Ok(None) => {
                    let way = ask_again(&asks_again, id).await;
                    e2e = way.map_err(|e| (e, Some(file.not_found())))?;
                }
                Err(e) => return Err((e, Some(file))),
            }
        }
        upload(e2e).await.map_err(|e| {
            let open = confirming.left_open(Some(&e));
            (e, open)
        })
    };
    let progress_stream = rx.map(move |(s, t)| Message::Progress(id, s, t));
    let done = futures::stream::once(async move {
        let (name, r) = match transfer.await {
            Ok(m) => (finish(id), Ok(Box::new(m))),
            Err((e, open)) => {
                let e = Failure::from(e);
                (fail(id, e.user_text(), open), Err(e))
            }
        };
        let name = name.unwrap_or_default();
        Message::Done(id, name, r)
    });

    Task::stream(futures::stream::select(
        futures::stream::select(progress_stream, asked),
        done,
    ))
}

/// Asks whether a transfer that goes as it is may take its next step
/// ([`AskPlain`]), reading its room from the server when told to. A read the
/// server limits waits here, in the transfer's own task, and asks again
/// meanwhile (`outgoing::ask_plain`).
async fn ask_plain(
    ask: &futures::channel::mpsc::UnboundedSender<Message>,
    rest: &RestClient,
    rid: &str,
    readable: bool,
    step: PlainStep,
) -> rocketchat::Result<()> {
    let ask = |said| {
        let (reply, answer) = oneshot::channel();
        let _ = ask.unbounded_send(Message::AsksPlain(AskPlain {
            rid: rid.to_owned(),
            readable,
            step,
            said,
            reply: Arc::new(Mutex::new(Some(reply))),
        }));
        async {
            let not_now = |_| t!("room_composer.upload.not_connected").into_owned();
            let next = answer.await.map_err(not_now).and_then(|r| r);
            match next.map_err(crate::e2e::outgoing::local_error)? {
                PlainNext::Go => Ok(None),
                PlainNext::ReadRoom => Ok(Some(())),
            }
        }
    };
    crate::e2e::outgoing::ask_plain(ask, |()| rest.rooms_info(rid)).await
}

/// Asks how the room takes a file that goes out again ([`AskAgain`]).
async fn ask_again(
    ask: &futures::channel::mpsc::UnboundedSender<Message>,
    id: u64,
) -> rocketchat::Result<Option<E2eManager>> {
    let (reply, answer) = oneshot::channel();
    let _ = ask.unbounded_send(Message::AsksAgain(AskAgain {
        id,
        reply: Arc::new(Mutex::new(Some(reply))),
    }));
    let not_now = |_| t!("room_composer.upload.not_connected").into_owned();
    let way = answer.await.map_err(not_now).and_then(|r| r);
    way.map_err(crate::e2e::outgoing::local_error)
}

fn file_stream(file: tokio::fs::File) -> BoxStream<'static, std::io::Result<Bytes>> {
    use tokio::io::AsyncReadExt;
    futures::stream::unfold(Some(file), |state| async move {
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

/// `1.5 MB` style sizes (binary units, as Rocket.Chat shows them; unit names
/// are localised).
pub fn human_size(bytes: u64) -> String {
    const UNITS: usize = 5;
    let mut v = bytes as f64;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS - 1 {
        v /= 1024.0;
        u += 1;
    }
    let unit = match u {
        0 => t!("room_composer.upload.unit.b"),
        1 => t!("room_composer.upload.unit.kb"),
        2 => t!("room_composer.upload.unit.mb"),
        3 => t!("room_composer.upload.unit.gb"),
        _ => t!("room_composer.upload.unit.tb"),
    };
    if u == 0 {
        format!("{bytes} {unit}")
    } else {
        format!("{v:.1} {unit}")
    }
}

/// One running upload: icon, name, progress, percent, cancel.
fn transfer_row<'a>(t: Transfer) -> Element<'a, Message> {
    let pct = if t.total == 0 {
        0.0
    } else {
        (t.sent as f32 / t.total as f32).clamp(0.0, 1.0)
    };
    row![
        icon(Icon::Upload).size(14.0).style(style::text_secondary),
        ellipsis(t.name)
            .size(TEXT_CAPTION)
            .width(Length::FillPortion(2)),
        progress_bar(0.0..=1.0, pct)
            .girth(6.0)
            .length(Length::FillPortion(3)),
        text(format!("{}%", (pct * 100.0).round() as u32))
            .size(TEXT_CAPTION)
            .style(style::text_secondary),
        icon_button_with(
            Icon::X,
            Some(Message::Cancel(t.id)),
            t!("room_composer.upload.cancel"),
            false,
            22.0
        ),
    ]
    .spacing(SPACE_2)
    .align_y(Alignment::Center)
    .into()
}

/// A failed upload: name, reason, and what can be done with it.
fn failed_row<'a>(f: FailedLine, locale: &str) -> Element<'a, Message> {
    let mut actions = Vec::new();
    if f.can_retry {
        actions.push((
            t!("room_timeline.retry", locale = locale).into_owned(),
            Message::Retry(f.id),
        ));
    }
    if f.has_texts {
        actions.push((
            t!("room_timeline.act_copy_text", locale = locale).into_owned(),
            Message::CopyTexts(f.id),
        ));
    }
    actions.push((
        t!("room_timeline.discard", locale = locale).into_owned(),
        Message::Discard(f.id),
    ));
    let title = t!(
        "room_composer.upload.failed",
        name = f.name,
        locale = locale
    );
    let reason = text(f.reason)
        .size(TEXT_CAPTION)
        .style(style::text_danger)
        .wrapping(text::Wrapping::WordOrGlyph)
        .width(Length::Fill);
    left_line(title.into_owned(), reason.into(), actions)
}

/// A line about something that did not go out: what, the text below it, and
/// what can be done with it.
pub(super) fn left_line<'a, M: Clone + 'a>(
    title: String,
    below: Element<'a, M>,
    actions: Vec<(String, M)>,
) -> Element<'a, M> {
    let links = actions.into_iter().map(|(label, msg)| {
        let label = text(label)
            .size(TEXT_CAPTION)
            .font(rustket_ui::theme::font_semibold())
            // Thai has no blanks between words.
            .wrapping(text::Wrapping::WordOrGlyph);
        let b = iced::widget::button(label)
            .padding([0, 4])
            .style(style::button_link)
            .on_press(msg.clone());
        rustket_ui::widget::focus_ring(b, Some(msg)).into()
    });
    row![
        icon(Icon::TriangleAlert)
            .size(14.0)
            .style(style::text_danger),
        column![
            ellipsis(title).size(TEXT_CAPTION).width(Length::Fill),
            below,
            row(links).spacing(SPACE_2).wrap(),
        ]
        .width(Length::Fill),
    ]
    .spacing(SPACE_2)
    .into()
}

/// A file without a thumbnail: its icon, name and type. A name that is one
/// word wider than the dialog breaks inside the word.
fn file_preview<'a>(name: &'a str, mime: &'a str) -> Element<'a, Message> {
    row![
        icon(Icon::File).size(28.0).style(style::text_secondary),
        column![
            text(name)
                .size(TEXT_SMALL)
                .wrapping(text::Wrapping::WordOrGlyph),
            text(mime).size(TEXT_CAPTION).style(style::text_secondary),
        ]
    ]
    .spacing(SPACE_3)
    .align_y(Alignment::Center)
    .into()
}

#[cfg(test)]
pub(crate) use tests::overflow_shot;

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use serde_json::json;

    fn settings(pairs: &[(&str, serde_json::Value)]) -> Settings {
        let mut s = Settings::new();
        for (k, v) in pairs {
            s.set_value(*k, v.clone());
        }
        s
    }

    /// An upload fails on another thread while the lines are drawn: it has one
    /// line in each frame.
    #[test]
    fn an_upload_that_fails_meanwhile_is_shown_once() {
        const SID: &str = "srv-fails-meanwhile";
        for i in 0..100 {
            register_failed(SID, "R1", &format!("f{i}"), "why", "");
        }
        let ids: Vec<u64> = failed(SID, "R1", None).iter().map(|f| f.id).collect();
        let again = |id: &u64| {
            if let Some(r) = running().get_mut(id) {
                r.failed = None;
            }
        };
        let done = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|s| {
            s.spawn(|| {
                for _ in 0..200 {
                    ids.iter().for_each(again);
                    for id in &ids {
                        fail(*id, "why".into(), None);
                    }
                }
                done.store(true, Ordering::Relaxed);
            });
            while !done.load(Ordering::Relaxed) {
                let (failed, transfers) = strip(SID, "R1", None);
                let mut shown: Vec<u64> = failed.iter().map(|f| f.id).collect();
                shown.extend(transfers.iter().map(|t| t.id));
                shown.sort_unstable();
                assert_eq!(shown, ids);
            }
        });
        cancel_server(SID);
    }

    /// The message of an upload whose confirm lost its answer comes before the
    /// app hears of the failure: the line goes without a word of it. Coming
    /// later, it takes the line along. Seen red with the line taken at once
    /// (the failure was told all the same).
    #[test]
    fn a_failure_is_not_told_once_the_message_is_there() {
        use rocketchat::models::{FileInfo, Room};
        const SID: &str = "srv-told";
        for told_first in [false, true] {
            let mut ws = rustket_core::Workspace::new();
            let room = Room {
                id: "R1".into(),
                ..Default::default()
            };
            ws.apply_room(rustket_core::Change::Inserted, room);
            ws.open_room("R1");
            register_failed(SID, "R1", "a.txt", "why", "");
            let id = failed(SID, "R1", None)[0].id;
            let c = Confirming::new(&ws, "R1", None, None);
            assert!(c.begins("f"));
            fail(id, "why".into(), c.left_open(None));
            let e = Failure::from(rocketchat::Error::Timeout("t"));
            let mut done = Some(Message::Done(id, "a.txt".into(), Err(e)));
            if told_first {
                assert!(orphan_result(done.take().unwrap(), &mut ws).is_some());
            }
            arrived(SID, &ws);
            assert_eq!(failed(SID, "R1", None).len(), 1);
            ws.apply_message(rocketchat::models::Message {
                id: "m".into(),
                rid: "R1".into(),
                ts: rocketchat::RcDate::from_millis(1_000),
                file: Some(FileInfo {
                    id: "f".into(),
                    ..Default::default()
                }),
                ..Default::default()
            });
            arrived(SID, &ws);
            if let Some(done) = done {
                assert!(orphan_result(done, &mut ws).is_none());
            }
            assert!(failed(SID, "R1", None).is_empty(), "{told_first}");
        }
    }

    /// Review: switching rooms dropped the composer and aborted its running
    /// uploads without a word. Uploads now live in the registry: they keep
    /// running, a new composer of the room shows them, and the outcome of
    /// one whose composer is gone is reported.
    #[test]
    fn uploads_outlive_the_composer() {
        rust_i18n::set_locale("en");
        let (_task, handle) =
            Task::<Message>::future(futures::future::pending::<Message>()).abortable();
        let watch = handle.clone();
        let id = NEXT_TRANSFER.fetch_add(1, Ordering::Relaxed);
        let composer = Uploads::default();
        register(
            "srv-outlive",
            "R1",
            None,
            Transfer {
                id,
                name: "video.mp4".into(),
                sent: 0,
                total: 300,
            },
            handle,
            None,
            None,
        );
        drop(composer);
        assert!(!watch.is_aborted(), "the room switch does not cancel it");
        // Another server's sign-out leaves it alone.
        cancel_server("srv-outlive-other");
        assert!(!watch.is_aborted());
        set_progress(id, 150, 300);
        let shown = transfers("srv-outlive", "R1", None);
        assert_eq!(shown.len(), 1);
        assert_eq!((shown[0].sent, shown[0].total), (150, 300));
        assert!(transfers("srv-outlive", "R1", Some("T1")).is_empty());
        assert!(transfers("srv-outlive", "R2", None).is_empty());
        assert!(
            Uploads::default()
                .transfers_view("srv-outlive", "R1", None)
                .is_some()
        );
        // The task removes its entry; the result reaches the app without
        // a composer and a failure becomes a toast.
        assert_eq!(finish(id).as_deref(), Some("video.mp4"));
        assert!(transfers("srv-outlive", "R1", None).is_empty());
        let mut ws = rustket_core::Workspace::new();
        let failed = Message::Done(
            id,
            "video.mp4".into(),
            Err(Failure::from(rocketchat::Error::Unauthorized {
                message: None,
                code: None,
            })),
        );
        match orphan_result(failed, &mut ws) {
            Some(Effect::Toast(BannerKind::Error, title, _)) => {
                assert!(title.contains("video.mp4"));
            }
            other => panic!("expected a toast, got {other:?}"),
        }
        // Cancel aborts.
        let (_task, handle) =
            Task::<Message>::future(futures::future::pending::<Message>()).abortable();
        let watch = handle.clone();
        let id = NEXT_TRANSFER.fetch_add(1, Ordering::Relaxed);
        register(
            "srv-outlive",
            "R1",
            None,
            Transfer {
                id,
                name: "b".into(),
                sent: 0,
                total: 1,
            },
            handle,
            None,
            None,
        );
        let mut env_ws = rustket_core::Workspace::new();
        let sid = rustket_core::ServerId("srv-outlive".into());
        let url = rocketchat::ServerUrl::parse("http://chat.test").unwrap();
        let images = crate::images::Images::new(None);
        let prefs = rustket_core::config::UiPrefs::default();
        let mut ctx = UpdateCtx {
            server_id: &sid,
            server: &url,
            rid: "R1",
            workspace: &mut env_ws,
            session: None,
            images: &images,
            prefs: &prefs,
        };
        let _ = Uploads::default().update(Message::Cancel(id), &mut ctx, None);
        assert!(watch.is_aborted());
        assert!(transfers("srv-outlive", "R1", None).is_empty());
    }

    /// Review: running uploads kept streaming (and posting) after sign-out
    /// or server removal; the session reset now aborts them.
    #[test]
    fn sign_out_aborts_the_servers_uploads() {
        let mut watches = Vec::new();
        for (server, rid) in [
            ("srv-signout", "R1"),
            ("srv-signout", "R2"),
            ("srv-keep", "R1"),
        ] {
            let (_task, handle) =
                Task::<Message>::future(futures::future::pending::<Message>()).abortable();
            watches.push(handle.clone());
            let id = NEXT_TRANSFER.fetch_add(1, Ordering::Relaxed);
            let transfer = Transfer {
                id,
                name: "f".into(),
                sent: 0,
                total: 1,
            };
            register(server, rid, None, transfer, handle, None, None);
        }
        cancel_server("srv-signout");
        assert!(watches[0].is_aborted() && watches[1].is_aborted());
        assert!(!watches[2].is_aborted());
        assert!(transfers("srv-signout", "R1", None).is_empty());
        assert_eq!(transfers("srv-keep", "R1", None).len(), 1);
        cancel_server("srv-keep");
        assert!(watches[2].is_aborted());
    }

    #[test]
    fn validation_follows_server_settings() {
        rust_i18n::set_locale("en");
        let s = settings(&[]);
        assert_eq!(validate(&s, "image/png", 10), None);
        assert!(
            validate(&s, "image/svg+xml", 10).is_some(),
            "svg blacklisted by default"
        );
        assert!(validate(&s, "image/png", 0).is_some());
        assert!(validate(&s, "image/png", 200 * 1024 * 1024).is_some());
        let s = settings(&[("FileUpload_Enabled", json!(false))]);
        assert!(validate(&s, "image/png", 10).is_some());
        let s = settings(&[
            ("FileUpload_MaxFileSize", json!(-1)),
            (
                "FileUpload_MediaTypeWhiteList",
                json!("image/*,application/pdf"),
            ),
        ]);
        assert_eq!(validate(&s, "image/jpeg", u64::MAX / 2), None);
        assert_eq!(validate(&s, "application/pdf", 5), None);
        assert!(validate(&s, "text/plain", 5).is_some());
    }

    /// A file that goes out readable from an encrypted room: the dialog warns,
    /// Enter and the usual button do not send it, the button beside the warning
    /// does, for this file only.
    #[tokio::test]
    async fn a_readable_file_needs_its_own_button() {
        use rocketchat::models::{Room, Setting};
        use rustket_core::Change;
        rust_i18n::set_locale("en");
        let set = |ws: &mut rustket_core::Workspace, id: &str, v: bool| {
            ws.apply_setting(
                Change::Updated,
                Setting {
                    id: id.into(),
                    value: json!(v),
                    ..Default::default()
                },
            );
        };
        let mut ws = rustket_core::Workspace::new();
        set(&mut ws, "E2E_Enable", true);
        set(&mut ws, "E2E_Allow_Unencrypted_Messages", true);
        set(&mut ws, "E2E_Enable_Encrypt_Files", true);
        ws.apply_room(
            Change::Inserted,
            Room {
                id: "g".into(),
                encrypted: Some(true),
                ..Default::default()
            },
        );
        let (mgr, ..) = crate::e2e::shown::tests::ready_manager_with_key("g").await;
        ws.set_e2e(Some(mgr));
        let sid = rustket_core::ServerId("srv-readable".into());
        let url = rocketchat::ServerUrl::parse("http://chat.test").unwrap();
        let images = crate::images::Images::new(None);
        let prefs = rustket_core::config::UiPrefs::default();
        let file = |name: &str| {
            load_bytes(
                name.into(),
                "text/plain".into(),
                Arc::new(b"x".to_vec()),
                &settings(&[]),
            )
        };
        let mut up = Uploads {
            dialog: Dialog::new(vec![file("a.txt"), file("b.txt")]),
        };
        let send = |up: &mut Uploads, ws: &mut rustket_core::Workspace, m| {
            let mut ctx = UpdateCtx {
                server_id: &sid,
                server: &url,
                rid: "g",
                workspace: ws,
                session: None,
                images: &images,
                prefs: &prefs,
            };
            up.update(m, &mut ctx, None).effects.len()
        };
        // Without a session a file that may go stops at "not connected".
        let readable = t!("room_composer.upload.send_readable").into_owned();
        let usual = t!("room_composer.upload.send").into_owned();
        let texts = |up: &Uploads, ws: &rustket_core::Workspace| {
            crate::tree_probe::texts(up.dialog_view(ws, "g", 0).unwrap())
        };
        assert!(texts(&up, &ws).contains(&usual) && !texts(&up, &ws).contains(&readable));
        assert_eq!(send(&mut up, &mut ws, Message::Send), 1, "encrypted");
        // The server stops encrypting files while the dialog is open.
        set(&mut ws, "E2E_Enable_Encrypt_Files", false);
        assert_eq!(send(&mut up, &mut ws, Message::Send), 0, "nothing goes");
        let shown = texts(&up, &ws);
        assert!(shown.contains(&t!("room_composer.upload.readable").into_owned()));
        assert!(!shown.contains(&usual), "{shown:?}");
        let enter = iced::keyboard::Key::Named(iced::keyboard::key::Named::Enter);
        let view = || up.dialog_view(&ws, "g", 0).unwrap();
        assert!(!crate::tree_probe::key_captured(
            view(),
            "none",
            enter.clone()
        ));
        let pressed = crate::tree_probe::click_text(view(), &readable).unwrap();
        assert!(matches!(pressed[..], [Message::SendReadable]));
        assert_eq!(send(&mut up, &mut ws, Message::SendReadable), 1);
        // The next file asks for itself.
        let _ = send(&mut up, &mut ws, Message::Skip);
        assert_eq!(up.dialog.as_ref().unwrap().name, "b.txt");
        assert_eq!(send(&mut up, &mut ws, Message::Send), 0);
        // A plain room: as ever, Enter included.
        ws.apply_room(
            Change::Inserted,
            Room {
                id: "p".into(),
                ..Default::default()
            },
        );
        let view = up.dialog_view(&ws, "p", 0).unwrap();
        assert!(crate::tree_probe::key_captured(view, "none", enter));
    }

    /// What a [`file_server`] says of the room: whether it is encrypted, or a
    /// refusal; the first `limited` reads are refused, naming a time that is
    /// over, or one `after` from now.
    #[derive(Clone, Default)]
    struct Says {
        encrypted: Option<bool>,
        limited: Arc<AtomicU64>,
        after: Option<std::time::Duration>,
    }

    /// A server that takes files and confirms them, and says of the room what
    /// `says` holds; the paths and bodies of its requests.
    fn file_server(says: Says) -> (rocketchat::ServerUrl, Arc<Mutex<Vec<String>>>) {
        use std::io::{Read as _, Write as _};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let got = Arc::new(Mutex::new(Vec::new()));
        let log = got.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let (mut s, log, says) = (stream.unwrap(), log.clone(), says.clone());
                std::thread::spawn(move || {
                    let (mut got, mut buf) = (String::new(), [0; 4096]);
                    loop {
                        let whole = got.split_once("\r\n\r\n").is_some_and(|(head, body)| {
                            let head = head.to_ascii_lowercase();
                            let len = head.split("content-length:").nth(1);
                            let len = len.map_or(0, |v| {
                                v.lines().next().unwrap().trim().parse::<usize>().unwrap()
                            });
                            body.len() >= len
                        });
                        if whole {
                            break;
                        }
                        match s.read(&mut buf) {
                            Ok(0) | Err(_) => return,
                            Ok(n) => got.push_str(&String::from_utf8_lossy(&buf[..n])),
                        }
                    }
                    let mut status = "200 OK".to_owned();
                    let encrypted = says.encrypted;
                    let limited = |n: u64| n.checked_sub(1);
                    let order = Ordering::SeqCst;
                    let answer = if got.contains("rooms.info")
                        && says.limited.try_update(order, order, limited).is_ok()
                    {
                        let now = std::time::SystemTime::UNIX_EPOCH.elapsed().unwrap();
                        let reset = says.after.map_or(1, |t| (now + t).as_millis());
                        status = format!("429 Too Many Requests\r\nx-ratelimit-reset: {reset}");
                        json!({"success": false, "error": "error-too-many-requests"})
                    } else if got.contains("rooms.info") {
                        if encrypted.is_none() {
                            status = "400 Bad Request".to_owned();
                        }
                        json!({"success": encrypted.is_some(),
                            "room": {"_id": "g", "t": "c", "encrypted": encrypted}})
                    } else if got.contains("rooms.mediaConfirm") {
                        json!({"success": true, "message": {"_id": "m1", "rid": "g", "msg": "",
                            "ts": "2026-01-01T00:00:00.000Z", "u": {"_id": "u", "username": "u"}}})
                    } else {
                        json!({"success": true, "file": {"_id": "f1", "url": "/file-upload/f1/x"}})
                    }
                    .to_string();
                    log.lock().unwrap().push(got);
                    let _ = write!(
                        s,
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\n\
                         Content-Length: {}\r\nConnection: close\r\n\r\n{answer}",
                        answer.len()
                    );
                });
            }
        });
        (rocketchat::ServerUrl::parse(&url).unwrap(), got)
    }

    /// A room that begins to encrypt before a file leaves gets nothing of it,
    /// and one that does while the file goes up neither the file nor its
    /// caption; a room that stays as it was gets both. The question is
    /// answered also where the composer is gone, and one nobody answers is a
    /// no. Without a live connection the room is read from the server first:
    /// one that is encrypted there, or cannot be read, gets nothing. Seen red
    /// without the question before the file.
    #[tokio::test]
    async fn a_plain_file_asks_before_it_leaves_and_before_its_confirm() {
        use rocketchat::models::Room;
        use rustket_core::Change;
        use rustket_core::workspace::ConnectionState;
        rust_i18n::set_locale("en");
        let room = |encrypted| Room {
            id: "g".into(),
            encrypted: Some(encrypted),
            ..Default::default()
        };
        #[derive(Debug, Clone, Copy, PartialEq)]
        enum Then {
            Nothing,
            Encrypts,
            Unanswered,
            /// The connection is gone; what the server says of the room.
            Offline(Option<bool>),
        }
        let all = [
            Then::Nothing,
            Then::Encrypts,
            Then::Unanswered,
            Then::Offline(Some(false)),
            Then::Offline(Some(true)),
            Then::Offline(None),
        ];
        // It happens before the question `at`: the file's, or the confirm's.
        for (then, at) in all.into_iter().flat_map(|t| [(t, 1), (t, 2)]) {
            let case = format!("{then:?} at {at}");
            let encrypted = match then {
                Then::Offline(encrypted) => encrypted,
                _ => Some(true),
            };
            let (url, got) = file_server(Says {
                encrypted,
                ..Says::default()
            });
            let mut ws = rustket_core::Workspace::new();
            ws.apply_setting(
                Change::Updated,
                rocketchat::models::Setting {
                    id: "E2E_Enable".into(),
                    value: json!(true),
                    ..Default::default()
                },
            );
            ws.apply_room(Change::Inserted, room(false));
            ws.apply_connection(ConnectionState::Connected);
            let rest =
                RestClient::new(url, &rocketchat::TlsConfig::new().build().unwrap()).unwrap();
            let file = load_bytes(
                "a.txt".into(),
                "text/plain".into(),
                Arc::new(b"bytes".to_vec()),
                &settings(&[]),
            );
            let id = NEXT_TRANSFER.fetch_add(1, Ordering::Relaxed);
            let caption = Some("hedgewick".to_owned());
            let task = start(
                id,
                rest,
                "g".into(),
                None,
                file,
                "a.txt".into(),
                None,
                caption,
                None,
                false,
                Confirming::new(&ws, "g", None, None),
                None,
            );
            let mut stream = iced_runtime::task::into_stream(task).unwrap();
            let (mut end, mut asked) = (None, 0);
            while let Some(action) = stream.next().await {
                let iced_runtime::Action::Output(m) = action else {
                    continue;
                };
                match m {
                    m @ Message::AsksPlain(_) => {
                        asked += 1;
                        if then == Then::Encrypts && asked == at {
                            let (mgr, ..) =
                                crate::e2e::shown::tests::ready_manager_with_key("g").await;
                            ws.set_e2e(Some(mgr));
                            ws.apply_room(Change::Updated, room(true));
                        }
                        if matches!(then, Then::Offline(_)) && asked == at {
                            ws.apply_connection(ConnectionState::Disconnected);
                        }
                        if then != Then::Unanswered || asked < at {
                            assert!(orphan_result(m, &mut ws).is_none());
                        }
                    }
                    Message::Done(_, _, r) => end = Some(r),
                    _ => {}
                }
            }
            let count = |what: &[&str]| {
                let got = got.lock().unwrap();
                got.iter()
                    .filter(|r| what.iter().any(|w| r.contains(w)))
                    .count()
            };
            let confirms = count(&["rooms.mediaConfirm", "hedgewick"]);
            let reads = match then {
                Then::Offline(Some(false)) => 3 - at,
                Then::Offline(_) => 1,
                _ => 0,
            };
            assert_eq!(count(&["rooms.info"]), reads, "{case}");
            let goes = at == 2 || matches!(then, Then::Nothing | Then::Offline(Some(false)));
            let sent = count(&["rooms.media/", "a.txt"]);
            assert_eq!(sent, usize::from(goes), "{case}");
            match (then, end.unwrap()) {
                (Then::Nothing | Then::Offline(Some(false)), Ok(_)) => assert_eq!(confirms, 1),
                (Then::Offline(None), Err(_)) => assert_eq!(confirms, 0),
                (Then::Encrypts | Then::Offline(Some(true)), Err(e)) => {
                    assert_eq!(confirms, 0);
                    assert_eq!(e.user_text(), t!("e2e.upload_encryption_changed"));
                }
                (Then::Unanswered, Err(_)) => assert_eq!(confirms, 0),
                (_, r) => panic!("{case}: {r:?}"),
            }
        }
    }

    /// The transfer of a file named `a.txt` to the room `g`, as it is.
    fn plain_transfer(url: rocketchat::ServerUrl) -> Task<Message> {
        let rest = RestClient::new(url, &rocketchat::TlsConfig::new().build().unwrap()).unwrap();
        let bytes = Arc::new(b"bytes".to_vec());
        let file = load_bytes("a.txt".into(), "text/plain".into(), bytes, &settings(&[]));
        let id = NEXT_TRANSFER.fetch_add(1, Ordering::Relaxed);
        let (room, name) = ("g".to_owned(), "a.txt".to_owned());
        let confirming = Confirming::new(&rustket_core::Workspace::new(), "g", None, None);
        start(
            id, rest, room, None, file, name, None, None, None, false, confirming, None,
        )
    }

    /// The room `g`, not encrypted, without a connection.
    fn offline() -> rustket_core::Workspace {
        let mut ws = rustket_core::Workspace::new();
        ws.apply_room(
            rustket_core::Change::Inserted,
            rocketchat::models::Room {
                id: "g".into(),
                encrypted: Some(false),
                ..Default::default()
            },
        );
        ws
    }

    /// Files sent one after the other without a connection, and a server that
    /// limits the reads of a room: all arrive, the first with a read for each
    /// question, the next with the one before its confirm alone. Seen red
    /// without the kept word and without the wait.
    #[tokio::test]
    async fn files_without_a_connection_wait_for_the_servers_limit() {
        let limited = Arc::new(AtomicU64::new(2));
        let (url, got) = file_server(Says {
            encrypted: Some(false),
            limited: limited.clone(),
            after: None,
        });
        let count = |what: &str| {
            let got = got.lock().unwrap();
            got.iter().filter(|r| r.contains(what)).count()
        };
        let start = std::time::Instant::now();
        let mut ws = offline();
        for n in 1..=3 {
            let mut stream = iced_runtime::task::into_stream(plain_transfer(url.clone())).unwrap();
            let mut end = None;
            while let Some(action) = stream.next().await {
                match action {
                    iced_runtime::Action::Output(Message::Done(_, _, r)) => end = Some(r),
                    iced_runtime::Action::Output(m) => {
                        assert!(orphan_result(m, &mut ws).is_none());
                    }
                    _ => {}
                }
            }
            assert!(matches!(end, Some(Ok(_))), "{n}: {end:?}");
            assert_eq!(count("rooms.mediaConfirm"), n);
            // A slower machine outlives the kept word.
            if start.elapsed() < std::time::Duration::from_secs(10) {
                assert_eq!(count("rooms.info"), 2 + 1 + n, "{n}");
            }
        }
    }

    /// A transfer whose question waits for the server's limit ends when it is
    /// cancelled and at a sign-out: nothing of it leaves once the server would
    /// answer. Seen red without either's abort.
    #[tokio::test]
    async fn a_transfer_waiting_for_the_limit_ends_when_it_is_stopped() {
        for signs_out in [false, true] {
            let limited = Arc::new(AtomicU64::new(u64::MAX));
            let (url, got) = file_server(Says {
                encrypted: Some(false),
                limited: limited.clone(),
                after: None,
            });
            let (task, handle) = plain_transfer(url.clone()).abortable();
            let id = NEXT_TRANSFER.fetch_add(1, Ordering::Relaxed);
            let transfer = Transfer {
                id,
                ..transfer("a.txt")
            };
            register("srv-limit", "g", None, transfer, handle, None, None);
            let mut stream = iced_runtime::task::into_stream(task).unwrap();
            let mut ws = offline();
            // The server has refused it twice: it waits.
            while got.lock().unwrap().len() < 2 {
                let step = std::time::Duration::from_millis(10);
                match tokio::time::timeout(step, stream.next()).await {
                    Ok(Some(iced_runtime::Action::Output(m))) => {
                        assert!(!matches!(m, Message::Done(..)));
                        assert!(orphan_result(m, &mut ws).is_none());
                    }
                    Ok(None) => panic!("ended"),
                    _ => {}
                }
            }
            if signs_out {
                cancel_server("srv-limit");
            } else {
                let mut ctx = UpdateCtx {
                    server_id: &rustket_core::ServerId("srv-limit".into()),
                    server: &url,
                    rid: "g",
                    workspace: &mut ws,
                    session: None,
                    images: &crate::images::Images::new(None),
                    prefs: &rustket_core::config::UiPrefs::default(),
                };
                let mut up = Uploads::default();
                let _ = up.update(Message::Cancel(id), &mut ctx, None);
            }
            limited.store(0, Ordering::SeqCst);
            assert!(transfers("srv-limit", "g", None).is_empty());
            assert!(stream.next().await.is_none(), "{signs_out}");
            let got = got.lock().unwrap();
            assert!(got.iter().all(|r| r.contains("rooms.info")));
        }
    }

    /// A transfer whose question waits for the server's limit goes on once the
    /// workspace is live again, and fails once an event says that its room is
    /// encrypted; the room is read once. Seen red with a wait that asks nobody.
    #[tokio::test]
    async fn a_transfer_waiting_for_the_limit_goes_by_the_workspace() {
        use rocketchat::models::{Room, Setting};
        use rustket_core::workspace::ConnectionState;
        rust_i18n::set_locale("en");
        for encrypts in [false, true] {
            let (url, got) = file_server(Says {
                encrypted: Some(false),
                limited: Arc::new(AtomicU64::new(u64::MAX)),
                after: Some(std::time::Duration::from_secs(50)),
            });
            let count = |what: &str| {
                let got = got.lock().unwrap();
                got.iter().filter(|r| r.contains(what)).count()
            };
            let mut ws = offline();
            ws.apply_setting(
                rustket_core::Change::Updated,
                Setting {
                    id: "E2E_Enable".into(),
                    value: json!(true),
                    ..Default::default()
                },
            );
            let mut stream = iced_runtime::task::into_stream(plain_transfer(url)).unwrap();
            let (mut end, mut changed) = (None, false);
            let run = async {
                loop {
                    let step = std::time::Duration::from_millis(10);
                    match tokio::time::timeout(step, stream.next()).await {
                        Ok(Some(iced_runtime::Action::Output(Message::Done(_, _, r)))) => {
                            end = Some(r);
                        }
                        Ok(Some(iced_runtime::Action::Output(m))) => {
                            assert!(orphan_result(m, &mut ws).is_none());
                        }
                        Ok(None) => break,
                        _ => {}
                    }
                    // The server refused the read: it waits.
                    if !changed && count("rooms.info") == 1 {
                        changed = true;
                        if encrypts {
                            let room = Room {
                                id: "g".into(),
                                encrypted: Some(true),
                                ..Default::default()
                            };
                            let change = rustket_core::Change::Updated;
                            ws.apply_room(change, room);
                        } else {
                            ws.apply_connection(ConnectionState::Connected);
                            assert!(ws.rooms_are_live());
                        }
                    }
                }
            };
            let limit = std::time::Duration::from_secs(30);
            tokio::time::timeout(limit, run).await.expect("still waits");
            let end = end.unwrap();
            assert_eq!(end.is_ok(), !encrypts, "{end:?}");
            assert_eq!(count("rooms.info"), 1, "{encrypts}");
            assert_eq!(count("rooms.media/"), usize::from(!encrypts));
            assert_eq!(count("rooms.mediaConfirm"), usize::from(!encrypts));
        }
    }

    /// The kept word on the desktop: 10 s for the next file, "encrypted" too,
    /// never for a confirm, another room or the next session; and a stream that
    /// brings the rooms down on a live connection has the room read.
    #[tokio::test(start_paused = true)]
    async fn the_servers_word_serves_the_next_file_and_no_confirm() {
        use crate::e2e::outgoing::goes_plain;
        use rocketchat::SessionEvent;
        use rocketchat::models::{Room, Setting};
        use rustket_core::session::apply_event;
        use rustket_core::workspace::ConnectionState;
        const LEAVES: PlainStep = PlainStep::Leaves;
        const CONFIRM: PlainStep = PlainStep::Confirm;
        const READ: Result<PlainNext, String> = Ok(PlainNext::ReadRoom);
        rust_i18n::set_locale("en");
        let secs = std::time::Duration::from_secs;
        for encrypted in [false, true] {
            let mut ws = offline();
            ws.apply_setting(
                rustket_core::Change::Updated,
                Setting {
                    id: "E2E_Enable".into(),
                    value: json!(true),
                    ..Default::default()
                },
            );
            let ask = |ws: &mut _, rid, step, said| goes_plain(ws, rid, false, step, said);
            let room = Room {
                encrypted: Some(encrypted),
                ..Default::default()
            };
            let read = || RoomSaid::read(std::future::ready(Ok(room.clone())));
            let word = if encrypted {
                Err(t!("e2e.upload_encryption_changed").into_owned())
            } else {
                Ok(PlainNext::Go)
            };
            assert_eq!(ask(&mut ws, "g", LEAVES, None), READ);
            let said = read().await.ok();
            assert_eq!(ask(&mut ws, "g", CONFIRM, said), word);
            assert_eq!(ask(&mut ws, "h", LEAVES, None), READ, "another room");
            tokio::time::advance(secs(9)).await;
            assert_eq!(ask(&mut ws, "g", LEAVES, None), word, "at 9 s");
            assert_eq!(ask(&mut ws, "g", CONFIRM, None), READ);
            tokio::time::advance(secs(2)).await;
            assert_eq!(ask(&mut ws, "g", LEAVES, None), READ, "at 11 s");
            let said = read().await.ok();
            assert_eq!(ask(&mut ws, "g", LEAVES, said), word);
            tokio::time::advance(secs(1)).await;
            let ready = SessionEvent::Ready { me: Box::default() };
            apply_event(&mut ws, &ready);
            assert_eq!(ask(&mut ws, "g", LEAVES, None), READ, "a new session");
        }
        let mut ws = offline();
        ws.apply_connection(ConnectionState::Connected);
        let ask = |ws: &mut _| goes_plain(ws, "g", false, CONFIRM, None);
        assert_eq!(ask(&mut ws), Ok(PlainNext::Go));
        let streams = vec!["stream-notify-user:u/rooms-changed".to_owned()];
        apply_event(&mut ws, &SessionEvent::Degraded { streams });
        assert_eq!(ask(&mut ws), READ);
    }

    #[test]
    fn mime_and_sizes() {
        rust_i18n::set_locale("en");
        assert_eq!(mime_for("a.PNG"), "image/png");
        assert_eq!(mime_for("archive.tar.gz"), "application/gzip");
        assert_eq!(mime_for("noext"), "application/octet-stream");
        assert_eq!(human_size(512), "512 B");
        assert_eq!(human_size(1536), "1.5 KB");
        assert_eq!(human_size(104_857_600), "100.0 MB");
    }

    #[test]
    fn dialog_queue() {
        let f = |n: &str| PendingFile {
            name: n.into(),
            mime: "text/plain".into(),
            size: 1,
            source: Source::Bytes(Arc::new(vec![1])),
            thumb: None,
            error: None,
        };
        let mut d = Dialog::new(vec![f("a.txt"), f("b.txt")]).unwrap();
        assert_eq!(d.name, "a.txt");
        d.description = "x".into();
        assert!(d.advance());
        assert_eq!(d.name, "b.txt");
        assert!(d.description.is_empty());
        assert!(!d.advance());
        assert!(Dialog::new(vec![]).is_none());
    }

    #[test]
    fn loads_files_from_disk() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("notes.txt");
        std::fs::write(&p, b"hello").unwrap();
        let f = load_path(&p, &settings(&[])).unwrap();
        assert_eq!(
            (f.name.as_str(), f.mime.as_str(), f.size),
            ("notes.txt", "text/plain", 5)
        );
        assert!(f.error.is_none() && f.thumb.is_none());
        assert!(
            load_path(dir.path(), &settings(&[])).is_none(),
            "directories are skipped"
        );
    }

    /// The pasted files of failed uploads fit in the bound: the oldest go,
    /// their lines and texts stay.
    #[test]
    fn the_oldest_pasted_file_of_a_failed_upload_goes() {
        let entry = |id: u64, bytes: usize, failed: bool| {
            let kept = Kept {
                file: load_bytes(
                    "a.png".into(),
                    "text/plain".into(),
                    Arc::new(vec![0; bytes]),
                    &settings(&[]),
                ),
                description: None,
                message: Some("typed with it".into()),
                readable: false,
                sealed: false,
                stamp: None,
                posted: None,
                no_picture: false,
            };
            let r = Running {
                server: "s".into(),
                rid: "r".into(),
                tmid: None,
                transfer: transfer("a.png"),
                handle: Task::<()>::none().abortable().1,
                kept: Some(kept),
                confirming: None,
                failed: failed.then(|| Failed {
                    why: String::new(),
                    told: true,
                }),
            };
            (id, r)
        };
        let mut all = BTreeMap::from([
            entry(1, 400, true),
            entry(2, 900, false),
            entry(3, 500, true),
            entry(4, 500, true),
        ]);
        drop_oldest_bytes(&mut all, 1_000);
        let gone = |all: &BTreeMap<u64, Running>| -> Vec<u64> {
            all.iter()
                .filter(|(_, r)| r.kept.as_ref().is_some_and(|k| k.no_picture))
                .map(|(id, _)| *id)
                .collect()
        };
        assert_eq!(
            gone(&all),
            [1],
            "a running one is not kept to be sent again"
        );
        drop_oldest_bytes(&mut all, 400);
        assert_eq!(gone(&all), [1, 3, 4]);
        let texts = |r: &Running| r.kept.as_ref().and_then(Kept::texts);
        assert!(all.values().all(|r| texts(r).is_some()));
    }

    /// The line of a failed upload fits a narrow composer in every language,
    /// with everything it can say.
    #[test]
    fn the_line_of_a_failed_upload_fits() {
        for locale in ["en", "ru", "es", "th", "zh"] {
            for width in [60.0, 120.0, 200.0, 400.0] {
                for can_retry in [true, false] {
                    let say = |key: &str| crate::i18n::t!(key, locale = locale).into_owned();
                    let line = FailedLine {
                        id: 1,
                        name: "a-rather-long-name-of-a-report-2026-12.pdf".into(),
                        reason: format!(
                            "{} {}",
                            say("room_composer.upload.maybe_there"),
                            say("room_composer.upload.picture_dropped")
                        ),
                        can_retry,
                        has_texts: true,
                    };
                    let o = crate::tree_probe::overflow(failed_row(line, locale), width, 900.0);
                    assert!(
                        o.overdrawn.is_empty(),
                        "{locale} {width}: {:?}",
                        o.overdrawn
                    );
                    assert_eq!(o.ink_beyond, 0, "{locale} {width}");
                }
            }
        }
    }

    fn transfer(name: &str) -> Transfer {
        Transfer {
            id: 1,
            name: name.to_owned(),
            sent: 40,
            total: 100,
        }
    }

    // A long file name covered the progress bar, the percent and the cancel
    // button.
    #[test]
    fn transfer_row_keeps_progress_and_cancel() {
        for (name, c) in crate::tree_probe::long_contents() {
            for width in [268.0, 408.0, 900.0] {
                let o = crate::tree_probe::overflow(transfer_row(transfer(&c)), width, 100.0);
                assert!(
                    o.overdrawn.is_empty(),
                    "{name} at {width}: {:?}",
                    o.overdrawn
                );
                assert_eq!(o.ink_beyond, 0, "{name} at {width}");
            }
        }
    }

    /// With a second file three buttons stand there: all of them are whole in
    /// a window of 300 and of 200 px, in every language.
    #[test]
    fn the_buttons_fit_a_narrow_window() {
        for locale in ["en", "ru", "es", "th", "zh"] {
            // The window less the margins around and in the dialog.
            for width in [104.0, 204.0, 412.0] {
                let label = |key: &str| t!(key, locale = locale).into_owned();
                let quiet = |key| action_button(label(key), style::button_secondary, None);
                let row = action_row(vec![
                    quiet("room_composer.upload.skip"),
                    quiet("room_composer.upload.cancel"),
                    action_button(
                        label("room_composer.upload.send_readable"),
                        style::button_danger,
                        Some(Message::SendReadable),
                    ),
                ]);
                let o = crate::tree_probe::overflow(row, width, 1200.0);
                assert!(
                    o.overdrawn.is_empty(),
                    "{locale} {width}: {:?}",
                    o.overdrawn
                );
                assert_eq!(o.ink_beyond, 0, "{locale} {width}");
            }
        }
    }

    // A file name that is one word wider than the dialog ran past it.
    #[test]
    fn file_name_breaks_inside_the_dialog() {
        for (name, c) in crate::tree_probe::wrapping_contents() {
            let o = crate::tree_probe::overflow(file_preview(&c, "application/pdf"), 412.0, 2000.0);
            // The file icon's 28 px glyph sits in a 16 px box (`icon` then
            // `size`) and spills 6 px into the padding on each side, as before.
            let icon = char::from(Icon::File).to_string();
            let over: Vec<_> = o.overdrawn.iter().filter(|t| **t != icon).collect();
            assert!(over.is_empty(), "{name} at 412: {over:?}");
            assert_eq!(o.ink_beyond, 0, "{name} at 412");
        }
    }

    /// `s2-*.png` and `s12-*.png` for the overflow pictures.
    pub(crate) fn overflow_shot(dir: &std::path::Path) {
        let long = crate::tree_probe::long_contents();
        for (file, name) in [
            ("s2-ordinary.png", "report-2026-12.pdf"),
            ("s2-long.png", long[0].1.as_str()),
        ] {
            crate::tree_probe::shoot(transfer_row(transfer(name)), 268.0, 30.0, dir, file);
        }
        for (file, name) in [
            ("s12-ordinary.png", "Договор поставки от 03.12.2026.pdf"),
            ("s12-long.png", long[0].1.as_str()),
        ] {
            crate::tree_probe::shoot(
                file_preview(name, "application/pdf"),
                412.0,
                140.0,
                dir,
                file,
            );
        }
    }
}
