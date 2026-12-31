//! The room area: one [`RoomView`] per open room, composed of four components
//! with their own messages — [`header`], [`timeline`], [`composer`] and the
//! right contextual [`panel`]. See `crates/rustket/COMPONENTS.md` for the
//! component contract.

pub mod bookmarks;
pub mod composer;
pub mod emoji_picker;
pub mod header;
pub mod panel;
pub mod render;
pub mod timeline;
pub mod upload;

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::i18n::t;
use iced::widget::{column, container, opaque, row, space, stack};
use iced::{Element, Length, Subscription, Task};
use rocketchat::rest::HistoryCursor;
use rocketchat::session::RoomWatch;
use rocketchat::{RestClient, ServerUrl};
use rustket_core::config::UiPrefs;
pub use rustket_core::permissions::preview_blocked;
pub(crate) use rustket_core::reads::mark_clears;
use rustket_core::reads::{
    MarkedUpto, SeenCount, counted_since, newest_from_others, room_read_due,
};
use rustket_core::sync::{RoomSync, driver};
use rustket_core::timeline::{FailedFirstPage, PageTicket};
use rustket_core::workspace::{Changes, ConnectionState};
use rustket_core::{ServerId, Workspace};
use rustket_ui::icon::Icon;
use rustket_ui::style;
use rustket_ui::widget::{BannerKind, empty_state, modal_keyed, vertical_divider};
use tokio::sync::watch;

use crate::error::{Failure, Res};
use crate::images::Images;
use crate::session::SessionHandle;

/// Read-only context for `view`.
pub struct ViewCtx<'a> {
    pub server_id: &'a ServerId,
    pub server: &'a ServerUrl,
    pub rid: &'a str,
    pub workspace: &'a Workspace,
    pub images: &'a Images,
    pub prefs: &'a UiPrefs,
    /// Realtime connection is up (disable sending etc. otherwise).
    pub connected: bool,
    /// Which right panel is open (header buttons show it as active).
    pub panel: Option<&'a panel::Kind>,
    /// How often something that stood over the room went away. A question whose
    /// yes counts only after it was seen ([`rustket_ui::widget::settle`]) has
    /// it in its key: once covered, it counts anew.
    pub uncovered: u64,
    pub now: Instant,
}

impl<'a> ViewCtx<'a> {
    /// The context of what stands under a dialog of the room while `covered`:
    /// its count is another one then, and again when the dialog goes.
    pub fn under(&self, covered: bool) -> ViewCtx<'a> {
        ViewCtx {
            uncovered: 2 * self.uncovered + u64::from(covered),
            ..*self
        }
    }
}

/// Context for `update` / `on_changes`: mutable workspace plus the session.
pub struct UpdateCtx<'a> {
    pub server_id: &'a ServerId,
    pub server: &'a ServerUrl,
    pub rid: &'a str,
    pub workspace: &'a mut Workspace,
    /// `None` while the session is (re)starting.
    pub session: Option<&'a SessionHandle>,
    pub images: &'a Images,
    pub prefs: &'a UiPrefs,
}

impl UpdateCtx<'_> {
    /// REST client of the session (authenticated), if the session is up.
    pub fn rest(&self) -> Option<RestClient> {
        self.session.map(|s| s.rest().clone())
    }

    /// Runs an authenticated REST call as a task. Without a session the result
    /// is an `Unauthorized` failure, so callers have a single error path.
    pub fn rest_task<T, M, F, Fut>(
        &self,
        call: F,
        map: impl FnOnce(Res<T>) -> M + Send + 'static,
    ) -> Task<M>
    where
        T: Send + 'static,
        M: Send + 'static,
        F: FnOnce(RestClient) -> Fut + Send + 'static,
        Fut: Future<Output = rocketchat::Result<T>> + Send + 'static,
    {
        let rest = self.rest();
        Task::perform(
            async move {
                match rest {
                    Some(r) => call(r).await.map_err(Failure::from),
                    None => Err(Failure::from(no_session())),
                }
            },
            map,
        )
    }

    /// Runs a call on the DDP session (`Session::call`, `set_user_activity`, …).
    pub fn session_task<T, M, F, Fut>(
        &self,
        call: F,
        map: impl FnOnce(Res<T>) -> M + Send + 'static,
    ) -> Task<M>
    where
        T: Send + 'static,
        M: Send + 'static,
        F: FnOnce(SessionHandle) -> Fut + Send + 'static,
        Fut: Future<Output = rocketchat::Result<T>> + Send + 'static,
    {
        let session = self.session.cloned();
        Task::perform(
            async move {
                match session {
                    Some(s) => call(s).await.map_err(Failure::from),
                    None => Err(Failure::from(no_session())),
                }
            },
            map,
        )
    }
}

impl Message {
    /// The message whose send this is the result of.
    pub fn sent_id(&self) -> Option<&str> {
        match self {
            Message::Composer(composer::Message::Sent(id, _))
            | Message::Panel(panel::Message::Body(
                _,
                panel::BodyMsg::Thread(panel::thread::Msg::Composer(composer::Message::Sent(
                    id,
                    _,
                ))),
            )) => Some(id),
            _ => None,
        }
    }
}

/// Results for a room view that is gone (room switched or closed): messages,
/// replies and uploads of its composers still settle (see
/// [`composer::orphan_result`]), and so does a switch of its encryption; anything else is dropped.
pub fn orphan_result(
    m: Message,
    server: &rustket_core::ServerId,
    rid: &str,
    ws: &mut Workspace,
) -> Vec<Effect> {
    match m {
        Message::Composer(m)
        | Message::Panel(panel::Message::Body(
            _,
            panel::BodyMsg::Thread(panel::thread::Msg::Composer(m)),
        )) => composer::orphan_result(m, server, rid, ws),
        Message::Header(header::Message::E2e(m)) => {
            crate::e2e::room::orphan_result(&m, rid, ws);
            Vec::new()
        }
        _ => Vec::new(),
    }
}

/// Whether a read mark would tell the server something: with read receipts on
/// also when only unread threads hold the alert ([`room_read_due`]).
fn unseen(sub: &rocketchat::models::Subscription, receipts: bool) -> bool {
    mark_clears(sub) || (receipts && sub.alert)
}

fn no_session() -> rocketchat::Error {
    rocketchat::Error::Unauthorized {
        message: Some("not connected".into()),
        code: None,
    }
}

/// Requests a component makes to its parents.
#[derive(Debug, Clone)]
pub enum Effect {
    /// Transient notification (title, body).
    Toast(BannerKind, String, String),
    /// An edit was not saved (`why`) and its room is gone: its text is offered
    /// to be copied.
    EditGone {
        why: String,
        edit: rustket_core::workspace::GoneEdit,
    },
    /// A "Save as…" download finished at this path (a toast that can show
    /// it in the file manager).
    Downloaded(std::path::PathBuf),
    /// Open another room of the same server.
    OpenRoom(String),
    /// Load the next older history page of this room.
    LoadOlder,
    /// Mark this room as read (automatic: only while it is readable, see
    /// [`RoomView::readable`]; unread threads stay).
    MarkRead,
    /// The explicit "Mark as read" action: the room and its unread threads.
    MarkAllRead,
    /// Shift+Esc in a composer: ask to mark every room of the server read
    /// (the app's dialog).
    AskReadAll,
    OpenPanel(panel::Kind),
    ClosePanel,
    /// Open a URL in the external browser (absolute http, https or mailto only;
    /// anything else is refused with a toast).
    OpenUrl(String),
    /// Close this room's view (e.g. after hiding the room).
    CloseRoom,
    /// Ask the composer to do something (edit, quote, react, …); routed to
    /// `Composer::intent`.
    Compose(ComposeIntent),
    /// An emoji was used (picker): record it in the persisted recent list.
    RecentEmoji(String),
    /// Show message (of this room): its thread for a reply, otherwise its
    /// place in the timeline (search results, pinned, permalinks).
    ShowMessage(Box<rocketchat::models::Message>),
    /// Mark the room unread from message `mid`. The app leaves the room
    /// first, like the web client, so the auto-read of the open room cannot
    /// undo it.
    MarkUnread(String),
    /// Open the "create discussion" dialog with this room as the parent,
    /// optionally started from message `pmid`.
    StartDiscussion {
        pmid: Option<String>,
    },
    /// Keep thread `tmid` of room `rid` in the sidebar's Threads section or
    /// remove it (a per-account list in the server's config entry).
    KeepThread {
        rid: String,
        tmid: String,
        keep: bool,
    },
    /// Star or unstar the parent of thread `tmid` (its row in the sidebar's
    /// Favorites follows right away).
    StarThread {
        rid: String,
        tmid: String,
        on: bool,
    },
    /// Set or remove the flag of this room or one of its threads (the app's
    /// flag sync stores it).
    SetFlag(rustket_core::flags::FlagEdit),
    /// Video call actions (start, join, call back, info): `crate::videoconf`.
    Call(crate::videoconf::CallAction),
    /// A request to the omnichannel part of the room (quick actions, panels);
    /// routed to `OmniRoom::request`.
    Omni(crate::omnichannel::room::Request),
    /// A UIKit interaction (blocks, app panel, app buttons); handled by the
    /// app's UIKit controller (`crate::uikit`).
    UiKit(Box<crate::uikit::UiKitMsg>),
    /// The account end-to-end encryption flow (enter/save the password).
    E2e(crate::e2e::RoomRequest),
    /// Pick a target room and forward these messages there (the app's quick
    /// switcher in forward mode).
    Forward(Vec<ForwardRef>),
    /// Open direct message `dm` with `quote`, a message of this room, quoted
    /// in its composer; nothing once the room is not shown any more.
    ReplyInDm {
        dm: String,
        quote: ForwardRef,
    },
    /// There is no direct message for that, and why; `retry`: whose it is and
    /// the quote, where asking again may help.
    ReplyInDmFailed {
        text: String,
        retry: Option<(String, ForwardRef)>,
    },
    /// Open the Settings on the mention groups ("Manage mention groups…" in
    /// the composer's `@` popup).
    ManageMentionGroups,
    /// A Later edit (status of a starred message; the app's Later sync
    /// stores it).
    Later(rustket_core::later::LaterEdit),
    /// A reminder edit (the app's reminder sync stores it).
    Reminder(rustket_core::reminders::ReminderEdit),
    /// Open the Drafts & scheduled view (the composer's "N scheduled").
    OpenDrafts,
}

/// Requests other room components make to the composer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ComposeIntent {
    /// Edit message `mid`.
    Edit(String),
    /// Quote message `mid` in the next message.
    Quote(String),
    /// Insert `@username`.
    Mention(String),
    InsertText(String),
    /// Open the emoji picker to react to message `mid`.
    React(String),
    /// Reply in thread `tmid` (also opens the thread panel).
    ReplyInThread(String),
    /// Send failed message `mid` again (room or thread; the room composer's
    /// outbox path).
    Retry(String),
    /// Drop failed message `mid` (room or thread).
    Discard(String),
    /// Quote these messages (of any room) as forwarded: they may be sent
    /// without a comment.
    Forward(Vec<ForwardRef>),
    /// Quote this message of another room, to be answered: as a quote it
    /// needs some text.
    ReplyTo(ForwardRef),
}

/// A message to forward or to quote elsewhere: where it is and what the composer's quote bar
/// shows (in memory only).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForwardRef {
    pub rid: String,
    pub mid: String,
    pub author: String,
    pub excerpt: String,
}

/// Characters of a message [`ForwardRef::of`] reads for its excerpt.
const EXCERPT_SOURCE_CHARS: usize = 8192;

impl ForwardRef {
    /// The author (username, else name) and the first line (80 characters)
    /// of `m`, without the links of the messages it quotes, as quote bars
    /// show them; of a message that only quotes, what it quotes
    /// ([`render::quoted_line`]).
    pub fn of(m: &rocketchat::models::Message) -> Self {
        let author =
            m.u.username
                .clone()
                .or_else(|| m.u.name.clone())
                .unwrap_or_default();
        let read = render::char_prefix(&m.msg, EXCERPT_SOURCE_CHARS);
        let shown = render::quoted_line(m, EXCERPT_SOURCE_CHARS)
            .map_or_else(|| rocketchat::models::without_quote_links(read), Into::into);
        let excerpt: String = shown
            .lines()
            .find(|l| !l.trim().is_empty())
            .unwrap_or_default()
            .chars()
            .take(80)
            .collect();
        Self {
            rid: m.rid.clone(),
            mid: m.id.clone(),
            author,
            excerpt,
        }
    }
}

/// Result of a component `update`: a task producing the component's messages
/// plus effects for the parents.
pub struct Action<M> {
    pub task: Task<M>,
    pub effects: Vec<Effect>,
}

impl<M> Default for Action<M> {
    fn default() -> Self {
        Self::none()
    }
}

impl<M> Action<M> {
    pub fn none() -> Self {
        Self {
            task: Task::none(),
            effects: Vec::new(),
        }
    }

    pub fn task(task: Task<M>) -> Self {
        Self {
            task,
            effects: Vec::new(),
        }
    }

    pub fn effect(effect: Effect) -> Self {
        Self {
            task: Task::none(),
            effects: vec![effect],
        }
    }

    pub fn effects(effects: Vec<Effect>) -> Self {
        Self {
            task: Task::none(),
            effects,
        }
    }

    pub fn with(mut self, effect: Effect) -> Self {
        self.effects.push(effect);
        self
    }

    /// This one and `other`.
    pub fn and(mut self, other: Self) -> Self
    where
        M: 'static,
    {
        self.task = Task::batch([self.task, other.task]);
        self.effects.extend(other.effects);
        self
    }

    pub fn map<N: Send + 'static>(self, f: impl Fn(M) -> N + Send + 'static) -> Action<N>
    where
        M: Send + 'static,
    {
        Action {
            task: self.task.map(f),
            effects: self.effects,
        }
    }
}

/// Keeps `Session::watch_room` alive while the room is open (cloneable so it
/// can travel in a message; the subscriptions end when the last clone drops).
#[derive(Debug, Clone)]
pub struct WatchGuard(pub Arc<RoomWatch>);

#[derive(Debug, Clone)]
pub enum Message {
    Header(header::Message),
    Timeline(timeline::Message),
    Composer(composer::Message),
    Panel(panel::Message),
    /// The room watch of the opening with this tag settled.
    Watched(u64, Res<WatchGuard>),
    /// [`WATCH_WAIT`] passed since the opening with this tag
    /// ([`RoomView::start_first_page`]): its first page waits no longer.
    WatchWaited(u64),
    /// [`ANNOUNCED_WAIT`] passed in the opening with this tag.
    AnnouncedWaited(u64),
    /// What the server has since the last seen time, asked for in the opening
    /// with this tag while it counted that many unread messages.
    AnnouncedAnswered(u64, SeenCount, Res<Box<RoomSync>>),
    HistoryPage(
        HistoryCursor,
        PageTicket,
        Result<Vec<rocketchat::models::Message>, PageFailure>,
    ),
    /// The wait after a failed first page is over: it is asked again.
    FirstPageAgain(FailedFirstPage),
    MarkedRead(Res<()>),
    /// Escape with nothing else to close: the explicit "Mark as read" (the
    /// room and its threads).
    MarkAllRead,
    /// The unread bar's "Mark as read": the room without its threads.
    MarkRoomRead,
    /// The unread bar's "Jump to first unread".
    JumpToFirstUnread,
    /// Files dropped onto the window while this room is shown: to the room
    /// composer's upload dialog when it is on screen (not under a dialog of
    /// the thread's), else the open thread's composer, else the room composer.
    FilesDropped(Vec<std::path::PathBuf>),
    /// The message of a permalink was fetched.
    Focused(Res<Box<rocketchat::models::Message>>),
    /// Omnichannel callouts and dialogs (`crate::omnichannel::room`).
    Omni(crate::omnichannel::room::Msg),
}

/// Everything shown for one open room.
pub struct RoomView {
    pub rid: String,
    watch: Option<WatchGuard>,
    pub header: header::Header,
    pub timeline: timeline::Timeline,
    pub composer: composer::Composer,
    pub panel: panel::Panel,
    /// Omnichannel callouts, quick actions and dialogs (inert for other rooms).
    pub omni: crate::omnichannel::room::OmniRoom,
    marking_read: bool,
    /// A read mark was asked for while one was in flight: checked again
    /// when it ends.
    read_again: bool,
    /// The explicit "Mark as read" waits for the request in flight.
    read_all_again: bool,
    /// The unread bar's "Mark as read" (without threads) waits for the
    /// request in flight.
    read_room_again: bool,
    /// The room was opened and not marked read yet (it was not readable):
    /// marked once it is.
    read_on_show: bool,
    /// Shown on screen (focused window, its server active, the server view
    /// without a page or dialog over it); told by the app.
    on_screen: bool,
    /// On screen, and nothing of the room's own covers it ([`Self::covered`]).
    visible: bool,
    /// [`Self::readable`] at the last [`Self::set_visible`].
    was_readable: bool,
    /// Newest message from others (`ts` ms) the user has seen as read (last
    /// read mark, or history loaded after the read mark of `open`): the
    /// automatic read mark only runs for messages newer than that, so an
    /// unread mark made elsewhere is not undone.
    marked_upto: MarkedUpto,
    /// `marked_upto` and `read_on_show` before the read mark in flight:
    /// restored when it fails, so the mark is tried again.
    mark_undo: Option<(MarkedUpto, bool)>,
    /// `UiPrefs::mark_read_on_open` (refreshed by `set_visible`).
    mark_on_open: bool,
    /// What was in the room when an explicit "Mark as read" was asked for:
    /// nothing waits for the first unread message (and no unread bar shows)
    /// until `ls` changes or something newer comes.
    dismissed: Option<Dismissed>,
    /// The number of unread messages whose newest one is waited or asked for
    /// ([`Self::await_announced`]).
    announced: Option<SeenCount>,
    /// Timeline epoch at `open`: history loaded under it counts as seen by
    /// the open's read mark, a reload after a timeline reset does not.
    open_epoch: Option<(u64, u64)>,
    /// A `watch_room` call is in flight.
    watching: bool,
    /// Ends (its sender goes) once the watch asked last was answered.
    watch_answered: Option<watch::Receiver<()>>,
    /// The first history page waits for the room watch (read receipts on,
    /// [`page_waits_for_watch`]): started by `Watched`, by
    /// `WatchWaited` or by whatever else loads a page first.
    page_after_watch: bool,
    /// Tags this opening's `Watched` and `WatchWaited`: answers to an
    /// earlier opening of the same room do not start this one's page.
    open_tag: u64,
    /// An explicit "Mark as read" over saved rows (with the threads or not):
    /// sent once the server's page is there, forgotten when it fails.
    read_with_page: Option<bool>,
    /// The first page that was asked to reach down to the saved rows
    /// ([`Self::reach_saved`]), once.
    reached: Option<PageTicket>,
    /// Set after the first history page arrived.
    pub loaded: bool,
}

/// Why a history or thread page did not come.
#[derive(Debug, Clone)]
pub struct PageFailure {
    text: String,
    /// The server said that the room or thread is not for the user to read
    /// ([`rustket_core::timeline::page_refused`]).
    refused: bool,
}

impl PageFailure {
    fn new(e: &rocketchat::Error, text: String) -> Self {
        Self {
            text,
            refused: rustket_core::timeline::page_refused(e),
        }
    }
}

impl<T: Into<String>> From<T> for PageFailure {
    fn from(text: T) -> Self {
        Self {
            text: text.into(),
            refused: false,
        }
    }
}

/// Longest wait of the first history page for the room watch.
pub const WATCH_WAIT: Duration = Duration::from_secs(3);

/// How long a message the server counted may take to come before the room asks
/// for it ([`RoomView::await_announced`]).
const ANNOUNCED_WAIT: Duration = Duration::from_secs(3);

/// How many older pages the first one brings along at most, for a view
/// scrolled up in saved rows.
const REACH_PAGES: usize = 3;

/// A first page that failed over rows that are not trusted is asked again
/// after the backoff of the syncs (`again`): messages may be missing among
/// those rows, and nothing is read from them.
fn first_page_later<M: Send + 'static>(
    t: Option<&rustket_core::timeline::Timeline>,
    again: impl Fn(FailedFirstPage) -> M + Send + 'static,
) -> Task<M> {
    let Some(failed) = t.and_then(|t| t.failed_first_page()) else {
        return Task::none();
    };
    let wait = driver::backoff(failed.times);
    Task::perform(async move { tokio::time::sleep(wait).await }, move |()| {
        again(failed)
    })
}

/// Whether the first history page of `rid` waits for the room watch: with a
/// session, a room whose history is shown, and read receipts on. A
/// `messagesRead` event sent between the page and the watch would be lost
/// for good (`stream-notify-room` events exist only once the watch
/// settled); a sync per open would spend `chat.syncMessages`' rate limit.
pub fn page_waits_for_watch(has_session: bool, ws: &Workspace, rid: &str) -> bool {
    has_session && !preview_blocked(ws, rid) && ws.settings().read_receipts_enabled()
}

/// A room's unread state when an explicit "Mark as read" was asked for.
#[derive(Clone, Copy)]
struct Dismissed {
    /// The subscription's `ls` (ms), `unread` and `alert`.
    state: (Option<i64>, u64, bool),
    /// The time (ms) of the newest loaded message from someone else; with
    /// none loaded, of the room's last message.
    upto: Option<i64>,
}

impl Dismissed {
    fn now(ws: &Workspace, rid: &str) -> Option<Self> {
        let last = || {
            let room = ws.room(rid)?.room.as_ref()?;
            room.lm.map(|d| d.timestamp_millis())
        };
        Some(Self {
            state: Self::state(ws, rid)?,
            upto: newest_from_others(ws, rid).or_else(last),
        })
    }

    fn state(ws: &Workspace, rid: &str) -> Option<(Option<i64>, u64, bool)> {
        let sub = ws.subscription(rid)?;
        let ls = sub.ls.map(|d| d.timestamp_millis());
        Some((ls, sub.unread, sub.alert))
    }

    /// Nothing says that something came since.
    fn holds(&self, ws: &Workspace, rid: &str) -> bool {
        Self::state(ws, rid) == Some(self.state) && newest_from_others(ws, rid) <= self.upto
    }
}

impl RoomView {
    /// Opens `rid`: workspace timeline, room watch, first history page, read
    /// mark. With read receipts on the first page waits for the watch (at
    /// most [`WATCH_WAIT`], [`page_waits_for_watch`]).
    pub fn open(ctx: &mut UpdateCtx<'_>) -> (Self, Action<Message>) {
        let rid = ctx.rid.to_owned();
        ctx.workspace.open_room(&rid);
        let mut view = Self {
            rid: rid.clone(),
            watch: None,
            header: header::Header::new(&rid),
            timeline: timeline::Timeline::new(&rid),
            composer: composer::Composer::new(&rid),
            panel: panel::Panel::new(&rid),
            omni: crate::omnichannel::room::OmniRoom::new(&rid),
            marking_read: false,
            read_again: false,
            read_all_again: false,
            read_room_again: false,
            read_on_show: false,
            on_screen: false,
            visible: false,
            was_readable: false,
            marked_upto: MarkedUpto::default(),
            mark_undo: None,
            mark_on_open: ctx.prefs.mark_read_on_open,
            dismissed: None,
            announced: None,
            open_epoch: ctx.workspace.timeline(&rid).map(|t| t.epoch()),
            watching: false,
            watch_answered: None,
            page_after_watch: false,
            open_tag: {
                static TAGS: AtomicU64 = AtomicU64::new(0);
                TAGS.fetch_add(1, Ordering::Relaxed)
            },
            read_with_page: None,
            reached: None,
            loaded: false,
        };
        let watch = if ctx.session.is_some() {
            view.watch_task(ctx)
        } else {
            Task::none()
        };
        let mut action = view.start_first_page(ctx.session.is_some(), ctx);
        action.task = Task::batch([action.task, watch]);
        let composer = view.composer.on_open(ctx).map(Message::Composer);
        action.task = Task::batch([action.task, composer.task]);
        action.effects.extend(composer.effects);
        // Marked read once it is shown (`set_visible`) when there is
        // anything to clear; a preview has no subscription to mark.
        view.read_on_show = ctx.workspace.subscription(&rid).is_some_and(mark_clears);
        (view, action)
    }

    /// Forgets the timeline, keeps the drafts (room and thread), closes the
    /// panel and stops the typing indicators; the room watch ends when
    /// `self` is dropped. The returned task only carries the stop-typing
    /// calls (their results are not needed).
    pub fn close(mut self, ws: &mut Workspace, session: Option<&SessionHandle>) -> Task<Message> {
        self.composer.on_close(ws);
        self.composer.keep_edit(ws);
        let typing = self.composer.leave(session).map(Message::Composer);
        let panel = self.panel.leave(ws, session).map(Message::Panel);
        ws.close_room(&self.rid);
        // A previewed room (never joined) leaves no trace in the workspace.
        ws.forget_preview(&self.rid);
        Task::batch([typing, panel])
    }

    /// Stores the composers' texts as drafts now (the Drafts view lists
    /// them).
    pub fn store_drafts(&self, ws: &mut Workspace) {
        self.composer.on_close(ws);
        self.panel.store_draft(ws);
    }

    /// `text`, typed in the room or in thread `tmid`, was not carried out: it
    /// stands again in the composer there, in front of what was typed since.
    /// `false`: no such composer is open.
    pub fn give_back(&mut self, tmid: Option<&str>, text: &str, ws: &mut Workspace) -> bool {
        match tmid {
            None => {
                self.composer.give_back(text, ws);
                true
            }
            Some(tmid) => self.panel.give_back(tmid, text, ws),
        }
    }

    /// Shows the stored drafts in the open composers that hold no text (they
    /// came back from the disk after the room was opened).
    pub fn show_drafts(&mut self, ws: &Workspace) {
        self.composer.show_draft(ws);
        self.panel.show_draft(ws);
    }

    /// The room stays open but is no longer shown (another server became
    /// active): stop the typing indicator.
    pub fn hide(&mut self, session: Option<&SessionHandle>) -> Task<Message> {
        Task::batch([
            self.composer.leave(session).map(Message::Composer),
            self.panel.hide(session).map(Message::Panel),
        ])
    }

    /// Whether the room is shown as a preview (not joined).
    pub fn is_preview(&self, ws: &Workspace) -> bool {
        ws.subscription(&self.rid).is_none()
    }

    /// Whether the automatic read mark should run: the room is unread and a
    /// message from someone else newer than the last read mark arrived, or
    /// only the alert is set without unread threads, or (read receipts on)
    /// the alert comes with unread threads and a newer message from someone
    /// else arrived ([`room_read_due`]). An unread mark made elsewhere
    /// (unread > 0, no newer message) is kept, and so are unread threads:
    /// the automatic mark leaves them (and with them the alert).
    pub fn wants_auto_read(&self, ws: &Workspace) -> bool {
        let Some(sub) = ws.subscription(&self.rid) else {
            return false;
        };
        room_read_due(
            sub,
            ws.settings().read_receipts_enabled(),
            newest_from_others(ws, &self.rid),
            self.marked_upto.get(),
        )
    }

    /// Whether the user can see the newest messages: the room is shown,
    /// its timeline is at the bottom (not the frozen view while scrolled
    /// up), not under the E2E cover, not covered by an expanded thread and
    /// not waiting for its first page ([`Self::awaiting_first_page`]), for
    /// its first unread message to be seen
    /// ([`Self::awaiting_first_unread`]) nor for a message the server
    /// announced ([`Self::awaiting_announced`]). The automatic read mark only
    /// runs then (like the web's `attemptMarkAsRead`), and never while the
    /// offline cache is shown.
    pub fn readable(&self, ws: &Workspace) -> bool {
        self.timeline_shown(ws)
            && self.timeline.at_bottom()
            && !self.awaiting_first_page(ws)
            && !self.awaiting_first_unread(ws)
            && self.awaiting_announced(ws).is_none()
    }

    /// Everything loaded was seen, but its read mark waits or failed, and the
    /// server counted a message since that is still on its way
    /// ([`timeline::Timeline::announced`]): a mark sent now would read it. The
    /// number it counts.
    fn awaiting_announced(&self, ws: &Workspace) -> Option<SeenCount> {
        let dismissed = self.dismissed.is_some_and(|d| d.holds(ws, &self.rid));
        self.timeline
            .announced(ws)
            .filter(|_| !self.mark_on_open && !dismissed)
    }

    /// An announced message normally comes at once. One that does not
    /// ([`ANNOUNCED_WAIT`]) is asked for, once per number: it may have been
    /// deleted, and the room must not wait for ever.
    fn await_announced(&mut self, ws: &Workspace) -> Task<Message> {
        let count = self.awaiting_announced(ws);
        let before = std::mem::replace(&mut self.announced, count);
        if count.is_none() || count == before {
            return Task::none();
        }
        let tag = self.open_tag;
        Task::perform(tokio::time::sleep(ANNOUNCED_WAIT), move |()| {
            Message::AnnouncedWaited(tag)
        })
    }

    /// [`ANNOUNCED_WAIT`] is over: asks the server for its messages since the
    /// last seen time. It stores a message before it counts it, so the answer
    /// holds the announced one unless it is gone.
    fn ask_announced(&mut self, ctx: &UpdateCtx<'_>) -> Task<Message> {
        let count = self.awaiting_announced(ctx.workspace);
        let ls = ctx.workspace.subscription(&self.rid).and_then(|s| s.ls);
        let (Some(count), Some(ls)) = (count.filter(|c| self.announced == Some(*c)), ls) else {
            // It came, or a later one is waited for.
            return Task::none();
        };
        let (tag, rid) = (self.open_tag, self.rid.clone());
        ctx.rest_task(
            move |rest| async move { rustket_core::sync::sync_room(&rest, &rid, ls).await },
            move |r| Message::AnnouncedAnswered(tag, count, r.map(Box::new)),
        )
    }

    /// The server's answer: with the message, its row waits to be seen like
    /// any other; with nothing to show the room is marked. After a failure the
    /// next change asks again.
    fn announced_answered(
        &mut self,
        count: SeenCount,
        answer: Res<Box<RoomSync>>,
        ctx: &mut UpdateCtx<'_>,
    ) -> Task<Message> {
        if self.announced == Some(count) {
            self.announced = None;
        }
        match answer {
            Ok(sync) => ctx.workspace.apply_room_sync(*sync),
            Err(e) => {
                tracing::debug!(rid = %self.rid, error = %e, "announced message not fetched");
                return Task::none();
            }
        }
        if self.awaiting_announced(ctx.workspace) != Some(count) {
            return Task::none();
        }
        self.timeline.nothing_announced(count);
        if self.wants_auto_read(ctx.workspace) {
            self.mark_read(ctx)
        } else {
            Task::none()
        }
    }

    /// The first history page is not loaded (on its way, or it failed), so
    /// nothing of the room was on screen, or only rows that are not trusted:
    /// no automatic mark. With `UiPrefs::mark_read_on_open` only such rows
    /// make it wait. [`Self::awaiting_first_unread`] says so
    /// only of a room with a last seen time.
    fn awaiting_first_page(&self, ws: &Workspace) -> bool {
        ws.timeline(&self.rid)
            .is_some_and(|t| !t.pagination.loaded && (!self.mark_on_open || t.has_seeded()))
    }

    /// An explicit "Mark as read" waits for the server's page while saved rows
    /// stand in its place: nobody saw what the mark would cover. Without a
    /// connection there is nothing to wait for, and nothing is sent.
    fn read_waits(&mut self, ws: &Workspace, threads: bool) -> bool {
        let Some(t) = ws.timeline(&self.rid) else {
            return false;
        };
        if !t.shows_cached() || t.pagination.loaded {
            return false;
        }
        if timeline::list::over_saved_rows(ws, t) {
            self.read_with_page = Some(threads || self.read_with_page == Some(true));
        }
        true
    }

    /// The first page has come while the user reads up in the saved rows, and
    /// it does not reach down to them all: older pages first (at most
    /// [`REACH_PAGES`]), so that what is read does not go with it.
    fn reach_saved(
        &mut self,
        cursor: &HistoryCursor,
        ticket: PageTicket,
        page: &[rocketchat::models::Message],
        ctx: &UpdateCtx<'_>,
    ) -> Option<Task<Message>> {
        let t = ctx.workspace.timeline(&self.rid)?;
        let to = t.oldest_seeded().filter(|_| t.shows_cached())?;
        let below = move |page: &[rocketchat::models::Message]| {
            let times = page.iter().filter_map(|m| m.ts);
            times.map(|ts| ts.timestamp_millis()).min() <= Some(to)
        };
        if self.timeline.at_bottom()
            || t.pagination.loaded
            || !t.is_outstanding(ticket)
            || self.reached == Some(ticket)
            || cursor.is_done()
            || (!page.is_empty() && below(page))
        {
            return None;
        }
        let rest = ctx.rest()?;
        self.reached = Some(ticket);
        let (mut cursor, mut all) = (cursor.clone(), page.to_vec());
        Some(Task::perform(
            async move {
                for _ in 0..REACH_PAGES {
                    let mut next = cursor.clone();
                    let Ok(older) = next.next_page(&rest).await else {
                        break;
                    };
                    cursor = next;
                    all.extend(older);
                    if cursor.is_done() || (!all.is_empty() && below(&all)) {
                        break;
                    }
                }
                (cursor, all)
            },
            move |(c, all)| Message::HistoryPage(c, ticket, Ok(all)),
        ))
    }

    /// The room's timeline is on screen and not covered (see
    /// [`Self::readable`]).
    fn timeline_shown(&self, ws: &Workspace) -> bool {
        self.visible
            && !ws.from_cache()
            && !self.is_preview(ws)
            && !self.panel.expanded()
            && crate::e2e::room::body_state(ws, &self.rid).is_none()
    }

    /// Rocket.Chat's rule (unless `UiPrefs::mark_read_on_open`): the room
    /// is unread (`unread`, or only `alert` where the server counts
    /// mentions only) and the first unread message
    /// ([`timeline::Timeline::first_unread`]) has not been on screen yet, or unread
    /// messages are older than the loaded history. The automatic read mark
    /// waits and the unread bar shows; the explicit "Mark as read" (the
    /// bar, Esc) does not wait. An alert from unread threads alone is
    /// never marked automatically without read receipts
    /// ([`Self::wants_auto_read`]): no wait then; with receipts on it
    /// waits like any alert.
    pub fn awaiting_first_unread(&self, ws: &Workspace) -> bool {
        let Some(sub) = ws.subscription(&self.rid) else {
            return false;
        };
        let thread_alert_waits = ws.settings().read_receipts_enabled();
        if self.mark_on_open
            || (sub.unread == 0
                && (!sub.alert || (sub.has_unread_threads() && !thread_alert_waits)))
            || self.dismissed.is_some_and(|d| d.holds(ws, &self.rid))
        {
            return false;
        }
        if timeline::unread_not_loaded(ws, &self.rid) {
            return true;
        }
        self.timeline
            .first_unread(ws)
            .is_some_and(|m| !self.timeline.unread_in_view(&m.id))
    }

    /// The room is on screen and its first unread message was seen
    /// ([`Self::readable`] but for the bottom): a message that goes out by
    /// itself may read it (`rustket_core::unseen`).
    pub fn seen(&self, ws: &Workspace) -> bool {
        self.timeline_shown(ws)
            && !self.awaiting_first_page(ws)
            && !self.awaiting_first_unread(ws)
            && self.awaiting_announced(ws).is_none()
    }

    /// The first unread message in view while the timeline is shown: it counts
    /// as seen, and what is there after it
    /// ([`timeline::Timeline::count_seen`]). Not while rows are shown that the
    /// first page replaces: messages may be missing between them.
    fn note_first_unread_seen(&mut self, ws: &Workspace) {
        let replaced = ws.timeline(&self.rid).is_some_and(|t| t.has_seeded());
        if replaced || !self.timeline_shown(ws) {
            return;
        }
        let first = self.timeline.first_unread(ws);
        if first.is_some_and(|m| self.timeline.unread_in_view(&m.id)) {
            self.timeline.count_seen(ws);
        }
    }

    /// A dialog, the viewer or a page of the room itself is over the timeline
    /// and the panel: nothing in them is seen.
    fn covered(&self, ctx: &UpdateCtx<'_>) -> bool {
        use crate::e2e::outgoing::{Mode, mode};
        let ws = &*ctx.workspace;
        // Of a composer that is drawn: one that a notice stands in for shows
        // no dialog.
        let dialog = |open: bool| {
            open && rustket_core::permissions::can_post(ws, &self.rid)
                && !matches!(mode(ws, &self.rid), Mode::Blocked)
        };
        self.timeline.has_overlay()
            || self.panel.has_overlay()
            || self.omni.has_overlay()
            || self.header.has_overlay()
            || dialog(self.panel.thread_dialog_shown(ws))
            || dialog(
                (self.composer.is_upload_dialog_open() || self.composer.is_confirm_open())
                    && self.omni.draws_composer(ctx),
            )
    }

    /// What the app told last ([`Self::set_visible`]).
    #[cfg(test)]
    pub(crate) fn is_on_screen(&self) -> bool {
        self.on_screen
    }

    /// Shown on screen (see [`Self::set_visible`]).
    pub fn is_visible(&self) -> bool {
        self.visible
    }

    /// The app tells the room whether it is on screen (after every update);
    /// under a cover of its own ([`Self::covered`]) it is not visible.
    /// Becoming readable catches up on the read mark of the room (opened
    /// while hidden, or messages arrived meanwhile); becoming visible on
    /// the one of the open thread.
    pub fn set_visible(&mut self, visible: bool, ctx: &mut UpdateCtx<'_>) -> Task<Message> {
        self.on_screen = visible;
        self.timeline.stop_looking();
        self.panel.stop_looking();
        let visible = visible && !self.covered(ctx);
        let was_visible = std::mem::replace(&mut self.visible, visible);
        self.panel.set_visible(visible);
        self.mark_on_open = ctx.prefs.mark_read_on_open;
        self.note_first_unread_seen(ctx.workspace);
        let readable = self.readable(ctx.workspace);
        let was_readable = std::mem::replace(&mut self.was_readable, readable);
        let mut tasks = Vec::new();
        if visible && !was_visible {
            tasks.push(self.mark_thread_read(ctx));
        }
        if readable && !was_readable && (self.read_on_show || self.wants_auto_read(ctx.workspace)) {
            tasks.push(self.mark_read(ctx));
        }
        Task::batch(tasks)
    }

    /// Opens panel `kind` and releases the body it replaces (a thread keeps
    /// its draft and stops typing).
    fn open_panel(&mut self, kind: panel::Kind, ctx: &mut UpdateCtx<'_>) -> Task<Message> {
        self.panel.open(kind);
        self.panel
            .retire(ctx.workspace, ctx.session)
            .map(Message::Panel)
    }

    /// Shows message `mid` (e.g. a permalink `?msg=`): fetched first unless
    /// it is loaded, then its thread or its place in the timeline.
    pub fn focus_message(&mut self, mid: &str, ctx: &mut UpdateCtx<'_>) -> Action<Message> {
        if let Some(m) = ctx
            .workspace
            .timeline(&self.rid)
            .and_then(|t| t.get(mid))
            .map(|i| i.message.clone())
        {
            let a = self.show_message(m, ctx);
            return self.handle_effects(a, ctx);
        }
        let mid = mid.to_owned();
        Action::task(ctx.rest_task(
            move |rest| async move { rest.get_message(&mid).await.map(Box::new) },
            Message::Focused,
        ))
    }

    /// Shows the first message of thread `tmid` in the timeline (a starred
    /// thread opened from Favorites): from the thread index's copy, else as
    /// a permalink (the timeline's copy, else fetched).
    pub fn show_thread_head(&mut self, tmid: &str, ctx: &mut UpdateCtx<'_>) -> Action<Message> {
        let copy = ctx
            .workspace
            .thread_index()
            .parent(tmid)
            .filter(|p| p.rid == self.rid && p.tmid.is_none() && p.ts.is_some())
            .cloned();
        match copy {
            Some(m) => self.show(m, ctx),
            None => self.focus_message(tmid, ctx),
        }
    }

    fn show_message(
        &mut self,
        m: rocketchat::models::Message,
        ctx: &mut UpdateCtx<'_>,
    ) -> Action<Message> {
        if m.rid != self.rid {
            return Action::none();
        }
        match m.tmid.clone() {
            Some(tmid) => {
                let kind = panel::Kind::Thread(tmid.clone());
                let task = if self.panel.kind() != Some(&kind) {
                    self.open_panel(kind, ctx)
                } else {
                    Task::none()
                };
                // The open thread scrolls to it now, a new one once loaded.
                let reveal = self
                    .panel
                    .focus_thread_reply(&m.id, ctx)
                    .map(Message::Panel);
                Action::task(Task::batch([task, reveal]))
            }
            None => self
                .timeline
                .jump_to(&m.id, m.ts, ctx)
                .map(Message::Timeline),
        }
    }

    /// Asks the composer to do something (forwarded quotes, reveal …), as
    /// a room component would with `Effect::Compose`.
    pub fn compose(&mut self, intent: ComposeIntent, ctx: &mut UpdateCtx<'_>) -> Action<Message> {
        self.handle_effects(Action::effect(Effect::Compose(intent)), ctx)
    }

    /// Shows message `m` of this room (its thread for a reply, else its
    /// place in the timeline) from a local copy, without fetching it.
    pub fn show(
        &mut self,
        m: rocketchat::models::Message,
        ctx: &mut UpdateCtx<'_>,
    ) -> Action<Message> {
        self.handle_effects(Action::effect(Effect::ShowMessage(Box::new(m))), ctx)
    }

    /// Effects other components raised for this room (e.g. a message body
    /// shown outside the room): the room's own ones run here, the rest are
    /// returned.
    pub fn run_effects(
        &mut self,
        effects: Vec<Effect>,
        ctx: &mut UpdateCtx<'_>,
    ) -> Action<Message> {
        self.handle_effects(Action::effects(effects), ctx)
    }

    /// The room timeline is selecting messages (Esc clears the selection).
    pub fn picking(&self) -> bool {
        self.timeline.picking()
    }

    /// Marks the open thread read when it is at the bottom (the app calls it
    /// while the window is focused and this room is shown).
    pub fn mark_thread_read(&mut self, ctx: &UpdateCtx<'_>) -> Task<Message> {
        self.panel.mark_thread_read(ctx).map(Message::Panel)
    }

    pub fn has_watch(&self) -> bool {
        self.watch.is_some()
    }

    /// Before a resync: asks the room watch if it is missing.
    pub fn ensure_watch(&mut self, ctx: &mut UpdateCtx<'_>) -> Action<Message> {
        if self.watch.is_none() && !self.watching && ctx.session.is_some() {
            Action::task(self.watch_task(ctx))
        } else {
            Action::none()
        }
    }

    /// While the room watch is asked: ends with its answer.
    pub fn watch_pending(&self) -> Option<watch::Receiver<()>> {
        self.watch_answered.clone().filter(|_| self.watching)
    }

    /// After a (re)connect or resync: re-subscribe the room watch if it is
    /// missing and reload the history when the first page never arrived or
    /// failed (a first page waiting for the watch starts now).
    pub fn on_reconnect(&mut self, ctx: &mut UpdateCtx<'_>) -> Action<Message> {
        let mut tasks = Vec::new();
        if self.watch.is_none() && !self.watching {
            tasks.push(self.watch_task(ctx));
        }
        let needs_history = !preview_blocked(ctx.workspace, &self.rid)
            && ctx
                .workspace
                .timeline(&self.rid)
                .is_none_or(|t| !t.pagination.loaded || t.pagination.error.is_some());
        if ctx.workspace.timeline(&self.rid).is_none() {
            ctx.workspace.open_room(&self.rid);
        }
        if needs_history {
            tasks.push(self.load_older(ctx).task);
        }
        tasks.push(self.panel.on_reconnect(ctx).map(Message::Panel));
        Action::task(Task::batch(tasks))
    }

    /// The room's history was replaced (`MessagesImported`): reload it.
    pub fn reload(&mut self, ctx: &mut UpdateCtx<'_>) -> Action<Message> {
        if ctx.workspace.timeline(&self.rid).is_none() {
            ctx.workspace.open_room(&self.rid);
        }
        self.load_older(ctx)
    }

    fn watch_task(&mut self, ctx: &UpdateCtx<'_>) -> Task<Message> {
        self.watching = true;
        let (answering, answered) = watch::channel(());
        self.watch_answered = Some(answered);
        let rid = self.rid.clone();
        let tag = self.open_tag;
        ctx.session_task(
            move |s| async move {
                let result = s.session().watch_room(&rid).await;
                drop(answering);
                result
            },
            move |r| Message::Watched(tag, r.map(|w| WatchGuard(Arc::new(w)))),
        )
    }

    /// The first history page at `open`: none for a channel the server does
    /// not let non-members read, after the room watch (at most
    /// [`WATCH_WAIT`]) when [`page_waits_for_watch`], else at once.
    fn start_first_page(&mut self, has_session: bool, ctx: &mut UpdateCtx<'_>) -> Action<Message> {
        if preview_blocked(ctx.workspace, &self.rid) {
            Action::none()
        } else if page_waits_for_watch(has_session, ctx.workspace, &self.rid) {
            let tag = self.open_tag;
            self.page_after_watch = true;
            self.timeline.set_first_page_waits(true);
            Action::task(Task::perform(tokio::time::sleep(WATCH_WAIT), move |_| {
                Message::WatchWaited(tag)
            }))
        } else {
            self.load_older(ctx)
        }
    }

    /// The first page that waited for the room watch, once.
    fn start_waiting_page(&mut self, ctx: &mut UpdateCtx<'_>) -> Action<Message> {
        if std::mem::take(&mut self.page_after_watch) {
            self.load_older(ctx)
        } else {
            Action::none()
        }
    }

    /// Requests the next older history page; the first one no longer waits
    /// for the room watch.
    fn load_older(&mut self, ctx: &mut UpdateCtx<'_>) -> Action<Message> {
        self.page_after_watch = false;
        self.timeline.set_first_page_waits(false);
        let Some((cursor, ticket)) = ctx.workspace.begin_load_older_ticket(&self.rid) else {
            return Action::none();
        };
        let Some(rest) = ctx.rest() else {
            ctx.workspace.finish_load_older_ticket(
                &self.rid,
                ticket,
                cursor,
                Err("not connected".into()),
            );
            return Action::none();
        };
        Action::task(Task::perform(
            async move {
                let mut c = cursor;
                let r = c.next_page(&rest).await;
                let r = r.map_err(|e| PageFailure::new(&e, e.to_string()));
                (c, r)
            },
            move |(c, r)| Message::HistoryPage(c, ticket, r),
        ))
    }

    /// The automatic `subscriptions.read` (unread threads stay): only while
    /// the room is [`readable`](Self::readable), one request at a time; one
    /// asked for while a request is in flight is checked again when it ends.
    pub fn mark_read(&mut self, ctx: &mut UpdateCtx<'_>) -> Task<Message> {
        if !self.readable(ctx.workspace) {
            return Task::none();
        }
        if self.marking_read {
            self.read_again = true;
            return Task::none();
        }
        self.send_read(ctx, false)
    }

    /// The explicit "Mark as read": the room and its unread threads, also
    /// while the room is not readable.
    pub fn mark_all_read(&mut self, ctx: &mut UpdateCtx<'_>) -> Task<Message> {
        if self.is_preview(ctx.workspace) {
            return Task::none();
        }
        if self.read_waits(ctx.workspace, true) {
            return Task::none();
        }
        self.dismiss_unread(ctx.workspace);
        if self.marking_read {
            self.read_all_again = true;
            return Task::none();
        }
        self.send_read(ctx, true)
    }

    /// The unread bar's "Mark as read": the room without its threads (like
    /// Rocket.Chat's indicator), also while the room is not readable.
    pub fn mark_room_read(&mut self, ctx: &mut UpdateCtx<'_>) -> Task<Message> {
        if self.is_preview(ctx.workspace) {
            return Task::none();
        }
        if self.read_waits(ctx.workspace, false) {
            return Task::none();
        }
        self.dismiss_unread(ctx.workspace);
        if self.marking_read {
            self.read_room_again = true;
            return Task::none();
        }
        self.send_read(ctx, false)
    }

    /// Asked for: nothing waits for the first unread message any more, the
    /// unread bar goes away (also when the mark fails; the automatic mark
    /// then tries again, unless something newer came: it would reach over
    /// messages nobody saw).
    fn dismiss_unread(&mut self, ws: &Workspace) {
        self.dismissed = Dismissed::now(ws, &self.rid);
    }

    fn send_read(&mut self, ctx: &mut UpdateCtx<'_>, read_threads: bool) -> Task<Message> {
        self.marking_read = true;
        self.mark_undo = Some((self.marked_upto, self.read_on_show));
        self.read_on_show = false;
        self.marked_upto
            .sent(newest_from_others(ctx.workspace, &self.rid));
        let before = ctx.workspace.reading_here(&self.rid);
        let rid = self.rid.clone();
        ctx.rest_task(
            move |rest| async move {
                rustket_core::unseen::over(before).await;
                rest.subscriptions_read_with(&rid, read_threads).await
            },
            Message::MarkedRead,
        )
    }

    pub fn update(&mut self, msg: Message, ctx: &mut UpdateCtx<'_>) -> Action<Message> {
        let action = match msg {
            Message::Header(m) => {
                // Menu entries open (or keep) their panel instead of toggling it.
                self.header.set_panel(self.panel.kind().cloned());
                self.header.update(m, ctx).map(Message::Header)
            }
            Message::Timeline(m) => self.timeline.update(m, ctx).map(Message::Timeline),
            Message::Composer(m) => self.composer.update(m, ctx).map(Message::Composer),
            Message::Panel(m) => self.panel.update(m, ctx).map(Message::Panel),
            Message::Omni(m) => self.omni.update(m, ctx).map(Message::Omni),
            // An earlier opening's watch (dropped with its answer).
            Message::Watched(tag, _) if tag != self.open_tag => Action::none(),
            // Settled either way: a page that waited for it starts.
            Message::Watched(_, result) => {
                self.watching = false;
                match result {
                    Ok(guard) => self.watch = Some(guard),
                    Err(e) => tracing::warn!(rid = %self.rid, error = %e, "room watch failed"),
                }
                self.start_waiting_page(ctx)
            }
            Message::WatchWaited(tag) if tag == self.open_tag => self.start_waiting_page(ctx),
            Message::AnnouncedWaited(tag) if tag == self.open_tag => {
                Action::task(self.ask_announced(ctx))
            }
            Message::AnnouncedAnswered(tag, count, answer) if tag == self.open_tag => {
                Action::task(self.announced_answered(count, answer, ctx))
            }
            Message::AnnouncedWaited(_) | Message::AnnouncedAnswered(..) => Action::none(),
            Message::WatchWaited(_) => Action::none(),
            Message::HistoryPage(cursor, ticket, result) => {
                if let Err(e) = &result {
                    tracing::warn!(rid = %self.rid, error = %e.text, "history page failed");
                }
                if let Ok(page) = &result
                    && let Some(task) = self.reach_saved(&cursor, ticket, page, ctx)
                {
                    return Action::task(task);
                }
                let ok = result.is_ok();
                let refused = result.as_ref().is_err_and(|e| e.refused);
                self.loaded = true;
                // A page for an earlier timeline (reset, reopened) is dropped.
                let applied = ctx.workspace.finish_load_older_ticket(
                    &self.rid,
                    ticket,
                    cursor,
                    result.map_err(|e| e.text),
                );
                let t = ctx.workspace.timeline(&self.rid);
                if applied && refused && t.is_some_and(|t| !t.pagination.loaded) {
                    ctx.workspace.refuse_page(&self.rid, None, false);
                }
                // The history of `open` counts as seen once the open's read
                // mark was sent (or nothing was unread, until the server says
                // otherwise: `MarkedUpto::follow`). A reload after a
                // timeline reset may bring messages nobody has read yet: the
                // automatic mark checks them (`App` on the timeline change,
                // `set_visible` once shown).
                if !self.read_on_show
                    && self.open_epoch.is_some()
                    && ctx.workspace.timeline(&self.rid).map(|t| t.epoch()) == self.open_epoch
                    && let Some(sub) = ctx.workspace.subscription(&self.rid)
                {
                    let newest = newest_from_others(ctx.workspace, &self.rid);
                    // Read when opened but unread now (messages arrived
                    // before the page) and no mark in flight: only what
                    // the server counts as seen (`ls`) is seen.
                    let receipts = ctx.workspace.settings().read_receipts_enabled();
                    let ls = sub.ls.map(|d| d.timestamp_millis());
                    self.marked_upto
                        .loaded(newest, ls, unseen(sub, receipts), self.marking_read);
                }
                // A page of hidden thread replies only: fetch the next one.
                let empty_page = ctx.workspace.timeline(&self.rid).is_some_and(|t| {
                    t.pagination.last_page_added == 0 && t.pagination.has_more_before
                });
                let read = self.read_with_page.take_if(|_| {
                    let t = ctx.workspace.timeline(&self.rid);
                    !ok || t.is_none_or(|t| t.pagination.loaded)
                });
                let read = match read.filter(|_| ok) {
                    Some(true) => self.mark_all_read(ctx),
                    Some(false) => self.mark_room_read(ctx),
                    None => Task::none(),
                };
                let mut next = if ok && empty_page {
                    self.load_older(ctx)
                } else {
                    Action::task(first_page_later(
                        ctx.workspace.timeline(&self.rid),
                        Message::FirstPageAgain,
                    ))
                };
                next.task = Task::batch([read, next.task]);
                next
            }
            // Without a connection the next one asks (`on_reconnect`).
            Message::FirstPageAgain(failed) => {
                let t = ctx.workspace.timeline(&self.rid);
                if t.and_then(|t| t.failed_first_page()) == Some(failed)
                    && *ctx.workspace.connection() == ConnectionState::Connected
                {
                    self.load_older(ctx)
                } else {
                    Action::none()
                }
            }
            Message::MarkedRead(r) => {
                self.marking_read = false;
                let undo = self.mark_undo.take();
                if let Err(e) = r {
                    tracing::debug!(rid = %self.rid, error = %e, "subscriptions.read failed");
                    ctx.workspace.reading_failed(&self.rid);
                    // Not marked: the next readable transition or subscription
                    // change tries again (not right away, the network may be
                    // down).
                    if let Some((upto, on_show)) = undo {
                        self.marked_upto = upto;
                        self.read_on_show |= on_show;
                    }
                    if !self.read_all_again && !self.read_room_again {
                        self.read_again = false;
                        return Action::none();
                    }
                }
                let room_again = std::mem::take(&mut self.read_room_again);
                if std::mem::take(&mut self.read_all_again) {
                    self.read_again = false;
                    return Action::task(self.send_read(ctx, true));
                }
                if room_again {
                    self.read_again = false;
                    return Action::task(self.send_read(ctx, false));
                }
                // A message that arrived meanwhile may have been counted after
                // the read mark (gated like any automatic mark).
                if std::mem::take(&mut self.read_again) && self.wants_auto_read(ctx.workspace) {
                    return Action::task(self.mark_read(ctx));
                }
                Action::none()
            }
            Message::MarkAllRead => Action::task(self.mark_all_read(ctx)),
            Message::MarkRoomRead => Action::task(self.mark_room_read(ctx)),
            Message::JumpToFirstUnread => self
                .timeline
                .jump_to_first_unread(ctx)
                .map(Message::Timeline),
            Message::FilesDropped(paths) => {
                // The room composer's upload dialog on screen takes the drop (it
                // joins the queue the user sees); else the open thread.
                let to_thread = if self.composer.is_upload_dialog_open()
                    && !self.panel.thread_dialog_shown(ctx.workspace)
                {
                    None
                } else {
                    self.panel.thread_files_dropped(&paths, ctx)
                };
                match to_thread {
                    Some(a) => a.map(Message::Panel),
                    None => self
                        .composer
                        .update(composer::Message::FilesDropped(paths), ctx)
                        .map(Message::Composer),
                }
            }
            Message::Focused(r) => match r {
                Ok(m) => self.show_message(*m, ctx),
                // Too large to load: what a jump that finds nothing says.
                Err(e) if matches!(e.error(), rocketchat::Error::Refused) => {
                    Action::effect(Effect::Toast(
                        BannerKind::Info,
                        t!("room_timeline.jump_not_loaded").into_owned(),
                        String::new(),
                    ))
                }
                Err(e) => Action::effect(Effect::Toast(
                    BannerKind::Warning,
                    e.user_text(),
                    String::new(),
                )),
            },
        };
        self.handle_effects(action, ctx)
    }

    /// Effects that concern the room itself are handled here; the rest bubble up.
    fn handle_effects(
        &mut self,
        action: Action<Message>,
        ctx: &mut UpdateCtx<'_>,
    ) -> Action<Message> {
        let mut tasks = vec![action.task];
        let mut up = Vec::new();
        for e in action.effects {
            match e {
                Effect::LoadOlder => tasks.push(self.load_older(ctx).task),
                Effect::MarkRead => tasks.push(self.mark_read(ctx)),
                Effect::MarkAllRead => tasks.push(self.mark_all_read(ctx)),
                // The open thread stays open (its summary was clicked again);
                // only header buttons toggle panels.
                Effect::OpenPanel(panel::Kind::Thread(t))
                    if self.panel.kind() == Some(&panel::Kind::Thread(t.clone())) => {}
                Effect::OpenPanel(kind) => tasks.push(self.open_panel(kind, ctx)),
                Effect::ShowMessage(m) => {
                    // Its effects (e.g. `LoadOlder` to reach older history)
                    // concern this room too.
                    let a = self.show_message(*m, ctx);
                    let a = self.handle_effects(a, ctx);
                    tasks.push(a.task);
                    up.extend(a.effects);
                }
                Effect::Compose(intent) => {
                    if let ComposeIntent::ReplyInThread(tmid) = &intent {
                        // The thread view owns the reply composer (focused
                        // when the thread opens).
                        let kind = panel::Kind::Thread(tmid.clone());
                        if self.panel.kind() == Some(&kind) {
                            tasks.push(self.panel.focus_thread_composer().map(Message::Panel));
                        } else {
                            tasks.push(self.open_panel(kind, ctx));
                        }
                        continue;
                    }
                    let a = self.composer.intent(intent, ctx).map(Message::Composer);
                    tasks.push(a.task);
                    // Effects of the composer itself (no recursion into intents).
                    up.extend(
                        a.effects
                            .into_iter()
                            .filter(|e| !matches!(e, Effect::Compose(_))),
                    );
                }
                Effect::Omni(r) => {
                    let a = self.omni.request(r, ctx).map(Message::Omni);
                    let a = self.handle_effects(a, ctx);
                    tasks.push(a.task);
                    up.extend(a.effects);
                }
                Effect::ClosePanel => {
                    self.panel.close();
                    tasks.push(
                        self.panel
                            .retire(ctx.workspace, ctx.session)
                            .map(Message::Panel),
                    );
                }
                other => up.push(other),
            }
        }
        Action {
            task: Task::batch(tasks),
            effects: up,
        }
    }

    /// Up to where (ms) the room and its open thread were marked read.
    #[cfg(test)]
    pub(crate) fn marked(&self) -> (Option<i64>, Option<i64>) {
        (self.marked_upto.get(), self.panel.thread_marked())
    }

    /// What the read marks of the room and its open thread are decided by.
    #[cfg(test)]
    pub(crate) fn read_state(&self, ws: &Workspace) -> String {
        format!(
            "due {} readable {} announced {:?} visible {} {} thread {:?}",
            self.wants_auto_read(ws),
            self.was_readable,
            self.announced,
            self.visible,
            self.timeline.read_state(),
            self.panel.read_state(ws),
        )
    }

    /// Between two events of a lot: the read marks as after a single event
    /// ([`Self::set_visible`], [`Self::on_changes`]), as the next one may take
    /// back what they are decided by.
    pub fn after_event(&mut self, ctx: &mut UpdateCtx<'_>) -> Task<Message> {
        let mut tasks = vec![self.set_visible(self.on_screen, ctx)];
        let changes = ctx.workspace.pending_changes();
        let changed = changes.rooms.contains(&self.rid);
        let messages = changes.timelines.contains(&self.rid);
        if messages {
            self.timeline.follow_rows(ctx.workspace, &self.rid);
        }
        let thread = self.panel.thread_tmid();
        let replies = thread.is_some_and(|t| changes.threads.contains(t));
        self.follow_server(changed, ctx.workspace);
        if (changed || messages) && self.wants_auto_read(ctx.workspace) {
            tasks.push(self.mark_read(ctx));
        }
        if changed || (replies && ctx.workspace.settings().read_receipts_enabled()) {
            tasks.push(self.mark_thread_read(ctx));
        }
        Task::batch(tasks)
    }

    /// What the server says is read here. `changed`: the room or its
    /// subscription did.
    fn follow_server(&mut self, changed: bool, ws: &mut Workspace) {
        ws.note_newer(&self.rid);
        self.timeline.follow_last_seen(ws);
        if !changed {
            return;
        }
        // The server says the room is read: everything up to `ls` was seen.
        // With read receipts on an alert held by unread threads stays after
        // a read (`room_read_due`), so `ls` counts then too.
        let receipts = ws.settings().read_receipts_enabled();
        if let Some(sub) = ws.subscription(&self.rid) {
            let read = sub.unread == 0 && (!sub.alert || (receipts && sub.has_unread_threads()));
            let ls = sub.ls.map(|d| d.timestamp_millis());
            self.marked_upto
                .follow(ls, read, unseen(sub, receipts), || {
                    counted_since(ws, &self.rid, ls)
                });
        }
        // While nobody looks at the room, the unread divider follows the
        // server's `ls` (like the web's `updateSubscription`): back in the
        // room it sits above what arrived meanwhile.
        if !self.visible
            && ws
                .subscription(&self.rid)
                .is_some_and(|s| s.unread > 0 || s.alert)
        {
            let (_, seen) = self.timeline.counted_seen(ws);
            ws.refresh_unread_since_past(&self.rid, seen);
        }
    }

    /// Called after workspace changes were applied (realtime events, syncs).
    pub fn on_changes(&mut self, changes: &Changes, ctx: &mut UpdateCtx<'_>) -> Action<Message> {
        self.follow_server(changes.rooms.contains(&self.rid), ctx.workspace);
        // Joined after a preview the server refused to show: load the history
        // (not a first page that waits for the room watch).
        let history = if changes.rooms.contains(&self.rid)
            && !self.page_after_watch
            && !preview_blocked(ctx.workspace, &self.rid)
            && ctx.workspace.timeline(&self.rid).is_some_and(|t| {
                !t.pagination.loaded && !t.pagination.loading_before && t.pagination.error.is_none()
            }) {
            self.load_older(ctx).task
        } else {
            Task::none()
        };
        let actions = [
            self.header.on_changes(changes, ctx).map(Message::Header),
            self.timeline
                .on_changes(changes, ctx)
                .map(Message::Timeline),
            self.composer
                .on_changes(changes, ctx)
                .map(Message::Composer),
            self.panel.on_changes(changes, ctx).map(Message::Panel),
            self.omni.on_changes(changes, ctx).map(Message::Omni),
        ];
        let mut merged = Action::none();
        let mut tasks = vec![history, self.await_announced(ctx.workspace)];
        // The first page failed before the saved rows came.
        if self.timeline.saved_rows_came() {
            tasks.push(first_page_later(
                ctx.workspace.timeline(&self.rid),
                Message::FirstPageAgain,
            ));
        }
        for a in actions {
            tasks.push(a.task);
            merged.effects.extend(a.effects);
        }
        merged.task = Task::batch(tasks);
        self.handle_effects(merged, ctx)
    }

    pub fn subscription(&self) -> Subscription<Message> {
        Subscription::batch([
            self.header.subscription().map(Message::Header),
            self.timeline.subscription().map(Message::Timeline),
            self.composer.subscription().map(Message::Composer),
            self.panel.subscription().map(Message::Panel),
        ])
    }

    /// The unread bar while the room waits for its first unread message
    /// ([`Self::awaiting_first_unread`]) above the view, with the unread
    /// count when it is known: the subscription's `unread` where the
    /// server counts every message (`Unread_Count*`, by default DMs and
    /// omnichannel only), else the loaded unread messages once all are
    /// loaded (`unread` then counts mentions). No bar while the first page
    /// loads or waits for the room watch, nor when every unread message
    /// arrived below the frozen view ("jump to latest" counts those), like
    /// Rocket.Chat's indicator.
    pub fn unread_bar_count(&self, ws: &Workspace) -> Option<Option<u64>> {
        if !self.awaiting_first_unread(ws) {
            return None;
        }
        let sub = ws.subscription(&self.rid)?;
        let tl = ws.timeline(&self.rid)?;
        // The bar over saved rows from before the connection stays.
        let from_before = tl.shows_cached() && !tl.seeded_connected();
        if (tl.pagination.loading_before || self.page_after_watch)
            && !tl.pagination.loaded
            && !from_before
        {
            return None;
        }
        // Nor between two tries of a page that saved rows stand in for.
        if tl.seeded_connected() {
            return None;
        }
        let not_loaded = timeline::unread_not_loaded(ws, &self.rid);
        if !not_loaded
            && self
                .timeline
                .first_unread(ws)
                .is_some_and(|m| self.timeline.below_view(ws, &m.id))
        {
            return None;
        }
        let counts_all = crate::help::server::ServerFacts::from_settings(ws.settings())
            .unread_count_for(sub.t)
            == crate::help::server::UnreadCount::AllMessages;
        // Once all are loaded, without those seen whose read mark has not gone
        // through.
        let seen = if not_loaded {
            0
        } else {
            self.timeline.counted_seen(ws).0 as u64
        };
        let unread = sub.unread.saturating_sub(seen);
        if counts_all && unread > 0 {
            return Some(Some(unread));
        }
        if not_loaded {
            return Some(None);
        }
        let loaded = (self.timeline.unread_loaded_count(ws) as u64).max(unread);
        Some((loaded > 0).then_some(loaded))
    }

    pub fn view<'a>(&'a self, ctx: &ViewCtx<'a>) -> Element<'a, Message> {
        // Dialogs and the image lightbox of the timeline and the panel
        // cover the whole room.
        let overlay = self
            .timeline
            .overlay(ctx)
            .map(|(k, e, d)| (k, e.map(Message::Timeline), Message::Timeline(d)))
            .or_else(|| {
                self.panel
                    .overlay(ctx)
                    .map(|(k, e, d)| (k + 10, e.map(Message::Panel), Message::Panel(d)))
            })
            .or_else(|| {
                self.omni
                    .overlay(ctx)
                    .map(|(k, e, d)| (k, e.map(Message::Omni), Message::Omni(d)))
            })
            .or_else(|| {
                self.header
                    .overlay(ctx)
                    .map(|(e, d)| (40, e.map(Message::Header), Message::Header(d)))
            });
        let thread_dialog = self.panel.thread_dialog_shown(ctx.workspace);
        let ctx = &ctx.under(overlay.is_some() || thread_dialog || self.panel.expanded());
        let timeline: Element<'a, Message> = if preview_blocked(ctx.workspace, &self.rid) {
            empty_state(
                Icon::Lock,
                t!("app.preview_not_allowed"),
                t!("app.preview_join_hint"),
            )
        } else {
            // The E2E body ("check back later", enter password) covers the
            // timeline instead of replacing it, so the timeline keeps its
            // widget state when the room becomes readable.
            let cover: Element<'a, Message> = match self.header.e2e_body(ctx) {
                Some(b) => opaque(
                    container(b.map(Message::Header))
                        .width(Length::Fill)
                        .height(Length::Fill)
                        .style(style::container_room),
                ),
                None => space().into(),
            };
            // The unread bar floats over the top of the timeline; its slot
            // always exists, so the timeline keeps its tree position.
            let bar: Element<'a, Message> = match self.unread_bar_count(ctx.workspace) {
                Some(n) => unread_bar(n),
                None => space().into(),
            };
            stack![self.timeline.view(ctx).map(Message::Timeline), bar, cover].into()
        };
        // A dialog of the thread's composer hides the room composer's: one
        // composer dialog on screen, the only one that gets the keys.
        let composer_view = self.composer.view_under(ctx, thread_dialog);
        let main = column![
            self.header.view(ctx).map(Message::Header),
            container(timeline)
                .id(crate::focus::TIMELINE)
                .width(Length::Fill)
                .height(Length::Fill),
            container(
                self.omni
                    .wrap_composer(composer_view.map(Message::Composer), ctx)
            )
            .id(crate::focus::COMPOSER),
        ]
        .width(Length::Fill)
        .height(Length::Fill);
        // One tree shape with and without a panel and for both panel layouts
        // (iced diffs children by position): the room column stays the first
        // child of a stack, so opening, closing or expanding a panel keeps
        // its widget state (timeline scroll, composer focus), and the panel
        // keeps its own when the thread is expanded or collapsed.
        // A docked panel narrows the room column, down to a minimum
        // (`rustket_ui::widget::side_panel`); the expanded thread is laid
        // out over it.
        let (side, side_width): (Element<'a, Message>, Option<f32>) = match self.panel.view(ctx) {
            Some(panel) => {
                let side = container(opaque(
                    row![
                        vertical_divider(),
                        container(panel.map(Message::Panel))
                            .id(crate::focus::PANEL)
                            .width(Length::Fill)
                            .height(Length::Fill)
                            .style(style::container_sidebar),
                    ]
                    .width(Length::Fill)
                    .height(Length::Fill),
                ))
                .height(Length::Fill);
                // The expanded thread covers the room column (up to a maximum
                // width) instead of squeezing it, like the web.
                let (side, docked) = if self.panel.expanded() {
                    let side = side
                        .width(Length::Fill)
                        .max_width(panel::thread::WIDTH_EXPANDED);
                    (side, None)
                } else {
                    // The panel plus its 1px divider.
                    let width = self.panel.width() + 1.0;
                    (side.width(Length::Fixed(width)), Some(width))
                };
                (
                    container(side)
                        .width(Length::Fill)
                        .height(Length::Fill)
                        .align_x(iced::Alignment::End)
                        .into(),
                    docked,
                )
            }
            None => (space().into(), None),
        };
        let body = rustket_ui::widget::side_panel(
            container(main).width(Length::Fill).height(Length::Fill),
            side,
            side_width,
        );
        let (overlay, dismiss) = match overlay {
            Some((k, e, d)) => (Some((k, e)), Some(d)),
            None => (None, None),
        };
        let body = modal_keyed(body, overlay, dismiss);
        container(body)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(style::container_room)
            .into()
    }
}

/// "N unread messages" with "Jump to first unread" and "Mark as read"
/// (Rocket.Chat's `UnreadMessagesIndicator`), at the top of the timeline.
fn unread_bar<'a>(count: Option<u64>) -> Element<'a, Message> {
    use rustket_ui::theme::{SPACE_1, SPACE_2, SPACE_3, TEXT_SMALL};
    use rustket_ui::widget::{ButtonSize, ghost_button, secondary_button, text};
    let label = match count {
        Some(count) => t!(
            format!("room_timeline.unread_count_{}", render::plural(count)),
            count = count
        ),
        None => t!("room_timeline.unread"),
    }
    .into_owned();
    let bar = container(
        row![
            text(label).size(TEXT_SMALL),
            secondary_button(
                t!("room_timeline.jump_first_unread").into_owned(),
                Some(Message::JumpToFirstUnread)
            )
            .icon(Icon::ArrowUp)
            .size(ButtonSize::Small),
            ghost_button(
                t!("room_timeline.mark_read").into_owned(),
                Some(Message::MarkRoomRead)
            )
            .icon(Icon::CheckCheck)
            .size(ButtonSize::Small),
        ]
        .spacing(SPACE_2)
        .align_y(iced::Alignment::Center)
        // A button that does not fit goes to a second line of the bar.
        .wrap()
        .vertical_spacing(SPACE_1)
        .align_x(iced::alignment::Horizontal::Center),
    )
    .padding([SPACE_1, SPACE_3])
    .style(style::container_popover);
    container(bar)
        .center_x(Length::Fill)
        .padding(SPACE_2)
        .into()
}

#[cfg(test)]
pub(crate) use tests::overflow_shot;

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    mod pictures;

    use super::*;
    use rocketchat::models::UserRef;
    use rocketchat::models::{Message as RcMessage, Room, RoomType, Subscription as Sub, User};
    use rocketchat::{RcDate, ServerUrl};
    use rustket_core::sync::InitialData;

    /// The line of a quote bar, of a reminder's dialog and of "Later" is the
    /// message's first line without the links of the messages it quotes.
    #[test]
    fn excerpts_of_quote_replies_are_their_text() {
        let of = |msg: &str| {
            ForwardRef::of(&RcMessage {
                msg: msg.into(),
                ..Default::default()
            })
            .excerpt
        };
        let q = "[ ](https://chat.example.com/channel/x?msg=abc)";
        assert_eq!(of(&format!("{q} agreed\nsecond")), "agreed");
        assert_eq!(of(&format!("{q}\n{q}\nagreed")), "agreed");
        assert_eq!(of(&format!("{q}\n\nagreed")), "agreed");
        let other = "[ ](https://example.com/x) agreed";
        assert_eq!(of(other), other);
        // Nothing but a quote (a forward without a comment): the first line
        // of what it quotes, else the address.
        assert_eq!(of(q), "https://chat.example.com/channel/x?msg=abc");
        let mut m = RcMessage {
            msg: q.into(),
            attachments: Some(vec![rocketchat::models::MessageAttachment {
                text: Some("\nthe quoted text\nmore".into()),
                ..Default::default()
            }]),
            ..Default::default()
        };
        assert_eq!(ForwardRef::of(&m).excerpt, "the quoted text");
        // What stands in an encrypted message that is not shown decrypted is
        // the server's.
        m.t = Some("e2e".into());
        m.content = Some(serde_json::json!({"algorithm": "rc.v2.aes-sha2"}));
        assert!(crate::e2e::shown::undecrypted(&m));
        assert_eq!(ForwardRef::of(&m).excerpt, "");
    }

    fn workspace() -> Workspace {
        let mut ws = Workspace::new();
        ws.apply_initial(InitialData {
            me: User {
                id: "me".into(),
                username: Some("me".into()),
                ..Default::default()
            },
            subscriptions: vec![Sub {
                id: "s1".into(),
                rid: "R1".into(),
                name: "general".into(),
                t: RoomType::Channel,
                u: UserRef {
                    id: "me".into(),
                    username: Some("me".into()),
                    name: None,
                },
                open: true,
                ..Default::default()
            }],
            rooms: vec![Room {
                id: "R1".into(),
                t: RoomType::Channel,
                name: Some("general".into()),
                ..Default::default()
            }],
            ..Default::default()
        });
        ws
    }

    fn message(id: &str, ms: i64) -> RcMessage {
        RcMessage {
            id: id.into(),
            rid: "R1".into(),
            ts: RcDate::from_millis(ms),
            ..Default::default()
        }
    }

    /// Review: a Pinned/Search result older than the loaded history asked
    /// for an older page, but the request went up to the app (ignored).
    #[test]
    fn show_message_loads_older_history_itself() {
        let mut ws = workspace();
        let sid = ServerId("s".into());
        let url = ServerUrl::parse("http://chat.test").unwrap();
        let images = Images::new(None);
        let prefs = UiPrefs::default();
        let mut ctx = UpdateCtx {
            server_id: &sid,
            server: &url,
            rid: "R1",
            workspace: &mut ws,
            session: None,
            images: &images,
            prefs: &prefs,
        };
        let (mut rv, _) = RoomView::open(&mut ctx);
        ctx.workspace.reset_room_timelines("R1");
        let (c, t) = ctx.workspace.begin_load_older_ticket("R1").unwrap();
        ctx.workspace
            .finish_load_older_ticket("R1", t, c, Ok(vec![message("new", 2_000_000)]));
        assert!(
            ctx.workspace
                .timeline("R1")
                .unwrap()
                .pagination
                .has_more_before
        );
        let a = rv.handle_effects(
            Action::effect(Effect::ShowMessage(Box::new(message("old", 1_000_000)))),
            &mut ctx,
        );
        assert!(!a.effects.iter().any(|e| matches!(e, Effect::LoadOlder)));
        // The page was requested here (it fails at once without a session).
        assert!(
            ctx.workspace
                .timeline("R1")
                .unwrap()
                .pagination
                .error
                .is_some()
        );
    }

    /// Select mode in the room timeline: Select starts it with that message,
    /// clicks toggle (up to the cap), Forward hands the selection over in
    /// timeline order and ends the mode; `compose` routes to the composer.
    #[test]
    fn selection_forwards_in_order_and_compose_reaches_the_composer() {
        use timeline::{Act, ItemMsg, Message as Tm};
        let mut ws = workspace();
        let sid = ServerId("s".into());
        let url = ServerUrl::parse("http://chat.test").unwrap();
        let images = Images::new(None);
        let prefs = UiPrefs::default();
        let mut ctx = UpdateCtx {
            server_id: &sid,
            server: &url,
            rid: "R1",
            workspace: &mut ws,
            session: None,
            images: &images,
            prefs: &prefs,
        };
        let (mut rv, _) = RoomView::open(&mut ctx);
        for (id, ms) in [("a", 1_000), ("b", 2_000), ("c", 3_000)] {
            let mut m = message(id, ms);
            m.msg = format!("text {id}");
            m.u = UserRef {
                id: "bob".into(),
                username: Some("bob".into()),
                name: None,
            };
            ctx.workspace.apply_message(m);
        }
        let tl = |m| Message::Timeline(m);
        let _ = rv.update(
            tl(Tm::Item(ItemMsg::Act("c".into(), Act::Select))),
            &mut ctx,
        );
        assert!(rv.picking());
        let _ = rv.update(tl(Tm::Item(ItemMsg::Pick("a".into()))), &mut ctx);
        let _ = rv.update(tl(Tm::Item(ItemMsg::Pick("b".into()))), &mut ctx);
        let _ = rv.update(tl(Tm::Item(ItemMsg::Pick("b".into()))), &mut ctx);
        let a = rv.update(tl(Tm::ForwardPicked), &mut ctx);
        let [Effect::Forward(refs)] = a.effects.as_slice() else {
            panic!("{:?}", a.effects);
        };
        let ids: Vec<&str> = refs.iter().map(|r| r.mid.as_str()).collect();
        assert_eq!(ids, ["a", "c"]);
        assert!(!rv.picking());
        // Cancel leaves the mode without forwarding.
        let _ = rv.update(
            tl(Tm::Item(ItemMsg::Act("a".into(), Act::Select))),
            &mut ctx,
        );
        let a = rv.update(tl(Tm::ClearPicks), &mut ctx);
        assert!(a.effects.is_empty() && !rv.picking());
        // Forwarded quotes land in the room composer.
        let _ = rv.compose(ComposeIntent::Forward(refs.clone()), &mut ctx);
        assert_eq!(rv.composer.quoted(), ["a", "c"]);
    }

    fn unread_sub(ws: &mut Workspace, unread: u64, tunread: Option<Vec<String>>) {
        let mut sub = ws.subscription("R1").unwrap().clone();
        sub.unread = unread;
        sub.alert = unread > 0 || tunread.is_some();
        sub.tunread = tunread;
        ws.apply_subscription(rustket_core::Change::Updated, sub);
    }

    fn from_bob(id: &str, ms: i64) -> RcMessage {
        let mut m = message(id, ms);
        m.u = UserRef {
            id: "bob".into(),
            username: Some("bob".into()),
            name: None,
        };
        m
    }

    /// Review: the room was marked read while it could not be seen (other
    /// page, background server, scrolled up in the frozen view); the read
    /// mark now waits until the room is readable, and one asked for while a
    /// request is in flight is not dropped.
    #[tokio::test]
    async fn read_mark_waits_until_the_room_is_readable() {
        let mut ws = workspace();
        let sid = ServerId("s".into());
        let url = ServerUrl::parse("http://chat.test").unwrap();
        let images = Images::new(None);
        let prefs = UiPrefs::default();
        let mut ctx = UpdateCtx {
            server_id: &sid,
            server: &url,
            rid: "R1",
            workspace: &mut ws,
            session: None,
            images: &images,
            prefs: &prefs,
        };
        unread_sub(ctx.workspace, 1, None);
        let (mut rv, _) = RoomView::open(&mut ctx);
        first_page(&mut rv, &mut ctx, Vec::new());
        ctx.workspace.apply_message(from_bob("a", 1_000_000));
        assert!(!rv.marking_read, "opened hidden: not read");
        let _ = rv.set_visible(false, &mut ctx);
        assert!(!rv.marking_read);
        // Shown while held at a jumped-to message: not yet.
        let _ = rv
            .timeline
            .jump_to("a", RcDate::from_millis(1_000_000), &mut ctx);
        assert!(!rv.timeline.at_bottom());
        let _ = rv.set_visible(true, &mut ctx);
        assert!(!rv.marking_read, "scrolled up");
        // Back at the bottom: the open's read mark runs.
        let a = rv
            .timeline
            .update(timeline::Message::JumpToLatest, &mut ctx);
        let _ = rv.handle_effects(a.map(Message::Timeline), &mut ctx);
        assert!(rv.marking_read && !rv.read_on_show);
        // A new message while the request is in flight: read again after it.
        ctx.workspace.apply_message(from_bob("b", 2_000_000));
        unread_sub(ctx.workspace, 2, None);
        assert!(rv.wants_auto_read(ctx.workspace));
        let _ = rv.mark_read(&mut ctx);
        assert!(rv.read_again);
        let _ = rv.update(Message::MarkedRead(Ok(())), &mut ctx);
        assert!(rv.marking_read, "the dropped mark was sent");
        assert!(!rv.wants_auto_read(ctx.workspace));
        let _ = rv.update(Message::MarkedRead(Ok(())), &mut ctx);
        assert!(!rv.marking_read);
        // Hidden again: new messages wait, and are read once it is shown.
        let _ = rv.set_visible(false, &mut ctx);
        ctx.workspace.apply_message(from_bob("c", 3_000_000));
        unread_sub(ctx.workspace, 1, None);
        let _ = rv.mark_read(&mut ctx);
        assert!(!rv.marking_read);
        let _ = rv.set_visible(true, &mut ctx);
        assert!(rv.marking_read, "read when shown again");
    }

    /// A room with unread messages last seen at 1 000 000 (`ls`): one read
    /// message before it and `unread` messages from bob after it, loaded
    /// as the first history page (more history exists).
    fn unread_room(ws: &mut Workspace, unread: u64) {
        let mut sub = ws.subscription("R1").unwrap().clone();
        sub.ls = RcDate::from_millis(1_000_000);
        sub.unread = unread;
        sub.alert = unread > 0;
        ws.apply_subscription(rustket_core::Change::Updated, sub);
    }

    /// The server counts every message in channels (`Unread_Count`).
    fn count_all_messages(ws: &mut Workspace) {
        ws.apply_setting(
            rustket_core::Change::Updated,
            rocketchat::models::Setting {
                id: "Unread_Count".into(),
                value: serde_json::json!("all_messages"),
                ..Default::default()
            },
        );
    }

    fn first_page(rv: &mut RoomView, ctx: &mut UpdateCtx<'_>, msgs: Vec<RcMessage>) {
        ctx.workspace.reset_room_timelines("R1");
        let (c, t) = ctx.workspace.begin_load_older_ticket("R1").unwrap();
        let _ = rv.update(Message::HistoryPage(c, t, Ok(msgs)), ctx);
    }

    fn unread_page() -> Vec<RcMessage> {
        vec![
            from_bob("old", 500_000),
            from_bob("u1", 2_000_000),
            from_bob("u2", 3_000_000),
            from_bob("u3", 4_000_000),
        ]
    }

    /// What the sensor around the first unread row reports when it shows.
    fn sensor_shows(rv: &mut RoomView, ctx: &mut UpdateCtx<'_>, mid: &str) {
        let w = rv.timeline.generation();
        let _ = rv.update(
            Message::Timeline(timeline::Message::UnreadShown(mid.into(), w)),
            ctx,
        );
    }

    /// Rocket.Chat: opening a room whose first unread message is above the
    /// viewport does not mark it read; the unread bar shows the count.
    /// Jumping to the first unread message and reaching the bottom does.
    #[tokio::test]
    async fn unread_above_the_viewport_waits_until_seen() {
        let mut ws = workspace();
        unread_room(&mut ws, 3);
        let sid = ServerId("s".into());
        let url = ServerUrl::parse("http://chat.test").unwrap();
        let images = Images::new(None);
        let prefs = UiPrefs::default();
        assert!(!prefs.mark_read_on_open);
        let mut ctx = UpdateCtx {
            server_id: &sid,
            server: &url,
            rid: "R1",
            workspace: &mut ws,
            session: None,
            images: &images,
            prefs: &prefs,
        };
        let (mut rv, _) = RoomView::open(&mut ctx);
        first_page(&mut rv, &mut ctx, unread_page());
        let _ = rv.set_visible(true, &mut ctx);
        assert!(rv.timeline.at_bottom());
        assert!(!rv.marking_read, "marked read with the first unread unseen");
        assert!(!rv.readable(ctx.workspace));
        assert_eq!(rv.unread_bar_count(ctx.workspace), Some(Some(3)));
        // New messages at the bottom do not mark it either.
        ctx.workspace.apply_message(from_bob("u4", 5_000_000));
        unread_room(ctx.workspace, 4);
        let ch = ctx.workspace.take_changes();
        let _ = rv.on_changes(&ch, &mut ctx);
        let _ = rv.mark_read(&mut ctx);
        let _ = rv.set_visible(true, &mut ctx);
        assert!(!rv.marking_read);
        // Jump to the first unread: held there, highlighted.
        let _ = rv.update(Message::JumpToFirstUnread, &mut ctx);
        assert_eq!(rv.timeline.selected(), Some("u1"));
        assert!(!rv.timeline.at_bottom());
        sensor_shows(&mut rv, &mut ctx, "u1");
        let _ = rv.set_visible(true, &mut ctx);
        assert!(!rv.marking_read, "not at the bottom yet");
        assert_eq!(rv.unread_bar_count(ctx.workspace), None, "caught up");
        // Back at the bottom: marked read (the first unread row is gone
        // from view by then).
        let _ = rv.update(
            Message::Timeline(timeline::Message::UnreadHidden(
                "u1".into(),
                rv.timeline.generation(),
            )),
            &mut ctx,
        );
        let a = rv
            .timeline
            .update(timeline::Message::JumpToLatest, &mut ctx);
        let _ = rv.handle_effects(a.map(Message::Timeline), &mut ctx);
        assert!(rv.marking_read);
    }

    /// The first unread message seen while the window had no focus counts
    /// once the room is shown; unread messages older than the loaded
    /// history keep the room waiting.
    #[test]
    fn unread_seen_only_while_shown_and_loaded() {
        let mut ws = workspace();
        count_all_messages(&mut ws);
        unread_room(&mut ws, 3);
        let sid = ServerId("s".into());
        let url = ServerUrl::parse("http://chat.test").unwrap();
        let images = Images::new(None);
        let prefs = UiPrefs::default();
        let mut ctx = UpdateCtx {
            server_id: &sid,
            server: &url,
            rid: "R1",
            workspace: &mut ws,
            session: None,
            images: &images,
            prefs: &prefs,
        };
        let (mut rv, _) = RoomView::open(&mut ctx);
        // The page starts after `ls`: more unread may be older.
        first_page(&mut rv, &mut ctx, unread_page()[1..].to_vec());
        sensor_shows(&mut rv, &mut ctx, "u1");
        let _ = rv.set_visible(true, &mut ctx);
        assert!(!rv.marking_read, "unread messages not loaded");
        assert_eq!(rv.unread_bar_count(ctx.workspace), Some(Some(3)));
        // All loaded: an older unread message is the first one now. Seen
        // while hidden, the room is marked once it is shown.
        let mut page = unread_page();
        page.insert(1, from_bob("u0", 1_500_000));
        first_page(&mut rv, &mut ctx, page);
        let _ = rv.set_visible(false, &mut ctx);
        sensor_shows(&mut rv, &mut ctx, "u0");
        let _ = rv.set_visible(false, &mut ctx);
        let first = rv.timeline.first_unread(ctx.workspace);
        assert_eq!(first.map(|m| m.id.as_str()), Some("u0"));
        assert!(!rv.marking_read, "hidden");
        let _ = rv.set_visible(true, &mut ctx);
        assert!(rv.marking_read);
    }

    /// The first unread message seen among rows that a reload's page will
    /// replace does not count: the page may bring older ones.
    #[test]
    fn nothing_is_read_from_rows_kept_over_a_reload() {
        let mut ws = workspace();
        count_all_messages(&mut ws);
        unread_room(&mut ws, 3);
        let sid = ServerId("s".into());
        let url = ServerUrl::parse("http://chat.test").unwrap();
        let images = Images::new(None);
        let prefs = UiPrefs::default();
        let mut ctx = UpdateCtx {
            server_id: &sid,
            server: &url,
            rid: "R1",
            workspace: &mut ws,
            session: None,
            images: &images,
            prefs: &prefs,
        };
        let (mut rv, _) = RoomView::open(&mut ctx);
        first_page(&mut rv, &mut ctx, unread_page());
        ctx.workspace.reset_room_timelines("R1");
        assert_eq!(ctx.workspace.timeline("R1").unwrap().len(), 4);
        let _ = rv.set_visible(true, &mut ctx);
        sensor_shows(&mut rv, &mut ctx, "u1");
        let _ = rv.set_visible(true, &mut ctx);
        assert!(!rv.readable(ctx.workspace) && !rv.marking_read);
        let hidden = timeline::Message::UnreadHidden("u1".into(), rv.timeline.generation());
        let _ = rv.update(Message::Timeline(hidden), &mut ctx);
        let (c, t) = ctx.workspace.begin_load_older_ticket("R1").unwrap();
        let _ = rv.update(Message::HistoryPage(c, t, Ok(unread_page())), &mut ctx);
        let _ = rv.set_visible(true, &mut ctx);
        assert!(!rv.marking_read, "read from rows not trusted");
        sensor_shows(&mut rv, &mut ctx, "u1");
        let _ = rv.set_visible(true, &mut ctx);
        assert!(rv.marking_read);
    }

    /// A room nobody of this account has read (no last seen time) is not
    /// marked while its first page is on its way or failed: no message of it
    /// was on screen. Once the page is in it is.
    #[test]
    fn a_room_never_read_waits_for_its_first_page() {
        let mut ws = workspace();
        let mut sub = ws.subscription("R1").unwrap().clone();
        sub.ls = None;
        sub.unread = 2;
        sub.alert = true;
        ws.apply_subscription(rustket_core::Change::Updated, sub);
        let sid = ServerId("s".into());
        let url = ServerUrl::parse("http://chat.test").unwrap();
        let images = Images::new(None);
        let prefs = UiPrefs::default();
        let mut ctx = UpdateCtx {
            server_id: &sid,
            server: &url,
            rid: "R1",
            workspace: &mut ws,
            session: None,
            images: &images,
            prefs: &prefs,
        };
        let (mut rv, _) = RoomView::open(&mut ctx);
        ctx.workspace.reset_room_timelines("R1");
        let (c, t) = ctx.workspace.begin_load_older_ticket("R1").unwrap();
        let _ = rv.set_visible(true, &mut ctx);
        assert!(!rv.marking_read, "marked while the first page loads");
        let failed = Err("no answer".into());
        let _ = rv.update(Message::HistoryPage(c, t, failed), &mut ctx);
        let _ = rv.set_visible(true, &mut ctx);
        assert!(!rv.marking_read, "marked after the first page failed");
        let (c, t) = ctx.workspace.begin_load_older_ticket("R1").unwrap();
        let _ = rv.update(Message::HistoryPage(c, t, Ok(unread_page())), &mut ctx);
        let _ = rv.set_visible(true, &mut ctx);
        assert!(rv.marking_read, "not marked once the page is in");
    }

    /// Unread messages that all fit on screen at the bottom are marked read
    /// on open, as before.
    #[test]
    fn unread_on_screen_is_marked_on_open() {
        let mut ws = workspace();
        unread_room(&mut ws, 3);
        let sid = ServerId("s".into());
        let url = ServerUrl::parse("http://chat.test").unwrap();
        let images = Images::new(None);
        let prefs = UiPrefs::default();
        let mut ctx = UpdateCtx {
            server_id: &sid,
            server: &url,
            rid: "R1",
            workspace: &mut ws,
            session: None,
            images: &images,
            prefs: &prefs,
        };
        let (mut rv, _) = RoomView::open(&mut ctx);
        first_page(&mut rv, &mut ctx, unread_page());
        sensor_shows(&mut rv, &mut ctx, "u1");
        let _ = rv.set_visible(true, &mut ctx);
        assert!(rv.marking_read);
        assert_eq!(rv.unread_bar_count(ctx.workspace), None);
        // Read on the server: a new message at the bottom is the next first
        // unread, marked once its row shows.
        let _ = rv.update(Message::MarkedRead(Ok(())), &mut ctx);
        let mut sub = ctx.workspace.subscription("R1").unwrap().clone();
        sub.ls = RcDate::from_millis(4_000_000);
        sub.unread = 0;
        sub.alert = false;
        ctx.workspace
            .apply_subscription(rustket_core::Change::Updated, sub);
        let ch = ctx.workspace.take_changes();
        let _ = rv.on_changes(&ch, &mut ctx);
        ctx.workspace.apply_message(from_bob("u4", 5_000_000));
        let mut sub = ctx.workspace.subscription("R1").unwrap().clone();
        sub.unread = 1;
        sub.alert = true;
        ctx.workspace
            .apply_subscription(rustket_core::Change::Updated, sub);
        let _ = ctx.workspace.take_changes();
        // `App::after_update`: the automatic mark waits for the new row.
        assert!(rv.wants_auto_read(ctx.workspace));
        let _ = rv.mark_read(&mut ctx);
        let _ = rv.set_visible(true, &mut ctx);
        assert!(!rv.marking_read);
        sensor_shows(&mut rv, &mut ctx, "u4");
        let _ = rv.set_visible(true, &mut ctx);
        assert!(rv.marking_read, "new message at the bottom not marked");
    }

    /// `UiPrefs::mark_read_on_open`: the room is marked read once shown at
    /// the bottom, whatever is above the viewport, and no bar shows.
    #[test]
    fn mark_read_on_open_keeps_the_old_behaviour() {
        let mut ws = workspace();
        unread_room(&mut ws, 3);
        let sid = ServerId("s".into());
        let url = ServerUrl::parse("http://chat.test").unwrap();
        let images = Images::new(None);
        let prefs = UiPrefs {
            mark_read_on_open: true,
            ..UiPrefs::default()
        };
        let mut ctx = UpdateCtx {
            server_id: &sid,
            server: &url,
            rid: "R1",
            workspace: &mut ws,
            session: None,
            images: &images,
            prefs: &prefs,
        };
        let (mut rv, _) = RoomView::open(&mut ctx);
        first_page(&mut rv, &mut ctx, unread_page()[1..].to_vec());
        assert_eq!(rv.unread_bar_count(ctx.workspace), None);
        let _ = rv.set_visible(true, &mut ctx);
        assert!(rv.marking_read);
    }

    /// The unread bar's "Mark as read" marks the room read without its
    /// threads (Rocket.Chat's indicator) while the first unread message is
    /// unseen; the bar goes away at once, also while unread messages are
    /// older than the loaded history and when the request fails, until the
    /// server's `ls` changes.
    #[test]
    fn unread_bar_mark_as_read() {
        let mut ws = workspace();
        count_all_messages(&mut ws);
        unread_room(&mut ws, 3);
        let sid = ServerId("s".into());
        let url = ServerUrl::parse("http://chat.test").unwrap();
        let images = Images::new(None);
        let prefs = UiPrefs::default();
        let mut ctx = UpdateCtx {
            server_id: &sid,
            server: &url,
            rid: "R1",
            workspace: &mut ws,
            session: None,
            images: &images,
            prefs: &prefs,
        };
        let (mut rv, _) = RoomView::open(&mut ctx);
        // The page does not reach back to `ls`.
        first_page(&mut rv, &mut ctx, unread_page()[1..].to_vec());
        let _ = rv.set_visible(true, &mut ctx);
        assert_eq!(rv.unread_bar_count(ctx.workspace), Some(Some(3)));
        // The bar is drawn over the timeline.
        {
            let vctx = view_ctx(ctx.workspace, &sid, &url, &images, &prefs);
            let texts = crate::tree_probe::texts(rv.view(&vctx));
            let label = t!("room_timeline.unread_count_many", count = 3).into_owned();
            assert!(texts.contains(&label), "{texts:?}");
        }
        let _ = rv.update(Message::MarkRoomRead, &mut ctx);
        assert!(rv.marking_read);
        assert_eq!(rv.unread_bar_count(ctx.workspace), None);
        assert!(!rv.awaiting_first_unread(ctx.workspace));
        // Asked again while in flight: the room alone, not its threads.
        let _ = rv.update(Message::MarkRoomRead, &mut ctx);
        assert!(rv.read_room_again && !rv.read_all_again);
        // Failed (offline): the bar stays away, the retry goes out.
        let _ = rv.update(
            Message::MarkedRead(Err(Failure::from(no_session()))),
            &mut ctx,
        );
        assert!(rv.marking_read && !rv.read_room_again);
        let _ = rv.update(
            Message::MarkedRead(Err(Failure::from(no_session()))),
            &mut ctx,
        );
        assert!(!rv.marking_read);
        assert_eq!(rv.unread_bar_count(ctx.workspace), None);
        // Unread again later with a new `ls`: the usual rules again.
        let mut sub = ctx.workspace.subscription("R1").unwrap().clone();
        sub.ls = RcDate::from_millis(2_500_000);
        ctx.workspace
            .apply_subscription(rustket_core::Change::Updated, sub);
        assert!(rv.awaiting_first_unread(ctx.workspace));
    }

    /// An explicit "Mark as read" that failed covers what was there when it
    /// was asked for: messages that come later (streamed, or missed in a cut
    /// and filled in above the view) wait for the first unread one as usual,
    /// and the bar is back; the automatic retry does not reach over them.
    /// Seen to catch: the dismissal kept until `ls` changes.
    #[tokio::test]
    async fn failed_mark_as_read_does_not_cover_later_messages() {
        let mut ws = workspace();
        unread_room(&mut ws, 0);
        // An alert without a count, as a channel has it: a later message
        // changes nothing of the subscription.
        unread_sub(&mut ws, 0, Some(Vec::new()));
        let sid = ServerId("s".into());
        let url = ServerUrl::parse("http://chat.test").unwrap();
        let images = Images::new(None);
        let prefs = UiPrefs::default();
        let mut ctx = UpdateCtx {
            server_id: &sid,
            server: &url,
            rid: "R1",
            workspace: &mut ws,
            session: None,
            images: &images,
            prefs: &prefs,
        };
        let (mut rv, _) = RoomView::open(&mut ctx);
        first_page(&mut rv, &mut ctx, unread_page());
        let _ = rv.set_visible(true, &mut ctx);
        assert!(rv.awaiting_first_unread(ctx.workspace));
        let _ = rv.update(Message::MarkRoomRead, &mut ctx);
        let _ = rv.update(
            Message::MarkedRead(Err(Failure::from(no_session()))),
            &mut ctx,
        );
        assert!(rv.readable(ctx.workspace), "nothing new: the retry may go");
        ctx.workspace.apply_message(from_bob("later", 9_000_000));
        let ch = ctx.workspace.take_changes();
        let _ = rv.on_changes(&ch, &mut ctx);
        assert!(!rv.marking_read, "marked over a message nobody saw");
        assert!(rv.awaiting_first_unread(ctx.workspace));
        assert!(rv.unread_bar_count(ctx.workspace).is_some());
    }

    /// More than the loaded page is unread and the page was seen: the divider of
    /// the hidden room stays above the page, as older unread messages stand
    /// above it. Seen to catch: `counted_seen` naming what was seen while older
    /// messages may be missing.
    #[tokio::test]
    async fn a_hidden_room_with_older_unread_messages_keeps_its_divider() {
        let mut ws = workspace();
        unread_room(&mut ws, 9);
        let sid = ServerId("s".into());
        let url = ServerUrl::parse("http://chat.test").unwrap();
        let images = Images::new(None);
        let prefs = UiPrefs::default();
        let mut ctx = UpdateCtx {
            server_id: &sid,
            server: &url,
            rid: "R1",
            workspace: &mut ws,
            session: None,
            images: &images,
            prefs: &prefs,
        };
        let (mut rv, _) = RoomView::open(&mut ctx);
        first_page(&mut rv, &mut ctx, unread_page()[1..].to_vec());
        let _ = rv.set_visible(true, &mut ctx);
        sensor_shows(&mut rv, &mut ctx, "u1");
        let _ = rv.set_visible(true, &mut ctx);
        assert_eq!(rv.timeline.counted_seen(ctx.workspace).0, 3);
        let _ = rv.set_visible(false, &mut ctx);
        unread_room(ctx.workspace, 10);
        let ch = ctx.workspace.take_changes();
        let _ = rv.on_changes(&ch, &mut ctx);
        let since = ctx.workspace.timeline("R1").unwrap().unread_since();
        assert_eq!(since, RcDate::from_millis(1_000_000));
    }

    /// All was seen and its mark failed; the server counts a message before it
    /// sends it. The next mark waits for the message, on screen or fetched; a
    /// message that is gone holds it up until the server said so, a failed
    /// question until the next change. Seen to catch: `readable` without
    /// [`RoomView::awaiting_announced`].
    #[tokio::test]
    async fn a_failed_mark_waits_for_a_message_that_was_counted() {
        for (case, answer) in [
            ("comes", Some(vec![from_bob("later", 9_000_000)])),
            ("gone", Some(Vec::new())),
            ("offline", None),
        ] {
            let mut ws = workspace();
            unread_room(&mut ws, 3);
            let sid = ServerId("s".into());
            let url = ServerUrl::parse("http://chat.test").unwrap();
            let images = Images::new(None);
            let prefs = UiPrefs::default();
            let mut ctx = UpdateCtx {
                server_id: &sid,
                server: &url,
                rid: "R1",
                workspace: &mut ws,
                session: None,
                images: &images,
                prefs: &prefs,
            };
            let (mut rv, _) = RoomView::open(&mut ctx);
            first_page(&mut rv, &mut ctx, unread_page());
            let _ = rv.set_visible(true, &mut ctx);
            sensor_shows(&mut rv, &mut ctx, "u1");
            let _ = rv.set_visible(true, &mut ctx);
            assert!(rv.marking_read, "{case}");
            let failed = Message::MarkedRead(Err(Failure::from(no_session())));
            let _ = rv.update(failed, &mut ctx);
            assert!(rv.readable(ctx.workspace), "{case}");
            unread_room(ctx.workspace, 4);
            let ch = ctx.workspace.take_changes();
            let _ = rv.on_changes(&ch, &mut ctx);
            assert!(
                !rv.readable(ctx.workspace),
                "{case}: over a message to come"
            );
            assert_eq!(rv.unread_bar_count(ctx.workspace), None, "{case}");
            let count = rv.announced.unwrap();
            let answer = match answer {
                Some(updated) => Ok(Box::new(RoomSync {
                    rid: "R1".into(),
                    updated,
                    ..RoomSync::default()
                })),
                None => Err(Failure::from(no_session())),
            };
            let answer = Message::AnnouncedAnswered(rv.open_tag, count, answer);
            let _ = rv.update(answer, &mut ctx);
            assert_eq!(rv.marking_read, case == "gone", "{case}");
            assert_eq!(rv.awaiting_first_unread(ctx.workspace), case == "comes");
            let ch = ctx.workspace.take_changes();
            let _ = rv.on_changes(&ch, &mut ctx);
            assert_eq!(rv.announced.is_some(), case == "offline", "asked again");
        }
    }

    /// Rocket.Chat's default `Unread_Count` for channels and groups counts
    /// mentions only: plain messages set `alert` and leave `unread` at 0.
    /// Such a room waits for its first unread message too; the bar counts
    /// the loaded unread messages (no number while some are not loaded). An
    /// alert from unread threads alone does not wait.
    #[test]
    fn alert_only_room_waits_for_the_first_unread() {
        let mut ws = workspace();
        unread_room(&mut ws, 0);
        let mut sub = ws.subscription("R1").unwrap().clone();
        sub.alert = true;
        ws.apply_subscription(rustket_core::Change::Updated, sub);
        let sid = ServerId("s".into());
        let url = ServerUrl::parse("http://chat.test").unwrap();
        let images = Images::new(None);
        let prefs = UiPrefs::default();
        let mut ctx = UpdateCtx {
            server_id: &sid,
            server: &url,
            rid: "R1",
            workspace: &mut ws,
            session: None,
            images: &images,
            prefs: &prefs,
        };
        let (mut rv, _) = RoomView::open(&mut ctx);
        first_page(&mut rv, &mut ctx, unread_page()[1..].to_vec());
        let _ = rv.set_visible(true, &mut ctx);
        assert!(!rv.marking_read, "alert-only room marked read on open");
        assert_eq!(rv.unread_bar_count(ctx.workspace), Some(None));
        {
            let vctx = view_ctx(ctx.workspace, &sid, &url, &images, &prefs);
            let texts = crate::tree_probe::texts(rv.view(&vctx));
            let label = t!("room_timeline.unread").into_owned();
            assert!(texts.contains(&label), "{texts:?}");
        }
        first_page(&mut rv, &mut ctx, unread_page());
        let _ = rv.set_visible(true, &mut ctx);
        assert!(!rv.marking_read);
        assert_eq!(rv.unread_bar_count(ctx.workspace), Some(Some(3)));
        // The alert comes from unread threads: nothing to wait for.
        let mut sub = ctx.workspace.subscription("R1").unwrap().clone();
        sub.tunread = Some(vec!["T1".into()]);
        ctx.workspace
            .apply_subscription(rustket_core::Change::Updated, sub);
        assert!(!rv.awaiting_first_unread(ctx.workspace));
        assert_eq!(rv.unread_bar_count(ctx.workspace), None);
        // Seen: the alert-only room is marked read at the bottom.
        let mut sub = ctx.workspace.subscription("R1").unwrap().clone();
        sub.tunread = None;
        ctx.workspace
            .apply_subscription(rustket_core::Change::Updated, sub);
        sensor_shows(&mut rv, &mut ctx, "u1");
        let _ = rv.set_visible(true, &mut ctx);
        assert!(rv.marking_read);
    }

    /// Review: with Rocket.Chat's default `Unread_Count` a channel's
    /// `unread` counts mentions only; the bar said "1 unread message" for
    /// one mention among many plain unread messages. It counts the loaded
    /// unread messages instead (no number while some are not loaded); a
    /// DM's `unread` counts every message.
    #[test]
    fn unread_bar_does_not_count_mentions_as_messages() {
        let mut ws = workspace();
        unread_room(&mut ws, 1);
        let sid = ServerId("s".into());
        let url = ServerUrl::parse("http://chat.test").unwrap();
        let images = Images::new(None);
        let prefs = UiPrefs::default();
        let mut ctx = UpdateCtx {
            server_id: &sid,
            server: &url,
            rid: "R1",
            workspace: &mut ws,
            session: None,
            images: &images,
            prefs: &prefs,
        };
        let (mut rv, _) = RoomView::open(&mut ctx);
        first_page(&mut rv, &mut ctx, unread_page());
        assert_eq!(rv.unread_bar_count(ctx.workspace), Some(Some(3)));
        first_page(&mut rv, &mut ctx, unread_page()[1..].to_vec());
        assert_eq!(rv.unread_bar_count(ctx.workspace), Some(None));
        let mut sub = ctx.workspace.subscription("R1").unwrap().clone();
        sub.t = RoomType::Direct;
        ctx.workspace
            .apply_subscription(rustket_core::Change::Updated, sub);
        assert_eq!(rv.unread_bar_count(ctx.workspace), Some(Some(1)));
    }

    /// Review: a message that arrived while the user was scrolled up (the
    /// frozen view) showed the unread bar although it is below the view
    /// ("N new messages" points at it), and its "Jump to first unread"
    /// did nothing: the target row was never built. No bar while the
    /// first page loads either.
    #[tokio::test]
    async fn unread_below_the_frozen_view_shows_no_bar() {
        let mut ws = workspace();
        unread_room(&mut ws, 0);
        let sid = ServerId("s".into());
        let url = ServerUrl::parse("http://chat.test").unwrap();
        let images = Images::new(None);
        let prefs = UiPrefs::default();
        let mut ctx = UpdateCtx {
            server_id: &sid,
            server: &url,
            rid: "R1",
            workspace: &mut ws,
            session: None,
            images: &images,
            prefs: &prefs,
        };
        let (mut rv, _) = RoomView::open(&mut ctx);
        // Unread while the first page is in flight: no bar yet.
        unread_room(ctx.workspace, 1);
        ctx.workspace.reset_room_timelines("R1");
        let (c, t) = ctx.workspace.begin_load_older_ticket("R1").unwrap();
        assert!(rv.awaiting_first_unread(ctx.workspace));
        assert_eq!(rv.unread_bar_count(ctx.workspace), None);
        let _ = rv.update(
            Message::HistoryPage(
                c,
                t,
                Ok(vec![from_bob("old", 500_000), from_bob("read", 900_000)]),
            ),
            &mut ctx,
        );
        unread_room(ctx.workspace, 0);
        let _ = rv.set_visible(true, &mut ctx);
        // Scrolled up: held at an older message, the view is frozen.
        let _ = rv
            .timeline
            .jump_to("old", RcDate::from_millis(500_000), &mut ctx);
        assert!(!rv.timeline.at_bottom());
        ctx.workspace.apply_message(from_bob("m", 2_000_000));
        unread_room(ctx.workspace, 1);
        let ch = ctx.workspace.take_changes();
        let _ = rv.on_changes(&ch, &mut ctx);
        assert!(rv.timeline.below_view(ctx.workspace, "m"));
        assert!(rv.awaiting_first_unread(ctx.workspace));
        assert_eq!(rv.unread_bar_count(ctx.workspace), None, "m is below");
        // Jumping to it anyway builds its row.
        let _ = rv.update(Message::JumpToFirstUnread, &mut ctx);
        assert_eq!(rv.timeline.selected(), Some("m"));
        assert!(!rv.timeline.below_view(ctx.workspace, "m"));
    }

    /// The built window cycles (arrivals at the bottom grow it, then it is
    /// trimmed back): a sensor report from an earlier build with the same
    /// window size must not count once the row has gone (a rebuild reports
    /// no hide).
    #[test]
    fn stale_sensor_report_does_not_count_after_the_window_cycles() {
        let mut ws = workspace();
        count_all_messages(&mut ws);
        unread_room(&mut ws, 3);
        let sid = ServerId("s".into());
        let url = ServerUrl::parse("http://chat.test").unwrap();
        let images = Images::new(None);
        let prefs = UiPrefs::default();
        let mut ctx = UpdateCtx {
            server_id: &sid,
            server: &url,
            rid: "R1",
            workspace: &mut ws,
            session: None,
            images: &images,
            prefs: &prefs,
        };
        let (mut rv, _) = RoomView::open(&mut ctx);
        first_page(&mut rv, &mut ctx, unread_page());
        let ch = ctx.workspace.take_changes();
        let _ = rv.on_changes(&ch, &mut ctx);
        // Shown while the window had no focus: not seen yet.
        let _ = rv.set_visible(false, &mut ctx);
        sensor_shows(&mut rv, &mut ctx, "u1");
        let window = rv.timeline.window();
        let mut cycled = false;
        for i in 0..200 {
            ctx.workspace
                .apply_message(from_bob(&format!("n{i}"), 5_000_000 + i));
            let ch = ctx.workspace.take_changes();
            let _ = rv.on_changes(&ch, &mut ctx);
            if i > 0 && rv.timeline.window() == window {
                cycled = true;
                break;
            }
        }
        assert!(cycled, "the window never came back to {window}");
        assert!(!rv.timeline.unread_in_view("u1"));
        let _ = rv.set_visible(true, &mut ctx);
        assert!(!rv.marking_read, "marked read from a stale sensor report");
        assert_eq!(rv.unread_bar_count(ctx.workspace), Some(Some(3)));
    }

    /// "Jump to first unread" loads older pages until it reaches `ls`, then
    /// selects the first unread message (without marking the room read).
    #[tokio::test]
    async fn jump_to_first_unread_loads_older_pages() {
        let mut ws = workspace();
        unread_room(&mut ws, 4);
        let sid = ServerId("s".into());
        let url = ServerUrl::parse("http://chat.test").unwrap();
        let images = Images::new(None);
        let prefs = UiPrefs::default();
        let mut ctx = UpdateCtx {
            server_id: &sid,
            server: &url,
            rid: "R1",
            workspace: &mut ws,
            session: None,
            images: &images,
            prefs: &prefs,
        };
        let (mut rv, _) = RoomView::open(&mut ctx);
        first_page(&mut rv, &mut ctx, unread_page()[1..].to_vec());
        let _ = ctx.workspace.take_changes();
        let _ = rv.set_visible(true, &mut ctx);
        let a = rv.timeline.jump_to_first_unread(&mut ctx);
        assert!(a.effects.iter().any(|e| matches!(e, Effect::LoadOlder)));
        assert_eq!(rv.timeline.selected(), None);
        // The older page arrives (its request is made here: no session).
        let (c, t) = ctx.workspace.begin_load_older_ticket("R1").unwrap();
        let _ = rv.update(
            Message::HistoryPage(
                c,
                t,
                Ok(vec![from_bob("old", 500_000), from_bob("u0", 1_500_000)]),
            ),
            &mut ctx,
        );
        let ch = ctx.workspace.take_changes();
        let _ = rv.on_changes(&ch, &mut ctx);
        assert_eq!(rv.timeline.selected(), Some("u0"));
        assert!(!rv.marking_read);
    }

    /// Runs `f` with a context for room R1 of `ws` (no session).
    fn in_room<R>(
        ws: &mut Workspace,
        prefs: &UiPrefs,
        f: impl FnOnce(&mut UpdateCtx<'_>) -> R,
    ) -> R {
        let sid = ServerId("s".into());
        let url = ServerUrl::parse("http://chat.test").unwrap();
        let images = Images::new(None);
        let mut ctx = UpdateCtx {
            server_id: &sid,
            server: &url,
            rid: "R1",
            workspace: ws,
            session: None,
            images: &images,
            prefs,
        };
        f(&mut ctx)
    }

    /// The parent `id` (sent at `ms`) of a thread the user starred, in the
    /// thread index as the sidebar's Favorites lists it.
    fn starred_head(ws: &mut Workspace, id: &str, ms: i64) -> RcMessage {
        let mut m = from_bob(id, ms);
        m.tcount = Some(2);
        m.starred = Some(vec![rocketchat::models::IdRef { id: "me".into() }]);
        ws.set_starred_threads(true);
        ws.apply_thread_parents(vec![m.clone()]);
        ws.set_thread_starred("R1", id, true);
        assert!(ws.thread_index().parent(id).is_some());
        m
    }

    /// The first history page is requested (`RoomView::open`), not here yet.
    fn page_in_flight(ws: &mut Workspace) -> (HistoryCursor, PageTicket) {
        ws.reset_room_timelines("R1");
        ws.begin_load_older_ticket("R1").unwrap()
    }

    fn deliver(
        rv: &mut RoomView,
        ctx: &mut UpdateCtx<'_>,
        ticket: (HistoryCursor, PageTicket),
        msgs: Vec<RcMessage>,
    ) {
        let _ = rv.update(Message::HistoryPage(ticket.0, ticket.1, Ok(msgs)), ctx);
    }

    /// What the app does after every update: the room sees the changes.
    fn settle(rv: &mut RoomView, ctx: &mut UpdateCtx<'_>) {
        let ch = ctx.workspace.take_changes();
        let _ = rv.on_changes(&ch, ctx);
    }

    /// Defect 2026-12-01: a starred thread opened from Favorites showed the
    /// room at its end. Its head is now shown once the first page is there.
    #[tokio::test]
    async fn thread_head_in_the_first_page_of_a_fresh_room() {
        let mut ws = workspace();
        let prefs = UiPrefs::default();
        in_room(&mut ws, &prefs, |ctx| {
            starred_head(ctx.workspace, "H", 1_500_000);
            let (mut rv, _) = RoomView::open(ctx);
            let ticket = page_in_flight(ctx.workspace);
            let _ = rv.show_thread_head("H", ctx);
            assert_eq!(rv.timeline.selected(), None, "waits for the page");
            assert!(rv.timeline.at_bottom());
            deliver(
                &mut rv,
                ctx,
                ticket,
                vec![
                    from_bob("old", 500_000),
                    from_bob("H", 1_500_000),
                    from_bob("n1", 2_000_000),
                    from_bob("n2", 3_000_000),
                ],
            );
            settle(&mut rv, ctx);
            assert_eq!(rv.timeline.selected(), Some("H"));
            assert!(!rv.timeline.at_bottom());
            assert!(!rv.timeline.below_view(ctx.workspace, "n2"));
        });
    }

    /// The head is older than the first page: older pages are loaded.
    #[tokio::test]
    async fn thread_head_older_than_the_first_page() {
        let mut ws = workspace();
        let prefs = UiPrefs::default();
        in_room(&mut ws, &prefs, |ctx| {
            starred_head(ctx.workspace, "H", 1_000_000);
            let (mut rv, _) = RoomView::open(ctx);
            let ticket = page_in_flight(ctx.workspace);
            let _ = rv.show_thread_head("H", ctx);
            deliver(
                &mut rv,
                ctx,
                ticket,
                vec![
                    from_bob("n1", 2_000_000),
                    from_bob("n2", 3_000_000),
                    from_bob("n3", 4_000_000),
                ],
            );
            // The older page is asked for (not run: no session here).
            let ch = ctx.workspace.take_changes();
            let a = rv.timeline.on_changes(&ch, ctx);
            assert!(a.effects.iter().any(|e| matches!(e, Effect::LoadOlder)));
            assert_eq!(rv.timeline.selected(), None);
            let ticket = ctx.workspace.begin_load_older_ticket("R1").unwrap();
            deliver(
                &mut rv,
                ctx,
                ticket,
                vec![from_bob("old", 500_000), from_bob("H", 1_000_000)],
            );
            settle(&mut rv, ctx);
            assert_eq!(rv.timeline.selected(), Some("H"));
            assert!(!rv.timeline.at_bottom());
            assert!(!rv.timeline.below_view(ctx.workspace, "n3"));
        });
    }

    /// An own message that waits to be sent can be older than the loaded
    /// history: it does not end the way to a message above that.
    #[tokio::test]
    async fn a_jump_goes_past_an_old_waiting_message() {
        for asked_before in [false, true] {
            let mut ws = workspace();
            let prefs = UiPrefs::default();
            in_room(&mut ws, &prefs, |ctx| {
                let (mut rv, _) = RoomView::open(ctx);
                let ticket = page_in_flight(ctx.workspace);
                let goal = RcDate::from_millis(1_000_000);
                if asked_before {
                    let _ = rv.timeline.jump_to("H", goal, ctx);
                }
                let page = vec![from_bob("n1", 2_000_000), from_bob("n2", 3_000_000)];
                deliver(&mut rv, ctx, ticket, page);
                ctx.workspace.add_pending(from_bob("waits", 100_000));
                let a = if asked_before {
                    let ch = ctx.workspace.take_changes();
                    rv.timeline.on_changes(&ch, ctx)
                } else {
                    rv.timeline.jump_to("H", goal, ctx)
                };
                assert!(
                    a.effects.iter().any(|e| matches!(e, Effect::LoadOlder)),
                    "asked before {asked_before}"
                );
                let ticket = ctx.workspace.begin_load_older_ticket("R1").unwrap();
                let page = vec![from_bob("old", 500_000), from_bob("H", 1_000_000)];
                deliver(&mut rv, ctx, ticket, page);
                settle(&mut rv, ctx);
                assert_eq!(rv.timeline.selected(), Some("H"));
            });
        }
    }

    /// The thread panel fetches the head at the same time as the room's
    /// first page and puts it into the room timeline (`Msg::Parent` →
    /// `apply_message`). Selected then, the view froze at it and the page
    /// pruned it: an empty room behind "N new messages".
    #[tokio::test]
    async fn thread_head_fetched_by_the_panel_before_the_first_page() {
        let mut ws = workspace();
        let prefs = UiPrefs::default();
        in_room(&mut ws, &prefs, |ctx| {
            let head = starred_head(ctx.workspace, "H", 1_000_000);
            let (mut rv, _) = RoomView::open(ctx);
            let ticket = page_in_flight(ctx.workspace);
            let _ = rv.show_thread_head("H", ctx);
            ctx.workspace.apply_message(head);
            settle(&mut rv, ctx);
            assert_eq!(rv.timeline.selected(), None, "waits for the page");
            deliver(
                &mut rv,
                ctx,
                ticket,
                vec![
                    from_bob("n1", 2_000_000),
                    from_bob("n2", 3_000_000),
                    from_bob("n3", 4_000_000),
                ],
            );
            let ch = ctx.workspace.take_changes();
            let a = rv.timeline.on_changes(&ch, ctx);
            assert!(a.effects.iter().any(|e| matches!(e, Effect::LoadOlder)));
            let ticket = ctx.workspace.begin_load_older_ticket("R1").unwrap();
            deliver(
                &mut rv,
                ctx,
                ticket,
                vec![from_bob("old", 500_000), from_bob("H", 1_000_000)],
            );
            settle(&mut rv, ctx);
            assert_eq!(rv.timeline.selected(), Some("H"));
            assert!(!rv.timeline.below_view(ctx.workspace, "n1"));
            assert!(!rv.timeline.below_view(ctx.workspace, "n3"));
        });
    }

    /// The room is open and scrolled elsewhere; without an index copy the
    /// head is taken from the timeline or fetched (the permalink path).
    #[tokio::test]
    async fn thread_head_in_an_open_room() {
        let mut ws = workspace();
        let prefs = UiPrefs::default();
        in_room(&mut ws, &prefs, |ctx| {
            starred_head(ctx.workspace, "H", 1_500_000);
            let (mut rv, _) = RoomView::open(ctx);
            first_page(
                &mut rv,
                ctx,
                vec![
                    from_bob("a", 500_000),
                    from_bob("H", 1_500_000),
                    from_bob("b", 2_000_000),
                    from_bob("c", 3_000_000),
                ],
            );
            settle(&mut rv, ctx);
            let _ = rv.timeline.jump_to("a", RcDate::from_millis(500_000), ctx);
            assert_eq!(rv.timeline.selected(), Some("a"));
            let _ = rv.show_thread_head("H", ctx);
            assert_eq!(rv.timeline.selected(), Some("H"));
            assert!(!rv.timeline.below_view(ctx.workspace, "c"));
            // Not indexed: the timeline's copy.
            let _ = rv.timeline.jump_to("a", RcDate::from_millis(500_000), ctx);
            let _ = rv.show_thread_head("b", ctx);
            assert_eq!(rv.timeline.selected(), Some("b"));
            // Not loaded either: fetched, then shown.
            let a = rv.show_thread_head("gone", ctx);
            assert_eq!(rv.timeline.selected(), Some("b"));
            assert!(a.effects.is_empty());
            let _ = rv.update(
                Message::Focused(Ok(Box::new(from_bob("c", 3_000_000)))),
                ctx,
            );
            assert_eq!(rv.timeline.selected(), Some("c"));
        });
    }

    /// A permalink to a message the client refuses (too large to load)
    /// says what a jump to a message it cannot find says.
    #[tokio::test]
    async fn permalink_to_a_refused_message_is_not_found() {
        let mut ws = workspace();
        let prefs = UiPrefs::default();
        in_room(&mut ws, &prefs, |ctx| {
            let (mut rv, _) = RoomView::open(ctx);
            let a = rv.update(
                Message::Focused(Err(crate::error::Failure::from(rocketchat::Error::Refused))),
                ctx,
            );
            let toast = a.effects.iter().find_map(|e| match e {
                Effect::Toast(kind, text, _) => Some((*kind, text.clone())),
                _ => None,
            });
            assert_eq!(
                toast,
                Some((
                    BannerKind::Info,
                    t!("room_timeline.jump_not_loaded").into_owned()
                ))
            );
        });
    }

    /// Review: an index copy of another room's message (the index never
    /// holds replies) is not shown; the head is fetched instead.
    #[tokio::test]
    async fn thread_head_ignores_another_rooms_index_copy() {
        use futures::StreamExt;
        let mut ws = workspace();
        let prefs = UiPrefs::default();
        let mut m = from_bob("H", 1_500_000);
        m.rid = "R2".into();
        m.tcount = Some(2);
        m.starred = Some(vec![rocketchat::models::IdRef { id: "me".into() }]);
        ws.set_starred_threads(true);
        ws.apply_thread_parents(vec![m]);
        assert!(ws.thread_index().parent("H").is_some());
        let task = in_room(&mut ws, &prefs, |ctx| {
            let (mut rv, _) = RoomView::open(ctx);
            first_page(&mut rv, ctx, vec![from_bob("a", 500_000)]);
            settle(&mut rv, ctx);
            let a = rv.show_thread_head("H", ctx);
            assert_eq!(rv.timeline.selected(), None);
            a.task
        });
        let out: Vec<_> = iced_runtime::task::into_stream(task)
            .expect("the head is fetched")
            .collect()
            .await;
        assert!(
            out.iter()
                .any(|a| matches!(a, iced_runtime::Action::Output(Message::Focused(_))))
        );
    }

    /// Opening at a thread's head marks the room read exactly as the other
    /// jumps (search, Activity: `show` of the message) do: not while held
    /// at the head, and under the Rocket.Chat rule only once the first
    /// unread message was seen at the bottom.
    #[tokio::test]
    async fn thread_head_reads_like_other_jumps() {
        #[derive(Debug, PartialEq)]
        struct Read {
            marking: bool,
            readable: bool,
            awaiting: bool,
            bar: Option<Option<u64>>,
        }
        /// The room held at the head, after "Jump to latest", after the
        /// first unread message (u1) showed.
        fn run(via_head: bool, mark_read_on_open: bool) -> [Read; 3] {
            let mut ws = workspace();
            unread_room(&mut ws, 3);
            let prefs = UiPrefs {
                mark_read_on_open,
                ..UiPrefs::default()
            };
            in_room(&mut ws, &prefs, |ctx| {
                let head = starred_head(ctx.workspace, "H", 500_000);
                let (mut rv, _) = RoomView::open(ctx);
                let ticket = page_in_flight(ctx.workspace);
                let _ = rv.set_visible(true, ctx);
                let _ = if via_head {
                    rv.show_thread_head("H", ctx)
                } else {
                    rv.show(head, ctx)
                };
                let mut page = unread_page();
                page[0] = from_bob("H", 500_000);
                deliver(&mut rv, ctx, ticket, page);
                let _ = rv.set_visible(true, ctx);
                settle(&mut rv, ctx);
                let _ = rv.set_visible(true, ctx);
                assert_eq!(rv.timeline.selected(), Some("H"));
                let state = |rv: &RoomView, ws: &Workspace| Read {
                    marking: rv.marking_read,
                    readable: rv.readable(ws),
                    awaiting: rv.awaiting_first_unread(ws),
                    bar: rv.unread_bar_count(ws),
                };
                let held = state(&rv, ctx.workspace);
                let a = rv.timeline.update(timeline::Message::JumpToLatest, ctx);
                let _ = rv.handle_effects(a.map(Message::Timeline), ctx);
                let _ = rv.set_visible(true, ctx);
                let latest = state(&rv, ctx.workspace);
                sensor_shows(&mut rv, ctx, "u1");
                let _ = rv.set_visible(true, ctx);
                [held, latest, state(&rv, ctx.workspace)]
            })
        }
        for on_open in [false, true] {
            let [held, latest, seen] = run(true, on_open);
            assert_eq!([&held, &latest, &seen], run(false, on_open).each_ref());
            let marked_on_open = Read {
                marking: true,
                readable: true,
                awaiting: false,
                bar: None,
            };
            if on_open {
                assert_eq!(
                    held,
                    Read {
                        readable: false,
                        ..marked_on_open
                    }
                );
                assert_eq!(latest, marked_on_open);
                assert_eq!(seen, marked_on_open);
            } else {
                let waiting = Read {
                    marking: false,
                    readable: false,
                    awaiting: true,
                    bar: Some(Some(3)),
                };
                assert_eq!(held, waiting);
                assert_eq!(latest, waiting, "the first unread was not seen");
                assert!(seen.marking && seen.readable && !seen.awaiting, "{seen:?}");
            }
        }
    }

    /// A jump from the bottom to a message far above it: the next frame
    /// reports the grown list at offset 0 from the bottom (the scrollable
    /// publishes every viewport change). That is no return to the bottom:
    /// the view stays held at the target and its row stays built.
    #[tokio::test]
    async fn a_deep_jump_survives_the_next_frame() {
        use iced::advanced::widget::Operation;
        use iced::{Rectangle, mouse};
        use iced_runtime::user_interface::{Cache, UserInterface};
        struct Find(iced::widget::Id, Option<Rectangle>);
        impl Operation for Find {
            fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
                operate(self);
            }
            fn container(&mut self, id: Option<&iced::widget::Id>, bounds: Rectangle) {
                if id == Some(&self.0) {
                    self.1 = Some(bounds);
                }
            }
        }
        let mut ws = workspace();
        let sid = ServerId("s".into());
        let url = ServerUrl::parse("http://chat.test").unwrap();
        let images = Images::new(None);
        let prefs = UiPrefs::default();
        let mut renderer = iced::Renderer::Secondary(iced_tiny_skia::Renderer::new(
            rustket_ui::theme::font_regular(),
            iced::Pixels(rustket_ui::theme::TEXT_BODY),
        ));
        let size = iced::Size::new(1000.0, 700.0);
        // One frame: build, redraw, hand what the widgets published back.
        let frame = |rv: &mut RoomView,
                     ws: &mut Workspace,
                     cache: Cache,
                     renderer: &mut iced::Renderer|
         -> (Cache, Option<Rectangle>) {
            let vctx = view_ctx(ws, &sid, &url, &images, &prefs);
            let mut ui = UserInterface::build(rv.view(&vctx), size, cache, renderer);
            let mut msgs = Vec::new();
            let _ = ui.update(
                &[iced::Event::Window(iced::window::Event::RedrawRequested(
                    std::time::Instant::now(),
                ))],
                mouse::Cursor::Unavailable,
                renderer,
                &mut iced::advanced::clipboard::Null,
                &mut msgs,
            );
            let mut find = Find(timeline::row_id("m030"), None);
            ui.operate(renderer, &mut find);
            let cache = ui.into_cache();
            in_room(ws, &prefs, |ctx| {
                for m in msgs {
                    let _ = rv.update(m, ctx);
                }
            });
            (cache, find.1)
        };
        let mut rv = in_room(&mut ws, &prefs, |ctx| {
            let (mut rv, _) = RoomView::open(ctx);
            let page = (0..150)
                .map(|i| {
                    let mut m = from_bob(&format!("m{i:03}"), 1_000_000 + i * 60_000);
                    m.msg = format!("message number {i} about the release notes");
                    m
                })
                .collect();
            first_page(&mut rv, ctx, page);
            settle(&mut rv, ctx);
            let _ = rv.set_visible(true, ctx);
            rv
        });
        let (cache, _) = frame(&mut rv, &mut ws, Cache::default(), &mut renderer);
        let (cache, _) = frame(&mut rv, &mut ws, cache, &mut renderer);
        assert!(rv.timeline.at_bottom());
        in_room(&mut ws, &prefs, |ctx| {
            let _ = rv
                .timeline
                .jump_to("m030", RcDate::from_millis(1_000_000 + 30 * 60_000), ctx);
        });
        assert!(!rv.timeline.at_bottom());
        let (cache, row) = frame(&mut rv, &mut ws, cache, &mut renderer);
        let (_, again) = frame(&mut rv, &mut ws, cache, &mut renderer);
        assert_eq!(rv.timeline.selected(), Some("m030"));
        assert!(!rv.timeline.at_bottom(), "released by the layout report");
        assert!(rv.timeline.window() >= 119 + 40, "{}", rv.timeline.window());
        assert!(row.is_some() && again.is_some(), "the target row is built");
    }

    /// Review: a jump to a message in the last screen of a room
    /// that was not open (Activity, search: a recent mention). The reveal
    /// stays at the bottom and the room's first frames report offset 0,
    /// which the hold ignores: the room stayed held and unread with its end
    /// on screen. The reveal's offset ends the hold as a report did before.
    #[tokio::test]
    async fn a_shallow_jump_in_a_fresh_room_ends_at_the_bottom() {
        use futures::{FutureExt, StreamExt};
        use iced::mouse;
        use iced_runtime::user_interface::{Cache, UserInterface};
        let mut ws = workspace();
        let sid = ServerId("s".into());
        let url = ServerUrl::parse("http://chat.test").unwrap();
        let images = Images::new(None);
        let prefs = UiPrefs {
            mark_read_on_open: true,
            ..UiPrefs::default()
        };
        let mut renderer = iced::Renderer::Secondary(iced_tiny_skia::Renderer::new(
            rustket_ui::theme::font_regular(),
            iced::Pixels(rustket_ui::theme::TEXT_BODY),
        ));
        let size = iced::Size::new(1000.0, 700.0);
        // One frame: build, redraw, run `task`'s widget operations like the
        // runtime, hand what the widgets and the task published back.
        let frame = |rv: &mut RoomView,
                     ws: &mut Workspace,
                     cache: Cache,
                     renderer: &mut iced::Renderer,
                     task: Task<Message>|
         -> Cache {
            let vctx = view_ctx(ws, &sid, &url, &images, &prefs);
            let mut ui = UserInterface::build(rv.view(&vctx), size, cache, renderer);
            let mut msgs = Vec::new();
            let _ = ui.update(
                &[iced::Event::Window(iced::window::Event::RedrawRequested(
                    std::time::Instant::now(),
                ))],
                mouse::Cursor::Unavailable,
                renderer,
                &mut iced::advanced::clipboard::Null,
                &mut msgs,
            );
            if let Some(mut stream) = iced_runtime::task::into_stream(task) {
                // A `Task::done` (also each `map`) yields once before its
                // value: many idle polls in a row mean nothing more comes.
                let mut idle = 0;
                while idle < 16 {
                    let action = match stream.next().now_or_never() {
                        Some(Some(action)) => action,
                        Some(None) => break,
                        None => {
                            idle += 1;
                            continue;
                        }
                    };
                    idle = 0;
                    match action {
                        iced_runtime::Action::Widget(op) => {
                            let mut current = Some(op);
                            while let Some(mut op) = current.take() {
                                ui.operate(renderer, op.as_mut());
                                if let iced::advanced::widget::operation::Outcome::Chain(next) =
                                    op.finish()
                                {
                                    current = Some(next);
                                }
                            }
                        }
                        iced_runtime::Action::Output(m) => msgs.push(m),
                        _ => {}
                    }
                }
            }
            let cache = ui.into_cache();
            in_room(ws, &prefs, |ctx| {
                for m in msgs {
                    let _ = rv.update(m, ctx);
                }
                let _ = rv.set_visible(true, ctx);
            });
            cache
        };
        unread_room(&mut ws, 2);
        let page: Vec<RcMessage> = (0..150)
            .map(|i| {
                let mut m = from_bob(&format!("m{i:03}"), 1_000_000 + i * 60_000);
                m.msg = format!("message number {i} about the release notes");
                m
            })
            .collect();
        let target = page[148].clone();
        let mut rv = in_room(&mut ws, &prefs, |ctx| {
            let (mut rv, _) = RoomView::open(ctx);
            let ticket = page_in_flight(ctx.workspace);
            let _ = rv.set_visible(true, ctx);
            let _ = rv.show(target, ctx);
            deliver(&mut rv, ctx, ticket, page);
            settle(&mut rv, ctx);
            let _ = rv.set_visible(true, ctx);
            rv
        });
        assert_eq!(rv.timeline.selected(), Some("m148"));
        assert!(!rv.timeline.at_bottom());
        let mut cache = Cache::default();
        for _ in 0..3 {
            cache = frame(&mut rv, &mut ws, cache, &mut renderer, Task::none());
        }
        assert!(!rv.timeline.at_bottom(), "held through the layout reports");
        // The reveal (60 ms after the jump) finds the row at the bottom.
        let reveal = in_room(&mut ws, &prefs, |ctx| {
            rv.update(
                Message::Timeline(timeline::Message::Reveal("m148".into())),
                ctx,
            )
            .task
        });
        let cache = frame(&mut rv, &mut ws, cache, &mut renderer, reveal);
        let _ = frame(&mut rv, &mut ws, cache, &mut renderer, Task::none());
        assert_eq!(rv.timeline.selected(), Some("m148"));
        assert!(rv.timeline.at_bottom(), "the end is on screen: it follows");
        assert!(rv.readable(&ws));
    }

    /// The jumped-to message is highlighted at the timeline's width: in a
    /// plain `container` (a `lazy` row hints `Shrink`) it collapsed to its
    /// side padding with the text wrapped at zero width, and the timeline
    /// showed a narrow tinted strip until the highlight ended (Activity →
    /// a mention).
    #[tokio::test]
    async fn jumped_to_row_keeps_the_timeline_width() {
        use iced::Rectangle;
        use iced::advanced::widget::Operation;
        use iced_runtime::user_interface::{Cache, UserInterface};
        struct Find(iced::widget::Id, Option<Rectangle>);
        impl Operation for Find {
            fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
                operate(self);
            }
            fn container(&mut self, id: Option<&iced::widget::Id>, bounds: Rectangle) {
                if id == Some(&self.0) {
                    self.1 = Some(bounds);
                }
            }
        }
        let mut ws = workspace();
        let sid = ServerId("s".into());
        let url = ServerUrl::parse("http://chat.test").unwrap();
        let images = Images::new(None);
        let prefs = UiPrefs::default();
        let mut ctx = UpdateCtx {
            server_id: &sid,
            server: &url,
            rid: "R1",
            workspace: &mut ws,
            session: None,
            images: &images,
            prefs: &prefs,
        };
        let (mut rv, _) = RoomView::open(&mut ctx);
        for (id, ms) in [("a", 1_000_000), ("b", 2_000_000), ("c", 3_000_000)] {
            let mut m = from_bob(id, ms);
            m.msg = "could you please review the release notes before the deploy".into();
            ctx.workspace.apply_message(m);
        }
        let _ = rv
            .timeline
            .jump_to("b", RcDate::from_millis(2_000_000), &mut ctx);
        assert_eq!(rv.timeline.selected(), Some("b"));
        let vctx = view_ctx(&ws, &sid, &url, &images, &prefs);
        let mut renderer = iced::Renderer::Secondary(iced_tiny_skia::Renderer::new(
            rustket_ui::theme::font_regular(),
            iced::Pixels(rustket_ui::theme::TEXT_BODY),
        ));
        let mut ui = UserInterface::build(
            rv.view(&vctx),
            iced::Size::new(1000.0, 700.0),
            Cache::default(),
            &mut renderer,
        );
        let mut find = Find(timeline::row_id("b"), None);
        ui.operate(&renderer, &mut find);
        let row = find.1.expect("highlighted row");
        assert!(row.width >= 980.0, "{row:?}");
        assert!(row.height < 120.0, "{row:?}");
    }

    /// Review: the automatic read mark cleared unread threads
    /// (`readThreads: true`) and, with `{rid}` only, an alert kept by unread
    /// threads would be marked again and again.
    #[test]
    fn unread_threads_do_not_trigger_the_automatic_read() {
        let mut ws = workspace();
        unread_sub(&mut ws, 0, Some(vec!["P".into()]));
        let sid = ServerId("s".into());
        let url = ServerUrl::parse("http://chat.test").unwrap();
        let images = Images::new(None);
        let prefs = UiPrefs::default();
        let mut ctx = UpdateCtx {
            server_id: &sid,
            server: &url,
            rid: "R1",
            workspace: &mut ws,
            session: None,
            images: &images,
            prefs: &prefs,
        };
        let (rv, _) = RoomView::open(&mut ctx);
        assert!(!rv.wants_auto_read(ctx.workspace));
        // An alert without unread threads is still read.
        unread_sub(ctx.workspace, 0, None);
        let mut sub = ctx.workspace.subscription("R1").unwrap().clone();
        sub.alert = true;
        ctx.workspace
            .apply_subscription(rustket_core::Change::Updated, sub);
        assert!(rv.wants_auto_read(ctx.workspace));
    }

    /// Review: the explicit "Mark as read" waits for an automatic mark in
    /// flight instead of being dropped.
    #[test]
    fn explicit_mark_read_is_not_dropped() {
        let mut ws = workspace();
        let sid = ServerId("s".into());
        let url = ServerUrl::parse("http://chat.test").unwrap();
        let images = Images::new(None);
        let prefs = UiPrefs::default();
        let mut ctx = UpdateCtx {
            server_id: &sid,
            server: &url,
            rid: "R1",
            workspace: &mut ws,
            session: None,
            images: &images,
            prefs: &prefs,
        };
        let (mut rv, _) = RoomView::open(&mut ctx);
        let _ = rv.mark_all_read(&mut ctx);
        assert!(rv.marking_read, "explicit: also while hidden");
        let _ = rv.handle_effects(Action::effect(Effect::MarkAllRead), &mut ctx);
        assert!(rv.read_all_again);
        let _ = rv.update(Message::MarkedRead(Ok(())), &mut ctx);
        assert!(rv.marking_read && !rv.read_all_again);
    }

    /// Review: the unread divider stayed where it was when the room opened;
    /// while the room is not looked at it follows the server's `ls`.
    #[test]
    fn unread_divider_follows_ls_while_hidden() {
        let mut ws = workspace();
        let mut sub = ws.subscription("R1").unwrap().clone();
        sub.ls = RcDate::from_millis(1_000_000);
        ws.apply_subscription(rustket_core::Change::Updated, sub);
        let sid = ServerId("s".into());
        let url = ServerUrl::parse("http://chat.test").unwrap();
        let images = Images::new(None);
        let prefs = UiPrefs::default();
        let mut ctx = UpdateCtx {
            server_id: &sid,
            server: &url,
            rid: "R1",
            workspace: &mut ws,
            session: None,
            images: &images,
            prefs: &prefs,
        };
        let (mut rv, _) = RoomView::open(&mut ctx);
        let since = |ws: &Workspace| ws.timeline("R1").unwrap().unread_since();
        let read_at = |ws: &mut Workspace, ms: i64, unread: u64| {
            let mut sub = ws.subscription("R1").unwrap().clone();
            sub.ls = RcDate::from_millis(ms);
            sub.unread = unread;
            sub.alert = unread > 0;
            ws.apply_subscription(rustket_core::Change::Updated, sub);
            ws.take_changes()
        };
        let _ = rv.set_visible(true, &mut ctx);
        // Looked at: the divider stays.
        let ch = read_at(ctx.workspace, 2_000_000, 1);
        let _ = rv.on_changes(&ch, &mut ctx);
        assert_eq!(since(ctx.workspace), RcDate::from_millis(1_000_000));
        // In the background it follows the last read mark.
        let _ = rv.set_visible(false, &mut ctx);
        let ch = read_at(ctx.workspace, 3_000_000, 2);
        let _ = rv.on_changes(&ch, &mut ctx);
        assert_eq!(since(ctx.workspace), RcDate::from_millis(3_000_000));
        // A read room (unread 0) keeps the mark of what arrived meanwhile.
        let ch = read_at(ctx.workspace, 4_000_000, 0);
        let _ = rv.on_changes(&ch, &mut ctx);
        assert_eq!(since(ctx.workspace), RcDate::from_millis(3_000_000));
    }

    /// Review: clicking the summary of the open thread closed it.
    #[test]
    fn opening_the_open_thread_keeps_it() {
        let mut ws = workspace();
        let sid = ServerId("s".into());
        let url = ServerUrl::parse("http://chat.test").unwrap();
        let images = Images::new(None);
        let prefs = UiPrefs::default();
        let mut ctx = UpdateCtx {
            server_id: &sid,
            server: &url,
            rid: "R1",
            workspace: &mut ws,
            session: None,
            images: &images,
            prefs: &prefs,
        };
        let (mut rv, _) = RoomView::open(&mut ctx);
        let open = || Action::effect(Effect::OpenPanel(panel::Kind::Thread("P".into())));
        let _ = rv.handle_effects(open(), &mut ctx);
        let g = rv.panel.generation();
        let _ = rv.handle_effects(open(), &mut ctx);
        assert_eq!(rv.panel.kind(), Some(&panel::Kind::Thread("P".into())));
        assert_eq!(rv.panel.generation(), g, "the same view");
        // Header buttons still toggle other panels.
        let pinned = || Action::effect(Effect::OpenPanel(panel::Kind::Pinned));
        let _ = rv.handle_effects(pinned(), &mut ctx);
        let _ = rv.handle_effects(pinned(), &mut ctx);
        assert_eq!(rv.panel.kind(), None);
    }

    fn view_ctx<'a>(
        ws: &'a Workspace,
        sid: &'a ServerId,
        url: &'a ServerUrl,
        images: &'a Images,
        prefs: &'a UiPrefs,
    ) -> ViewCtx<'a> {
        ViewCtx {
            server_id: sid,
            server: url,
            rid: "R1",
            workspace: ws,
            images,
            prefs,
            connected: true,
            panel: None,
            uncovered: 0,
            now: std::time::Instant::now(),
        }
    }

    /// The room as the app shows it: under the connection strip, a dialog
    /// and the toasts (`App::view`).
    fn in_app<'a>(
        rv: &'a RoomView,
        ctx: &ViewCtx<'a>,
        toasts: &'a [rustket_ui::widget::Toast<Message>],
        strip: bool,
        dialog: bool,
    ) -> Element<'a, Message> {
        use rustket_ui::widget::text;
        let strip = strip.then(|| text("offline").into());
        let base = rustket_ui::widget::above(strip, 0.0, rv.view(ctx)).into();
        let overlay = dialog.then(|| (String::from("app"), text("dialog").into()));
        let dismiss = dialog.then_some(Message::Timeline(timeline::Message::JumpToLatest));
        // The call layer: the call dialog's modal over the app modal.
        let calls = |c: Element<'a, Message>| rustket_ui::widget::modal(c, None, None);
        crate::app::layered(base, overlay, dismiss, calls, Vec::new(), toasts, |_| {
            Message::Timeline(timeline::Message::JumpToLatest)
        })
    }

    /// Opening a panel used to turn the room's body from the room column into
    /// a row (or a stack for the expanded thread) around it, rebuilding the
    /// timeline (scroll offset) and the composer (focus); expanding or
    /// collapsing the thread rebuilt the panel. Toasts, dialogs and the
    /// connection strip must not touch either.
    #[test]
    fn room_keeps_timeline_and_editor_trees() {
        use crate::tree_probe::{assert_first_kept, assert_kept, scrollable_tag, text_editor_tag};
        use iced::advanced::widget::Tree;
        use rustket_ui::widget::{BannerKind, Toast};
        let mut ws = workspace();
        let sid = ServerId("s".into());
        let url = ServerUrl::parse("http://chat.test").unwrap();
        let images = Images::new(None);
        let prefs = UiPrefs::default();
        let uctx = |ws: &mut Workspace, f: &mut dyn FnMut(&mut UpdateCtx<'_>)| {
            let mut ctx = UpdateCtx {
                server_id: &sid,
                server: &url,
                rid: "R1",
                workspace: ws,
                session: None,
                images: &images,
                prefs: &prefs,
            };
            f(&mut ctx);
        };
        let mut rv = None;
        uctx(&mut ws, &mut |ctx| rv = Some(RoomView::open(ctx).0));
        let mut rv = rv.unwrap();
        ws.apply_message(message("a", 1_000_000));
        ws.apply_message(message("b", 2_000_000));
        let mut p = message("P", 3_000_000);
        p.tcount = Some(0);
        ws.apply_message(p);
        let toast = [Toast {
            id: 1,
            kind: BannerKind::Info,
            title: "toast".into(),
            body: String::new(),
            action: None,
        }];
        let (s, ed) = (scrollable_tag(), text_editor_tag());
        let mut tree = {
            let ctx = view_ctx(&ws, &sid, &url, &images, &prefs);
            Tree::new(in_app(&rv, &ctx, &[], false, false).as_widget())
        };
        type Step<'s> = (&'s str, bool, bool, bool, Option<Effect>);
        let open = |k: panel::Kind| Some(Effect::OpenPanel(k));
        let steps: Vec<Step<'_>> = vec![
            ("toast", true, false, false, None),
            ("dialog", true, false, true, None),
            ("strip", true, true, true, None),
            ("layers gone", false, false, false, None),
            (
                "members panel",
                false,
                false,
                false,
                open(panel::Kind::Members),
            ),
            (
                "thread panel",
                false,
                false,
                false,
                open(panel::Kind::Thread("P".into())),
            ),
        ];
        for (step, toasts, strip, dialog, effect) in steps {
            if let Some(e) = effect {
                uctx(&mut ws, &mut |ctx| {
                    let _ = rv.handle_effects(Action::effect(e.clone()), ctx);
                    let g = rv.panel.generation();
                    let _ = rv.update(Message::Panel(panel::Message::Activate(g)), ctx);
                });
            }
            let ctx = view_ctx(&ws, &sid, &url, &images, &prefs);
            let list: &[Toast<Message>] = if toasts { &toast } else { &[] };
            let view = in_app(&rv, &ctx, list, strip, dialog);
            // The room's timeline and composer come first; another panel
            // replaces the previous panel's widgets.
            assert_first_kept(&mut tree, &view, s, 1, step);
            assert_first_kept(&mut tree, &view, ed, 1, step);
        }
        // The thread shows its composer: expanding and collapsing it keeps
        // both editors (and the scrollables).
        assert_eq!(crate::tree_probe::states(&tree, ed).len(), 2);
        for step in ["expanded", "collapsed"] {
            let g = rv.panel.generation();
            let m = Message::Panel(panel::Message::Body(
                g,
                panel::BodyMsg::Thread(panel::thread::Msg::ToggleExpand),
            ));
            uctx(&mut ws, &mut |ctx| {
                let _ = rv.update(m.clone(), ctx);
            });
            let ctx = view_ctx(&ws, &sid, &url, &images, &prefs);
            let view = in_app(&rv, &ctx, &[], false, false);
            assert_kept(&mut tree, &view, s, step);
            assert_kept(&mut tree, &view, ed, step);
        }
        assert!(!rv.panel.expanded());
        uctx(&mut ws, &mut |ctx| {
            let _ = rv.update(Message::Panel(panel::Message::Close), ctx);
        });
        let ctx = view_ctx(&ws, &sid, &url, &images, &prefs);
        let view = in_app(&rv, &ctx, &[], false, false);
        // The room's own editor and timeline survive closing the panel.
        let before = crate::tree_probe::states(&tree, ed);
        tree.diff(view.as_widget());
        assert_eq!(crate::tree_probe::states(&tree, ed), before[..1]);
    }

    /// Review: a history reload that arrived while the room was hidden
    /// counted the messages that came in meanwhile as seen, so the room was
    /// not marked read when shown again.
    #[test]
    fn reload_while_hidden_is_marked_when_shown() {
        let mut ws = workspace();
        // Unread when opened: the open marks it once shown.
        unread_sub(&mut ws, 1, None);
        let sid = ServerId("s".into());
        let url = ServerUrl::parse("http://chat.test").unwrap();
        let images = Images::new(None);
        let prefs = UiPrefs::default();
        let mut ctx = UpdateCtx {
            server_id: &sid,
            server: &url,
            rid: "R1",
            workspace: &mut ws,
            session: None,
            images: &images,
            prefs: &prefs,
        };
        let (mut rv, _) = RoomView::open(&mut ctx);
        first_page(&mut rv, &mut ctx, Vec::new());
        let _ = rv.set_visible(true, &mut ctx);
        assert!(rv.marking_read);
        let _ = rv.update(Message::MarkedRead(Ok(())), &mut ctx);
        // Hidden (Settings page, other server, unfocused window).
        let _ = rv.set_visible(false, &mut ctx);
        ctx.workspace.apply_message(from_bob("b", 2_000_000));
        unread_sub(ctx.workspace, 1, None);
        // The room timeline is reset and reloaded (RoomReset / resync) while hidden.
        ctx.workspace.reset_room_timelines("R1");
        let (c, t) = ctx.workspace.begin_load_older_ticket("R1").unwrap();
        let _ = rv.update(
            Message::HistoryPage(c, t, Ok(vec![from_bob("b", 2_000_000)])),
            &mut ctx,
        );
        let _ = rv.set_visible(true, &mut ctx);
        assert_eq!(ctx.workspace.subscription("R1").unwrap().unread, 1);
        assert!(
            rv.marking_read,
            "shown again with unread=1 but not marked read"
        );
    }

    /// Review: a message that arrived (and made the room unread) before the
    /// first history page of a room that was read when opened was counted
    /// as seen by the page: once its row showed at the bottom nothing
    /// marked the room read, and no unread bar showed either.
    #[test]
    fn message_before_the_first_page_is_marked_once_seen() {
        let mut ws = workspace();
        unread_room(&mut ws, 0);
        let sid = ServerId("s".into());
        let url = ServerUrl::parse("http://chat.test").unwrap();
        let images = Images::new(None);
        let prefs = UiPrefs::default();
        let mut ctx = UpdateCtx {
            server_id: &sid,
            server: &url,
            rid: "R1",
            workspace: &mut ws,
            session: None,
            images: &images,
            prefs: &prefs,
        };
        let (mut rv, _) = RoomView::open(&mut ctx);
        assert!(!rv.read_on_show);
        let _ = rv.set_visible(true, &mut ctx);
        // Bob's message and the unread subscription come before the page.
        ctx.workspace.apply_message(from_bob("m", 2_000_000));
        unread_room(ctx.workspace, 1);
        let _ = ctx.workspace.take_changes();
        assert!(rv.wants_auto_read(ctx.workspace));
        let _ = rv.mark_read(&mut ctx);
        // `App::after_update` tells the room after every update.
        let _ = rv.set_visible(true, &mut ctx);
        assert!(!rv.marking_read, "nothing loaded yet");
        // The first page of the open (same timeline epoch).
        let (c, t) = ctx.workspace.begin_load_older_ticket("R1").unwrap();
        let _ = rv.update(
            Message::HistoryPage(
                c,
                t,
                Ok(vec![from_bob("old", 500_000), from_bob("m", 2_000_000)]),
            ),
            &mut ctx,
        );
        let ch = ctx.workspace.take_changes();
        let _ = rv.on_changes(&ch, &mut ctx);
        assert!(rv.wants_auto_read(ctx.workspace), "the page swallowed m");
        let _ = rv.mark_read(&mut ctx);
        let _ = rv.set_visible(true, &mut ctx);
        assert!(!rv.marking_read, "m not on screen yet");
        sensor_shows(&mut rv, &mut ctx, "m");
        let _ = rv.set_visible(true, &mut ctx);
        assert!(rv.marking_read, "m seen at the bottom but not marked read");
    }

    /// The first page holds a message that the subscription does not count yet:
    /// the page counted as read, and once the server had counted the message
    /// nothing marked it.
    #[test]
    fn message_of_the_first_page_that_is_counted_later_is_marked() {
        let mut ws = workspace();
        unread_room(&mut ws, 0);
        let sid = ServerId("s".into());
        let url = ServerUrl::parse("http://chat.test").unwrap();
        let images = Images::new(None);
        let prefs = UiPrefs::default();
        let mut ctx = UpdateCtx {
            server_id: &sid,
            server: &url,
            rid: "R1",
            workspace: &mut ws,
            session: None,
            images: &images,
            prefs: &prefs,
        };
        let (mut rv, _) = RoomView::open(&mut ctx);
        let _ = rv.set_visible(true, &mut ctx);
        let (c, t) = ctx.workspace.begin_load_older_ticket("R1").unwrap();
        let _ = rv.update(
            Message::HistoryPage(
                c,
                t,
                Ok(vec![from_bob("old", 500_000), from_bob("m", 2_000_000)]),
            ),
            &mut ctx,
        );
        let ch = ctx.workspace.take_changes();
        let _ = rv.on_changes(&ch, &mut ctx);
        let _ = rv.set_visible(true, &mut ctx);
        assert!(!rv.marking_read, "the server says it is read");
        unread_room(ctx.workspace, 1);
        let ch = ctx.workspace.take_changes();
        let _ = rv.on_changes(&ch, &mut ctx);
        assert!(rv.wants_auto_read(ctx.workspace), "the page swallowed m");
        let _ = rv.mark_read(&mut ctx);
        let _ = rv.set_visible(true, &mut ctx);
        assert!(!rv.marking_read, "m not on screen yet");
        sensor_shows(&mut rv, &mut ctx, "m");
        let _ = rv.set_visible(true, &mut ctx);
        assert!(rv.marking_read, "m seen at the bottom but not marked read");
    }

    /// The same with read receipts on, when an unread thread holds the alert too;
    /// and a room marked as unread elsewhere by its last message, a join that
    /// never made it unread, stays so.
    #[test]
    fn the_first_page_counts_as_read_until_the_server_says_otherwise() {
        for (receipts, join, due) in [
            (true, false, true),
            (false, false, false),
            (false, true, false),
        ] {
            let mut ws = workspace();
            unread_room(&mut ws, 0);
            if receipts {
                ws.apply_setting(
                    rustket_core::Change::Updated,
                    rocketchat::models::Setting {
                        id: "Message_Read_Receipt_Enabled".into(),
                        value: serde_json::json!(true),
                        ..Default::default()
                    },
                );
                assert!(ws.settings().read_receipts_enabled());
            }
            let sid = ServerId("s".into());
            let url = ServerUrl::parse("http://chat.test").unwrap();
            let images = Images::new(None);
            let prefs = UiPrefs::default();
            let mut ctx = UpdateCtx {
                server_id: &sid,
                server: &url,
                rid: "R1",
                workspace: &mut ws,
                session: None,
                images: &images,
                prefs: &prefs,
            };
            let (mut rv, _) = RoomView::open(&mut ctx);
            let _ = rv.set_visible(true, &mut ctx);
            let mut last = from_bob("m", 2_000_000);
            last.t = join.then(|| "uj".to_owned());
            let (c, t) = ctx.workspace.begin_load_older_ticket("R1").unwrap();
            let page = Ok(vec![from_bob("old", 500_000), last]);
            let _ = rv.update(Message::HistoryPage(c, t, page), &mut ctx);
            assert_eq!(rv.marked_upto.get(), Some(2_000_000));
            if join {
                let mut sub = ctx.workspace.subscription("R1").unwrap().clone();
                sub.ls = RcDate::from_millis(1_999_999);
                (sub.unread, sub.alert) = (1, true);
                ctx.workspace
                    .apply_subscription(rustket_core::Change::Updated, sub);
            } else {
                unread_sub(ctx.workspace, 0, Some(vec!["t".into()]));
            }
            let ch = ctx.workspace.take_changes();
            let _ = rv.on_changes(&ch, &mut ctx);
            assert_eq!(rv.wants_auto_read(ctx.workspace), due, "{receipts} {join}");
        }
    }

    /// Review: a failed automatic mark was never retried: the room stayed
    /// unread on the server while it was read on screen.
    #[test]
    fn failed_mark_is_retried() {
        let mut ws = workspace();
        // Unread when opened: the open marks it once shown.
        unread_sub(&mut ws, 1, None);
        let sid = ServerId("s".into());
        let url = ServerUrl::parse("http://chat.test").unwrap();
        let images = Images::new(None);
        let prefs = UiPrefs::default();
        let mut ctx = UpdateCtx {
            server_id: &sid,
            server: &url,
            rid: "R1",
            workspace: &mut ws,
            session: None,
            images: &images,
            prefs: &prefs,
        };
        let (mut rv, _) = RoomView::open(&mut ctx);
        first_page(&mut rv, &mut ctx, Vec::new());
        let _ = rv.set_visible(true, &mut ctx);
        let _ = rv.update(Message::MarkedRead(Ok(())), &mut ctx);
        ctx.workspace.apply_message(from_bob("b", 2_000_000));
        unread_sub(ctx.workspace, 1, None);
        assert!(rv.wants_auto_read(ctx.workspace));
        let _ = rv.mark_read(&mut ctx);
        assert!(rv.marking_read);
        let _ = rv.update(
            Message::MarkedRead(Err(Failure::from(no_session()))),
            &mut ctx,
        );
        // Server still says unread=1; the next check does not mark again.
        let _ = rv.set_visible(false, &mut ctx);
        let _ = rv.set_visible(true, &mut ctx);
        assert!(rv.marking_read, "failed mark not retried (unread stays 1)");
    }

    /// Review: same while the room is shown and readable: a reset + reload
    /// swallowed the read mark of the messages it brought.
    #[test]
    fn reload_while_readable_is_marked() {
        let mut ws = workspace();
        // Unread when opened: the open marks it once shown.
        unread_sub(&mut ws, 1, None);
        let sid = ServerId("s".into());
        let url = ServerUrl::parse("http://chat.test").unwrap();
        let images = Images::new(None);
        let prefs = UiPrefs::default();
        let mut ctx = UpdateCtx {
            server_id: &sid,
            server: &url,
            rid: "R1",
            workspace: &mut ws,
            session: None,
            images: &images,
            prefs: &prefs,
        };
        let (mut rv, _) = RoomView::open(&mut ctx);
        first_page(&mut rv, &mut ctx, Vec::new());
        let _ = rv.set_visible(true, &mut ctx);
        let _ = rv.update(Message::MarkedRead(Ok(())), &mut ctx);
        // Resync: the timeline is reset, the subscription says unread=1.
        ctx.workspace.reset_room_timelines("R1");
        unread_sub(ctx.workspace, 1, None);
        let ch = ctx.workspace.take_changes();
        let _ = rv.on_changes(&ch, &mut ctx);
        if rv.wants_auto_read(ctx.workspace) {
            let _ = rv.mark_read(&mut ctx);
        }
        assert!(!rv.marking_read, "nothing loaded yet");
        let (c, t) = ctx.workspace.begin_load_older_ticket("R1").unwrap();
        let _ = rv.update(
            Message::HistoryPage(c, t, Ok(vec![from_bob("b", 2_000_000)])),
            &mut ctx,
        );
        let ch = ctx.workspace.take_changes();
        let _ = rv.on_changes(&ch, &mut ctx);
        // What App::after_update does next:
        if rv.wants_auto_read(ctx.workspace) {
            let _ = rv.mark_read(&mut ctx);
        }
        let _ = rv.set_visible(true, &mut ctx);
        assert!(rv.readable(ctx.workspace));
        assert!(
            rv.marking_read,
            "readable room with unread=1 after reload is never marked"
        );
    }

    pub(crate) fn receipts_on(ws: &mut Workspace) {
        ws.apply_setting(
            rustket_core::Change::Updated,
            rocketchat::models::Setting {
                id: "Message_Read_Receipt_Enabled".into(),
                value: serde_json::json!(true),
                ..Default::default()
            },
        );
    }

    /// Read receipts (S4): the first page waits for the room watch only
    /// with a session, a room whose history is shown and receipts on.
    #[test]
    fn page_waits_for_the_watch_only_with_receipts_and_a_session() {
        let mut ws = workspace();
        assert!(!page_waits_for_watch(true, &ws, "R1"), "receipts off");
        receipts_on(&mut ws);
        assert!(page_waits_for_watch(true, &ws, "R1"));
        assert!(!page_waits_for_watch(false, &ws, "R1"), "no session");
        // A channel the user has not joined and may not preview.
        ws.apply_room(
            rustket_core::Change::Inserted,
            Room {
                id: "R2".into(),
                t: RoomType::Channel,
                name: Some("closed".into()),
                ..Default::default()
            },
        );
        ws.apply_permission(
            rustket_core::Change::Inserted,
            rocketchat::models::Permission {
                id: "preview-c-room".into(),
                roles: vec!["admin".into()],
                updated_at: None,
            },
        );
        assert!(preview_blocked(&ws, "R2"));
        assert!(!page_waits_for_watch(true, &ws, "R2"), "preview blocked");
    }

    /// Read receipts (S4): a first page that waits for the room watch
    /// starts once, on the watch's answer (also a failure), on the timer or
    /// on a reconnect, and not on a subscription change meanwhile.
    #[test]
    fn waiting_first_page_starts_once() {
        // Started: without a REST client it fails at once.
        fn started(ws: &Workspace) -> bool {
            let p = &ws.timeline("R1").unwrap().pagination;
            p.error.is_some() || p.loading_before
        }
        let mut ws = workspace();
        receipts_on(&mut ws);
        let sid = ServerId("s".into());
        let url = ServerUrl::parse("http://chat.test").unwrap();
        let images = Images::new(None);
        let prefs = UiPrefs::default();
        let mut ctx = UpdateCtx {
            server_id: &sid,
            server: &url,
            rid: "R1",
            workspace: &mut ws,
            session: None,
            images: &images,
            prefs: &prefs,
        };
        let (mut rv, _) = RoomView::open(&mut ctx);
        assert!(
            started(ctx.workspace),
            "no session: the page starts at open"
        );
        assert!(!rv.page_after_watch);
        // What `open` leaves with a session.
        let wait = |rv: &mut RoomView, ctx: &mut UpdateCtx<'_>| {
            ctx.workspace.reset_room_timelines("R1");
            rv.page_after_watch = true;
            assert!(!started(ctx.workspace));
        };
        let tag = rv.open_tag;
        let failed = || Message::Watched(tag, Err(Failure::from(no_session())));
        for (first, second) in [
            (failed(), Message::WatchWaited(tag)),
            (Message::WatchWaited(tag), failed()),
        ] {
            wait(&mut rv, &mut ctx);
            unread_sub(ctx.workspace, 1, None);
            let ch = ctx.workspace.take_changes();
            let _ = rv.on_changes(&ch, &mut ctx);
            assert!(!started(ctx.workspace), "a subscription change waits too");
            let _ = rv.update(first, &mut ctx);
            assert!(started(ctx.workspace) && !rv.page_after_watch);
            ctx.workspace.reset_room_timelines("R1");
            let _ = rv.update(second, &mut ctx);
            assert!(!started(ctx.workspace), "started twice");
        }
        wait(&mut rv, &mut ctx);
        let _ = rv.on_reconnect(&mut ctx);
        assert!(started(ctx.workspace) && !rv.page_after_watch);
        ctx.workspace.reset_room_timelines("R1");
        let _ = rv.update(Message::WatchWaited(tag), &mut ctx);
        assert!(!started(ctx.workspace), "the reconnect's page was the one");
    }

    /// What `App::after_update` does after every update.
    fn after_update(rv: &mut RoomView, ctx: &mut UpdateCtx<'_>) {
        let ch = ctx.workspace.take_changes();
        let _ = rv.on_changes(&ch, ctx);
        if rv.wants_auto_read(ctx.workspace) {
            let _ = rv.mark_read(ctx);
        }
        let _ = rv.set_visible(true, ctx);
    }

    /// Read receipts (S0): an alert held by unread threads (`unread` 0)
    /// with a plain message from someone else since `ls` gets the automatic
    /// room read (without threads) once its first unread message was seen,
    /// then once per newer message; without receipts it never does.
    #[test]
    fn thread_alert_is_read_per_new_message_with_receipts() {
        for receipts in [true, false] {
            let mut ws = workspace();
            if receipts {
                receipts_on(&mut ws);
            }
            unread_room(&mut ws, 0);
            unread_sub(&mut ws, 0, Some(vec!["t".into()]));
            let sid = ServerId("s".into());
            let url = ServerUrl::parse("http://chat.test").unwrap();
            let images = Images::new(None);
            let prefs = UiPrefs::default();
            let mut ctx = UpdateCtx {
                server_id: &sid,
                server: &url,
                rid: "R1",
                workspace: &mut ws,
                session: None,
                images: &images,
                prefs: &prefs,
            };
            let (mut rv, _) = RoomView::open(&mut ctx);
            assert!(!rv.read_on_show, "the sidebar rule is unchanged");
            let after = after_update;
            after(&mut rv, &mut ctx);
            let (c, t) = ctx.workspace.begin_load_older_ticket("R1").unwrap();
            let page = vec![from_bob("old", 500_000), from_bob("m", 2_000_000)];
            let _ = rv.update(Message::HistoryPage(c, t, Ok(page)), &mut ctx);
            after(&mut rv, &mut ctx);
            if receipts {
                // The first unread message "m" (after `ls`) is not seen yet.
                assert!(!rv.marking_read, "marked with the first unread unseen");
                assert!(!rv.readable(ctx.workspace));
                assert!(rv.unread_bar_count(ctx.workspace).is_some());
                sensor_shows(&mut rv, &mut ctx, "m");
                after(&mut rv, &mut ctx);
                assert!(rv.marking_read, "read once the first unread was seen");
            } else {
                assert!(rv.readable(ctx.workspace));
                assert!(!rv.marking_read);
            }
            let _ = rv.update(Message::MarkedRead(Ok(())), &mut ctx);
            after(&mut rv, &mut ctx);
            assert!(!rv.marking_read, "once per message (receipts {receipts})");
            // The server moved `ls` and keeps the thread alert; another
            // message comes, the next first unread.
            let mut sub = ctx.workspace.subscription("R1").unwrap().clone();
            sub.ls = RcDate::from_millis(2_000_000);
            ctx.workspace
                .apply_subscription(rustket_core::Change::Updated, sub);
            ctx.workspace.apply_message(from_bob("n", 3_000_000));
            unread_sub(ctx.workspace, 0, Some(vec!["t".into()]));
            after(&mut rv, &mut ctx);
            assert!(!rv.marking_read, "marked with the new first unread unseen");
            if receipts {
                sensor_shows(&mut rv, &mut ctx, "n");
                after(&mut rv, &mut ctx);
            }
            assert_eq!(rv.marking_read, receipts, "receipts {receipts}");
            let _ = rv.update(Message::MarkedRead(Ok(())), &mut ctx);
            // Own messages never count.
            let mut own = message("o", 4_000_000);
            own.u = UserRef {
                id: "me".into(),
                username: Some("me".into()),
                name: None,
            };
            ctx.workspace.apply_message(own);
            after(&mut rv, &mut ctx);
            assert!(!rv.marking_read, "own message (receipts {receipts})");
        }
    }

    /// Review N1: with read receipts on, a room read on another device while
    /// unread threads hold its alert sends no `subscriptions.read` of its
    /// own once shown: the server's `ls` counts as seen.
    #[test]
    fn read_elsewhere_with_a_thread_alert_is_not_read_again() {
        let mut ws = workspace();
        receipts_on(&mut ws);
        unread_room(&mut ws, 0);
        unread_sub(&mut ws, 0, Some(vec!["t".into()]));
        let sid = ServerId("s".into());
        let url = ServerUrl::parse("http://chat.test").unwrap();
        let images = Images::new(None);
        let prefs = UiPrefs::default();
        let mut ctx = UpdateCtx {
            server_id: &sid,
            server: &url,
            rid: "R1",
            workspace: &mut ws,
            session: None,
            images: &images,
            prefs: &prefs,
        };
        let (mut rv, _) = RoomView::open(&mut ctx);
        let (c, t) = ctx.workspace.begin_load_older_ticket("R1").unwrap();
        let page = vec![from_bob("old", 500_000), from_bob("m", 2_000_000)];
        let _ = rv.update(Message::HistoryPage(c, t, Ok(page)), &mut ctx);
        let _ = ctx.workspace.take_changes();
        // Read on another device: `ls` moves past "m", the alert stays.
        let mut sub = ctx.workspace.subscription("R1").unwrap().clone();
        sub.ls = RcDate::from_millis(3_000_000);
        ctx.workspace
            .apply_subscription(rustket_core::Change::Updated, sub);
        unread_sub(ctx.workspace, 0, Some(vec!["t".into()]));
        after_update(&mut rv, &mut ctx);
        assert!(rv.readable(ctx.workspace));
        assert!(!rv.marking_read, "read again after the other device");
        // A newer message from someone else is read once seen.
        ctx.workspace.apply_message(from_bob("n", 4_000_000));
        unread_sub(ctx.workspace, 0, Some(vec!["t".into()]));
        after_update(&mut rv, &mut ctx);
        assert!(!rv.marking_read, "\"n\" not seen yet");
        sensor_shows(&mut rv, &mut ctx, "n");
        after_update(&mut rv, &mut ctx);
        assert!(rv.marking_read);
    }

    /// An unread room with read receipts on, opened with a session: the
    /// first page waits for the room watch (and its timer).
    fn waiting_open<'a>(
        ws: &'a mut Workspace,
        sid: &'a ServerId,
        url: &'a ServerUrl,
        images: &'a Images,
        prefs: &'a UiPrefs,
    ) -> (RoomView, UpdateCtx<'a>) {
        receipts_on(ws);
        let mut ctx = UpdateCtx {
            server_id: sid,
            server: url,
            rid: "R1",
            workspace: ws,
            session: None,
            images,
            prefs,
        };
        let (mut rv, _) = RoomView::open(&mut ctx);
        ctx.workspace.reset_room_timelines("R1");
        let a = rv.start_first_page(true, &mut ctx);
        assert!(rv.page_after_watch);
        assert_eq!(a.task.units(), 1, "the watch's timer");
        let p = &ctx.workspace.timeline("R1").unwrap().pagination;
        assert!(!p.loading_before && p.error.is_none(), "no page yet");
        (rv, ctx)
    }

    /// Read receipts (S4): the first page with a session and receipts on
    /// does not start; the watch's answer (or its timer) starts it, once;
    /// without receipts it starts at once. `open` passes
    /// `ctx.session.is_some()`; the choice itself is tested here.
    #[tokio::test]
    async fn first_page_with_a_session_waits_for_the_watch() {
        let (sid, url, images, prefs) = (
            ServerId("s".into()),
            ServerUrl::parse("http://chat.test").unwrap(),
            Images::new(None),
            UiPrefs::default(),
        );
        let mut ws = workspace();
        let (mut rv, mut ctx) = waiting_open(&mut ws, &sid, &url, &images, &prefs);
        let _ = rv.update(
            Message::Watched(rv.open_tag, Err(Failure::from(no_session()))),
            &mut ctx,
        );
        let p = &ctx.workspace.timeline("R1").unwrap().pagination;
        assert!(
            p.loading_before || p.error.is_some(),
            "started by the watch"
        );
        assert!(!rv.page_after_watch);

        let mut ws = workspace();
        let mut ctx = UpdateCtx {
            server_id: &sid,
            server: &url,
            rid: "R1",
            workspace: &mut ws,
            session: None,
            images: &images,
            prefs: &prefs,
        };
        let (mut rv, _) = RoomView::open(&mut ctx);
        ctx.workspace.reset_room_timelines("R1");
        let _ = rv.start_first_page(true, &mut ctx);
        assert!(!rv.page_after_watch, "receipts off");
        let p = &ctx.workspace.timeline("R1").unwrap().pagination;
        assert!(p.loading_before || p.error.is_some(), "started at once");
    }

    /// Review R4: the timer of an earlier open of the same room does not
    /// start the page of a later one; its own timer does.
    #[tokio::test]
    async fn an_earlier_opens_timer_does_not_start_the_page() {
        let (sid, url, images, prefs) = (
            ServerId("s".into()),
            ServerUrl::parse("http://chat.test").unwrap(),
            Images::new(None),
            UiPrefs::default(),
        );
        let mut ws = workspace();
        let (first, mut ctx) = waiting_open(&mut ws, &sid, &url, &images, &prefs);
        let earlier = first.open_tag;
        let _ = first.close(ctx.workspace, None);
        let (mut rv, _) = RoomView::open(&mut ctx);
        ctx.workspace.reset_room_timelines("R1");
        let _ = rv.start_first_page(true, &mut ctx);
        let started = |ws: &Workspace| {
            let p = &ws.timeline("R1").unwrap().pagination;
            p.loading_before || p.error.is_some()
        };
        let _ = rv.update(Message::WatchWaited(earlier), &mut ctx);
        assert!(
            !started(ctx.workspace),
            "started by the earlier open's timer"
        );
        assert!(rv.page_after_watch);
        let own = rv.open_tag;
        let _ = rv.update(Message::WatchWaited(own), &mut ctx);
        assert!(started(ctx.workspace) && !rv.page_after_watch);
    }

    /// Re-check C1: a failed watch of an earlier opening of the same room
    /// does not start the page of a later one; its own watch's answer does.
    #[tokio::test]
    async fn an_earlier_opens_watch_does_not_start_the_page() {
        let (sid, url, images, prefs) = (
            ServerId("s".into()),
            ServerUrl::parse("http://chat.test").unwrap(),
            Images::new(None),
            UiPrefs::default(),
        );
        let mut ws = workspace();
        let (first, mut ctx) = waiting_open(&mut ws, &sid, &url, &images, &prefs);
        let earlier = first.open_tag;
        let _ = first.close(ctx.workspace, None);
        let (mut rv, _) = RoomView::open(&mut ctx);
        ctx.workspace.reset_room_timelines("R1");
        let _ = rv.start_first_page(true, &mut ctx);
        rv.watching = true;
        let started = |ws: &Workspace| {
            let p = &ws.timeline("R1").unwrap().pagination;
            p.loading_before || p.error.is_some()
        };
        let failed = |tag| Message::Watched(tag, Err(Failure::from(no_session())));
        let _ = rv.update(failed(earlier), &mut ctx);
        assert!(
            !started(ctx.workspace),
            "started by the earlier open's watch"
        );
        assert!(rv.page_after_watch && rv.watching);
        let _ = rv.update(failed(rv.open_tag), &mut ctx);
        assert!(started(ctx.workspace) && !rv.page_after_watch && !rv.watching);
    }

    /// Review N2: a jump while the first page waits for the room watch
    /// waits with it (no early page, no "not loaded" toast).
    #[tokio::test]
    async fn a_jump_waits_with_the_first_page() {
        let (sid, url, images, prefs) = (
            ServerId("s".into()),
            ServerUrl::parse("http://chat.test").unwrap(),
            Images::new(None),
            UiPrefs::default(),
        );
        let mut ws = workspace();
        let (mut rv, mut ctx) = waiting_open(&mut ws, &sid, &url, &images, &prefs);
        let started = |ws: &Workspace| {
            let p = &ws.timeline("R1").unwrap().pagination;
            p.loading_before || p.error.is_some()
        };
        for ts in [RcDate::from_millis(500_000), None] {
            let a = rv.timeline.jump_to("x", ts, &mut ctx);
            let a = rv.handle_effects(a.map(Message::Timeline), &mut ctx);
            assert!(!started(ctx.workspace), "started by the jump ({ts:?})");
            assert!(a.effects.is_empty(), "{ts:?}");
        }
        let _ = rv.update(Message::WatchWaited(rv.open_tag), &mut ctx);
        assert!(started(ctx.workspace));
        // Final review R6: once the page started the jump no longer waits.
        let (c, t) = ctx.workspace.begin_load_older_ticket("R1").unwrap();
        let page = vec![from_bob("x", 400_000)];
        let _ = rv.update(Message::HistoryPage(c, t, Ok(page)), &mut ctx);
        after_update(&mut rv, &mut ctx);
        assert_eq!(rv.timeline.selected(), Some("x"));
    }

    /// Final review R6: the room watch answers with this opening's tag.
    #[tokio::test]
    async fn the_watch_answers_with_the_open_tag() {
        use iced::futures::StreamExt;
        let (sid, url, images, prefs) = (
            ServerId("s".into()),
            ServerUrl::parse("http://chat.test").unwrap(),
            Images::new(None),
            UiPrefs::default(),
        );
        let mut ws = workspace();
        let (mut rv, ctx) = waiting_open(&mut ws, &sid, &url, &images, &prefs);
        let stream = iced_runtime::task::into_stream(rv.watch_task(&ctx)).unwrap();
        let got: Vec<_> = stream
            .filter_map(|a| async move {
                match a {
                    iced_runtime::Action::Output(m) => Some(m),
                    _ => None,
                }
            })
            .collect()
            .await;
        assert!(
            matches!(got.as_slice(), [Message::Watched(t, Err(_))] if *t == rv.open_tag),
            "{}",
            got.len()
        );
        assert!(rv.watching);
    }

    /// Final review R6: with read receipts on, a room marked unread on
    /// another device (`ls` back before a message Rustket marked read, the
    /// thread alert kept) is not marked read again when that message shows.
    #[test]
    fn unread_mark_from_elsewhere_is_kept() {
        let mut ws = workspace();
        receipts_on(&mut ws);
        unread_room(&mut ws, 0);
        unread_sub(&mut ws, 0, Some(vec!["t".into()]));
        let sid = ServerId("s".into());
        let url = ServerUrl::parse("http://chat.test").unwrap();
        let images = Images::new(None);
        let prefs = UiPrefs::default();
        let mut ctx = UpdateCtx {
            server_id: &sid,
            server: &url,
            rid: "R1",
            workspace: &mut ws,
            session: None,
            images: &images,
            prefs: &prefs,
        };
        let (mut rv, _) = RoomView::open(&mut ctx);
        after_update(&mut rv, &mut ctx);
        let (c, t) = ctx.workspace.begin_load_older_ticket("R1").unwrap();
        let page = vec![from_bob("old", 500_000), from_bob("m", 2_000_000)];
        let _ = rv.update(Message::HistoryPage(c, t, Ok(page)), &mut ctx);
        after_update(&mut rv, &mut ctx);
        sensor_shows(&mut rv, &mut ctx, "m");
        after_update(&mut rv, &mut ctx);
        assert!(rv.marking_read);
        let _ = rv.update(Message::MarkedRead(Ok(())), &mut ctx);
        after_update(&mut rv, &mut ctx);
        assert!(!rv.marking_read);
        // Marked unread elsewhere: `ls` back before "m", the alert kept.
        let mut sub = ctx.workspace.subscription("R1").unwrap().clone();
        sub.ls = RcDate::from_millis(1_500_000);
        ctx.workspace
            .apply_subscription(rustket_core::Change::Updated, sub);
        unread_sub(ctx.workspace, 0, Some(vec!["t".into()]));
        after_update(&mut rv, &mut ctx);
        sensor_shows(&mut rv, &mut ctx, "m");
        after_update(&mut rv, &mut ctx);
        assert!(
            !rv.marking_read,
            "the unread mark from elsewhere was undone"
        );
    }

    /// Final review R2: a live message while the first page waits for the
    /// room watch draws the list, whose top sensor does not start the page.
    #[tokio::test]
    async fn the_top_sensor_waits_with_the_first_page() {
        let (sid, url, images, prefs) = (
            ServerId("s".into()),
            ServerUrl::parse("http://chat.test").unwrap(),
            Images::new(None),
            UiPrefs::default(),
        );
        let mut ws = workspace();
        let (mut rv, mut ctx) = waiting_open(&mut ws, &sid, &url, &images, &prefs);
        let started = |ws: &Workspace| {
            let p = &ws.timeline("R1").unwrap().pagination;
            p.loading_before || p.error.is_some()
        };
        ctx.workspace.apply_message(from_bob("live", 2_000_000));
        after_update(&mut rv, &mut ctx);
        let _ = rv.update(Message::Timeline(timeline::Message::ReachedTop), &mut ctx);
        assert!(!started(ctx.workspace), "started by the top sensor");
        assert!(rv.page_after_watch);
        let _ = rv.update(Message::WatchWaited(rv.open_tag), &mut ctx);
        assert!(started(ctx.workspace) && !rv.page_after_watch);
    }

    /// Review R1: with read receipts on, a message from someone else that
    /// arrives while the first page waits for the watch does not mark a
    /// room whose alert comes with unread threads.
    #[tokio::test]
    async fn live_message_before_the_first_page_does_not_mark_the_room() {
        let (sid, url, images, prefs) = (
            ServerId("s".into()),
            ServerUrl::parse("http://chat.test").unwrap(),
            Images::new(None),
            UiPrefs::default(),
        );
        let mut ws = workspace();
        unread_room(&mut ws, 0);
        unread_sub(&mut ws, 0, Some(vec!["t".into()]));
        let (mut rv, mut ctx) = waiting_open(&mut ws, &sid, &url, &images, &prefs);
        after_update(&mut rv, &mut ctx);
        assert!(!rv.marking_read);
        ctx.workspace.apply_message(from_bob("live", 2_000_000));
        unread_sub(ctx.workspace, 0, Some(vec!["t".into()]));
        after_update(&mut rv, &mut ctx);
        assert!(!rv.marking_read, "marked before any history was loaded");
        assert!(rv.wants_auto_read(ctx.workspace));
        assert!(!rv.readable(ctx.workspace));
    }

    /// Review R3: no unread bar while the first page waits for the watch.
    #[tokio::test]
    async fn no_unread_bar_while_the_page_waits_for_the_watch() {
        let (sid, url, images, prefs) = (
            ServerId("s".into()),
            ServerUrl::parse("http://chat.test").unwrap(),
            Images::new(None),
            UiPrefs::default(),
        );
        let mut ws = workspace();
        unread_room(&mut ws, 3);
        let (mut rv, mut ctx) = waiting_open(&mut ws, &sid, &url, &images, &prefs);
        let _ = rv.set_visible(true, &mut ctx);
        assert!(rv.awaiting_first_unread(ctx.workspace));
        assert_eq!(rv.unread_bar_count(ctx.workspace), None);
        first_page(&mut rv, &mut ctx, unread_page());
        assert_eq!(rv.unread_bar_count(ctx.workspace), Some(Some(3)));
    }

    // In a narrow room column "Mark as read" was squeezed and its label drawn
    // past the bar.
    #[test]
    fn unread_bar_keeps_its_buttons() {
        use crate::tree_probe::{bounds_at, overflow};
        for width in [274.0, 360.0, 489.0, 930.0] {
            let o = overflow(unread_bar(Some(12)), width, 400.0);
            assert!(o.overdrawn.is_empty(), "at {width}: {:?}", o.overdrawn);
            let bar = bounds_at(&o.node, &[0]).unwrap();
            assert!(bar.x + bar.width <= width + 0.5, "at {width}: {bar:?}");
            for i in 0..3 {
                let b = bounds_at(&o.node, &[0, 0, i]).unwrap();
                assert!(b.width > 0.0, "at {width}: child {i} {b:?}");
                assert!(
                    b.x + b.width <= bar.x + bar.width + 0.5,
                    "at {width}: child {i} {b:?} in {bar:?}"
                );
            }
        }
    }

    /// What a task publishes, run to its end.
    fn outputs<M: Send + 'static>(task: Task<M>) -> Vec<M> {
        use futures::StreamExt;
        let Some(stream) = iced_runtime::task::into_stream(task) else {
            return Vec::new();
        };
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(
            stream
                .filter_map(|a| async move {
                    match a {
                        iced_runtime::Action::Output(m) => Some(m),
                        _ => None,
                    }
                })
                .collect::<Vec<_>>(),
        )
    }

    /// Drops `path` on the room view and applies what the drop loads.
    fn drop_file(rv: &mut RoomView, path: &std::path::Path, ctx: &mut UpdateCtx<'_>) {
        let a = rv.update(Message::FilesDropped(vec![path.to_path_buf()]), ctx);
        assert!(a.effects.is_empty(), "{:?}", a.effects);
        for m in outputs(a.task) {
            let _ = rv.update(m, ctx);
        }
    }

    /// A room view with thread "P" open in its panel, and two small files.
    fn with_thread(ctx: &mut UpdateCtx<'_>) -> (RoomView, tempfile::TempDir) {
        let (mut rv, _) = RoomView::open(ctx);
        rv.panel.open(panel::Kind::Thread("P".into()));
        let g = rv.panel.generation();
        let _ = rv.update(Message::Panel(panel::Message::Activate(g)), ctx);
        assert_eq!(rv.panel.thread_upload_files(), Some(0));
        let dir = tempfile::tempdir().unwrap();
        for name in ["a.txt", "b.txt"] {
            std::fs::write(dir.path().join(name), b"hello").unwrap();
        }
        (rv, dir)
    }

    /// Review: with the room composer's upload dialog open, a drop opened a
    /// second dialog in the thread composer, and one Enter uploaded both.
    #[test]
    fn a_drop_joins_the_rooms_open_upload_dialog() {
        let mut ws = workspace();
        let sid = ServerId("s".into());
        let url = ServerUrl::parse("http://chat.test").unwrap();
        let images = Images::new(None);
        let prefs = UiPrefs::default();
        let mut ctx = UpdateCtx {
            server_id: &sid,
            server: &url,
            rid: "R1",
            workspace: &mut ws,
            session: None,
            images: &images,
            prefs: &prefs,
        };
        let (mut rv, dir) = with_thread(&mut ctx);
        // The room composer's dialog opens with one file (a paste or the
        // attach button of the room composer).
        let a = rv.composer.update(
            composer::Message::FilesDropped(vec![dir.path().join("a.txt")]),
            &mut ctx,
        );
        for m in outputs(a.task) {
            let _ = rv.composer.update(m, &mut ctx);
        }
        assert_eq!(rv.composer.upload_files(), 1);
        drop_file(&mut rv, &dir.path().join("b.txt"), &mut ctx);
        assert_eq!(rv.panel.thread_upload_files(), Some(0), "no thread dialog");
        assert_eq!(rv.composer.upload_files(), 2, "queued in the room's dialog");
    }

    /// Guard: with no dialog of the room composer open, a drop goes to the
    /// open thread, and a second one joins the thread's dialog.
    #[test]
    fn a_drop_goes_to_the_open_thread_otherwise() {
        let mut ws = workspace();
        let sid = ServerId("s".into());
        let url = ServerUrl::parse("http://chat.test").unwrap();
        let images = Images::new(None);
        let prefs = UiPrefs::default();
        let mut ctx = UpdateCtx {
            server_id: &sid,
            server: &url,
            rid: "R1",
            workspace: &mut ws,
            session: None,
            images: &images,
            prefs: &prefs,
        };
        let (mut rv, dir) = with_thread(&mut ctx);
        drop_file(&mut rv, &dir.path().join("a.txt"), &mut ctx);
        assert_eq!(rv.panel.thread_upload_files(), Some(1));
        assert!(!rv.composer.is_upload_dialog_open());
        drop_file(&mut rv, &dir.path().join("b.txt"), &mut ctx);
        assert_eq!(rv.panel.thread_upload_files(), Some(2));
        assert!(!rv.composer.is_upload_dialog_open());
    }

    /// A room view with thread "P" open and its parent loaded, so that the
    /// thread's composer is drawn.
    fn with_shown_thread(ws: &mut Workspace, prefs: &UiPrefs) -> RoomView {
        in_room(ws, prefs, |ctx| {
            let (mut rv, _) = RoomView::open(ctx);
            rv.panel.open(panel::Kind::Thread("P".into()));
            let g = rv.panel.generation();
            let _ = rv.update(Message::Panel(panel::Message::Activate(g)), ctx);
            let parent = Box::new(from_bob("P", 1_000_000));
            let _ = rv.update(
                Message::Panel(panel::Message::Body(
                    g,
                    panel::BodyMsg::Thread(panel::thread::Msg::Parent(Ok(parent))),
                )),
                ctx,
            );
            rv
        })
    }

    /// The next connection asks for the page that the open thread misses.
    #[test]
    fn a_reconnect_reaches_the_open_thread() {
        let mut ws = workspace();
        let prefs = UiPrefs::default();
        let mut rv = with_shown_thread(&mut ws, &prefs);
        let mut reply = from_bob("r1", 1_000_001);
        reply.tmid = Some("P".into());
        ws.apply_message(reply);
        ws.reset_room_timelines("R1");
        let (_, ticket) = ws.begin_load_thread_ticket("P").unwrap();
        assert!(ws.finish_load_thread_ticket("P", ticket, Err("busy".into())));
        assert!(ws.thread("P").unwrap().failed_first_page().is_some());
        in_room(&mut ws, &prefs, |ctx| {
            let _ = rv.on_reconnect(ctx);
        });
        assert!(ws.thread("P").unwrap().pagination.loading_before);
    }

    /// `m` for the shown thread's composer.
    fn to_thread(rv: &RoomView, m: composer::Message) -> Message {
        Message::Panel(panel::Message::Body(
            rv.panel.generation(),
            panel::BodyMsg::Thread(panel::thread::Msg::Composer(m)),
        ))
    }

    /// The `Loaded` a paste ends in, with one image.
    fn loaded(name: &str) -> composer::Message {
        composer::Message::Upload(upload::Message::Loaded(vec![upload::PendingFile {
            name: name.into(),
            mime: "image/png".into(),
            size: 10,
            source: upload::Source::Bytes(std::sync::Arc::new(vec![1; 10])),
            thumb: None,
            error: None,
        }]))
    }

    fn apply(rv: &mut RoomView, ws: &mut Workspace, prefs: &UiPrefs, ms: Vec<Message>) {
        in_room(ws, prefs, |ctx| {
            for m in ms {
                let _ = rv.update(m, ctx);
            }
        });
    }

    /// A key press as winit sends it.
    fn press(named: iced::keyboard::key::Named) -> iced::Event {
        use iced::keyboard::key::{Code, Named, Physical};
        use iced::keyboard::{self, Key, Location, Modifiers};
        let key = Key::Named(named);
        iced::Event::Keyboard(keyboard::Event::KeyPressed {
            modified_key: key.clone(),
            key,
            physical_key: Physical::Code(match named {
                Named::Escape => Code::Escape,
                Named::ArrowLeft => Code::ArrowLeft,
                Named::ArrowRight => Code::ArrowRight,
                _ => Code::Enter,
            }),
            location: Location::Standard,
            modifiers: Modifiers::empty(),
            text: (named == Named::Enter).then(|| "\r".into()),
            repeat: false,
        })
    }

    fn enter() -> iced::Event {
        press(iced::keyboard::key::Named::Enter)
    }

    fn escape() -> iced::Event {
        press(iced::keyboard::key::Named::Escape)
    }

    /// Published messages: `room …` from the room composer, `thread …` from
    /// the thread's, uploads as `Upload::<variant>`.
    fn who(ms: &[Message]) -> Vec<String> {
        let upload = |u: &upload::Message| {
            let s = format!("{u:?}");
            format!("Upload::{}", s.split(['(', ' ']).next().unwrap_or_default())
        };
        ms.iter()
            .map(|m| match m {
                Message::Composer(composer::Message::Upload(u)) => format!("room {}", upload(u)),
                Message::Composer(c) => format!("room {c:?}"),
                Message::Panel(panel::Message::Body(
                    _,
                    panel::BodyMsg::Thread(panel::thread::Msg::Composer(c)),
                )) => match c {
                    composer::Message::Upload(u) => format!("thread {}", upload(u)),
                    c => format!("thread {c:?}"),
                },
                other => format!("{other:?}"),
            })
            .collect()
    }

    /// The room view in a 1000x700 window, rebuilt from its cache for every
    /// step as the runtime rebuilds the view after each update.
    struct Screen {
        cache: Option<iced_runtime::user_interface::Cache>,
        renderer: iced::Renderer,
    }

    impl Screen {
        fn new() -> Self {
            Self {
                cache: Some(Default::default()),
                renderer: crate::tree_probe::renderer(),
            }
        }

        fn with_ui<T>(
            &mut self,
            rv: &RoomView,
            ws: &Workspace,
            prefs: &UiPrefs,
            f: impl FnOnce(
                &mut iced_runtime::user_interface::UserInterface<
                    '_,
                    Message,
                    iced::Theme,
                    iced::Renderer,
                >,
                &mut iced::Renderer,
            ) -> T,
        ) -> T {
            let sid = ServerId("s".into());
            let url = ServerUrl::parse("http://chat.test").unwrap();
            let images = Images::new(None);
            let vctx = view_ctx(ws, &sid, &url, &images, prefs);
            let cache = self.cache.take().unwrap_or_default();
            let mut ui = iced_runtime::user_interface::UserInterface::build(
                rv.view(&vctx),
                iced::Size::new(1000.0, 700.0),
                cache,
                &mut self.renderer,
            );
            let out = f(&mut ui, &mut self.renderer);
            self.cache = Some(ui.into_cache());
            out
        }

        /// Feeds `events`; what the widgets published.
        fn send(
            &mut self,
            rv: &RoomView,
            ws: &Workspace,
            prefs: &UiPrefs,
            events: &[iced::Event],
        ) -> Vec<Message> {
            self.with_ui(rv, ws, prefs, |ui, r| {
                let mut out = Vec::new();
                let _ = ui.update(
                    events,
                    iced::mouse::Cursor::Unavailable,
                    r,
                    &mut iced::advanced::clipboard::Null,
                    &mut out,
                );
                out
            })
        }

        fn operate(
            &mut self,
            rv: &RoomView,
            ws: &Workspace,
            prefs: &UiPrefs,
            op: &mut dyn iced::advanced::widget::Operation,
        ) {
            self.with_ui(rv, ws, prefs, |ui, r| ui.operate(r, op));
        }
    }

    /// Review: with an upload dialog open in both composers of a room view
    /// (a file of one arrived late), the thread's lay over the room's, both
    /// got every key, and one Enter uploaded from both.
    #[test]
    fn one_enter_uploads_only_from_the_thread_dialog_on_top() {
        let mut ws = workspace();
        let prefs = UiPrefs::default();
        let mut rv = with_shown_thread(&mut ws, &prefs);
        let mut s = Screen::new();
        apply(
            &mut rv,
            &mut ws,
            &prefs,
            vec![Message::Composer(loaded("room.png"))],
        );
        let _ = s.send(&rv, &ws, &prefs, &[]);
        let m = to_thread(&rv, loaded("thread.png"));
        apply(&mut rv, &mut ws, &prefs, vec![m]);
        assert_eq!(rv.composer.upload_files(), 1);
        assert_eq!(rv.panel.thread_upload_files(), Some(1));
        let ms = s.send(&rv, &ws, &prefs, &[enter()]);
        assert_eq!(who(&ms), ["thread Upload::Send"]);
        assert_eq!(rv.composer.upload_files(), 1, "the room's file waits");
        // Escape closes the thread's dialog alone.
        let ms = s.send(&rv, &ws, &prefs, &[escape()]);
        assert_eq!(who(&ms), ["thread Upload::Close"]);
        apply(&mut rv, &mut ws, &prefs, ms);
        assert_eq!(rv.panel.thread_upload_files(), Some(0));
        assert_eq!(rv.composer.upload_files(), 1);
        // The room's dialog is back and takes the next Enter.
        let ms = s.send(&rv, &ws, &prefs, &[enter()]);
        assert_eq!(who(&ms), ["room Upload::Send"]);
    }

    /// Review: a drop opened the thread's upload dialog over the room
    /// composer's poll, and one Enter sent the poll and uploaded.
    #[test]
    fn one_enter_does_not_send_the_poll_under_the_thread_dialog() {
        use composer::poll;
        let mut ws = workspace();
        let prefs = UiPrefs::default();
        let mut rv = with_shown_thread(&mut ws, &prefs);
        let mut s = Screen::new();
        let draft = [
            composer::Message::OpenPoll,
            composer::Message::Poll(poll::Msg::Question("Lunch?".into())),
            composer::Message::Poll(poll::Msg::Option(0, "Yes".into())),
            composer::Message::Poll(poll::Msg::Option(1, "No".into())),
        ];
        apply(
            &mut rv,
            &mut ws,
            &prefs,
            draft.into_iter().map(Message::Composer).collect(),
        );
        // The question field has the focus, as the poll opens.
        s.operate(
            &rv,
            &ws,
            &prefs,
            &mut iced::advanced::widget::operation::focusable::focus::<()>(iced::widget::Id::new(
                poll::QUESTION_ID,
            )),
        );
        let m = to_thread(&rv, loaded("thread.png"));
        apply(&mut rv, &mut ws, &prefs, vec![m]);
        let ms = s.send(&rv, &ws, &prefs, &[enter()]);
        assert_eq!(who(&ms), ["thread Upload::Send"]);
        apply(&mut rv, &mut ws, &prefs, ms);
        assert_eq!(
            rv.composer.poll_question(),
            Some("Lunch?"),
            "the draft waits"
        );
        assert!(ws.pending_messages("R1").is_empty(), "no poll sent");
        let ms = s.send(&rv, &ws, &prefs, &[escape()]);
        assert_eq!(who(&ms), ["thread Upload::Close"]);
        apply(&mut rv, &mut ws, &prefs, ms);
        // The poll is back with nothing focused: Enter does nothing.
        let ms = s.send(&rv, &ws, &prefs, &[enter()]);
        assert!(ms.is_empty(), "{:?}", who(&ms));
        assert_eq!(rv.composer.poll_question(), Some("Lunch?"));
    }

    /// The mirror: the room's file arrives late while the thread's poll is
    /// open; one Enter in the poll's question did that and uploaded too.
    #[test]
    fn one_enter_in_the_thread_poll_uploads_nothing_under_it() {
        use composer::poll;
        let mut ws = workspace();
        let prefs = UiPrefs::default();
        let mut rv = with_shown_thread(&mut ws, &prefs);
        let mut s = Screen::new();
        let draft = [
            composer::Message::OpenPoll,
            composer::Message::Poll(poll::Msg::Question("Lunch?".into())),
        ];
        let ms = draft.into_iter().map(|m| to_thread(&rv, m)).collect();
        apply(&mut rv, &mut ws, &prefs, ms);
        s.operate(
            &rv,
            &ws,
            &prefs,
            &mut iced::advanced::widget::operation::focusable::focus::<()>(iced::widget::Id::new(
                poll::QUESTION_ID,
            )),
        );
        apply(
            &mut rv,
            &mut ws,
            &prefs,
            vec![Message::Composer(loaded("room.png"))],
        );
        let ms = s.send(&rv, &ws, &prefs, &[enter()]);
        assert_eq!(who(&ms), ["thread Poll(Submit)"]);
        apply(&mut rv, &mut ws, &prefs, ms);
        assert_eq!(rv.composer.upload_files(), 1, "the room's file waits");
        // Escape cancels the thread's poll; the room's dialog comes back.
        let ms = s.send(&rv, &ws, &prefs, &[escape()]);
        assert_eq!(who(&ms), ["thread Poll(Cancel)"]);
        apply(&mut rv, &mut ws, &prefs, ms);
        let ms = s.send(&rv, &ws, &prefs, &[enter()]);
        assert_eq!(who(&ms), ["room Upload::Send"]);
    }

    /// Guard: a thread whose parent is still loading draws no composer, so
    /// its open upload dialog is not on screen and hides nothing.
    #[test]
    fn a_thread_dialog_not_on_screen_hides_nothing() {
        let mut ws = workspace();
        let prefs = UiPrefs::default();
        let mut rv = in_room(&mut ws, &prefs, |ctx| with_thread(ctx).0);
        let mut s = Screen::new();
        let m = to_thread(&rv, loaded("thread.png"));
        apply(
            &mut rv,
            &mut ws,
            &prefs,
            vec![Message::Composer(loaded("room.png")), m],
        );
        assert_eq!(rv.panel.thread_upload_files(), Some(1));
        let ms = s.send(&rv, &ws, &prefs, &[enter()]);
        assert_eq!(who(&ms), ["room Upload::Send"]);
    }

    /// Guard: while the room's dialog is hidden under the thread's and when
    /// it comes back, both composers' editors keep their widget state (and
    /// focus): the room composer's body keeps its tree.
    #[test]
    fn the_editors_keep_their_tree_under_the_thread_dialog() {
        use crate::tree_probe::{assert_kept, text_editor_tag};
        let mut ws = workspace();
        let prefs = UiPrefs::default();
        let mut rv = with_shown_thread(&mut ws, &prefs);
        let sid = ServerId("s".into());
        let url = ServerUrl::parse("http://chat.test").unwrap();
        let images = Images::new(None);
        apply(
            &mut rv,
            &mut ws,
            &prefs,
            vec![Message::Composer(loaded("room.png"))],
        );
        let mut tree = {
            let vctx = view_ctx(&ws, &sid, &url, &images, &prefs);
            iced::advanced::widget::Tree::new(rv.view(&vctx).as_widget())
        };
        let ed = text_editor_tag();
        let m = to_thread(&rv, loaded("thread.png"));
        apply(&mut rv, &mut ws, &prefs, vec![m]);
        let vctx = view_ctx(&ws, &sid, &url, &images, &prefs);
        assert_kept(&mut tree, &rv.view(&vctx), ed, "thread dialog opens");
        let m = to_thread(&rv, composer::Message::Upload(upload::Message::Close));
        apply(&mut rv, &mut ws, &prefs, vec![m]);
        let vctx = view_ctx(&ws, &sid, &url, &images, &prefs);
        assert_kept(&mut tree, &rv.view(&vctx), ed, "thread dialog closes");
    }

    /// A drop while the room's upload dialog waits under the thread's joins
    /// the dialog on screen.
    #[test]
    fn a_drop_joins_the_upload_dialog_on_screen() {
        let mut ws = workspace();
        let prefs = UiPrefs::default();
        let mut rv = with_shown_thread(&mut ws, &prefs);
        apply(
            &mut rv,
            &mut ws,
            &prefs,
            vec![Message::Composer(loaded("room.png"))],
        );
        let m = to_thread(&rv, loaded("thread.png"));
        apply(&mut rv, &mut ws, &prefs, vec![m]);
        let dir = tempfile::tempdir().unwrap();
        let b = dir.path().join("b.txt");
        std::fs::write(&b, b"hello").unwrap();
        in_room(&mut ws, &prefs, |ctx| drop_file(&mut rv, &b, ctx));
        assert_eq!(
            rv.panel.thread_upload_files(),
            Some(2),
            "the dialog on screen"
        );
        assert_eq!(rv.composer.upload_files(), 1);
    }

    /// `c3-ordinary.png` and `c3-long.png` for the overflow pictures.
    pub(crate) fn overflow_shot(dir: &std::path::Path) {
        crate::tree_probe::shoot(unread_bar(Some(12)), 600.0, 90.0, dir, "c3-ordinary.png");
        crate::tree_probe::shoot(unread_bar(Some(12)), 360.0, 90.0, dir, "c3-long.png");
    }
}
