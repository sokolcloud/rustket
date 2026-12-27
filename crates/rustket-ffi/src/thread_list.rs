//! The `ThreadList` object: one open thread list of a room
//! (`Room.thread_list`), and the [`ThreadListObserver`] that receives it.
//!
//! The work lives in the account's actor (`account/rooms/lists.rs`): the
//! object only sends commands and reads its last published list from its
//! slot.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tokio::sync::oneshot;

use crate::account::actions::ActCmd;
use crate::account::rooms::RoomCmd;
use crate::account::{AccountShared, Cmd, Reply};
use crate::dto::thread_list::ThreadListSnapshot;
use crate::dto::timeline::RoomClosedReason;
use crate::notify::{NotifyHandle, ObserverCell, Slot};
use crate::room::NEXT_HANDLE;
use crate::{FfiError, runtime};

/// Receives one thread list. Implemented by the host app; called on the
/// Rust thread `rustket-cb`, one call at a time, never on the UI thread. An
/// error a method returns is logged and otherwise ignored.
#[uniffi::export(foreign)]
pub trait ThreadListObserver: Send + Sync {
    /// The latest list. Coalesced: a slow observer gets only the newest.
    fn on_threads(&self, list: ThreadListSnapshot) -> Result<(), FfiError>;
    /// The list ended without `ThreadList.detach`: `Gone` when its room left
    /// the account, `SignedOut` when the account signed out, the server
    /// ended its session or it signed in again. The last call, at most once,
    /// as `RoomObserver.on_closed`.
    fn on_closed(&self, reason: RoomClosedReason) -> Result<(), FfiError>;
}

pub(crate) type ListSlot = Slot<ThreadListSnapshot, dyn ThreadListObserver>;

/// What a list object and the actor share: the observer, the published
/// list and whether the list ended.
pub(crate) struct ListShared {
    pub(crate) observer: Arc<ObserverCell<dyn ThreadListObserver>>,
    pub(crate) list: Arc<ListSlot>,
    notify: NotifyHandle,
    /// Closed by the host, or ended by the actor (`on_closed`).
    closed: AtomicBool,
}

impl ListShared {
    pub(crate) fn new(notify: NotifyHandle, observer: Arc<dyn ThreadListObserver>) -> Arc<Self> {
        let cell = ObserverCell::<dyn ThreadListObserver>::new();
        cell.set(Some(observer));
        Arc::new(Self {
            list: Slot::new(notify.clone(), cell.clone(), "on_threads", |o, l| {
                o.on_threads(l)
            }),
            observer: cell,
            notify,
            closed: AtomicBool::new(false),
        })
    }

    /// The actor ended the list: queues `on_closed` behind the lists already
    /// queued; the observer is released right after that call.
    pub(crate) fn end(&self, reason: RoomClosedReason) {
        if self.closed.swap(true, Ordering::AcqRel) {
            return;
        }
        let cell = self.observer.clone();
        self.notify.notice(&self.observer, "on_closed", move |o| {
            cell.set(None);
            o.on_closed(reason)
        });
    }

    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }
}

/// One open thread list of a room (see `Room.thread_list`). It keeps its room
/// open as a thread does. End it when it leaves the screen for good: in
/// Kotlin with the generated `close()` or `use {}`, in Swift with
/// `detach()` (an observer that refers to its `ThreadList` would otherwise
/// keep both alive). Releasing the last reference ends it too.
#[derive(uniffi::Object)]
pub struct ThreadList {
    rid: String,
    handle: u64,
    account: Arc<AccountShared>,
    shared: Arc<ListShared>,
}

impl ThreadList {
    pub(crate) fn new(rid: String, account: Arc<AccountShared>, shared: Arc<ListShared>) -> Self {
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
}

#[uniffi::export]
impl ThreadList {
    /// The room id.
    pub fn rid(&self) -> String {
        self.rid.clone()
    }

    /// The latest list, as last published to the observer (the first one,
    /// still loading and without rows, is published before
    /// `Room.thread_list` returns).
    pub fn snapshot(&self) -> Option<ThreadListSnapshot> {
        self.shared.list.get()
    }

    /// Loads the next page (25 threads). `true` once a page was read and
    /// published: it may have added no row (every thread of it left out or
    /// already listed), so call again while `has_more`; `false` at the end
    /// (`has_more` false, also at 500 rows) or while a page is loading. A
    /// failed page is returned as the error and also shown as the list's
    /// `error`; calling again retries it. Refused before any request as
    /// `Room.thread_list` is (`Refused { ThreadsOff }` once the server turned
    /// threads off; for a list with a text those of `RoomEncryption.search`);
    /// `NotConnected` when the account has no client;
    /// `UnknownRoom` after `detach` or once the list ended.
    pub async fn load_more(&self) -> Result<bool, FfiError> {
        let handle = self.handle;
        self.ask(|reply| RoomCmd::MoreThreads { handle, reply })
            .await
    }

    /// Follows (`follow`) or unfollows thread `tmid`, a row's `id`, as
    /// `Room.follow_thread` does: answers once the server took it, with the
    /// list (and every open timeline that shows the thread) published with
    /// the new `following`. A removed parent's row is followed as any other
    /// (its thread keeps its replies). `UnknownRoom` after `detach` or once
    /// the list ended; `Refused { MessageGone }` for an id this list does not
    /// show; the other refusals of `Room.follow_thread`.
    pub async fn follow_thread(&self, tmid: String, follow: bool) -> Result<(), FfiError> {
        let handle = self.handle;
        self.ask(|reply| RoomCmd::Act {
            handle,
            cmd: ActCmd::Follow {
                id: tmid,
                follow,
                reply,
            },
        })
        .await
    }

    /// Ends this list; idempotent. No callback starts afterwards (one being
    /// delivered may still complete); later calls answer `UnknownRoom`. The
    /// room closes when nothing else keeps it open.
    pub fn detach(&self) {
        self.shared.observer.set(None);
        if self.shared.closed.swap(true, Ordering::AcqRel) {
            return;
        }
        let _ = self.account.send(Cmd::Room(RoomCmd::Close {
            handle: self.handle,
        }));
    }
}

impl Drop for ThreadList {
    fn drop(&mut self) {
        self.detach();
    }
}
