//! The `Room` object: one open handle of a room of an [`Account`](crate::Account),
//! and the [`RoomObserver`] that receives its timeline.
//!
//! The work lives in the account's actor (`account/rooms.rs`): a handle only
//! sends commands and reads its last published timeline from its slot.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use tokio::sync::oneshot;

use crate::account::actions::{ActCmd, Flag};
use crate::account::rooms::{DetailsCmd, PeopleJob, QueueJob, Recover, RoomCmd};
use crate::account::{AccountShared, Cmd, Reply};
use crate::dto::actions::{MessageAction, WhoReacted};
use crate::dto::details::{
    FilesPage, FilesQuery, MembersPage, MembersQuery, MessageListKind, RoomDetails,
};
use crate::dto::discussions::{
    DiscussionDraft, DiscussionsPage, NewDiscussion, RoomsQuery, StartedDiscussion,
    TeamChannelsPage,
};
use crate::dto::encryption::UnencryptedReason;
use crate::dto::people::{InviteLink, InviteOutcome, MemberAction, check_invites};
use crate::dto::room_list::RoomKind;
use crate::dto::room_notify::RoomNotificationsChanges;
use crate::dto::search::{LinkTarget, MessagePlace, Reveal, SearchPage};
use crate::dto::settings::{RoomSettings, RoomSettingsChanges, check_changes};
use crate::dto::suggest::Suggestions;
use crate::dto::thread_list::ThreadFilter;
use crate::dto::timeline::{
    RoomClosedReason, RoomHeader, SendAvailability, SendOptions, TimelineSnapshot,
    UploadAvailability,
};
use crate::dto::upload::{FileOptions, FileToSend, UploadRow};
use crate::notify::{NotifyHandle, ObserverCell, Slot};
use crate::thread_list::{ListShared, ThreadList, ThreadListObserver};
use crate::{FfiError, runtime};

/// Receives the timeline of one open room. Implemented by the host app;
/// called on the Rust thread `rustket-cb` (the account observer's thread),
/// one call at a time, never on the UI thread. An error a method returns is
/// logged and otherwise ignored.
#[uniffi::export(foreign)]
pub trait RoomObserver: Send + Sync {
    /// The latest timeline. Coalesced: a slow observer gets only the newest.
    fn on_timeline(&self, timeline: TimelineSnapshot) -> Result<(), FfiError>;
    /// The handle ended without `Room.detach`: `Gone` when the room left the
    /// account (deleted, or the user left or was removed), `SignedOut` when
    /// the account signed out, the server ended its session or it signed in
    /// again. The last call of a handle, at most once. Not started once
    /// `Room.detach` returned (a call already being delivered then may
    /// still complete), nor when the account stops with its `Rustket` or
    /// after a failure (the account's state shows that).
    fn on_closed(&self, reason: RoomClosedReason) -> Result<(), FfiError>;
    /// The uploads of this room or thread (`Room.send_file`), in the order
    /// they were sent: the first list once the handle is open (empty when
    /// there are none), then every change. Coalesced like the timeline: a
    /// slow observer gets only the newest list.
    fn on_uploads(&self, uploads: Vec<UploadRow>) -> Result<(), FfiError>;
}

/// Shared with the room's or thread's other handles and with the actor's
/// last published snapshot (`account::rooms`): the rows are copied only when
/// the host takes them (a callback, `Room.snapshot`), with no lock held.
pub(crate) type TimelineSlot = Slot<Arc<TimelineSnapshot>, dyn RoomObserver>;
pub(crate) type UploadsSlot = Slot<Vec<UploadRow>, dyn RoomObserver>;

/// Handle numbers, unique in the process (thread lists take theirs here
/// too): a handle of an earlier actor of the account is never taken for one
/// of a new actor.
pub(crate) static NEXT_HANDLE: AtomicU64 = AtomicU64::new(1);

/// What a handle and the actor share: the observer, the published timeline
/// and whether the handle ended.
pub(crate) struct RoomShared {
    pub(crate) observer: Arc<ObserverCell<dyn RoomObserver>>,
    pub(crate) timeline: Arc<TimelineSlot>,
    /// The uploads of the handle's room or thread (`account::rooms::uploads`).
    pub(crate) uploads: Arc<UploadsSlot>,
    notify: NotifyHandle,
    /// Closed by the host, or ended by the actor (`on_closed`).
    closed: AtomicBool,
    /// A thread handle's thread, set by the actor before `open_thread`
    /// answers; never set on a room handle.
    pub(crate) tmid: OnceLock<String>,
    /// The handle's room: set when the handle is made, or for
    /// `Account.open_target` by the actor before it answers.
    pub(crate) rid: OnceLock<String>,
}

impl RoomShared {
    pub(crate) fn new(notify: NotifyHandle, observer: Arc<dyn RoomObserver>) -> Arc<Self> {
        let cell = ObserverCell::<dyn RoomObserver>::new();
        cell.set(Some(observer));
        Arc::new(Self {
            timeline: Slot::new(notify.clone(), cell.clone(), "on_timeline", |o, t| {
                o.on_timeline(Arc::unwrap_or_clone(t))
            }),
            uploads: Slot::new(notify.clone(), cell.clone(), "on_uploads", |o, u| {
                o.on_uploads(u)
            }),
            observer: cell,
            notify,
            closed: AtomicBool::new(false),
            tmid: OnceLock::new(),
            rid: OnceLock::new(),
        })
    }

    /// The actor ended the handle: queues `on_closed` behind the timelines
    /// already queued. The observer is released right after that call, so
    /// no later timeline reaches it.
    pub(crate) fn end(&self, reason: RoomClosedReason) {
        if self.closed.swap(true, Ordering::AcqRel) {
            return;
        }
        let cell = self.observer.clone();
        self.notify.notice(&self.observer, "on_closed", move |o| {
            // `o` is the job's own reference: the cell lets go of its one
            // first, with no lock held.
            cell.set(None);
            o.on_closed(reason)
        });
    }

    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }
}

/// One open room. Several handles may be open on the same room; each has its
/// own observer and visibility. End the handle when the room leaves the
/// screen for good: in Kotlin with the generated `close()` or `use {}`, which
/// release the object; in Swift with `detach()`, because an observer that
/// refers to its `Room` would otherwise keep both alive. Releasing the last
/// reference ends it too.
/// Every call returns at once or awaits a reply from the account's actor; a
/// caller that stops waiting never stops the work (a message is still sent).
#[derive(uniffi::Object)]
pub struct Room {
    handle: u64,
    account: Arc<AccountShared>,
    shared: Arc<RoomShared>,
}

impl Room {
    pub(crate) fn new(rid: String, account: Arc<AccountShared>, shared: Arc<RoomShared>) -> Self {
        let _ = shared.rid.set(rid);
        Self::unresolved(account, shared)
    }

    /// A handle whose room the actor names (`shared.rid`) when it opens it
    /// (`Account.open_target`).
    pub(crate) fn unresolved(account: Arc<AccountShared>, shared: Arc<RoomShared>) -> Self {
        Self {
            handle: NEXT_HANDLE.fetch_add(1, Ordering::Relaxed),
            account,
            shared,
        }
    }

    pub(crate) fn handle(&self) -> u64 {
        self.handle
    }

    fn post(&self, cmd: RoomCmd) {
        if !self.shared.is_closed() {
            let _ = self.account.send(Cmd::Room(cmd));
        }
    }

    /// Sends the command `make` builds and waits for its reply; only the wait
    /// stops when the caller stops waiting.
    async fn ask<T: Send + 'static>(
        &self,
        make: impl FnOnce(Reply<T>) -> RoomCmd,
    ) -> Result<T, FfiError> {
        if self.shared.is_closed() {
            return Err(FfiError::UnknownRoom);
        }
        let (reply, rx) = oneshot::channel();
        self.account.send(Cmd::Room(make(reply)))?;
        runtime::run(async move { rx.await.map_err(|_| FfiError::AccountStopped)? }).await
    }

    /// Sends a room action (`account::rooms::room_actions`) and waits for its
    /// reply; the action runs on when the caller stops waiting.
    async fn room_action(
        &self,
        action: rustket_core::room_details::RoomAction,
    ) -> Result<(), FfiError> {
        let handle = self.handle;
        self.ask(|reply| RoomCmd::Action {
            handle,
            job: QueueJob::Room { action, reply },
        })
        .await
    }

    /// Sends a write of the room's administration (`save_settings`,
    /// `set_archived`) to the room's queue and waits for its reply; the
    /// write runs on when the caller stops waiting.
    async fn room_job(&self, make: impl FnOnce(Reply<()>) -> QueueJob) -> Result<(), FfiError> {
        let handle = self.handle;
        self.ask(|reply| RoomCmd::Action {
            handle,
            job: make(reply),
        })
        .await
    }

    /// Sends a write of a room's people (`account::rooms::people`) to the
    /// room's queue and waits for its reply; the write runs on when the
    /// caller stops waiting.
    async fn people<T: Send + 'static>(
        &self,
        make: impl FnOnce(Reply<T>) -> PeopleJob,
    ) -> Result<T, FfiError> {
        let handle = self.handle;
        self.ask(|reply| RoomCmd::Action {
            handle,
            job: QueueJob::People(make(reply)),
        })
        .await
    }

    /// Sends an action on a message ([`ActCmd`]) and waits for its reply.
    async fn act<T: Send + 'static>(
        &self,
        make: impl FnOnce(Reply<T>) -> ActCmd,
    ) -> Result<T, FfiError> {
        let handle = self.handle;
        self.ask(|reply| RoomCmd::Act {
            handle,
            cmd: make(reply),
        })
        .await
    }

    /// The timeline before the actor published one.
    /// The handle's room id (empty only before an `open_target` answered,
    /// when no caller holds the handle).
    fn rid_str(&self) -> &str {
        self.shared.rid.get().map_or("", String::as_str)
    }

    fn placeholder(&self) -> TimelineSnapshot {
        TimelineSnapshot {
            rid: self.rid_str().to_owned(),
            epoch: 0,
            version: 0,
            header: RoomHeader {
                name: crate::dto::text::shown_label(self.rid_str()).into_owned(),
                kind: RoomKind::Channel,
                avatar_url: String::new(),
                topic: None,
                send: SendAvailability::Allowed,
                can_react: false,
                dm_status: None,
                threads: false,
                threads_unread: None,
                unread_threads: Vec::new(),
                upload: UploadAvailability::Blocked,
                upload_max_bytes: None,
                join: None,
                details_digest: 0,
                encryption: crate::dto::encryption::RoomEncryption::OFF,
                video_call: None,
            },
            rows: Vec::new(),
            has_more_before: false,
            loading_before: false,
            first_page_loaded: false,
            history_error: None,
            unread_divider_id: None,
            typing: None,
            reading: crate::dto::timeline::RoomReading::NotWaiting,
            first_unread_id: None,
            thread: None,
            saved_rows: false,
            viewing: 0,
            loaded_from_ms: None,
        }
    }
}

/// A text over what the server's filter is given: refused before anything
/// reads it.
fn check_rooms_query(query: &RoomsQuery) -> Result<(), FfiError> {
    if crate::dto::find::too_long(&query.text) {
        return Err(FfiError::invalid_argument(
            "the text is longer than 256 characters",
        ));
    }
    Ok(())
}

#[uniffi::export]
impl Room {
    /// The room id (on a thread handle too).
    pub fn rid(&self) -> String {
        self.rid_str().to_owned()
    }

    /// The thread of a handle `Account.open_thread` returned (the parent's
    /// id, also when it was opened by a reply's id); `None` for a room
    /// handle. Fixed for the handle's life; never waits.
    pub fn tmid(&self) -> Option<String> {
        self.shared.tmid.get().cloned()
    }

    /// The latest timeline, as last published to the observer (the first one
    /// is published before `Account.open_room` returns).
    pub fn snapshot(&self) -> TimelineSnapshot {
        self.shared
            .timeline
            .get()
            .map_or_else(|| self.placeholder(), Arc::unwrap_or_clone)
    }

    /// Whether the room is on screen with the app in the foreground; handles
    /// start hidden. Becoming visible (no handle of the room visible before)
    /// moves the unread divider to what arrived while the room was hidden.
    /// What marks a visible room read depends on the rule
    /// (`Rustket.mark_read_on_open`). On: the facade has no viewport, so a
    /// visible room counts as seen: it is marked read as messages arrive,
    /// after a reconnect when it is unread, and when it becomes visible if
    /// it was unread when this handle was opened or is unread now. Off (the
    /// default): the same, once nothing is left to wait for. An unread
    /// visible room waits while a catch-up is outstanding (after a lost
    /// connection, a resume or a failed message sync, until the room's
    /// messages are synced); while unread messages may be older than the
    /// loaded history (page back with `load_older`); until its first unread
    /// message was seen since the room last became visible, or was seen
    /// before and is still the first unread (see `message_shown`); and while
    /// no loaded row explains the unread state: after three seconds without
    /// the message (it normally arrives meanwhile) the facade asks the
    /// server for the room's messages since the last seen time. What they
    /// bring is waited for as above; if nothing explains the state (the
    /// message was deleted, the user renamed the room) the room is marked,
    /// then or when it can be. A question that failed is asked again, after
    /// the wait, at the next sync, reconnect or show. Without a last seen
    /// time (such as a new group) only the first page is waited for; nothing
    /// is waited for when the unread messages are loaded but none is shown
    /// (hidden system messages).
    /// `Room.mark_read` never waits.
    pub fn set_visible(&self, visible: bool) {
        self.post(RoomCmd::Visible {
            handle: self.handle,
            visible,
        });
    }

    /// Begins a new viewing of a visible room whose user did not leave it:
    /// what was reported (`message_shown`) counts no more, as after
    /// `set_visible(false)` and `set_visible(true)`, but the unread divider
    /// stays where it is. For a host's gap rule (the guide: Rooms, Marking
    /// read). The new number comes with the next snapshot. Nothing on a
    /// hidden handle.
    pub fn renew_viewing(&self) {
        self.post(RoomCmd::RenewViewing {
            handle: self.handle,
        });
    }

    /// Reports that message `message_id` (a row's `id`) is on screen in this
    /// handle's list. Report every row as it becomes visible, in any order
    /// (Compose: the list's visible items; iOS: the frames of the list's rows,
    /// never `onAppear`, which also runs for rows made ahead of the screen),
    /// while the list is at rest or has gone slowly with a finger for a moment
    /// (the guide's `seen.json`, Rule tables).
    ///
    /// `viewing` is the one of the snapshot the row was laid out from
    /// (`TimelineSnapshot.viewing`, not of the newest one received): a report
    /// counts only while it is the timeline's current one, so that rows laid
    /// out before messages were filled in between them cannot stand for those.
    /// When the snapshot that is laid out has another `viewing` than the one
    /// before, forget what was reported and report the rows on screen of this
    /// layout. That is the only occasion to report rows again: a handle shown,
    /// a suspension, a reconnect, missed messages filled in, a new first unread
    /// message, the first page in place of saved rows all bring a snapshot with a new number (a first
    /// unread already seen stays seen while it is the first unread and the
    /// server has not marked it read).
    ///
    /// Cheap and idempotent; an id no longer in the timeline, another room's
    /// id, a hidden handle's report and a pending row are ignored (report the
    /// row again once it is sent). It only matters under the rule
    /// `Rustket.mark_read_on_open() == false`: an unread visible room is marked
    /// read once its first unread message (`TimelineSnapshot.first_unread_id`)
    /// lies between the oldest and the newest row reported since the room
    /// became visible, its own row included, and nothing else is waited for (a
    /// catch-up, unread messages older than the loaded history, the server's
    /// answer about an unread state no loaded row explains: see `set_visible`):
    /// a list that opens at the bottom and shows the newest rows leaves the
    /// room unread until the user scrolls up to it, and a fast scroll that
    /// skips its row but reports rows on both sides counts. The view need not
    /// be at the bottom (the desktop's condition): a list opened at the divider
    /// is marked once its row is reported. While unread messages may be older
    /// than the loaded history (the timeline's `reading` is `OlderMessages`),
    /// page back with `load_older` as the user scrolls up; a page too many is
    /// harmless. Then, as long as the room stays visible, each new message is
    /// marked read once it is reported in turn. What the room waits for is the
    /// timeline's `reading` (`RoomReading`), the row it takes for the first
    /// unread `first_unread_id`. A visible room shows an unread bar under
    /// `OlderMessages`, and under `FirstUnread` while the row of
    /// `first_unread_id` is neither on screen (its report makes the state
    /// `NotWaiting` a round trip later) nor below the rows on screen (the way
    /// to the newest rows counts it then), as the desktop's bar shows; none
    /// while the first page loads, the timeline's `loading_before` and not
    /// its `first_page_loaded` (the state is `OlderMessages` until the page
    /// is in, also for a room whose unread rows will all be on screen, and
    /// also when a live message or the user's own send already gave it
    /// rows). Under `CatchingUp` and `AskingServer`, short waits as a rule, a
    /// bar that is not on screen yet shows only after a moment (the Android
    /// app waits a second, and under `AskingServer` past the three seconds
    /// before the facade asks), so that each incoming message does not flash
    /// it, and a bar already on screen stays. The bar always
    /// offers "mark read" (`mark_read`, which never waits); with a
    /// `first_unread_id`, or under `OlderMessages`, also "jump to first unread"
    /// (scroll to that row, paging back with `load_older` while the state is
    /// `OlderMessages`). While the timeline shows saved rows (its
    /// `saved_rows`), reports are ignored. The guide (Rooms, Marking read) has
    /// the whole rule.
    ///
    /// A row with a video call (`MessageRow.call`) is asked about through the
    /// same reports, in a room and in a thread.
    pub fn message_shown(&self, message_id: String, viewing: u64) {
        self.post(RoomCmd::Shown {
            handle: self.handle,
            id: message_id,
            viewing,
        });
    }

    /// Loads the next older page of history. `true` once a page was loaded
    /// and published; pages that show nothing (hidden thread replies or
    /// system messages) are skipped, at most 200 in a row, after which it
    /// answers `true` with nothing new shown and `has_more_before` as the
    /// server says (call again to go on); on a thread handle a page that
    /// added no reply also answers `true`. `false`
    /// when the start of the room was reached or a page is loading already.
    /// A failed page is returned as the error and also shown as the
    /// timeline's `history_error`; calling again retries it. Offline, the
    /// call fails with the network error (also shown as `history_error`);
    /// `NotConnected` only when the account has no client at all.
    /// `UnknownRoom` after `detach` or once the room ended.
    pub async fn load_older(&self) -> Result<bool, FfiError> {
        let handle = self.handle;
        self.ask(|reply| RoomCmd::Older { handle, reply }).await
    }

    /// Sends `text` as the desktop's composer sends it and returns the
    /// message id at once: the message is `Sending` in the timeline published
    /// before this returns, and keeps its id when it becomes `Sent` or
    /// `Failed`. The text is trimmed and an unclosed code block closed; with
    /// `options.quoting` the permalinks of the quoted messages go before it,
    /// one line each (the server turns them into quote attachments), and with
    /// `options.forwarding` those of the forwarded messages before them; the
    /// text may be empty then. The limit counts the whole text that goes out.
    ///
    /// Refused, with nothing sent: `InvalidArgument` for an empty text or a
    /// quoted id that is not a sent message shown in this room (not pending,
    /// system, removed, undecrypted or ephemeral); `Refused { CommandNotSent }` for a
    /// slash command (`/leave`, also with quotes: `send` never posts one as a
    /// message; without quotes run it with `run_command`; `//text` and
    /// `\/text` are plain text); `Refused { RoomNotWritable }` when the room does not
    /// accept messages from the user (the header's `send` says why);
    /// `EncryptionRequired` while the header's `send` is `EncryptionRequired`
    /// or `AskUnencrypted`; `Refused { EncryptionChanged }` with
    /// `options.only_encrypted` when the text would go out readable;
    /// `MessageTooLong` above the
    /// server's limit or above 1 MiB of UTF-8 (then with `max` 349,525). With
    /// `forwarding`: `InvalidArgument` for a message not chosen,
    /// `Refused { MessageGone }` or `Refused { Encrypted }` for one that is by
    /// now, `Refused { ForwardRefused }` where this room takes none. With
    /// `options.id`: `Refused { MessageIdRefused }`, and right after a start it
    /// waits for the saved data to be read (at most 2 seconds). The
    /// message still goes out, and settles, when the room is closed meanwhile.
    pub async fn send(&self, text: String, options: SendOptions) -> Result<String, FfiError> {
        let handle = self.handle;
        self.ask(|reply| RoomCmd::Send {
            handle,
            text,
            quoting: options.quoting,
            forwarding: options.forwarding,
            also_to_room: options.also_to_room,
            id: options.id,
            only_encrypted: options.only_encrypted,
            reply,
        })
        .await
    }

    /// The person agreed to write readable text into this room (on a thread
    /// handle: into its room) for `why`, the reason of
    /// `SendAvailability::AskUnencrypted` they were shown. Once this returns
    /// the header's `send` is `Allowed` and `encryption.sending` says that
    /// texts go out as they are. The answer is kept over a restart and holds
    /// until the encryption it was given for is back. Files accepted as they
    /// are that the question stopped go on by themselves; a message or a file
    /// accepted for encryption never goes out readable. A `Failed` message
    /// goes out with `retry_send`.
    ///
    /// `Refused { EncryptionChanged }` when that is not the open question any
    /// more: nothing is agreed to, show what the header says now.
    pub async fn write_unencrypted(&self, why: UnencryptedReason) -> Result<(), FfiError> {
        let handle = self.handle;
        self.ask(|reply| RoomCmd::WriteUnencrypted { handle, why, reply })
            .await
    }

    /// Sends a `Failed` message of this room again, or a `Waiting` one now
    /// (nothing for one that is still `Sending`); `InvalidArgument` for any other id. The room checks
    /// of `send` apply first: `Refused { RoomNotWritable }` when the room no
    /// longer accepts messages from the user, `EncryptionRequired` when nothing
    /// can be encrypted now, the person has to agree first
    /// (`SendAvailability::AskUnencrypted`), or the message was accepted for
    /// encryption and would go out readable, `Refused { EncryptionChanged }`
    /// with `only_encrypted` (as `SendOptions.only_encrypted`: the person saw
    /// this room encrypt as they tapped) when the message would go out
    /// readable, `Refused { CommandNotSent }` for a command text;
    /// the message then stays as it was. The same whole text goes out again
    /// (a quote reply with its links).
    ///
    /// The server is first asked for a message that may have arrived before
    /// (`MessageRow.maybe_sent`), and again when it refuses the retry: the row
    /// stays `Sending` for up to 10 seconds a question and becomes `Sent` when
    /// it is there, or goes when it was deleted there since. `Network` while
    /// only saved data is shown.
    #[uniffi::method(default(only_encrypted = false))]
    pub async fn retry_send(
        &self,
        message_id: String,
        only_encrypted: bool,
    ) -> Result<(), FfiError> {
        let handle = self.handle;
        self.ask(|reply| RoomCmd::Retry {
            handle,
            id: message_id,
            only_encrypted,
            reply,
        })
        .await
    }

    /// Joins the previewed room of this handle (`RoomHeader.join` says
    /// whether the user may, and whether a code is asked) with `code`, the
    /// room's join code when it asks for one (ignored when blank). Once
    /// this returns, the handle's published timeline shows the room joined
    /// (`send` no longer `NotJoined`, `join` `None`), the room is in the
    /// room list and its history loads as a member's. Joining a room the
    /// user has joined already does nothing. A second call while a join of
    /// the room runs waits for it: answered from its success, else run
    /// with its own code. When the user's subscription cannot be read after
    /// the server joined, the call waits for the session to bring it (at
    /// most 10 seconds), then answers the read's error (`RateLimited`,
    /// `Network`, `Timeout`, `Server`): the join may have gone through, and
    /// a retry is harmless. Refused, with nothing joined:
    /// `UnknownRoom` after `detach` or on a thread handle; `NotSignedIn`;
    /// `CleartextNotAllowed`; `NotConnected` without a client;
    /// `Refused { NotAllowed }` where `RoomHeader.join` is `None` (not a
    /// channel or discussion) or the server refuses; `Refused
    /// { WrongJoinCode }` for a missing or wrong code (checked by the
    /// server; a blank one when the header asks for a code, before any
    /// request); `InvalidArgument` for a code over 1,024 bytes. The code
    /// reaches no log line and no error text. Cancelling the call (Kotlin)
    /// does not stop the join.
    pub async fn join(&self, code: Option<String>) -> Result<(), FfiError> {
        let handle = self.handle;
        self.ask(|reply| RoomCmd::Join {
            handle,
            code: code.map(crate::account::rooms::JoinCode),
            reply,
        })
        .await
    }

    /// Removes a `Failed` or `Sending` message of this room from the
    /// timeline (one on its way may still arrive later); nothing for any
    /// other id.
    pub fn discard(&self, message_id: String) {
        self.post(RoomCmd::Discard {
            handle: self.handle,
            id: message_id,
        });
    }

    /// Sends a file into the room, or into the thread of a thread handle
    /// (with `options.text` as its message and `options.description` as its
    /// caption), and returns the upload's id once its row is in the uploads
    /// (`uploads()`, published before this returns): `Waiting`, then
    /// `Uploading`, then the row leaves the list when the message is posted
    /// (it shows in the timeline as the server's message), or it stays
    /// `Failed` for `retry_upload` or `discard_upload`. The upload belongs
    /// to the account: it goes on when the handle is closed, and a handle
    /// opened later on the same room or thread lists it; one that fails
    /// while no handle of its room or thread is open raises the account's
    /// `UploadFailed` notice. Two uploads of an account run at once, the
    /// others wait in order; when its turn comes, an upload is checked again
    /// as here (the room's refusals, uploads off, the file still a regular
    /// file) and a refusal fails it with that error, sending nothing. A
    /// sign-out, `remove_server` and the account's end stop every upload
    /// and empty the lists; a suspension does not. The uploads of a room the
    /// account no longer has (left, removed from it, deleted) stop and leave
    /// the lists.
    ///
    /// The facade only reads the file: never changes or deletes it. The host
    /// may delete its copy once the row has left the list (posted, cancelled
    /// or discarded), or the account signed out; a retry reads the file
    /// again from `file.path`.
    ///
    /// In an end-to-end encrypted room where `RoomEncryption.files_encrypted`
    /// says so, the file goes out encrypted on this device: its bytes, name,
    /// type, `text` and `description` reach the server only inside the
    /// ciphertext, under a random name. How a file goes out is read when it
    /// is accepted, at its start and at each retry, and the stricter
    /// decision wins: a file accepted encrypted is sealed from then on, and
    /// at its start and every retry it goes out encrypted or fails
    /// (`EncryptionRequired`, `Refused { EncryptedTooLarge }`, or the room's
    /// refusal), never as it is, also when the room would now take files
    /// unencrypted (a retry is then answered `EncryptionRequired`); a file
    /// accepted unencrypted goes out encrypted when its start finds the
    /// room asking for that. Its encrypted copy is written to a temporary
    /// file in the account's download directory (removed at the upload's
    /// end, whatever it is; a cancel or a sign-out stops the encryption
    /// between two chunks), and a retry encrypts it again with a new key.
    ///
    /// Refused, with nothing registered: `NotSignedIn`; `UnknownRoom` after
    /// `detach`; `InvalidArgument` for an empty or relative path, a path or
    /// name longer than 4 KiB, or a file that is not a regular file the app
    /// can read (no path in the text); the room's refusals of `send` (`Refused {
    /// RoomNotWritable }`, `EncryptionRequired`, and on a thread handle `Refused {
    /// ThreadsOff }` or `{ MessageGone }`); `Refused { FilesMustBeEncrypted }`
    /// where `RoomHeader.upload` is `Encrypted`; `Refused { EncryptionChanged }`
    /// where the file would go out readable in an encrypted room and
    /// `options.readable` was not set; `Refused { UploadsOff }` where
    /// `RoomHeader.upload` is `Off` or `OffInDirectMessages`; for `text`
    /// `Refused { CommandNotSent }` (a slash command) and `MessageTooLong`, for
    /// `description` `MessageTooLong` (both against the server's limit, as
    /// `send` counts it); `Refused { TooManyUploads }` with 50 uploads
    /// waiting, running or failed; then, by the file: `Refused { FileEmpty }`,
    /// `Refused { FileTooLarge }` (over `RoomHeader.upload_max_bytes`),
    /// `Refused { FileTypeNotAllowed }` (the server's type lists, for
    /// `file.mime` or, without one, the type of the name's extension).
    /// `CleartextNotAllowed` for an `http://` server the host does not allow.
    /// A caller that stops waiting does not stop it.
    pub async fn send_file(
        &self,
        file: FileToSend,
        options: FileOptions,
    ) -> Result<String, FfiError> {
        let handle = self.handle;
        self.ask(|reply| RoomCmd::SendFile {
            handle,
            file,
            options,
            reply,
        })
        .await
    }

    /// The uploads of this room or thread, as last published to the
    /// observer (`on_uploads`); empty before the first.
    pub fn uploads(&self) -> Vec<UploadRow> {
        self.shared.uploads.get().unwrap_or_default()
    }

    /// Stops a waiting or running upload of this room or thread and removes
    /// it from the list (a failed one is removed too). A file whose message
    /// the server was already posting may still appear. `InvalidArgument`
    /// for an id the list does not hold (it may have finished meanwhile).
    pub async fn cancel_upload(&self, id: String) -> Result<(), FfiError> {
        let handle = self.handle;
        self.ask(|reply| RoomCmd::Upload {
            handle,
            id,
            op: crate::account::rooms::UploadOp::Cancel,
            reply,
        })
        .await
    }

    /// Sends a `Failed` upload again, both steps, reading the file again
    /// from its path; it waits for its turn behind the others. Nothing for
    /// one that is waiting or running; `InvalidArgument` for an id the list
    /// does not hold. The room checks of `send_file` apply first
    /// (`NotSignedIn`, `Refused { RoomNotWritable }`, `EncryptionRequired`,
    /// `Refused { FilesMustBeEncrypted }`, `Refused { EncryptionChanged }`,
    /// `Refused { UploadsOff }`, `Refused { ThreadsOff }`,
    /// `CleartextNotAllowed`), and `EncryptionRequired` for a file accepted
    /// encrypted where the room would now take it unencrypted: the upload
    /// then stays `Failed`. A file removed
    /// or no longer readable fails again with `InvalidArgument`.
    ///
    /// Of a row that says `maybe_sent` the retry looks for the file's message
    /// first, before all these questions (only `NotSignedIn` and
    /// `CleartextNotAllowed` are answered at once): `Uploading` while it asks
    /// the server. There, the message is shown and the row leaves the list,
    /// nothing is sent; not there, the file goes out again as above, and what
    /// refuses it fails the row; when the server cannot be asked, the row is
    /// `Failed` with that error and still says `maybe_sent`. A message that
    /// appears before the new attempt has begun its last step ends it too.
    pub async fn retry_upload(&self, id: String) -> Result<(), FfiError> {
        let handle = self.handle;
        self.ask(|reply| RoomCmd::Upload {
            handle,
            id,
            op: crate::account::rooms::UploadOp::Retry,
            reply,
        })
        .await
    }

    /// Removes a `Failed` upload of this room or thread from the list;
    /// nothing for any other id.
    pub fn discard_upload(&self, id: String) {
        let (reply, _) = oneshot::channel();
        self.post(RoomCmd::Upload {
            handle: self.handle,
            id,
            op: crate::account::rooms::UploadOp::Discard,
            reply,
        });
    }

    /// Marks the room read now, its unread threads too with
    /// `include_threads`, and returns the server's answer. One request runs
    /// at a time per room: a call meanwhile waits for the next one. Visible
    /// rooms are marked automatically (see `set_visible` and
    /// `message_shown`); this call marks under either rule, and under the
    /// rule that waits for the first unread message the room waits for
    /// nothing more of what is there now until its last seen time changes:
    /// `reading` says `NotWaiting` and the bar goes, also when the call fails
    /// (offline, for one). The room then stays unread on the server and is
    /// marked by itself at the next change of its subscription or the next
    /// reconnect while it is visible, unless a message from someone else came
    /// after the call: that one waits to be seen as usual.
    pub async fn mark_read(&self, include_threads: bool) -> Result<(), FfiError> {
        let handle = self.handle;
        self.ask(|reply| RoomCmd::Read {
            handle,
            threads: include_threads,
            reply,
        })
        .await
    }

    /// The room's draft: the text the core keeps for it (`set_draft`), empty
    /// when there is none. Drafts go with a sign-out and with a sign-in (a new
    /// workspace), and with the process unless the host keeps drafts
    /// (`Rustket.set_keep_unsent`; then this waits for the saved data to be
    /// read, at most 2 seconds). `UnknownRoom` after `detach` or once the room ended.
    pub async fn draft(&self) -> Result<String, FfiError> {
        let handle = self.handle;
        self.ask(|reply| RoomCmd::Draft { handle, reply }).await
    }

    /// Sets the room's draft to `text` (as typed; a text of white space
    /// only, or an empty one, clears it). The room list's `has_draft`
    /// follows. Only queues the change, in call order. Every change of the
    /// text recomputes the room list (and the open room's timeline), so call
    /// it when the user pauses typing, when the room is left and when the app
    /// goes to the background, and at once when the field is emptied (a
    /// send); not at every keystroke. Nothing after `detach` or once the
    /// room ended; the draft itself stays when the room is closed.
    pub fn set_draft(&self, text: String) {
        self.post(RoomCmd::SetDraft {
            handle: self.handle,
            text,
        });
    }

    /// Moves what thread `thread_id` of this room leaves to the person in
    /// front of the room's draft, and returns the text it put there (`None`:
    /// there was none). For a thread that is gone: its handle ended with
    /// `on_closed(ThreadGone)`, or `open_thread` by the thread's own id was
    /// `Refused { MessageGone }`, or `thread_is_gone` answered `true`. That is
    /// not checked here.
    ///
    /// The text: the thread's replies whose row says `Failed`, oldest first,
    /// without what they quote or forward, then `draft` (what the host's field
    /// of the thread holds; `None`: the core's draft of it). One line break
    /// stands between two parts and before the room's draft; an empty part
    /// leaves none. These replies are discarded and the thread's draft is
    /// cleared in the same step, on the disk too. A reply on its way or waiting
    /// is not touched: call again with `None` when it fails later
    /// (`KeptMessage.failed`).
    ///
    /// `restored`: `draft` is what a saved state put into the field, the core
    /// had been told of it, nobody changed it, and it was not compared with
    /// `draft()` of the thread (it did not open). The core may know better by
    /// now: where its draft of the thread holds that text whole, or the room's
    /// draft has it as lines of its own (it was moved before the process
    /// ended), the core's draft of the thread counts, if there is one.
    ///
    /// A joined text that the disk does not take (over 32,000 characters, or
    /// in a room whose question about encryption is open) lives as long as the
    /// process, as any draft: the replies and the drafts it came from are no
    /// longer on the disk then.
    ///
    /// The host puts the text in front of its own field of the room, and tells
    /// the core the field's text (`set_draft`) before the call. Where the host
    /// keeps no drafts (`KeepUnsent.drafts`), the room's draft here stays as it
    /// is: the text is only in the answer.
    ///
    /// Right after a start it waits for the saved data to be read (at most 2
    /// seconds). `NotSignedIn`; `UnknownRoom` after `detach` or once the room
    /// ended; `Refused { MessageGone }` for an id over 255 bytes: nothing
    /// changed then. A handle of a thread stands for its room.
    pub async fn recover_thread(
        &self,
        thread_id: String,
        draft: Option<String>,
        restored: bool,
    ) -> Result<Option<String>, FfiError> {
        let handle = self.handle;
        self.ask(|reply| {
            RoomCmd::RecoverThread(Recover {
                handle,
                tmid: thread_id,
                draft,
                restored,
                reply,
            })
        })
        .await
    }

    /// What the user may do with message `message_id` now, in menu order
    /// (see `MessageAction`): the desktop's rules for this message, this
    /// room and this user at the time of the call. Each call the list names
    /// checks again when it is made, so a menu kept open a while can still
    /// be refused. Empty for a message that takes no action: `Sending`,
    /// `Failed`, a message only this client sees, a system message, a
    /// removed one. An encrypted message never lists `CopyLink`, and `Quote`
    /// and `Edit` only while it is shown decrypted (`Edit` also only where
    /// the edit would go out encrypted). `Refused { MessageGone }` when the
    /// timeline shows no such message.
    pub async fn message_actions(
        &self,
        message_id: String,
    ) -> Result<Vec<MessageAction>, FfiError> {
        let id = message_id;
        self.act(|reply| ActCmd::Actions { id, reply }).await
    }

    /// Sets (`on`) or removes the user's reaction `reaction` on message
    /// `message_id`: a key of the message's reactions (`ReactionStub.key`,
    /// `ReactionUsers.key`) as given, a Unicode emoji (`👍`) or the name of
    /// one of the server's emoji (`thumbsup`, `:party_parrot:`). Idempotent:
    /// setting a reaction the user has, or removing one they do not have,
    /// changes nothing. Answers once the server took it, with the timeline
    /// published that shows the server's record read back after it
    /// (`MessageRow.reactions`). Refused, with nothing sent: `UnknownEmoji`
    /// for anything else, `NotAllowed` for a system message, the kinds of
    /// `message_actions` (`NotSent`, `MessageGone`), and `RoomNotWritable`
    /// where the room takes no reactions from the user. The server refuses
    /// a key it does not know as an emoji, also to remove it (a deleted
    /// custom emoji): `NotAllowed`.
    /// `FfiError.may_have_happened` says whether a failed call may have changed
    /// something.
    pub async fn react(
        &self,
        message_id: String,
        reaction: String,
        on: bool,
    ) -> Result<(), FfiError> {
        let id = message_id;
        self.act(|reply| ActCmd::React {
            id,
            reaction,
            on,
            reply,
        })
        .await
    }

    /// The text to put into the edit field of message `message_id`: the text an
    /// edit replaces, as the server takes it: a file's caption (the first
    /// attachment's `description`) when it has one, otherwise the message's
    /// text (a quote reply's link lines included); empty when both are. After
    /// the check `Edit` is listed by. Refused: `Encrypted` for an encrypted
    /// message, `NotAllowed` without the permission or for a message the
    /// core kept only part of (its text over 1 MiB, its decrypted payload,
    /// or a caption: saving the kept part would replace the original),
    /// `MessageLocked` past the edit time limit, `RoomNotWritable` where the
    /// room takes no messages from the user, `EncryptionRequired` in an
    /// encrypted room, `MessageTooLong` for a source longer than the server's
    /// limit, and the kinds of `message_actions`.
    pub async fn edit_source(&self, message_id: String) -> Result<String, FfiError> {
        let id = message_id;
        self.act(|reply| ActCmd::EditSource { id, reply }).await
    }

    /// Saves `text` as the new text of message `message_id`, with the rules
    /// of `send`: trimmed, an unclosed code block closed, the limit checked.
    /// Answers once the server saved it, with the timeline that shows the
    /// edited message published. An unchanged text answers at once, with
    /// nothing sent. Refused, with nothing sent: `InvalidArgument` for an
    /// empty text (offer to delete the message instead), `Refused {
    /// CommandNotSent }` for a slash command (also after a quote reply's
    /// links: an edit never posts a command), `MessageTooLong` (as for
    /// `send`, also above 1 MiB of UTF-8), and the refusals of `edit_source`,
    /// checked again now. `Refused { CatchingUp }` (`NotConnected` without a
    /// connection), with nothing sent, before the first load is in: saved
    /// rooms do not say whether a room was encrypted since.
    /// `FfiError.may_have_happened` says whether a failed call may have changed
    /// something.
    ///
    /// `base`: what `edit_source` gave when the edit began. When the message's
    /// source is another one now (an edit on another device, a moderator's),
    /// `Refused { ChangedMeanwhile }`, with nothing sent; compared as it is,
    /// not trimmed. An unchanged text answers `Ok` first, whatever `base` says.
    /// A text this account's own edit gave the message since `edit_source` (in
    /// this process) is no other one: an edit that goes on after a save may keep
    /// its first `base`; better is the text that was saved, trimmed (after the
    /// end of the process no text counts as its own). `Refused { CatchingUp }`
    /// (`NotConnected` without a connection), nothing sent, while the copy of this
    /// device may be an old one (saved rows, a catch-up): keep `base` then.
    /// Without `base` the text replaces whatever is there. It is compared with
    /// the copy of this device: a change that has not arrived here is not seen,
    /// and the server checks nothing of the kind.
    #[uniffi::method(default(base = None))]
    pub async fn edit(
        &self,
        message_id: String,
        text: String,
        base: Option<String>,
    ) -> Result<(), FfiError> {
        let id = message_id;
        self.act(|reply| ActCmd::Edit {
            id,
            text,
            base,
            reply,
        })
        .await
    }

    /// Deletes message `message_id`. Answers once the server deleted it,
    /// with the timeline published that shows it gone, or shows a "message
    /// removed" row where the server keeps one (its show-deleted setting,
    /// or a thread parent). Refused, with nothing sent: `NotAllowed`
    /// without the permission, `MessageLocked` past the delete time limit,
    /// `RoomNotWritable` in a read-only room, and the kinds of
    /// `message_actions`. Ask the user before calling it.
    /// `FfiError.may_have_happened` says whether a failed call may have changed
    /// something.
    pub async fn delete_message(&self, message_id: String) -> Result<(), FfiError> {
        let id = message_id;
        self.act(|reply| ActCmd::Delete { id, reply }).await
    }

    /// Reports message `message_id` to the server's moderators with the
    /// user's `description` (`chat.reportMessage`), when `message_actions`
    /// offers `Report`: the desktop's "Report" dialog. The description is
    /// trimmed and sent as it is otherwise; ask for it first. Nothing is
    /// published: the server keeps the report for its moderators (and the
    /// reported person is not told). Answers after the server's answer.
    ///
    /// A write that runs to its end in the account when the caller stops
    /// waiting (Kotlin); one report of a message at a time.
    /// Refused, with nothing sent: `InvalidArgument` for an empty
    /// description (after trimming), one longer than `report_max_chars()`
    /// characters (nothing is cut), and while a report of the same message
    /// runs; `Refused { NotAllowed }` where the list would not offer it
    /// (the user's own message, a room the user is not in, an omnichannel
    /// room, a system message); `NotSignedIn`; `NotConnected` while the app
    /// is suspended or without a client; `CleartextNotAllowed`; and the
    /// kinds of `message_actions` (`NotSent`, `MessageGone`). The server's
    /// answers: `Refused { MessageGone }` for a message it does not have or
    /// show (`error-invalid-message_id`); the others as for the other
    /// actions. `FfiError.may_have_happened` says whether a failed report
    /// may have been filed all the same (no automatic retry). A sign-out
    /// while the request is out does not end the wait: the call answers what
    /// the server did. The description reaches no log line, no error text
    /// and no `Debug` output.
    pub async fn report_message(
        &self,
        message_id: String,
        description: String,
    ) -> Result<(), FfiError> {
        let description = crate::account::rooms::reports::description(&description)?.to_owned();
        let id = message_id;
        self.act(|reply| ActCmd::Report {
            id,
            author: false,
            description,
            reply,
        })
        .await
    }

    /// Reports the author of message `message_id` to the server's
    /// moderators with the user's `description` (`moderation.reportUser`
    /// with the message's `u._id`), when `message_actions` offers
    /// `ReportUser`: the desktop's "Report user" of a message's menu. The
    /// host passes the message, never a user id. As `report_message`, but:
    /// one report of a user at a time (also with `Account.report_user`), and
    /// the server's `Refused { UnknownUser }` for an author it does not have
    /// ("Invalid user id provided.").
    pub async fn report_author(
        &self,
        message_id: String,
        description: String,
    ) -> Result<(), FfiError> {
        let description = crate::account::rooms::reports::description(&description)?.to_owned();
        let id = message_id;
        self.act(|reply| ActCmd::Report {
            id,
            author: true,
            description,
            reply,
        })
        .await
    }

    /// The link of message `message_id` (what "copy link" copies; the
    /// desktop's): `{Site_Url}/channel|group|direct|live/{name or id}?msg=…`.
    /// Refused: `Encrypted` for an encrypted message, `NotAllowed` for a
    /// system message or when no link can be made, and the kinds of
    /// `message_actions`.
    pub async fn message_link(&self, message_id: String) -> Result<String, FfiError> {
        let id = message_id;
        self.act(|reply| ActCmd::Link { id, reply }).await
    }

    /// Who reacted to message `message_id`, by reaction, bounded (see
    /// `WhoReacted`). Empty for a message without reactions. Refused with the
    /// kinds of `message_actions` (`NotSent`, `MessageGone`).
    pub async fn who_reacted(&self, message_id: String) -> Result<WhoReacted, FfiError> {
        let id = message_id;
        self.act(|reply| ActCmd::WhoReacted { id, reply }).await
    }

    /// Follows (`follow`) or unfollows the thread of message `message_id`:
    /// the message's own thread for a top-level message, its parent's for a
    /// reply. `message_id` must be a row of this handle (on a thread handle a
    /// reply, the parent, or the thread's own id). Always sends what was
    /// asked (also when the bell already shows it, or shows `Unknown`).
    /// Answers once the server took it, with every timeline and thread list
    /// that shows the thread published with the new `following` (no
    /// optimistic change before). Refused, with nothing sent: `NotSignedIn`;
    /// `UnknownRoom` after `detach` or once the room ended;
    /// `Refused { ThreadsOff }` when the server has threads off;
    /// `Refused { NotAllowed }` in an omnichannel room and for a system
    /// message; `Refused { MessageGone }` for an id that is no row of the
    /// handle, a removed thread or a thread id longer than 255 bytes;
    /// `Refused { NotSent }` for a pending, failed or ephemeral message;
    /// `NotConnected` without a client. The server's refusals as for the
    /// other actions (`Refused { NotAllowed }` when it refuses access or
    /// has threads off itself, `RateLimited`: 5 calls per 5 s). A caller
    /// that stops waiting does not stop it.
    /// `FfiError.may_have_happened` says whether a failed call may have changed
    /// something.
    pub async fn follow_thread(&self, message_id: String, follow: bool) -> Result<(), FfiError> {
        let id = message_id;
        self.act(|reply| ActCmd::Follow { id, follow, reply }).await
    }

    /// Pins (`pin`) or unpins message `message_id` for the whole room, a row
    /// of this handle. Answers once the server took it, with the message's
    /// actions as they are then (`Unpin` in place of `Pin`); nothing changes
    /// before, so a refusal leaves everything as it was. The room's pinned
    /// messages (`message_list`) are the server's and have it by then. `Ok`
    /// with nothing sent when the message is pinned (or not) already.
    /// Refused with the kinds of `message_actions` and `Refused { NotAllowed }`
    /// when they do not offer it now; the server's refusals as for the other
    /// actions. A caller that stops waiting does not stop it.
    /// `FfiError.may_have_happened` says whether a failed call may have changed
    /// something.
    pub async fn pin_message(&self, message_id: String, pin: bool) -> Result<(), FfiError> {
        let id = message_id;
        self.act(|reply| ActCmd::Flag {
            id,
            flag: Flag::Pin,
            on: pin,
            reply,
        })
        .await
    }

    /// Stars (`star`) message `message_id` for the user alone, or takes the
    /// star away; otherwise as `pin_message`. When both are listed (more
    /// people starred it than a client keeps) what was asked is sent.
    /// `FfiError.may_have_happened` says whether a failed call may have changed
    /// something.
    pub async fn star_message(&self, message_id: String, star: bool) -> Result<(), FfiError> {
        let id = message_id;
        self.act(|reply| ActCmd::Flag {
            id,
            flag: Flag::Star,
            on: star,
            reply,
        })
        .await
    }

    /// Marks the room unread from message `message_id` on, a row of this room
    /// handle (`subscriptions.unread`). The room list shows it at once, and
    /// the viewing of every handle open now is over: whatever the host
    /// reports about them (`set_visible`, `message_shown`), a new message, a
    /// reconnect or a resume, the room stays unread until it is opened again
    /// (a new handle) or `mark_read` is called. Leave the room after calling
    /// this, without waiting for the answer. A failure puts the room back as
    /// it was, its handles count again. Refused with the kinds of
    /// `message_actions`, `Refused { NotAllowed }` when they do not offer it
    /// now (always on a thread handle), `NotConnected` without a client. A
    /// caller that stops waiting, or `detach`, does not stop it.
    /// `FfiError.may_have_happened` says whether a failed call may have changed
    /// something.
    pub async fn mark_unread(&self, message_id: String) -> Result<(), FfiError> {
        let id = message_id;
        self.act(|reply| ActCmd::MarkUnread { id, reply }).await
    }

    /// Chooses message `message_id`, a row of this handle, to be forwarded:
    /// a send into another room may name it from now on
    /// (`SendOptions.forwarding`), also after this handle was detached, until
    /// the user signs out (the 64 chosen last are kept). Asks the server
    /// nothing. Refused with the kinds of `message_actions`,
    /// `Refused { Encrypted }` for an end-to-end encrypted message and
    /// `Refused { NotAllowed }` when they do not offer `Forward` now.
    pub async fn forward_message(&self, message_id: String) -> Result<(), FfiError> {
        let id = message_id;
        self.act(|reply| ActCmd::Forward { id, reply }).await
    }

    /// Opens the room's thread list (`chat.getThreadsList`): the threads
    /// `filter` selects whose parent contains `text` (trimmed; matched by
    /// the server, case-insensitive; empty for no search), newest reply
    /// first, 25 a page. Returns once the first list (`loading`, no rows)
    /// is published; the first page follows, `ThreadList.load_more` asks
    /// for the next. Rows follow their threads' changes (replies, follows,
    /// edits, unread marks) but no row is added or moved: a new filter or
    /// search is a new list (debounce typing). The list keeps the room open
    /// and ends with `on_closed` as a room handle does. Refused: `UnknownRoom`
    /// after `detach`; `NotSignedIn`; `Refused { ThreadsOff }`;
    /// `Refused { NotAllowed }` in an omnichannel room; `InvalidArgument`
    /// for a text longer than 1,000 characters; with a text also the refusals
    /// of `RoomEncryption.search`, as `search`. The text never reaches a log
    /// line or an error.
    pub async fn thread_list(
        &self,
        filter: ThreadFilter,
        text: String,
        observer: Arc<dyn ThreadListObserver>,
    ) -> Result<Arc<ThreadList>, FfiError> {
        let shared = ListShared::new(self.account.notify_handle(), observer);
        // Made first: when the caller stops waiting, dropping it closes the
        // list the actor may have opened meanwhile.
        let list = Arc::new(ThreadList::new(
            self.rid_str().to_owned(),
            self.account.clone(),
            shared.clone(),
        ));
        let (room, handle) = (self.handle, list.handle());
        self.ask(|reply| RoomCmd::OpenList {
            room,
            handle,
            filter,
            text,
            shared,
            reply,
        })
        .await?;
        Ok(list)
    }

    /// Searches the room's messages (the server's `chat.search`, as the
    /// desktop's search panel): one page of at most 25 hits from `offset`
    /// (0 for the first), in the server's order (newest first unless the
    /// text asks otherwise); ask the next page with the answer's
    /// `next_offset`. The text is trimmed and passed as typed: the server
    /// reads its own search syntax (words, `/regex/`, `from:user`,
    /// `mention:user`, `has:star`, `is:pinned`, `before:dd/mm/yyyy`,
    /// `order:asc` and more). A
    /// blank text answers an empty page and asks the server nothing. A read:
    /// it changes nothing, and cancelling the call (Kotlin) stops the
    /// request; a sign-out stops it too and answers `NotSignedIn` at once.
    /// The server allows about 10 searches a minute per user: wait for a
    /// pause in the typing before calling it. A hit of a thread reply is
    /// shown on a handle of that thread (see `SearchHit`). Refused, with
    /// nothing asked: `InvalidArgument` for a text longer than 256
    /// characters (before anything reads it) and on a thread's handle (the
    /// search is the room's); `Refused` with `Encrypted` in an encrypted
    /// room (the server holds only ciphertext), `MaybeEncrypted` or
    /// `EncryptionUnknown` where a new message would not go out readable
    /// (`RoomEncryption.search`; also for a request under way when the room
    /// becomes encrypted); `UnknownRoom` after `detach`;
    /// `NotSignedIn`; `NotConnected` without a client;
    /// `CleartextNotAllowed`. The server's answers: `Refused { NotAllowed }`
    /// where it does not let the user read the room; `InvalidArgument` for
    /// a pattern it cannot run (never with its text); `RateLimited` with
    /// its wait; the others as for the other actions. The text and the
    /// hits' texts never reach a log line or an error.
    pub async fn search(&self, text: String, offset: u32) -> Result<SearchPage, FfiError> {
        if crate::dto::find::too_long(&text) {
            return Err(FfiError::invalid_argument(
                "the text is longer than 256 characters",
            ));
        }
        let handle = self.handle;
        self.ask(|reply| RoomCmd::Search {
            handle,
            text,
            offset,
            reply,
        })
        .await
    }

    /// What the composer suggests for the token at `cursor` of `text`, as
    /// the desktop's composer does: people after `@` (the room's members
    /// first, then the server's; `@all` and `@here` where the user may use
    /// them), channels and private groups after `#`, emoji after `:` and two
    /// characters (the server's own first), and the slash commands the user
    /// may run after a `/` at the very start of the text. `cursor` is in
    /// UTF-16 code units (what the text field reports; one inside a
    /// surrogate pair or past the text is moved back to the character's
    /// start or to the end). Call it at every change of the text or the
    /// cursor while the selection is empty; a newer call makes an older one
    /// moot (cancel it). Apply a tapped item only with `apply_suggestion`.
    ///
    /// `None`: nothing to suggest (no trigger at the cursor, a canned
    /// response's `!`, a token longer than 256 characters, a text over 1 MiB
    /// of UTF-8, a composer that may not send here, as `send` refuses it,
    /// or a `/` where slash commands are not run). On a thread's handle it
    /// suggests for the thread's room.
    ///
    /// Two passes. With `ask_server` false it answers at once from what the
    /// account holds, asking the server nothing for this answer; the first
    /// `@` in a room starts the load of its members (its first 100, kept 5
    /// minutes) and the first `/` the load of the server's commands (kept 10
    /// minutes), both in the background. `pending` true says the server may
    /// add to the list: wait for a pause in the typing (`suggest_delay_ms`)
    /// and call again with `ask_server` true for the same text and cursor.
    /// That call waits for the loads its trigger needs and, after `@` and
    /// `#`, asks the server for the token (one request), then answers the
    /// merged list with `pending` false. A load or a query that fails leaves
    /// out what it would have added. A read: nothing on the server changes
    /// and nothing the snapshots show; cancelling the call (Kotlin) stops its
    /// query and its wait (a load goes on and fills what is kept).
    ///
    /// Refused: `UnknownRoom` after `detach`; `NotSignedIn` (also when a
    /// sign-out ends a waiting call); with `ask_server` only,
    /// `NotConnected` while the app is suspended (also when a suspension
    /// ends a waiting call) or without a client, and `CleartextNotAllowed`.
    /// The text, the token and the names never reach a log line or an
    /// error.
    pub async fn suggest(
        &self,
        text: String,
        cursor: u32,
        ask_server: bool,
    ) -> Result<Option<Suggestions>, FfiError> {
        if self.shared.is_closed() {
            return Err(FfiError::UnknownRoom);
        }
        let Some(asked) = crate::dto::suggest::locate(&text, cursor) else {
            return Ok(None);
        };
        drop(text);
        let handle = self.handle;
        self.ask(|reply| RoomCmd::Suggest {
            handle,
            asked,
            ask_server,
            reply,
        })
        .await
    }

    /// Runs the slash command `text` (`/topic Release on Friday`, as typed:
    /// trimmed, the command's name and its parameters) on the server, as
    /// the desktop does (`commands.run`); on a thread's handle in the
    /// thread. Call it with the composer's text when `send` answered
    /// `Refused { CommandNotSent }` and there were no quotes; keep the text
    /// in the field until this answers `Ok`. `Ok` once the server answered:
    /// what the command did comes as the session brings it (a message in
    /// the timeline, a room's new topic in `details`); nothing is shown
    /// before. Some commands answer only with a message only this user
    /// sees, which this version does not show yet.
    ///
    /// The command must be in the server's list (`commands.list`, the one
    /// `suggest` keeps: the call waits for its load when it is not there,
    /// and tries it again at once after a failed one). One command of a
    /// room at a time: a call while one runs waits and runs after the
    /// calls before it, in their order, checked again at its turn.
    /// Cancelling the call (Kotlin) does not stop the command: a request
    /// sent runs to its end, a call waiting for its turn still runs.
    ///
    /// Refused, with nothing run: `UnknownRoom` after `detach`;
    /// `NotSignedIn`; `InvalidArgument` for a text that is not a command
    /// or is over 1 MiB of UTF-8; `MessageTooLong` above the server's
    /// limit of a message; `Refused { RoomNotWritable }` where the
    /// composer may not write (as `send`), on a thread's handle the
    /// thread's refusals of `send`; `EncryptionRequired` in every end-to-end
    /// encrypted room, as `send` (a command may post its parameters as a
    /// message, and this version sends no plain text into such a room, also
    /// where the server allows unencrypted messages);
    /// `Refused { UnknownCommand }` for a command the server does not list
    /// (the server's
    /// `Message_AllowUnrecognizedSlashCommand` is not followed: such a text
    /// is never posted); `Refused { AppCommand }` for a command of an app
    /// (it may answer with a dialog this version cannot show);
    /// `Refused { NotAllowed }` without the command's permission;
    /// `NotConnected` while the app is suspended (also a call waiting for
    /// its turn when the suspension comes), before the first load is in
    /// (saved rooms do not say whether a room was encrypted since) or
    /// without a client;
    /// `CleartextNotAllowed`; a failed load of the list with its error.
    /// The server's refusals by their code: `Refused { UnknownCommand }`,
    /// `Refused { NotAllowed }` (no permission, no access to the room),
    /// `Refused { LastOwner }` (`/leave`), `Refused { MessageGone }` (the
    /// thread is not the room's), `UnknownRoom`, `InvalidArgument` (the
    /// parameters), the others as for the other actions, never the
    /// server's text. After `RateLimited`, `Network`, `Timeout`, `Server` or
    /// `Internal` the command may have run all the same (only
    /// `NotConnected`, a refusal and the argument errors mean it did not);
    /// a sign-out while a request
    /// runs answers `NotSignedIn` and the command may still run. For a host
    /// that keeps what is unsent (`Rustket.set_keep_unsent`) the text of a
    /// command that ends in an error is the draft of this room or thread
    /// again, in front of one set since, also after `detach` or a cancelled
    /// call; not after a sign-out. The text
    /// reaches no log line and no error.
    pub async fn run_command(&self, text: String) -> Result<(), FfiError> {
        let handle = self.handle;
        self.ask(|reply| RoomCmd::RunCommand {
            handle,
            text,
            reply,
        })
        .await
    }

    /// What the room is, as the desktop's room info shows it: its names,
    /// kind, avatar, topic, announcement and description, member count,
    /// marks, the favourite mark and the room actions offered now. From what
    /// the account holds: no request, so it answers at once (also offline).
    /// On a thread's handle it answers for the thread's room. Read it again
    /// when the handle's `on_timeline` brings a header whose
    /// `details_digest` changed (a topic changed elsewhere, a favourite set
    /// from another client, a member joined). Refused: `UnknownRoom` after
    /// `detach`. Its texts reach no log line and no `Debug` output.
    pub async fn details(&self) -> Result<RoomDetails, FfiError> {
        let handle = self.handle;
        self.ask(|reply| RoomCmd::Details(DetailsCmd::Details { handle, reply }))
            .await
    }

    /// One page of the room's members (`rooms.membersOrderedByRole`, in a
    /// direct message `im.members`, as the desktop's member list): at most
    /// 25 from `query.offset`, owners and moderators first; ask the next
    /// page with the answer's `next_offset`. `query.text` filters by user
    /// name and name on the server (trimmed; empty for all; debounce
    /// typing). Open a member's card with `Account.user_card(UserRef::Id {
    /// user_id }, rid)`. A read: it changes nothing, and cancelling the call (Kotlin)
    /// stops the request; a sign-out stops it too and answers `NotSignedIn`
    /// at once. On a thread's handle it lists the thread's room. Refused,
    /// with nothing asked: `InvalidArgument` for a text longer than 256
    /// characters (before anything reads it); `UnknownRoom` after `detach`;
    /// `NotSignedIn`; `NotConnected` without a client (a cleartext server no
    /// longer allowed, an account signed in while its server was refused;
    /// a suspension keeps the client); `CleartextNotAllowed`. The server's answers: `Refused { NotAllowed }`
    /// where it does not let the user see the members (a broadcast room
    /// without `view-broadcast-member-list`, a room the user may not read);
    /// `RateLimited` with its wait; the others as for the other actions.
    /// The text and the names never reach a log line or an error.
    pub async fn members(&self, query: MembersQuery) -> Result<MembersPage, FfiError> {
        if crate::dto::find::too_long(&query.text) {
            return Err(FfiError::invalid_argument(
                "the text is longer than 256 characters",
            ));
        }
        let handle = self.handle;
        self.ask(|reply| {
            RoomCmd::Details(DetailsCmd::Members {
                handle,
                query,
                reply,
            })
        })
        .await
    }

    /// One page of the room's pinned messages, the messages the user
    /// starred in it, or the ones that mention the user
    /// (`chat.getPinnedMessages`, `getStarredMessages`,
    /// `getMentionedMessages`, as the desktop's panels): at most 25 from
    /// `offset` (0 for the first), newest first, as the same `SearchPage`
    /// and `SearchHit`s as `Room.search` (the same bounds and left-out
    /// messages): list and show them the same way (`Room.reveal`). A page of
    /// heavy messages is shorter than 25: only a `next_offset` of `None` is
    /// the end, not a short or an empty page. A read as `members` (cancellable, a
    /// sign-out answers `NotSignedIn` at once, the thread handle's room).
    /// Refused: `UnknownRoom` after `detach`; `NotSignedIn`;
    /// `NotConnected`; `CleartextNotAllowed`; the server's answers as for
    /// `members` (`Refused { NotAllowed }` where it does not let the user
    /// read the room). An encrypted message's hit has no text.
    pub async fn message_list(
        &self,
        kind: MessageListKind,
        offset: u32,
    ) -> Result<SearchPage, FfiError> {
        let handle = self.handle;
        self.ask(|reply| {
            RoomCmd::Details(DetailsCmd::List {
                handle,
                kind,
                offset,
                reply,
            })
        })
        .await
    }

    /// One page of the room's discussions (`chat.getDiscussions`, as the
    /// desktop's list): at most 25 from `query.offset`, the newest first;
    /// `query.text` filters by name on the server (trimmed; empty for all).
    /// Offered where `RoomDetails.discussions`. Open one with
    /// `Account.open_target(Room { rid })`: one the user is not in opens as a
    /// preview they may join. A read as `members`, with the same refusals
    /// (`InvalidArgument` for a text longer than 256 characters).
    pub async fn discussions(&self, query: RoomsQuery) -> Result<DiscussionsPage, FfiError> {
        check_rooms_query(&query)?;
        let handle = self.handle;
        self.ask(|reply| {
            RoomCmd::Details(DetailsCmd::Discussions {
                handle,
                query,
                reply,
            })
        })
        .await
    }

    /// One page of the rooms of the team whose main room this is
    /// (`teams.listRooms`, as the desktop's list): the public ones and the
    /// private ones the user is in (all of them with
    /// `view-all-team-channels`), the main room left out. Offered where
    /// `RoomDetails.team_channels`; `InvalidArgument` for any other room.
    /// Otherwise as `discussions`.
    pub async fn team_channels(&self, query: RoomsQuery) -> Result<TeamChannelsPage, FfiError> {
        check_rooms_query(&query)?;
        let handle = self.handle;
        self.ask(|reply| {
            RoomCmd::Details(DetailsCmd::TeamChannels {
                handle,
                query,
                reply,
            })
        })
        .await
    }

    /// What the form of a new discussion starts with: the parent room, the
    /// name filled in from message `message_id`, and whether a first message
    /// may be written. From what the account holds, no request. Refused:
    /// `Refused { NotAllowed }` where the user may not start one
    /// (`RoomDetails.start_discussion`, `MessageAction::StartDiscussion`),
    /// `Refused { MessageGone }`, `Refused { NotSent }`, `NotConnected`
    /// before the account's first load, `NotSignedIn`, `UnknownRoom` after
    /// `detach`.
    pub async fn discussion_draft(
        &self,
        message_id: Option<String>,
    ) -> Result<DiscussionDraft, FfiError> {
        let handle = self.handle;
        self.ask(|reply| RoomCmd::DiscussionDraft {
            handle,
            message: message_id,
            reply,
        })
        .await
    }

    /// Starts a discussion (`rooms.createDiscussion`) and returns its room.
    /// When this returns `Ok`, the room and the user's subscription are
    /// in the account's rooms and in the published room list, as after
    /// `Account.create_room`, whose waits and cancellation it shares: a
    /// caller that stops waiting does not stop it.
    ///
    /// Refused, with nothing made, besides `discussion_draft`'s refusals:
    /// `InvalidArgument` for a blank name or one over 256 characters, and for
    /// `members` as `create_room`; `MessageTooLong` for the first message;
    /// `EncryptionRequired` for a first message where
    /// `DiscussionDraft.first_message` is false (it would go out readable);
    /// `CleartextNotAllowed`; `NotConnected` when the request certainly never
    /// left. The server's refusals as for `create_room`; one with a first
    /// message may have come after the room was made, so the discussion is
    /// looked for first and, when it is there, returned.
    ///
    /// After `RateLimited`, `Network`, `Timeout` or `Server` the discussion
    /// may exist all the same. The same call (room, message, name) with
    /// `again` makes no second one: it looks first for one of that name which
    /// the user started and was not in before. Without `again` it does so only
    /// until the room list has the discussion, for ten minutes at most. A call
    /// while the same one still runs is answered with that one. What of this
    /// call such a discussion does not have is in the answer
    /// (`StartedDiscussion.unsent`, `not_added`) and is not sent. No error
    /// repeats a text.
    pub async fn create_discussion(
        &self,
        new: NewDiscussion,
    ) -> Result<StartedDiscussion, FfiError> {
        let handle = self.handle;
        self.ask(|reply| RoomCmd::CreateDiscussion { handle, new, reply })
            .await
    }

    /// One page of the files uploaded to the room (`channels.files`,
    /// `groups.files`, `im.files`, as the desktop's files list): at most 25
    /// from `query.offset`, newest first, of one type group
    /// (`query.kind`) and whose name contains `query.text` (trimmed; empty
    /// for all). Open a file as the desktop does: `Account.download(url,
    /// name, …)` saves it (then the host opens or shares it), and a picture
    /// may be shown with `Account.fetch_asset(url)` (up to 8 MiB). A read as
    /// `members`, with the same refusals (`InvalidArgument` for a text
    /// longer than 256 characters), and with a text also those of
    /// `RoomEncryption.search`, as `search`.
    pub async fn files(&self, query: FilesQuery) -> Result<FilesPage, FfiError> {
        if crate::dto::find::too_long(&query.text) {
            return Err(FfiError::invalid_argument(
                "the text is longer than 256 characters",
            ));
        }
        let handle = self.handle;
        self.ask(|reply| {
            RoomCmd::Details(DetailsCmd::Files {
                handle,
                query,
                reply,
            })
        })
        .await
    }

    /// Marks the room as a favourite of the user, or unmarks it
    /// (`rooms.favorite`), when `RoomDetails.actions.favorite` offers it.
    /// When this returns `Ok`, the published room list's row and `details`
    /// show the new mark. Setting the mark the room has already does
    /// nothing. On a thread's handle it acts on the thread's room.
    ///
    /// The server's change of the user's subscription usually arrives
    /// within moments of its answer: the call answers once both are in.
    /// When the change has not arrived 5 seconds after the server's answer,
    /// or the app is suspended, the account applies what the server
    /// confirmed to its copy of the subscription when that copy is still
    /// the one the request started from, and answers; the server's next
    /// copy replaces it. When a newer copy came meanwhile, it stays and the
    /// call answers `Ok`. One action of a room at a time: a call while one
    /// runs is answered with it when it is the same action and no other
    /// call waits behind it, and otherwise runs after the calls before it,
    /// in their order (`UnknownRoom` when the room is gone by its turn).
    /// Cancelling the call (Kotlin) does not stop the action: it ends, and
    /// the state shows it.
    ///
    /// Refused, with nothing asked: `UnknownRoom` after `detach`;
    /// `NotSignedIn`; `Refused { NotAllowed }` where `actions.favorite` is
    /// false (a preview, favourites turned off by the server);
    /// `CleartextNotAllowed`; `NotConnected` without a client. The server's
    /// refusals by their code: `Refused { NotAllowed }` (no permission, an
    /// archived room, the user no longer in it), `UnknownRoom` (the room no
    /// longer exists, also when the user left it meanwhile), the others as
    /// for the other actions, never the server's text. After `RateLimited`,
    /// `Network`, `Timeout` or `Server` the action may have reached the
    /// server all the same: the room list shows it when it did.
    pub async fn set_favorite(&self, on: bool) -> Result<(), FfiError> {
        self.room_action(rustket_core::room_details::RoomAction::Favorite(on))
            .await
    }

    /// Hides the room from the room list (`rooms.hide`) when
    /// `RoomDetails.actions.hide` offers it (a room the user is in). When
    /// this returns `Ok`, the room is out of the published room list. The
    /// handle stays open, as when the room is hidden from another client:
    /// its timeline goes on; a new message in the room brings it back to
    /// the room list by itself (the server opens it again), and so does
    /// `Account.open_target(Room …)`. Hiding a hidden room does nothing.
    /// Ask the user to confirm first, as the desktop does. The wait for the
    /// change, a second call, cancellation and the refusals as for
    /// `set_favorite`.
    pub async fn hide(&self) -> Result<(), FfiError> {
        self.room_action(rustket_core::room_details::RoomAction::Hide)
            .await
    }

    /// Leaves the room (`rooms.leave`) when `RoomDetails.actions.leave`
    /// offers it (a channel or private group the user is in, with the
    /// permission `leave-c` or `leave-p`; never a direct message: hide it).
    /// When this returns `Ok`, the room is out of the published room list,
    /// and every open handle of it, this one included, has ended as when
    /// the user leaves from another client or is removed: its calls answer
    /// `UnknownRoom`, and its `on_closed(Gone)` was queued before this
    /// returned (it may reach the observer's thread just after). Ask the user to confirm first, as the desktop does.
    /// Refused also with `Refused { LastOwner }`: the user is the room's
    /// last owner and must name another owner first (the server's
    /// `error-you-are-last-owner`). The wait for the change, a second call,
    /// cancellation and the other refusals as for `set_favorite`.
    pub async fn leave(&self) -> Result<(), FfiError> {
        self.room_action(rustket_core::room_details::RoomAction::Leave)
            .await
    }

    /// Acts on a member of the room as the desktop's user panel does, when
    /// the member's card (`Account.user_card(UserRef.Id(…), rid)` with this
    /// room's `rid`) offers it in `UserCard.member`: gives or takes a room
    /// role (`channels|groups.addOwner`, `removeOwner`, `addModerator`,
    /// `removeModerator`, `addLeader`, `removeLeader`), mutes or unmutes
    /// (`rooms.muteUser`, `rooms.unmuteUser`, by user name), removes the
    /// member (`channels|groups.kick`; in a team's main room
    /// `teams.removeMember`, which takes them out of the team), ignores or
    /// stops ignoring them (`chat.ignoreUser`). `user_id` and `username`
    /// are the card's. Ask the user to confirm first where the desktop does
    /// (muting and removing). On a thread's handle it acts in the thread's
    /// room.
    ///
    /// A write in the room's queue (with `set_favorite`, `hide`, `leave`,
    /// `invite`, `invite_link`): one call of a room at a time, in the order
    /// made, each checked again at its turn by the rule that offers it (the
    /// permission, never oneself for mute, remove and ignore, a channel or
    /// private group); the request runs to its end when the caller stops
    /// waiting (Kotlin), and is never sent twice. A role or a removal
    /// answers after the server's answer: the card asked again reads the
    /// room roles from the server each time (and the members list asked
    /// again shows a removal). A mute, an unmute, an ignore and an unignore
    /// answer once the account's state shows them, so that the card asked
    /// right after the answer offers the opposite action (except a mute in
    /// a read-only room seen by a user with `post-readonly`: the server
    /// only takes the member out of `unmuted`, and such a user sees them as
    /// muted only when the room lists them in `muted`, as the web client
    /// does, so the card offers Mute again): the server
    /// streams the room's record (its `muted` list) or the user's
    /// subscription (its `ignored` list) within moments of its answer; when
    /// that has not arrived 5 seconds after the answer (or the app is
    /// suspended meanwhile), the account applies what the server confirmed
    /// to the copy the request started from and answers after that publish.
    /// When a newer copy came meanwhile, that copy stands and the server's
    /// next one corrects it. Read the card again after the call's answer and
    /// whenever it opens: a mute or an ignore made from another client shows
    /// at the card's next read. Other clients see the change by the
    /// server's stream.
    ///
    /// `Block`/`Unblock` (offered by `UserCard.block`, on the handle of
    /// that direct room): `im.blockUser` from 8.6, the methods `blockUser`
    /// and `unblockUser` before; `Ok` with nothing sent when the
    /// subscription's `blocker` already says so (every other action goes
    /// out as asked); answered once it does (the composer's `YouBlocked`),
    /// with the same 5-second rule. Not sent while suspended
    /// (`NotConnected`). The server's `error-invalid-room` (a room that
    /// takes no block) is `Refused { NotAllowed }`.
    ///
    /// Refused, with nothing asked: `InvalidArgument` for an empty id or
    /// user name or one longer than 255 bytes; `UnknownRoom` after `detach`
    /// or when the room is gone by the call's turn; `NotSignedIn`;
    /// `Refused { NotAllowed }` where the card would not offer it;
    /// `NotConnected` while the app is suspended or without a client;
    /// `CleartextNotAllowed`. The server's refusals by their code, never its
    /// text: `Refused { NotInRoom }` (`error-user-not-in-room`), `Refused
    /// { NoChange }` (the member has the role already or has it not:
    /// `error-user-already-owner`, `error-user-not-moderator`, …; taking a
    /// role from someone who left, the server's `error-invalid-room` there,
    /// is `NotInRoom`), `Refused { LastOwner }` (taking the role from the
    /// last owner, removing the last owner: the room would be left without
    /// an owner), `Refused { UnknownUser }`, `Refused { NotAllowed }` (no
    /// permission, an archived room), `UnknownRoom`, the others as for the
    /// other actions. Muting a muted member or unmuting one who is not muted
    /// is no refusal on Rocket.Chat 8.9.1. `FfiError.may_have_happened`
    /// says whether a failed action may have been carried out all the same:
    /// ask the card again then (no automatic retry). A sign-out while the
    /// request is out does not end the wait: the call answers what the
    /// server did. What the server carried out is `Ok`, also when the room
    /// is gone before the state shows it.
    pub async fn member_action(
        &self,
        user_id: String,
        username: String,
        action: MemberAction,
    ) -> Result<(), FfiError> {
        let bad = |s: &str| s.is_empty() || s.len() > crate::dto::text::MAX_ID_LEN;
        if bad(&user_id) || bad(&username) {
            return Err(FfiError::invalid_argument(
                "the user id or name is empty or longer than 255 bytes",
            ));
        }
        match action.split() {
            Ok(action) => {
                self.people(|reply| PeopleJob::member(user_id, username, action, reply))
                    .await
            }
            Err(on) => {
                self.room_job(|reply| QueueJob::Block {
                    user_id,
                    username,
                    on,
                    reply,
                })
                .await
            }
        }
    }

    /// Adds people to the room as the desktop's invite panel does
    /// (`channels.invite`, `groups.invite`), when `RoomDetails.actions.invite`
    /// offers it: one request a user name, in the order given (names from
    /// `Account.find` or a card: `FoundPerson.username`, `UserCard.username`).
    /// The answer says what happened to each name: `added` (also a name
    /// that was a member already: the server answers both alike), `failed`
    /// with the server's refusal of that name (`UnknownUser`, `NotAllowed`
    /// for a user banned from the room, `Other`; the next names are still
    /// tried), and `stopped` when the call ended before its last name: a
    /// refusal that holds for every name (`Refused { NotAllowed }`: no
    /// permission, an archived room; that name is in `failed`), the room
    /// gone (`UnknownRoom`), a rate limit, a connection that could not be
    /// made (the names in `not_tried` were not carried out), or an outcome
    /// that is not known (`Network`, `Timeout`, `Server`, `Internal`: an
    /// answer lost, cut or not understood after the request was sent; that
    /// name is `unsure`, it may be a member now), a sign-out (`NotSignedIn`)
    /// or the suspension (`NotConnected`) before the next name. A name in
    /// `not_tried` was never carried out; `unsure` may have been. Nothing is
    /// asked again by itself: offer the `not_tried` names again. A server's
    /// default rate limit is ten calls a minute for an endpoint and this
    /// call makes one a name, so an invite of more names stops with
    /// `RateLimited` and its `not_tried` list: offer that list again after
    /// the wait the error carries (`retry_after_ms`).
    ///
    /// A write in the room's queue as `member_action`; it runs to its end
    /// when the caller stops waiting, also when the host detaches or drops
    /// the handle of a room the user is in (the handle is checked only at
    /// the call's turn; a previewed room is forgotten with its last handle,
    /// and the invite stops before its next name with `UnknownRoom`); each
    /// later name is
    /// checked again before its request (the room there by its id, the
    /// rule, signed in, not suspended, the cleartext rule).
    /// Refused, with nothing asked: `InvalidArgument` for no name, more than
    /// 50 (`MAX_INVITES`, which the bindings do not carry: 50), an empty one
    /// or one longer than 255 bytes, or a name given twice
    /// (in any case); `UnknownRoom`; `NotSignedIn`; `Refused { NotAllowed }`
    /// where `actions.invite` is false; `NotConnected`;
    /// `CleartextNotAllowed`. The names reach no log line and no error.
    pub async fn invite(&self, usernames: Vec<String>) -> Result<InviteOutcome, FfiError> {
        check_invites(&usernames)?;
        self.people(|reply| PeopleJob::Invite {
            names: usernames,
            reply,
        })
        .await
    }

    /// The room's invite link, as the desktop's invite panel gets it
    /// (`findOrCreateInvite` with its defaults: valid one day, no limit of
    /// uses; the server gives the same link again while it is valid), when
    /// `RoomDetails.actions.invite_link` offers it. Whoever has the link
    /// may join the room: show it, copy or share it only when the user asks,
    /// and never log it. `url` is an `https://` address (the server's link
    /// service) or one of the account's own server, written out as the
    /// facade parsed and checked it (another parser reads the same host in
    /// it); any other answer is `Server` and nothing is returned. A write in
    /// the room's queue as `member_action`. Refused, with nothing asked: `UnknownRoom`;
    /// `NotSignedIn`; `Refused { NotAllowed }` where `actions.invite_link`
    /// is false; `NotConnected`; `CleartextNotAllowed`. The server's
    /// refusals by code: `Refused { NotAllowed }` (no `create-invite-links`,
    /// a room the user is not in, a room type without links), the others as
    /// for the other actions; after `Network`, `Timeout`, `Server`,
    /// `RateLimited` or `Internal` the server may have made a link (asking
    /// again gives the same one).
    pub async fn invite_link(&self) -> Result<InviteLink, FfiError> {
        self.people(|reply| PeopleJob::Link { reply }).await
    }

    /// The room's settings as the desktop's settings panel shows them, from
    /// what the account holds (no request, so it answers at once, also
    /// offline): name, topic, announcement, description, private, read-only,
    /// reacting when read-only, hidden system messages, and per field
    /// whether the user may change it (`locks`). Offered where
    /// `RoomDetails.actions.edit` is true; elsewhere every field is locked.
    /// Read it when the settings screen opens, and again after a save. On a
    /// thread's handle it answers for the thread's room. `UnknownRoom` after
    /// `detach`. Its texts reach no log line and no `Debug` output.
    pub async fn settings(&self) -> Result<RoomSettings, FfiError> {
        let handle = self.handle;
        self.ask(|reply| RoomCmd::Details(DetailsCmd::Settings { handle, reply }))
            .await
    }

    /// Saves what the user changed of the room's settings
    /// (`rooms.saveRoomSettings`, one request with only the changed fields,
    /// as the desktop's panel sends it). Pass in `changes` the fields the
    /// user changed and `None` for the others; a field passed with the value
    /// `settings()` shows is not sent. A call that leaves nothing to send
    /// (nothing changed, or every value equal to the server's) answers `Ok`
    /// at once without a request: the room already shows what was asked.
    ///
    /// A write in the room's queue (with `set_favorite`, `hide`, `leave`,
    /// the people's writes, `set_archived`, `delete`): one call of a room at
    /// a time, in the order made, each checked again at its turn by the rule
    /// that offers it; it runs to its end when the caller stops waiting
    /// (Kotlin), and is never sent twice. When this returns `Ok`, the
    /// account's state shows the change (`settings()`, `details()`, the
    /// room list's name): the server streams the room's new record and the
    /// user's subscription within moments of its answer, and the call
    /// answers after the publish that shows the change; or, when the server
    /// confirmed it and 5 seconds passed (or the app is suspended
    /// meanwhile), after the change was applied to the copies of the room
    /// and the subscription the request started from; when a newer copy
    /// came meanwhile, that copy stands (also one that shows an earlier
    /// save's value) and the server's next one corrects it.
    /// Making a channel private (or a group public) keeps the room, its id
    /// and its open handles; the room list's row follows. Ask the user to
    /// confirm making a room private: afterwards only its members can find
    /// and join it.
    ///
    /// Refused, with nothing asked: `InvalidArgument` for a name longer than
    /// 300 characters or a text longer than 2,000 (before anything reads
    /// it), and at its turn for an empty name or, on a server that does not
    /// allow special characters, a name with white space; `UnknownRoom`
    /// after `detach` or when the room is gone by its turn; `NotSignedIn`;
    /// `Refused { NotAllowed }` when a field that differs is locked;
    /// `NotConnected` while the app is suspended or without a client;
    /// `CleartextNotAllowed`. The server's refusals by their code, never its
    /// text: `Refused { NameTaken }` (`error-duplicate-channel-name`,
    /// `error-archived-duplicate-name`, `error-duplicate-handle`), `Refused
    /// { NameInvalid }` (`error-invalid-room-name`: the server's name
    /// rules), `Refused { NotAllowed }` (`error-action-not-allowed`: no
    /// permission, a broadcast room's read-only, the type of a room the
    /// user may not change), `UnknownRoom`, the others as for the other
    /// actions. A refused save of several fields may have saved some of
    /// them (the server saves the fields one after the other and stops at
    /// the one it refuses): the account reads the room once before it
    /// answers, and `settings()` after the answer shows what the room holds.
    /// After `Network`, `Timeout`, `Server`, `RateLimited` or `Internal` the
    /// change may have happened: read `settings()` again (no automatic
    /// retry); only `NotConnected`, a refusal and the argument errors mean
    /// it did not (`NotConnected` after the call reached its turn means
    /// nothing was sent). A sign-out while it runs answers `NotSignedIn`.
    pub async fn save_settings(&self, changes: RoomSettingsChanges) -> Result<(), FfiError> {
        check_changes(&changes)?;
        self.room_job(|reply| QueueJob::Settings { changes, reply })
            .await
    }

    /// Archives the room (`true`) or unarchives it
    /// (`rooms.changeArchivationState`), when `RoomDetails.actions.archive`
    /// offers it (`Archive`, `Unarchive`). When this returns `Ok`, the
    /// account's state shows it (`details().archived`): an archived room
    /// leaves the room list (the server closes the user's subscription) and
    /// takes no messages; unarchiving brings it back. The room's open
    /// handles go on. Asking for the state the room has already does
    /// nothing. Ask the user to confirm archiving. The queue, the wait for
    /// the change, cancellation and the refusals as for `save_settings`
    /// (`Refused { NotAllowed }` where it is not offered; the server's
    /// `error-not-authorized`, `error-direct-message-room`). After
    /// `Network`, `Timeout`, `Server`, `RateLimited` or `Internal` the room
    /// may be archived (or unarchived) all the same: `details()` shows it
    /// when it is; only `NotConnected`, a refusal and the argument errors
    /// mean it was not.
    pub async fn set_archived(&self, archived: bool) -> Result<(), FfiError> {
        self.room_job(|reply| QueueJob::Archive { archived, reply })
            .await
    }

    /// Changes the user's notification settings of the room
    /// (`rooms.saveNotification`), where `RoomDetails.notifications` is set.
    /// Pass in `changes` the fields the user changed and `None` for the
    /// others: the request names only those that differ from what the
    /// account holds at the call's turn, and the server keeps the rest (the
    /// settings for computers and e-mail among them). A call that leaves
    /// nothing to send answers `Ok` at once. When this returns `Ok`,
    /// `details().notifications` and `RoomRow.muted` show the change, or a
    /// newer copy of the server that came meanwhile. The queue, the wait for
    /// the change (at most 5 seconds after the server's answer),
    /// cancellation and the refusals as for `save_settings`: `Refused {
    /// NotAllowed }` with nothing asked in a room the user is not in, and
    /// for the server's `error-invalid-subscription`; `UnknownRoom` when the
    /// user left the room meanwhile. After `Network`, `Timeout`, `Server`,
    /// `RateLimited` or `Internal` the change may have happened:
    /// `details()` shows it when it did.
    pub async fn save_notifications(
        &self,
        changes: RoomNotificationsChanges,
    ) -> Result<(), FfiError> {
        self.room_job(|reply| QueueJob::Notify {
            changes: changes.into(),
            reply,
        })
        .await
    }

    /// Switches the room's end-to-end encryption on or off
    /// (`rooms.saveRoomSettings {encrypted}`), where
    /// `RoomHeader.encryption.can_toggle` offers it. Ask the person to
    /// confirm (the desktop's `e2e.enable_room_body`,
    /// `e2e.disable_room_body`). When this returns `Ok`, the header shows the
    /// room `encrypted` (or not). Switched on while the keys are ready, this
    /// device makes the room's first key when the room has none (its
    /// `key` passes `Establishing` to `Ready`); switched off, messages
    /// encrypted before stay encrypted and readable here. Asking for the
    /// state the room has already does nothing. Refused with nothing sent:
    /// `Refused { NotAllowed }` where it is not offered (a federated room
    /// included); `NotConnected` while no session runs. The room's queue, the wait for the change,
    /// cancellation and the server's errors as for `set_archived`.
    pub async fn set_encrypted(&self, on: bool) -> Result<(), FfiError> {
        self.room_job(|reply| QueueJob::Encrypted { on, reply })
            .await
    }

    /// Makes a new key for the room's end-to-end encryption (the core's
    /// `reset_room_key`, `e2e.resetRoomKey`), where
    /// `RoomHeader.encryption.can_reset_key` offers it: when members cannot
    /// read the room because its key is lost. Ask the person to confirm
    /// (the desktop's `e2e.reset_room_key_body`). Returns once the header
    /// shows the new key `Ready`; members get it from online members who
    /// hold it, and messages encrypted before stay readable where the old
    /// key is. Refused with nothing sent: `NotSignedIn`; `UnknownRoom`;
    /// `NotConnected` while no session runs; `Refused
    /// { EncryptionNotWaiting }` while the account's keys are not loaded or
    /// another reset of this room's key runs;
    /// `Refused { EncryptionRoomNoKey }` when the room has no key yet;
    /// `Refused { NotAllowed }` where it is not offered otherwise. The same
    /// two refusals when the manager finds them at its turn; the server's
    /// errors by kind. Runs to its end when the caller stops waiting.
    pub async fn reset_encryption_key(&self) -> Result<(), FfiError> {
        let handle = self.handle;
        self.ask(|reply| RoomCmd::ResetEncryptionKey { handle, reply })
            .await
    }

    /// Deletes the room with all its messages and files (`rooms.delete`),
    /// when `RoomDetails.actions.delete` offers it. It cannot be undone:
    /// ask the user to confirm, naming the room. When this returns `Ok`,
    /// the room is out of the account (the room list, `Account.open_target`)
    /// and every open handle of it, this one included, has ended as when
    /// the room is deleted from another client: its calls answer
    /// `UnknownRoom`, and its `on_closed(Gone)` was queued before this
    /// returned (it may reach the observer's thread just after), once for
    /// each handle. The server removes the room and the subscription and
    /// streams it; when that has not arrived 5 seconds after its answer (or
    /// the app is suspended meanwhile), the account removes the room itself.
    /// The queue, cancellation and the refusals with nothing asked as for
    /// `save_settings` (`Refused { NotAllowed }` where it is not offered).
    /// The server's refusals by their code: `Refused { NotAllowed }`
    /// (`error-not-allowed`, a team's main room
    /// `error-cannot-delete-team-channel`, a federated room, an app that
    /// prevents it `error-app-prevented-deleting`), `UnknownRoom` (the room
    /// no longer exists: `error-invalid-room`), the others as for the other
    /// actions. After `Network`, `Timeout`, `Server`, `RateLimited` or
    /// `Internal` the room may be gone all the same: the room list shows it
    /// when it is; only `NotConnected`, a refusal and `UnknownRoom` at the
    /// call's turn mean it was not asked.
    pub async fn delete(&self) -> Result<(), FfiError> {
        self.room_action(rustket_core::room_details::RoomAction::Delete)
            .await
    }

    /// Shows message `message_id` (sent at `ts_ms`, Unix milliseconds, when
    /// known) in this handle's timeline, paging back as the desktop's jump
    /// to a message does: a search hit, a quoted message, a link to a
    /// message, the first unread (`TimelineSnapshot.first_unread_id`). A
    /// thread reply is shown on a handle of its thread (the room's timeline
    /// holds it only when it was also sent to the room); on a thread handle
    /// the thread's id shows its parent. `Shown` once the message is a row
    /// of the timeline this handle published before the answer: scroll to
    /// it and mark it. Already loaded, it answers at once; otherwise it
    /// waits for the first page, then loads older pages (the ones
    /// `load_older` loads, one at a time, shared with a `load_older` made
    /// meanwhile) until the message is loaded, and answers `NotLoaded` when
    /// the oldest loaded message is older than `ts_ms` without it, when the
    /// start of the room or thread was reached, or after 20 pages it asked
    /// for itself (as the desktop: a page that follows by itself because the
    /// one before showed nothing, a `load_older` and a reload's first page
    /// are waited for and do not count; after 100 requests for the room or
    /// thread in all it stops waiting); `Gone` when the timeline holds it as
    /// removed. On a thread handle, the parent's fetch in flight is waited
    /// for. A failed page ends it with that error
    /// (also shown as `history_error`). A newer `reveal` on the same handle
    /// ends a running one with `Cancelled`. Cancelling the call (Kotlin)
    /// lets the page in flight finish and asks for no further page.
    /// `UnknownRoom` after `detach` or once the room or thread ended;
    /// `NotSignedIn` after a sign-out; `NotConnected` without a client or
    /// when another page would be needed while the app is suspended;
    /// `InvalidArgument` for an empty id or one longer than 255 bytes. The
    /// id reaches no log line and no error text.
    pub async fn reveal(&self, message_id: String, ts_ms: Option<i64>) -> Result<Reveal, FfiError> {
        if message_id.is_empty() || message_id.len() > crate::dto::text::MAX_ID_LEN {
            return Err(FfiError::invalid_argument(
                "the message id is empty or longer than 255 bytes",
            ));
        }
        let handle = self.handle;
        self.ask(|reply| RoomCmd::Reveal {
            handle,
            id: message_id,
            ts_ms,
            reply,
        })
        .await
    }

    /// Where the quote of message `quoted_message_id` in the row
    /// `message_id` of this handle's timeline leads, when it quotes a message
    /// of another room: the room to open and the message (`LinkTarget`, as
    /// `Account.link_target` answers the quote's own link: open the target,
    /// then `locate` and `reveal` there). `None` when the row or the quote
    /// is not there (the quote's id is `AttachmentContent::Quote.message_id`,
    /// found as the row's attachments nest), its link is no message link of
    /// this server, or it names this room: show the message in this room
    /// then (`locate`, `reveal`). Answered from what the account holds: no
    /// request, nothing changes. Refused: `InvalidArgument` for an empty id
    /// or one longer than 255 bytes; `UnknownRoom` after `detach`. The ids
    /// and the link reach no log line and no error text.
    pub async fn quote_target(
        &self,
        message_id: String,
        quoted_message_id: String,
    ) -> Result<Option<LinkTarget>, FfiError> {
        let bad = |s: &str| s.is_empty() || s.len() > crate::dto::text::MAX_ID_LEN;
        if bad(&message_id) || bad(&quoted_message_id) {
            return Err(FfiError::invalid_argument(
                "a message id is empty or longer than 255 bytes",
            ));
        }
        let handle = self.handle;
        self.ask(|reply| RoomCmd::QuoteTarget {
            handle,
            message_id,
            quoted: quoted_message_id,
            reply,
        })
        .await
    }

    /// Where message `message_id` of this room is shown, for `reveal`: the
    /// thread it is a reply of (`thread_id`: reveal it on a handle of that
    /// thread, as the desktop shows a reply in its thread also when it was
    /// sent to the room as well; `None`: on the room's handle) and its time
    /// (`ts_ms`). For a link to a message (`Account.link_target`) or a quote
    /// whose thread is not known; a search hit carries both already. A
    /// message the room's loaded timeline holds is answered from it;
    /// otherwise one request (`chat.getMessage`, the server allows about 10
    /// a minute). A read: it changes nothing, and cancelling the call
    /// (Kotlin) stops the request. The same answer on a thread's handle as on its room's.
    /// Refused: `InvalidArgument` for an empty id or one longer than 255
    /// bytes (nothing sent); `UnknownRoom` after `detach`; `NotSignedIn`;
    /// `NotConnected` without a client;
    /// `CleartextNotAllowed`; `Refused { MessageGone }` for a message of
    /// another room, a missing or removed one, one the user may not read or
    /// an answer about another message
    /// (never with the server's text); `RateLimited` with its wait; the
    /// others as for the other actions. The id reaches no log line and no
    /// error text.
    pub async fn locate(&self, message_id: String) -> Result<MessagePlace, FfiError> {
        if message_id.is_empty() || message_id.len() > crate::dto::text::MAX_ID_LEN {
            return Err(FfiError::invalid_argument(
                "the message id is empty or longer than 255 bytes",
            ));
        }
        use crate::account::rooms::{LocateStep, located};
        let (handle, id) = (self.handle, message_id.clone());
        match self
            .ask(|reply| RoomCmd::Locate { handle, id, reply })
            .await?
        {
            LocateStep::Answer(place) => Ok(place),
            LocateStep::Ask(rid, rest) => {
                runtime::run(async move {
                    let found = rest.get_message(&message_id).await;
                    located(&rid, &message_id, found)
                })
                .await
            }
        }
    }

    /// Whether thread `thread_id` of this room no longer exists, for a host
    /// that keeps something of the person's in it and has no handle of it: the
    /// sign for `recover_thread` where nobody hears `on_closed(ThreadGone)`.
    /// By the rule of `open_thread`: `true` only when the server says that
    /// there is no such message, or that it stands in another room. `false`
    /// for a first message that is there, also one kept as removed because it
    /// has replies (its thread still takes replies; `locate` answers
    /// `MessageGone` for it), and, without a request, for one that the room's
    /// loaded timeline or an open thread of the room holds (rows from the
    /// offline cache do not count). Otherwise one request (`chat.getMessage`,
    /// the server allows about 10 a minute). A read: it changes nothing, and
    /// cancelling the call (Kotlin) stops the request. The same answer on a
    /// thread's handle as on its room's.
    ///
    /// Whatever else happens says nothing about the thread and is an error,
    /// never `true` and never `Refused { MessageGone }`: `InvalidArgument` for
    /// an empty id or one longer than 255 bytes (nothing sent); `UnknownRoom`
    /// after `detach`; `NotSignedIn`; `NotConnected` without a client;
    /// `CleartextNotAllowed`; `Refused { NotAllowed }` for a message the user
    /// may not read; `Server` also for an answer about another message;
    /// `RateLimited` with its wait; the others as for the other actions. The id
    /// reaches no log line and no error text.
    pub async fn thread_is_gone(&self, thread_id: String) -> Result<bool, FfiError> {
        if thread_id.is_empty() || thread_id.len() > crate::dto::text::MAX_ID_LEN {
            return Err(FfiError::invalid_argument(
                "the thread's id is empty or longer than 255 bytes",
            ));
        }
        let (handle, tmid) = (self.handle, thread_id.clone());
        let step = self
            .ask(|reply| RoomCmd::ThreadIsGone {
                handle,
                tmid,
                reply,
            })
            .await?;
        let Some((rid, rest)) = step else {
            return Ok(false);
        };
        runtime::run(async move {
            let found = rest.get_message(&thread_id).await;
            crate::account::rooms::thread_gone(&rid, &thread_id, found)
        })
        .await
    }

    /// Ends this handle; idempotent. No callback starts afterwards, also
    /// when the account had already ended the handle and its `on_closed` is
    /// still queued; a callback already being delivered may still complete.
    /// The last handle of a room releases its server-side subscriptions.
    /// Later calls answer `UnknownRoom` or do nothing. In Kotlin, the
    /// generated `close()` (or `use {}`) releases the object, which ends the
    /// handle once no call on it is still in flight; call `detach()` when
    /// callbacks must stop at once. In Swift always call it, because an
    /// observer that refers to its `Room` would otherwise keep both alive.
    pub fn detach(&self) {
        // Released here, with no lock held, in every case: an `on_closed`
        // not yet running finds no observer.
        self.shared.observer.set(None);
        if self.shared.closed.swap(true, Ordering::AcqRel) {
            return;
        }
        let _ = self.account.send(Cmd::Room(RoomCmd::Close {
            handle: self.handle,
        }));
    }
}

impl Drop for Room {
    fn drop(&mut self) {
        self.detach();
    }
}
