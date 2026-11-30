//! The `Room` object: one open handle of a room of an [`Account`](crate::Account),
//! and the [`RoomObserver`] that receives its timeline.
//!
//! The work lives in the account's actor (`account/rooms.rs`): a handle only
//! sends commands and reads its last published timeline from its slot.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use tokio::sync::oneshot;

use crate::account::rooms::RoomCmd;
use crate::account::{AccountShared, Cmd, Reply};
use crate::dto::room_list::RoomKind;
use crate::dto::timeline::{RoomClosedReason, RoomHeader, SendAvailability, TimelineSnapshot};
use crate::notify::{NotifyHandle, ObserverCell, Slot};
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

/// Handle numbers, unique in the process: a handle of an earlier actor of
/// the account is never taken for one of a new actor.
static NEXT_HANDLE: AtomicU64 = AtomicU64::new(1);

/// What a handle and the actor share: the observer, the published timeline
/// and whether the handle ended.
pub(crate) struct RoomShared {
    pub(crate) observer: Arc<ObserverCell<dyn RoomObserver>>,
    pub(crate) timeline: Arc<TimelineSlot>,
    notify: NotifyHandle,
    /// Closed by the host, or ended by the actor (`on_closed`).
    closed: AtomicBool,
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

    fn send(&self, cmd: RoomCmd) {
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
                dm_status: None,
            },
            rows: Vec::new(),
            has_more_before: false,
            loading_before: false,
            history_error: None,
            unread_divider_id: None,
            typing: None,
        }
    }
}

#[uniffi::export]
impl Room {
    /// The room id.
    pub fn rid(&self) -> String {
        self.rid.clone()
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
    /// start hidden. The facade has no viewport: a visible room counts as
    /// seen. It is marked read as messages arrive and after a reconnect when
    /// it is unread. Becoming visible (no handle of the room visible before)
    /// moves the unread divider to what arrived while the room was hidden,
    /// then marks the room read when it was unread when this handle was
    /// opened or is unread now.
    pub fn set_visible(&self, visible: bool) {
        self.send(RoomCmd::Visible {
            handle: self.handle,
            visible,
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

    /// Sends `text` (whitespace around it is trimmed) and returns the
    /// message id at once: the message is `Sending` in the timeline published
    /// before this returns, and keeps its id when it becomes `Sent` or
    /// `Failed`. Refused with `InvalidArgument` for an empty text or when the
    /// room does not accept messages from the user (the header's `send` says
    /// why), `EncryptionRequired` in an encrypted room, `MessageTooLong`
    /// above the server's limit. The message still goes out, and settles,
    /// when the room is closed meanwhile.
    pub async fn send_text(&self, text: String) -> Result<String, FfiError> {
        let handle = self.handle;
        self.ask(|reply| RoomCmd::Send {
            handle,
            text,
            reply,
        })
        .await
    }

    /// Sends a `Failed` message of this room again (nothing for one that is
    /// still `Sending`); `InvalidArgument` for any other id. The room checks
    /// of `send_text` apply first: `InvalidArgument` when the room no longer
    /// accepts messages from the user, `EncryptionRequired` when it became
    /// encrypted; the message then stays `Failed`.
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
        self.send(RoomCmd::Discard {
            handle: self.handle,
            id: message_id,
        });
    }

    /// Marks the room read now, its unread threads too with
    /// `include_threads`, and returns the server's answer. One request runs
    /// at a time per room: a call meanwhile waits for the next one. Visible
    /// rooms are marked automatically (see `set_visible`): the facade has no
    /// viewport, so a visible room counts as seen.
    pub async fn mark_read(&self, include_threads: bool) -> Result<(), FfiError> {
        let handle = self.handle;
        self.ask(|reply| RoomCmd::Read {
            handle,
            threads: include_threads,
            reply,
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
