//! The `Room` object: one open handle of a room of an [`Account`](crate::Account),
//! and the [`RoomObserver`] that receives its timeline.
//!
//! The work lives in the account's actor (`account/rooms.rs`): a handle only
//! sends commands and reads its last published timeline from its slot.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use tokio::sync::oneshot;

use crate::account::actions::ActCmd;
use crate::account::rooms::RoomCmd;
use crate::account::{AccountShared, Cmd, Reply};
use crate::dto::actions::{MessageAction, WhoReacted};
use crate::dto::room_list::RoomKind;
use crate::dto::thread_list::ThreadFilter;
use crate::dto::timeline::{
    RoomClosedReason, RoomHeader, SendAvailability, SendOptions, TimelineSnapshot,
};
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
}

pub(crate) type TimelineSlot = Slot<TimelineSnapshot, dyn RoomObserver>;

/// Handle numbers, unique in the process (thread lists take theirs here
/// too): a handle of an earlier actor of the account is never taken for one
/// of a new actor.
pub(crate) static NEXT_HANDLE: AtomicU64 = AtomicU64::new(1);

/// What a handle and the actor share: the observer, the published timeline
/// and whether the handle ended.
pub(crate) struct RoomShared {
    pub(crate) observer: Arc<ObserverCell<dyn RoomObserver>>,
    pub(crate) timeline: Arc<TimelineSlot>,
    notify: NotifyHandle,
    /// Closed by the host, or ended by the actor (`on_closed`).
    closed: AtomicBool,
    /// A thread handle's thread, set by the actor before `open_thread`
    /// answers; never set on a room handle.
    pub(crate) tmid: OnceLock<String>,
}

impl RoomShared {
    pub(crate) fn new(notify: NotifyHandle, observer: Arc<dyn RoomObserver>) -> Arc<Self> {
        let cell = ObserverCell::<dyn RoomObserver>::new();
        cell.set(Some(observer));
        Arc::new(Self {
            timeline: Slot::new(notify.clone(), cell.clone(), "on_timeline", |o, t| {
                o.on_timeline(t)
            }),
            observer: cell,
            notify,
            closed: AtomicBool::new(false),
            tmid: OnceLock::new(),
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
    rid: String,
    handle: u64,
    account: Arc<AccountShared>,
    shared: Arc<RoomShared>,
}

impl Room {
    pub(crate) fn new(rid: String, account: Arc<AccountShared>, shared: Arc<RoomShared>) -> Self {
        Self {
            rid,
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
    fn placeholder(&self) -> TimelineSnapshot {
        TimelineSnapshot {
            rid: self.rid.clone(),
            epoch: 0,
            version: 0,
            header: RoomHeader {
                name: crate::dto::text::sanitize_bidi(&self.rid).into_owned(),
                kind: RoomKind::Channel,
                avatar_url: String::new(),
                topic: None,
                send: SendAvailability::Allowed,
                can_react: false,
                dm_status: None,
                threads: false,
                threads_unread: None,
                unread_threads: Vec::new(),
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
        }
    }
}

#[uniffi::export]
impl Room {
    /// The room id (on a thread handle too).
    pub fn rid(&self) -> String {
        self.rid.clone()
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
            .unwrap_or_else(|| self.placeholder())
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
    /// the wait, at the next sync, reconnect or show. Nothing is waited for
    /// without a last seen time (such as a new group), or when the unread
    /// messages are loaded but none is shown (hidden system messages).
    /// `Room.mark_read` never waits.
    pub fn set_visible(&self, visible: bool) {
        self.post(RoomCmd::Visible {
            handle: self.handle,
            visible,
        });
    }

    /// Reports that message `message_id` (a row's `id`) is on screen in this
    /// handle's list. Report every row as it becomes visible, in any order
    /// (Compose: the list's visible items; SwiftUI: `onAppear`), and again the
    /// rows on screen right after `set_visible(true)`: reports made while the
    /// handle is hidden are ignored, and those made before the room was last
    /// hidden, before a suspension or a reconnect, or before a sync that filled
    /// in messages among them count no more (a first unread they showed stays
    /// seen while it is the first unread and the server has not marked it
    /// read). Cheap and idempotent; an id no longer in the timeline, a pending
    /// row or another room's id is ignored. It only matters under the rule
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
    /// `OlderMessages`). The guide (Rooms, Marking read) has the whole rule.
    pub fn message_shown(&self, message_id: String) {
        self.post(RoomCmd::Shown {
            handle: self.handle,
            id: message_id,
        });
    }

    /// Loads the next older page of history. `true` once a page was loaded
    /// and published (pages of hidden thread replies are skipped); `false`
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
    /// one line each (the server turns them into quote attachments). The
    /// limit counts the whole text that goes out.
    ///
    /// Refused, with nothing sent: `InvalidArgument` for an empty text or a
    /// quoted id that is not a sent message shown in this room (not pending,
    /// system, removed, undecrypted or ephemeral); `Refused { CommandNotSent }` for a
    /// slash command (`/leave`, also with quotes: this version runs no
    /// commands and never posts one as a message; `//text` and `\/text`
    /// are plain text); `Refused { RoomNotWritable }` when the room does not
    /// accept messages from the user (the header's `send` says why);
    /// `EncryptionRequired` in an encrypted room; `MessageTooLong` above the
    /// server's limit or above 1 MiB of UTF-8 (then with `max` 349,525). The
    /// message still goes out, and settles, when the room is closed meanwhile.
    pub async fn send(&self, text: String, options: SendOptions) -> Result<String, FfiError> {
        let handle = self.handle;
        self.ask(|reply| RoomCmd::Send {
            handle,
            text,
            quoting: options.quoting,
            also_to_room: options.also_to_room,
            reply,
        })
        .await
    }

    /// Sends a `Failed` message of this room again (nothing for one that is
    /// still `Sending`); `InvalidArgument` for any other id. The room checks
    /// of `send` apply first: `Refused { RoomNotWritable }` when the room no
    /// longer accepts messages from the user, `EncryptionRequired` when it
    /// became encrypted, `Refused { CommandNotSent }` for a command text;
    /// the message then stays `Failed`. The same whole text goes out again
    /// (a quote reply with its links).
    pub async fn retry_send(&self, message_id: String) -> Result<(), FfiError> {
        let handle = self.handle;
        self.ask(|reply| RoomCmd::Retry {
            handle,
            id: message_id,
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

    /// Marks the room read now, its unread threads too with
    /// `include_threads`, and returns the server's answer. One request runs
    /// at a time per room: a call meanwhile waits for the next one. Visible
    /// rooms are marked automatically (see `set_visible` and
    /// `message_shown`); this call marks under either rule, and under the
    /// rule that waits for the first unread message the room waits for
    /// nothing more until its last seen time changes: `reading` says
    /// `NotWaiting` and the bar goes, also when the call fails (offline, for
    /// one). The room then stays unread on the server and is marked by
    /// itself at the next change of its subscription or the next reconnect
    /// while it is visible.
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
    /// when there is none. Drafts live in the account's memory only: they go
    /// with the process, with a sign-out and with a sign-in (a new
    /// workspace); a host that must keep them across a process death saves
    /// its own copy. `UnknownRoom` after `detach` or once the room ended.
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

    /// What the user may do with message `message_id` now, in menu order
    /// (see `MessageAction`): the desktop's rules for this message, this
    /// room and this user at the time of the call. Each call the list names
    /// checks again when it is made, so a menu kept open a while can still
    /// be refused. Empty for a message that takes no action: `Sending`,
    /// `Failed`, a message only this client sees, a system message, a
    /// removed one. An encrypted message lists at most react, who reacted
    /// and delete. `Refused { MessageGone }` when the timeline shows no
    /// such message.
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
    /// checked again now.
    pub async fn edit(&self, message_id: String, text: String) -> Result<(), FfiError> {
        let id = message_id;
        self.act(|reply| ActCmd::Edit { id, text, reply }).await
    }

    /// Deletes message `message_id`. Answers once the server deleted it,
    /// with the timeline published that shows it gone, or shows a "message
    /// removed" row where the server keeps one (its show-deleted setting,
    /// or a thread parent). Refused, with nothing sent: `NotAllowed`
    /// without the permission, `MessageLocked` past the delete time limit,
    /// `RoomNotWritable` in a read-only room, and the kinds of
    /// `message_actions`. Ask the user before calling it.
    pub async fn delete_message(&self, message_id: String) -> Result<(), FfiError> {
        let id = message_id;
        self.act(|reply| ActCmd::Delete { id, reply }).await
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
    pub async fn follow_thread(&self, message_id: String, follow: bool) -> Result<(), FfiError> {
        let id = message_id;
        self.act(|reply| ActCmd::Follow { id, follow, reply }).await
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
    /// for a text longer than 1,000 characters. The text never reaches a log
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
            self.rid.clone(),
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
