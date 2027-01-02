//! The user's own status: what can be chosen (`Account.status_options`) and
//! the writes `Account.set_status`, `set_custom_status`, `set_status_text`
//! and `keep_status`, by the desktop's rules (`rustket_core::own_status`,
//! the status menu of `crates/rustket/src/workspace/status_menu.rs`); and
//! the queue the profile's writes share (`profile`: `save_profile`,
//! `set_avatar`, `reset_avatar`; `credentials`: `change_password`, `change_email`).
//!
//! The writes are actor commands that run to their end whatever the caller
//! does, through one queue per account: one write is on the server at a
//! time, the others wait in order and are checked at their turn; none is
//! merged, dropped or sent twice, and the facade never repeats one. Checks
//! before sending, in order: `NotSignedIn`; `NotConnected` while the app is
//! suspended, before the first load of this sign-in or without a client;
//! `CleartextNotAllowed`; then the call's own rules. The request runs in a
//! task of its own (`users.setStatus`); when the server took it, the change
//! is applied to the workspace as the desktop applies it (the expiry sent,
//! then the chosen status or the shown status with the new text), the state
//! is published, and only then does the caller get its answer
//! (`rooms::answer`, flushed after the publish). Any error applies nothing:
//! a refusal and `RateLimited` mean nothing was done; `Network`, `Timeout`,
//! `Server` and `Internal` mean the answer is not known, and the stream or
//! the next sync shows what the server holds. A sign-out answers the
//! running and the waiting writes `NotSignedIn` (a request already sent
//! still reaches the server); the account's end answers them
//! `AccountStopped`.

use std::collections::VecDeque;

use chrono::{DateTime, FixedOffset, Utc};
use rocketchat::models::UserStatus;
use rocketchat::{RcDate, RestClient};
use rustket_core::Workspace;
use rustket_core::own_status::{self, NoServerExpiry};

use rocketchat::models::User;
use tokio::sync::mpsc;
use tokio::task::AbortHandle;

use super::actor::{Actor, Cmd, Done, Reply};
use super::rooms::answer;
use super::{Account, credentials, deletion, lifecycle, profile, view};
use crate::FfiError;
use crate::dto::account::PresenceStatus;
use crate::dto::own::{
    self as dto, OwnProfile, PasswordPolicy as PolicyRecord, ProfileEdits, StatusClear,
    StatusOptions,
};
use crate::dto::text::{MAX_LABEL, label, line};
use crate::dto::upload::FileToSend;
use crate::error::{ErrorInfo, Refusal};

/// A command of this area.
pub(crate) enum OwnCmd {
    /// `Account.status_options`.
    Options { reply: Reply<StatusOptions> },
    /// `Account.profile`.
    Profile { reply: Reply<OwnProfile> },
    /// `Account.password_policy` (`credentials`).
    Policy { reply: Reply<PolicyRecord> },
    /// `Account.request_profile_code` (`credentials`).
    RequestCode { reply: Reply<()> },
    /// `Account.set_own_read_bound_for_tests` (`credentials`).
    TestMeBound(std::time::Duration),
    /// A write, queued.
    Write(OwnWrite),
    /// `Account.delete_own_account` (`deletion`), not queued.
    Delete(deletion::Asked),
}

/// A write of the own status, profile or avatar, as the host asked it, with
/// its reply. No `Debug`: it carries the user's texts and file.
pub(crate) enum OwnWrite {
    Status {
        write: StatusWrite,
        reply: Reply<()>,
    },
    /// `Account.save_profile` (`profile`).
    Profile {
        edits: ProfileEdits,
        reply: Reply<OwnProfile>,
    },
    /// `Account.set_avatar` (`profile`).
    Avatar { file: FileToSend, reply: Reply<()> },
    /// `Account.reset_avatar` (`profile`).
    ResetAvatar { reply: Reply<()> },
    /// `Account.change_password`, `change_email` (`credentials`).
    Credentials(Box<credentials::Pending>),
}

impl OwnWrite {
    /// Answers the write `e` without sending it.
    fn fail(self, actor: &mut Actor, e: FfiError) {
        match self {
            Self::Status { reply, .. }
            | Self::Avatar { reply, .. }
            | Self::ResetAvatar { reply } => {
                answer(actor, reply, Err(e));
            }
            Self::Profile { reply, .. } => answer(actor, reply, Err(e)),
            Self::Credentials(pending) => pending.fail(actor, e),
        }
    }
}

/// A write of the own status, as the host asked it.
pub(crate) enum StatusWrite {
    /// `Account.set_status`.
    Set {
        status: PresenceStatus,
        clear: StatusClear,
    },
    /// `Account.set_custom_status`.
    Custom { id: String, clear: StatusClear },
    /// `Account.set_status_text`.
    Text { text: String, clear: StatusClear },
    /// `Account.keep_status`.
    Keep,
}

/// The end of a write's request, of a policy read, of a code request or of
/// the account's deletion.
pub(crate) enum OwnDone {
    Ended {
        epoch: u64,
        seq: u64,
        outcome: Outcome,
    },
    /// `pw.getPolicy` answered (`credentials`).
    Policy {
        epoch: u64,
        result: rocketchat::Result<rustket_core::profile::PasswordPolicy>,
    },
    /// The e-mailed code was asked for (`credentials`).
    Code {
        epoch: u64,
        result: Result<(), FfiError>,
        reply: Reply<()>,
    },
    /// The deletion of the own account answered (`deletion`).
    Deleted(Box<deletion::Ended>),
}

/// What a write's request ended with, by kind of write.
pub(crate) enum Outcome {
    Status(rocketchat::Result<()>),
    Profile(Box<rocketchat::Result<User>>),
    /// The file's checks and read, then the upload; or the reset.
    Avatar(Result<(), FfiError>),
    Credentials(Box<credentials::Ended>),
}

/// The account's own writes: the one on the server and the ones waiting.
#[derive(Default)]
pub(super) struct OwnState {
    running: Option<Running>,
    pub(super) queued: VecDeque<OwnWrite>,
    /// Numbers the writes.
    next: u64,
    /// The epoch the profile's base (`AccountShared::profile_base`) was last
    /// built in (`profile::after_changes`).
    pub(super) base_epoch: Option<u64>,
    /// The password policy of this sign-in, once read (`credentials`).
    pub(super) policy: Option<std::sync::Arc<rustket_core::profile::PasswordPolicy>>,
    /// The epoch a policy read was started in, while it runs.
    pub(super) policy_reading: Option<u64>,
    /// The callers waiting for that read.
    pub(super) policy_waiters: Vec<Reply<PolicyRecord>>,
    /// Set by the facade's tests: the bound of a credential change's read
    /// of the own user (`credentials::ME_READ_BOUND` otherwise).
    pub(super) me_read_bound: Option<std::time::Duration>,
    /// The session (its sign-out count) whose user's deletion is on the
    /// server (`deletion`).
    pub(super) deleting: Option<u64>,
}

struct Running {
    seq: u64,
    job: Job,
}

/// What the running write applies and whom it answers.
pub(super) enum Job {
    Status {
        sent: Sent,
        reply: Reply<()>,
    },
    Profile {
        reply: Reply<OwnProfile>,
    },
    /// A change of the e-mail address or password: its request holds the
    /// secrets, this the reply and the method of the factor sent.
    Credentials {
        reply: Reply<OwnProfile>,
        sent: Option<rocketchat::TwoFactorMethod>,
    },
    /// `task`: the read and the upload, stopped when the write is dropped.
    Avatar {
        reply: Reply<()>,
        task: Option<Task>,
    },
}

/// A running write's task, aborted when dropped.
pub(super) struct Task(AbortHandle);

impl Drop for Task {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl Job {
    fn fail(self, actor: &mut Actor, e: FfiError) {
        match self {
            Self::Status { reply, .. } | Self::Avatar { reply, .. } => answer(actor, reply, Err(e)),
            Self::Profile { reply } | Self::Credentials { reply, .. } => {
                answer(actor, reply, Err(e))
            }
        }
    }
}

/// What a started write's task needs to post its end.
pub(super) struct Ticket {
    epoch: u64,
    seq: u64,
    tx: mpsc::UnboundedSender<Done>,
}

impl Ticket {
    pub(super) fn send(self, outcome: Outcome) {
        let _ = self.tx.send(Done::Own(OwnDone::Ended {
            epoch: self.epoch,
            seq: self.seq,
            outcome,
        }));
    }
}

/// Makes `job` the running write; its task posts its end with the ticket.
pub(super) fn begin(actor: &mut Actor, job: Job) -> Ticket {
    actor.own.next += 1;
    let seq = actor.own.next;
    actor.own.running = Some(Running { seq, job });
    Ticket {
        epoch: actor.epoch,
        seq,
        tx: actor.done_tx.clone(),
    }
}

/// Ties `task` to the running avatar write: a sign-out, a removal or the
/// actor's end, which drop the write, stop it before it is sent.
pub(super) fn hold(actor: &mut Actor, task: AbortHandle) {
    if let Some(Running {
        job: Job::Avatar { task: slot, .. },
        ..
    }) = &mut actor.own.running
    {
        *slot = Some(Task(task));
    }
}

/// What a status write sends, and what it applies once the server took it.
pub(super) struct Sent {
    /// `status` of `users.setStatus`; `None`: the server keeps the chosen
    /// status (a text alone).
    status: Option<UserStatus>,
    /// `message`; `None`: not sent, the text stays.
    text: Option<String>,
    /// `expiresAt`; `None`: not sent, the status does not clear itself.
    expires: Option<RcDate>,
    /// The status is recorded as the chosen one (a pick); otherwise the
    /// shown status stays and only the text and the expiry change.
    chosen: bool,
    /// A text for the recent texts.
    remember: Option<String>,
}

pub(super) fn handle(actor: &mut Actor, cmd: OwnCmd) {
    match cmd {
        OwnCmd::Options { reply } => {
            let r = options(actor);
            answer(actor, reply, r);
        }
        OwnCmd::Profile { reply } => profile::read(actor, reply),
        OwnCmd::Policy { reply } => credentials::policy(actor, reply),
        OwnCmd::RequestCode { reply } => credentials::request_code(actor, reply),
        OwnCmd::Delete(asked) => deletion::ask(actor, asked),
        OwnCmd::TestMeBound(bound) => actor.own.me_read_bound = Some(bound),
        OwnCmd::Write(write) => {
            if !actor.is_signed_in() {
                return write.fail(actor, FfiError::NotSignedIn);
            }
            match write {
                // Checked now as well: a change that cannot be sent is
                // answered at once, not after the writes before it.
                OwnWrite::Credentials(pending) => credentials::ask(actor, *pending),
                write => actor.own.queued.push_back(write),
            }
            next(actor);
        }
    }
}

/// `Account.status_options`: read from the workspace and the config.
fn options(actor: &Actor) -> Result<StatusOptions, FfiError> {
    if !actor.is_signed_in() {
        return Err(FfiError::NotSignedIn);
    }
    let ws = &actor.ws;
    let recent = actor
        .with_app(|app| {
            app.config
                .read(|c| dto::recent_texts(&c.recent_status_texts))
        })
        .and_then(Result::ok)
        .unwrap_or_default();
    Ok(StatusOptions {
        can_send: sendable(actor).is_ok(),
        offered: own_status::offered(ws)
            .into_iter()
            .map(PresenceStatus::from)
            .collect(),
        chosen: ws.my_chosen_status().map(PresenceStatus::from),
        custom: dto::custom_statuses(ws),
        text_allowed: own_status::text_allowed(ws),
        text_max: own_status::MAX_TEXT as u32,
        clear_after: ws.status_expiry_on_server(),
        recent_texts: recent,
    })
}

/// The client a write is sent with now, or why none is.
pub(super) fn sendable(actor: &Actor) -> Result<RestClient, FfiError> {
    if !actor.is_signed_in() {
        return Err(FfiError::NotSignedIn);
    }
    if lifecycle::is_suspended(actor) || !view::is_loaded(actor) {
        return Err(FfiError::NotConnected);
    }
    actor.check_cleartext()?;
    actor.rest.clone().ok_or(FfiError::NotConnected)
}

/// Starts the next waiting write when none runs; each one its checks
/// answer is answered at once.
fn next(actor: &mut Actor) {
    while actor.own.running.is_none() {
        let Some(write) = actor.own.queued.pop_front() else {
            return;
        };
        match write {
            OwnWrite::Status { write, reply } => match step(actor, write) {
                Ok(Some((rest, sent))) => start(actor, rest, sent, reply),
                Ok(None) => answer(actor, reply, Ok(())),
                Err(e) => answer(actor, reply, Err(e)),
            },
            OwnWrite::Profile { edits, reply } => profile::save(actor, edits, reply),
            OwnWrite::Avatar { file, reply } => profile::set_avatar(actor, file, reply),
            OwnWrite::ResetAvatar { reply } => profile::reset_avatar(actor, reply),
            OwnWrite::Credentials(pending) => credentials::start(actor, *pending),
        }
    }
}

fn not_allowed() -> FfiError {
    FfiError::Refused {
        refusal: Refusal::NotAllowed,
    }
}

/// The checks of `write` asked now: `None` when there is nothing to send,
/// else the client and what to send.
fn step(actor: &Actor, write: StatusWrite) -> Result<Option<(RestClient, Sent)>, FfiError> {
    let rest = sendable(actor)?;
    let ws = &actor.ws;
    let now = Utc::now();
    let sent = match write {
        StatusWrite::Set { status, clear } => {
            let status = UserStatus::from(status);
            if !own_status::offered(ws).contains(&status) {
                return Err(not_allowed());
            }
            let expires = expiry(ws, clear, now)?;
            // A preset clears the text, as the web client does; without
            // the text permission none is sent.
            let text = own_status::text_allowed(ws).then(String::new);
            let cleared = own_status::is_cleared(Some(status), text.as_deref());
            Sent {
                status: Some(status),
                text,
                expires: expires.filter(|_| !cleared),
                chosen: true,
                remember: None,
            }
        }
        StatusWrite::Custom { id, clear } => {
            let offered = own_status::offered(ws);
            let Some(custom) = own_status::offered_custom(ws).into_iter().find(|c| {
                c.id == id
                    && dto::usable(c)
                    && offered.contains(&c.status_type)
                    && !label(&c.name, MAX_LABEL).is_empty()
            }) else {
                return Err(not_allowed());
            };
            let (status, name) = (custom.status_type, custom.name.clone());
            Sent {
                status: Some(status),
                text: Some(name.clone()),
                expires: expiry(ws, clear, now)?,
                chosen: true,
                remember: Some(name),
            }
        }
        StatusWrite::Text { text, clear } => {
            if !own_status::text_allowed(ws) {
                return Err(not_allowed());
            }
            let text = text.trim();
            // The cut text sent back unchanged (as the account holds it, or
            // as `Me.status_text` shows it): nothing to send.
            if own_status::text_cut(ws) {
                let mine = own_status::my_text(ws);
                if text == mine.trim() || text == line(&mine, MAX_LABEL) {
                    return Ok(None);
                }
            }
            // The server cuts at 120 UTF-16 code units, as Kotlin's
            // `String.length` counts.
            if text.encode_utf16().count() > own_status::MAX_TEXT {
                return Err(too_long_text());
            }
            let expires = expiry(ws, clear, now)?;
            let cleared = own_status::is_cleared(ws.my_chosen_status(), Some(text));
            Sent {
                status: None,
                text: Some(text.to_owned()),
                expires: expires.filter(|_| !cleared),
                chosen: false,
                remember: Some(text.to_owned()),
            }
        }
        StatusWrite::Keep => {
            if ws.my_status_expiry(now.timestamp_millis()).is_none() {
                return Ok(None);
            }
            // The chosen status again, without `expiresAt`; its text with it
            // where the server would clear it, the text alone when the
            // chosen status is not known.
            let Some((status, text)) = own_status::keep_status_args(ws) else {
                return Err(FfiError::Unsupported {
                    reason: "the status cannot be kept: its text cannot be sent back".to_owned(),
                });
            };
            Sent {
                status,
                text,
                expires: None,
                chosen: false,
                remember: None,
            }
        }
    };
    Ok(Some((rest, sent)))
}

fn too_long_text() -> FfiError {
    FfiError::invalid_argument("the status text is longer than 120 UTF-16 code units")
}

/// The `expiresAt` of a status set at `now` that clears by `clear`.
fn expiry(
    ws: &Workspace,
    clear: StatusClear,
    now: DateTime<Utc>,
) -> Result<Option<RcDate>, FfiError> {
    let now_ms = now.timestamp_millis();
    let at_ms = match clear {
        StatusClear::Never => return Ok(None),
        StatusClear::Current => match ws.my_status_expiry(now_ms) {
            Some(at) => at.timestamp_millis(),
            None => return Ok(None),
        },
        StatusClear::After {
            after,
            utc_offset_min,
        } => {
            if utc_offset_min.unsigned_abs() > 18 * 60 {
                return Err(FfiError::invalid_argument("the UTC offset is out of range"));
            }
            let offset = utc_offset_min
                .checked_mul(60)
                .and_then(FixedOffset::east_opt)
                .ok_or_else(|| FfiError::invalid_argument("the UTC offset is out of range"))?;
            rustket_core::quiet::ClearAfter::from(after)
                .at(&now.with_timezone(&offset))
                .map_or(now_ms, |at| at.timestamp_millis())
        }
        StatusClear::At { at_ms } => {
            if at_ms <= now_ms {
                return Err(FfiError::invalid_argument("the time is not in the future"));
            }
            at_ms
        }
    };
    if RcDate::from_millis(at_ms).is_none() {
        return Err(FfiError::invalid_argument("the time is out of range"));
    }
    match own_status::expiry_to_send(ws, Some(at_ms)) {
        Ok(at) => Ok(at),
        Err(NoServerExpiry) => Err(FfiError::Unsupported {
            reason: "this server does not clear statuses".to_owned(),
        }),
    }
}

/// Sends `sent` in a task of its own; its end comes back as
/// [`OwnDone::Ended`].
fn start(actor: &mut Actor, rest: RestClient, sent: Sent, reply: Reply<()>) {
    let (status, text, expires) = (sent.status, sent.text.clone(), sent.expires);
    let ticket = begin(actor, Job::Status { sent, reply });
    tokio::spawn(async move {
        let result = match status {
            Some(st) => rest.users_set_status(st, text.as_deref(), expires).await,
            None => {
                rest.users_set_status_message(text.as_deref().unwrap_or(""), expires)
                    .await
            }
        };
        ticket.send(Outcome::Status(result));
    });
}

pub(super) fn done(actor: &mut Actor, done: OwnDone) {
    let (epoch, seq, outcome) = match done {
        OwnDone::Ended {
            epoch,
            seq,
            outcome,
        } => (epoch, seq, outcome),
        OwnDone::Policy { epoch, result } => {
            return credentials::policy_read(actor, epoch, result);
        }
        OwnDone::Code {
            epoch,
            result,
            reply,
        } => return credentials::code_sent(actor, epoch, result, reply),
        OwnDone::Deleted(ended) => return deletion::ended(actor, *ended),
    };
    if epoch != actor.epoch || actor.own.running.as_ref().map(|r| r.seq) != Some(seq) {
        return;
    }
    let Some(Running { job, .. }) = actor.own.running.take() else {
        return;
    };
    match (job, outcome) {
        (Job::Status { sent, reply }, Outcome::Status(result)) => {
            status_done(actor, sent, result, reply)
        }
        (Job::Profile { reply }, Outcome::Profile(result)) => profile::saved(actor, *result, reply),
        (Job::Avatar { reply, .. }, Outcome::Avatar(result)) => {
            profile::avatar_done(actor, result, reply)
        }
        (Job::Credentials { reply, sent }, Outcome::Credentials(ended)) => {
            credentials::done(actor, *ended, sent, reply)
        }
        (job, _) => job.fail(
            actor,
            FfiError::internal("an own write ended with another's result"),
        ),
    }
    next(actor);
}

/// The end of a status write.
fn status_done(actor: &mut Actor, sent: Sent, result: rocketchat::Result<()>, reply: Reply<()>) {
    match result {
        Ok(()) => {
            apply(&mut actor.ws, &sent);
            if let Some(text) = sent.remember {
                actor.with_app(|app| {
                    let _ = app
                        .config
                        .edit(|c| own_status::remember(&mut c.recent_status_texts, &text));
                });
            }
            answer(actor, reply, Ok(()));
        }
        Err(e) => {
            let e = FfiError::of_action(&e);
            tracing::debug!(
                server = %actor.sid,
                kind = ?ErrorInfo::from(&e).kind,
                "a status write failed"
            );
            answer(actor, reply, Err(e));
        }
    }
}

/// What the server took, applied before the stream confirms it (the
/// desktop's `Message::StatusSet`).
fn apply(ws: &mut Workspace, sent: &Sent) {
    let Some(uid) = ws.user_id().map(str::to_owned) else {
        return;
    };
    ws.apply_status_expiry(&uid, sent.expires);
    match sent.status {
        Some(st) if sent.chosen => ws.apply_my_status(st, sent.text.as_deref()),
        _ => {
            let shown = ws.my_status();
            let username = ws.username().map(str::to_owned);
            ws.apply_user_status(&uid, username.as_deref(), shown, sent.text.as_deref());
        }
    }
}

/// The workspace is about to be replaced: the running and the waiting
/// writes answer `NotSignedIn`; the running one's end is dropped (an avatar
/// not yet sent is not sent, a waiting change of the credentials is never
/// sent), `check_profile` has no base and the password policy goes.
pub(super) fn workspace_replaced(actor: &mut Actor) {
    actor.shared.set_profile_base(None);
    credentials::workspace_replaced(actor);
    if let Some(running) = actor.own.running.take() {
        running.job.fail(actor, FfiError::NotSignedIn);
    }
    for write in std::mem::take(&mut actor.own.queued) {
        write.fail(actor, FfiError::NotSignedIn);
    }
}

#[uniffi::export]
impl Account {
    /// What can be chosen for the own status now: the statuses and custom
    /// statuses offered, the chosen one, whether a text may be set and its
    /// limit, whether "Clear after" may be offered (`clear_after`), the
    /// recent texts, and whether a write can be sent now (`can_send`).
    /// Read from what the account holds; asks the server nothing.
    /// `NotSignedIn` when signed out.
    pub async fn status_options(&self) -> Result<StatusOptions, FfiError> {
        self.ask(|reply| Cmd::Own(OwnCmd::Options { reply })).await
    }

    /// Sets the status to `status` (`Offline` is "Invisible") and clears
    /// the status text, as a pick of a preset does on the web; `clear`
    /// says when the server clears the status. Refused before sending:
    /// `Refused { NotAllowed }` for a status not in `offered`;
    /// `Unsupported` for a `clear` with a time where `clear_after` is
    /// false; `InvalidArgument` for a time not in the future or a UTC
    /// offset beyond ±18 hours. The server gives `Online` without a text no
    /// expiry: none is sent and `Me` shows none, whatever `clear` says. A
    /// write: see `set_status_text`.
    pub async fn set_status(
        &self,
        status: PresenceStatus,
        clear: StatusClear,
    ) -> Result<(), FfiError> {
        self.write(StatusWrite::Set { status, clear }).await
    }

    /// Sets a custom status of `status_options().custom`: its status, with
    /// its name as the text (remembered among the recent texts).
    /// `Refused { NotAllowed }` for an id not offered now. Otherwise as
    /// `set_status`.
    pub async fn set_custom_status(&self, id: String, clear: StatusClear) -> Result<(), FfiError> {
        self.write(StatusWrite::Custom { id, clear }).await
    }

    /// Sets the status text alone (trimmed; empty clears it): the server
    /// keeps the status the user chose. A non-empty text is remembered
    /// among the recent texts. Pass `StatusClear::Current` to keep the
    /// current expiry: any other value replaces it (`Never` drops it).
    /// Refused before sending: `InvalidArgument` for a text longer than
    /// 120 UTF-16 code units; `Refused { NotAllowed }` without `text_allowed`;
    /// `clear` as in `set_status`. The text `Me` shows with
    /// `status_text_cut`, passed back unchanged, answers `Ok` and sends
    /// nothing.
    ///
    /// Every write of the own status is sent once, in order with the
    /// account's other own writes, and runs to its end when the caller
    /// stops waiting. When it answers `Ok` the state shows the change.
    /// `NotSignedIn`; `NotConnected` while suspended or before the first
    /// load (nothing sent); `CleartextNotAllowed`. A refusal of the server
    /// is `Refused` and `RateLimited` passes with its wait (the server
    /// takes five a minute): nothing was done. `Network`, `Timeout`,
    /// `Server` and `Internal` mean the answer is not known: nothing is
    /// applied here, the state follows what the server holds; do not send
    /// again by itself.
    pub async fn set_status_text(&self, text: String, clear: StatusClear) -> Result<(), FfiError> {
        self.write(StatusWrite::Text { text, clear }).await
    }

    /// "Keep this status": the current status no longer clears itself (the
    /// chosen status is sent again without an expiry; the text stays).
    /// Answers `Ok` with nothing sent when the status has no expiry;
    /// `Unsupported` in the rare case that the text would have to be sent
    /// again and cannot: it is cut (`Me.status_text_cut`), or the status is
    /// online and the server takes no texts now. A write: see
    /// `set_status_text`.
    pub async fn keep_status(&self) -> Result<(), FfiError> {
        self.write(StatusWrite::Keep).await
    }
}

impl Account {
    async fn write(&self, write: StatusWrite) -> Result<(), FfiError> {
        self.ask(|reply| Cmd::Own(OwnCmd::Write(OwnWrite::Status { write, reply })))
            .await
    }
}
