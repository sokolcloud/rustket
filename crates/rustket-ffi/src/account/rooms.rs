//! Open rooms (design 3.8, 3.9): opening and closing, the room watch, history
//! pages, sending, reading, publishing timelines, and downloading assets.
//!
//! A room is open while it has at least one handle (`crate::room::Room`).
//! The workspace timeline, the watch, the history pages and the read marks
//! are per room; the observer, the slot and the visibility per handle. Every
//! reply of a room command and every `on_closed` waits in
//! `RoomsState::answers` until the batch's timelines, account state and room
//! list are published ([`flush`]), so a caller never sees an answer before
//! the state that shows it.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use futures::StreamExt as _;
use rocketchat::e2e::Zeroizing;
use rocketchat::models::{Message, OutgoingMessage, Paginated, RoomType};
use rocketchat::rest::HistoryCursor;
use rocketchat::session::{RoomWatch, log_safe};
use rocketchat::{RcDate, RestClient, ServerUrl};
use rustket_core::Dirty;
use rustket_core::compose;
use rustket_core::e2e::E2eManager;
use rustket_core::e2e::outgoing::{self, Mode};
use rustket_core::indicators::IndicatorScheme;
use rustket_core::permissions;
use rustket_core::reads::{MarkedUpto, SeenCount, counted_since, mark_clears, newest_from_others};
use rustket_core::send_queue::{self, Earlier, LookUp};
use rustket_core::sync::{RoomSync, driver};
use rustket_core::timeline::{DeliveryState, FailedFirstPage, PageTicket, WaitFor};
use rustket_core::typing::TypingLabel;
use rustket_core::workspace::{Changes, ConnectionState};
use tokio::sync::{oneshot, watch};
use tokio::task::AbortHandle;

use super::Account;
use super::actor::{Actor, Cmd, Done, Reply};
use super::cache::unsent;
use super::reading;
use super::session;

mod commands;
mod details;
mod discussions;
mod links;
mod lists;
mod people;
mod person_block;
pub(super) mod quick;
pub(crate) mod reports;
mod reveal;
mod room_actions;
mod search;
pub(super) mod sends;
mod settings;
mod suggest;
mod targets;
mod threads;
pub(crate) mod unread;
mod uploads;
#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod walk;

use crate::dto::account::Connection;
use crate::dto::encryption::UnencryptedReason;
use crate::dto::letter_avatar::LetterAvatar;
use crate::dto::room_list::{ThreadsUnsent, threads_unsent};
use crate::dto::text::{MAX_ID_LEN, cut_at};
use crate::dto::thread_list::ThreadFilter;
use crate::dto::timeline::{
    self as dto, Asset, FailedSend, RoomClosedReason, TimelineInput, TimelineSnapshot,
};
use crate::error::{ErrorInfo, Refusal, is_message_gone};
use crate::room::{Room, RoomObserver, RoomShared};
use crate::thread_list::ListShared;
use crate::{FfiError, runtime};
pub(crate) use details::DetailsCmd;
pub(crate) use links::{LocateStep, located, thread_gone};
pub(crate) use people::Job as PeopleJob;
pub(crate) use room_actions::Job as QueueJob;
pub(crate) use targets::JoinCode;
pub(super) use threads::HandleKind;
pub(crate) use threads::Recover;
use threads::{OpenThread, Opening};
pub(crate) use uploads::UploadOp;

/// The most `Account.fetch_asset` reads.
const MAX_ASSET_BYTES: u64 = 8 * 1024 * 1024;

/// The longest `Account.fetch_asset` takes, on top of the limit between reads.
const ASSET_DEADLINE: Duration = Duration::from_secs(120);

/// Query parameters that carry credentials; removed from an asset URL so
/// that the download always runs as this account.
const CREDENTIAL_PARAMS: [&str; 4] = ["rc_uid", "rc_token", "rc_rid", "rc_room_type"];

/// How long rule B's row (e) waits before it asks the server about an unread
/// state no loaded row explains ([`ask`]): Rocket.Chat sends a message's
/// subscription change before the message, which normally arrives within
/// this time and explains the state by itself.
const UNEXPLAINED_GRACE: Duration = Duration::from_secs(3);

/// Room commands, sent by `Account.open_room` and the `Room` handles.
pub(crate) enum RoomCmd {
    /// What a person does in a notification (`quick`).
    Quick(quick::QuickCmd),
    Open {
        rid: String,
        handle: u64,
        shared: Arc<RoomShared>,
        reply: Reply<()>,
    },
    /// `Account.open_thread`: the thread of message `id` of room `rid`.
    OpenThread {
        rid: String,
        id: String,
        handle: u64,
        shared: Arc<RoomShared>,
        reply: Reply<()>,
    },
    /// `Room.thread_list` on handle `room`: list `handle`.
    OpenList {
        room: u64,
        handle: u64,
        filter: ThreadFilter,
        /// No `Debug`: the search text is the user's.
        text: String,
        shared: Arc<ListShared>,
        reply: Reply<()>,
    },
    /// `ThreadList.load_more`.
    MoreThreads {
        handle: u64,
        reply: Reply<bool>,
    },
    Close {
        handle: u64,
    },
    Visible {
        handle: u64,
        visible: bool,
    },
    RenewViewing {
        handle: u64,
    },
    Older {
        handle: u64,
        reply: Reply<bool>,
    },
    /// No `Debug`: the text is the user's.
    Send {
        handle: u64,
        text: String,
        /// Ids of the messages the text quotes (`SendOptions.quoting`).
        quoting: Vec<String>,
        /// `SendOptions.forwarding`.
        forwarding: Vec<crate::dto::timeline::ForwardedMessage>,
        /// `SendOptions.also_to_room` (a thread reply's `tshow`).
        also_to_room: bool,
        /// `SendOptions.id`.
        id: Option<String>,
        /// `SendOptions.only_encrypted`.
        only_encrypted: bool,
        reply: Reply<String>,
    },
    Retry {
        handle: u64,
        id: String,
        /// As `SendOptions.only_encrypted`.
        only_encrypted: bool,
        reply: Reply<()>,
    },
    Discard {
        handle: u64,
        id: String,
    },
    /// `Room.write_unencrypted`.
    WriteUnencrypted {
        handle: u64,
        why: UnencryptedReason,
        reply: Reply<()>,
    },
    /// `Account.take_cut_uploads`.
    TakeCutUploads {
        reply: Reply<Vec<crate::dto::upload::CutUpload>>,
    },
    /// `Account.kept_messages`.
    KeptMessages {
        reply: Reply<Vec<crate::dto::account::KeptMessage>>,
    },
    /// `Account.unsent`.
    Unsent {
        reply: Reply<crate::dto::account::Unsent>,
    },
    /// `Room.send_file`. No `Debug`: the file and the texts are the user's.
    SendFile {
        handle: u64,
        file: crate::dto::upload::FileToSend,
        options: crate::dto::upload::FileOptions,
        reply: Reply<String>,
    },
    /// `Account.cancel_uploads`.
    CancelUploads {
        reply: Reply<()>,
    },
    /// `Room.cancel_upload`, `retry_upload`, `discard_upload` (whose reply
    /// nobody reads).
    Upload {
        handle: u64,
        id: String,
        op: UploadOp,
        reply: Reply<()>,
    },
    Read {
        handle: u64,
        threads: bool,
        reply: Reply<()>,
    },
    /// `Room.search`. No `Debug`: the text is the user's.
    Search {
        handle: u64,
        text: String,
        offset: u32,
        reply: Reply<crate::dto::search::SearchPage>,
    },
    /// `Room.discussion_draft` (`discussions`).
    DiscussionDraft {
        handle: u64,
        message: Option<String>,
        reply: Reply<crate::dto::discussions::DiscussionDraft>,
    },
    /// `Room.create_discussion` (`discussions`). No `Debug`: its texts are
    /// the user's.
    CreateDiscussion {
        handle: u64,
        new: crate::dto::discussions::NewDiscussion,
        reply: Reply<crate::dto::discussions::StartedDiscussion>,
    },
    /// `Room.details`, `members`, `message_list`, `files`, `discussions`,
    /// `team_channels` and
    /// `Account.user_card` (`details`).
    Details(details::DetailsCmd),
    /// `Room.suggest` (`suggest`). No `Debug`: the query is the user's.
    Suggest {
        handle: u64,
        asked: crate::dto::suggest::Asked,
        ask_server: bool,
        reply: Reply<Option<crate::dto::suggest::Suggestions>>,
    },
    /// `Room.reveal`. No `Debug`: the id is the caller's.
    Reveal {
        handle: u64,
        id: String,
        ts_ms: Option<i64>,
        reply: Reply<crate::dto::search::Reveal>,
    },
    /// `Account.link_target`. No `Debug`: the link is the user's.
    LinkTarget {
        url: String,
        reply: Reply<Option<crate::dto::search::LinkTarget>>,
    },
    /// `Room.quote_target`. No `Debug`: the ids are the caller's.
    QuoteTarget {
        handle: u64,
        message_id: String,
        quoted: String,
        reply: Reply<Option<crate::dto::search::LinkTarget>>,
    },
    /// `Room.locate`. No `Debug`: the id is the caller's.
    Locate {
        handle: u64,
        id: String,
        reply: Reply<links::LocateStep>,
    },
    /// `Room.thread_is_gone`: the room and the client to ask with, `None`
    /// when the first message is held. No `Debug`: the id is the caller's.
    ThreadIsGone {
        handle: u64,
        tmid: String,
        reply: Reply<Option<(String, RestClient)>>,
    },
    /// The account's REST client, for `fetch_asset`.
    Rest {
        reply: Reply<RestClient>,
    },
    /// The account's REST client and the downloads' current cut, for
    /// `download` (`super::download`).
    Transfer {
        reply: Reply<super::download::Grant>,
    },
    /// `Room.message_shown`: message `id` was on screen, laid out from a
    /// snapshot of `viewing`.
    Shown {
        handle: u64,
        id: String,
        viewing: u64,
    },
    /// `Room.draft`.
    Draft {
        handle: u64,
        reply: Reply<String>,
    },
    /// `Room.set_draft`. No `Debug`: the text is the user's.
    SetDraft {
        handle: u64,
        text: String,
    },
    /// `Room.recover_thread` (`threads::recover`).
    RecoverThread(threads::Recover),
    /// An action on a message (`super::actions`).
    Act {
        handle: u64,
        cmd: super::actions::ActCmd,
    },
    /// `Account.open_target`: handle `handle`, whose room the result names.
    /// No `Debug`: the target's names are the user's.
    OpenTarget {
        target: crate::dto::find::RoomTarget,
        /// `Account.open_target_for`: opened only when the room is of these.
        rooms: Option<crate::dto::find::TargetRooms>,
        handle: u64,
        shared: Arc<RoomShared>,
        reply: Reply<()>,
    },
    /// `Account.create_room`. No `Debug`: the texts are the user's.
    Create {
        room: crate::dto::find::NewRoom,
        reply: Reply<String>,
    },
    /// `Room.join`. No `Debug`: the code is the room's password.
    Join {
        handle: u64,
        code: Option<JoinCode>,
        reply: Reply<()>,
    },
    /// The facade's tests: row (e)'s grace period (`None` keeps it) and a
    /// step of the rooms' clock ([`now`]).
    TestClock {
        grace: Option<Duration>,
        advance: Duration,
    },
    /// The facade's tests: how long a creation or a join waits for the
    /// user's subscription (`targets`).
    TestWait {
        wait: Duration,
    },
    /// `Room.run_command` (`commands`). No `Debug`: the text is the user's.
    RunCommand {
        handle: u64,
        text: String,
        reply: Reply<()>,
    },
    /// `Room.set_favorite`, `hide`, `leave` and the writes of `people`
    /// (`member_action`, `invite`, `invite_link`): the room's queue
    /// (`room_actions`).
    Action {
        handle: u64,
        job: room_actions::Job,
    },
    /// The same of room `rid`, without a handle (`Account.hide_room` and its
    /// like).
    ActionIn {
        rid: String,
        job: room_actions::Job,
    },
    /// The facade's tests: how long a room action waits for its change
    /// (`room_actions`).
    TestActionWait {
        wait: Duration,
    },
    /// `Room.reset_encryption_key` (`e2e::keys`).
    ResetEncryptionKey {
        handle: u64,
        reply: Reply<()>,
    },
    /// `Account.block_person` (`person_block`).
    BlockPerson(person_block::Ask),
    /// `Account.report_user` (`reports`). No `Debug`: the description is
    /// the user's.
    ReportUser {
        user_id: String,
        description: String,
        reply: Reply<()>,
    },
}

/// Results of spawned room work. Watches are checked against the session
/// generation, everything else against the workspace epoch only.
pub(crate) enum RoomDone {
    Quick(quick::QuickDone),
    /// `Room.draft` after the saved data was read.
    Draft {
        handle: u64,
        reply: Reply<String>,
    },
    /// `Room.recover_thread` after the saved data was read.
    RecoverThread(threads::Recover),
    /// `Account.kept_messages`: after the saved data was read, then with the
    /// ids that stand on the disk.
    Kept(unsent::KeptAsk),
    /// The saved data was read: the sends that waited for it.
    Early,
    /// `Account.unsent` after the saved data was read.
    Unsent {
        reply: Reply<crate::dto::account::Unsent>,
    },
    Watched {
        generation: u64,
        rid: String,
        result: Box<rocketchat::Result<RoomWatch>>,
    },
    Page {
        epoch: u64,
        rid: String,
        ticket: PageTicket,
        cursor: HistoryCursor,
        result: rocketchat::Result<Vec<Message>>,
    },
    Sent {
        epoch: u64,
        /// The number of the send (`sends::Going`).
        number: u64,
        rid: String,
        id: String,
        result: Box<Result<Message, SendError>>,
    },
    MarkedRead {
        epoch: u64,
        rid: String,
        /// The number of the request (`RoomsState::next_read`).
        read: u64,
        result: rocketchat::Result<()>,
    },
    /// The server's answer to rule B's question about an unread state no
    /// loaded row explains ([`ask`]).
    Answered {
        epoch: u64,
        rid: String,
        /// The number of the question (`RoomsState::next_question`).
        question: u64,
        result: Box<rocketchat::Result<RoomSync>>,
    },
    /// An action on a message came back (`super::actions`).
    Act(super::actions::ActDone),
    /// The request that keeps a room unread ended (`sends::keep_unseen`).
    Unseen {
        epoch: u64,
        answer: rustket_core::unseen::Answer,
    },
    /// The request of a `Room.mark_unread` ended (`unread`).
    Unread(unread::UnreadDone),
    /// Upload work came back (`uploads`).
    Upload(uploads::UpDone),
    /// A write of `targets` came back.
    Target(targets::TargetDone),
    /// A room action's request or wait ended (`room_actions`).
    Action(room_actions::ActionDone),
    /// The request of a `Room.search` ended (`search`).
    Search(search::SearchDone),
    /// A request of `details` ended.
    Details(Box<details::DetailsDone>),
    /// A load or a query of `suggest` ended.
    Suggest(Box<suggest::SuggestDone>),
    /// The request of a `Room.run_command` ended (`commands`).
    Command(commands::CommandDone),
    /// The request of a report ended (`reports`).
    Report(reports::ReportDone),
    /// A step of `Account.block_person` ended (`person_block`).
    BlockPerson(person_block::StepDone),
    /// Row (e)'s grace period of an open room ended ([`Grace`]).
    GraceOver {
        epoch: u64,
        rid: String,
        /// The number of the period (`RoomsState::next_grace`).
        seq: u64,
    },
    /// The `chat.getMessage` of an `open_thread` whose id the facade did not
    /// hold (`RoomsState::opening`).
    Resolved {
        epoch: u64,
        handle: u64,
        /// The number of the request (`RoomsState::next_fetch`).
        fetch: u64,
        result: Box<rocketchat::Result<Message>>,
    },
    /// A page of an open thread's replies.
    ThreadPage {
        epoch: u64,
        rid: String,
        tmid: String,
        ticket: PageTicket,
        result: rocketchat::Result<Paginated<Message>>,
    },
    /// The wait after a failed first page of an open room or thread is over
    /// ([`first_page_later`]).
    FirstPageAgain {
        epoch: u64,
        rid: String,
        tmid: Option<String>,
        failed: FailedFirstPage,
    },
    /// The fetch of an open thread's parent (`threads::ParentState`).
    Parent {
        epoch: u64,
        rid: String,
        tmid: String,
        /// The number of the request (`RoomsState::next_fetch`).
        fetch: u64,
        result: Box<rocketchat::Result<Message>>,
    },
    /// A `chat.readThread`, of the read rule or of `Room.mark_read` on a
    /// thread handle.
    ThreadMarked {
        epoch: u64,
        rid: String,
        tmid: String,
        /// The number of the request (`RoomsState::next_read`).
        read: u64,
        result: rocketchat::Result<()>,
    },
    /// The answer to the read rule's question about an open thread
    /// (`threads::ask`).
    ThreadAsked {
        epoch: u64,
        rid: String,
        tmid: String,
        /// The number of the question (`RoomsState::next_question`).
        question: u64,
        result: rocketchat::Result<Paginated<Message>>,
    },
    /// A page of an open thread list (`lists`).
    ListPage {
        epoch: u64,
        rid: String,
        handle: u64,
        /// The number of the list's request (`lists::OpenList`).
        ticket: u64,
        result: Box<rocketchat::Result<Paginated<Message>>>,
    },
    /// The read rule's grace period of an open thread ended.
    ThreadGraceOver {
        epoch: u64,
        rid: String,
        tmid: String,
        /// The number of the period (`RoomsState::next_grace`).
        seq: u64,
    },
}

type Answer = Box<dyn FnOnce() + Send>;

/// The open rooms, their watches and the failed sends.
#[derive(Default)]
pub(super) struct RoomsState {
    rooms: BTreeMap<String, OpenRoom>,
    /// Handle number to its room or thread.
    handles: HashMap<u64, HandleOf>,
    /// `open_thread` calls waiting for the `chat.getMessage` of an id the
    /// facade did not hold, by handle.
    opening: HashMap<u64, Opening>,
    /// Open thread lists: handle number to its room (`OpenRoom::lists`).
    /// Not in `handles`: no room command but `MoreThreads`, `Close` and the
    /// follow (`ActCmd::Follow`) takes a list's handle.
    lists: HashMap<u64, String>,
    /// Numbers `chat.getMessage` requests of `open_thread` and of parent
    /// fetches.
    next_fetch: u64,
    /// Failed sends by room, then message id; kept after a room closes (its
    /// pending messages stay in the workspace) while the message is failed.
    failed: HashMap<String, HashMap<String, FailedSend>>,
    /// The messages on their way, those that wait to be sent by themselves,
    /// and which may have arrived (`MessageRow::maybe_sent`; kept while the
    /// message is pending, also through a retry, until the server says that it
    /// has no such message).
    pub(super) sends: sends::Sends,
    /// Sends made while the saved data is still being read, the first with
    /// an id of the host's ([`waits_for_saved`]).
    early: Vec<RoomCmd>,
    /// The replies and marks of notifications (`quick`).
    quick: quick::Quick,
    /// Orders handles by opening (`kept_unread`).
    next_seq: u64,
    /// Numbers read requests (`ReadState::in_flight`).
    next_read: u64,
    /// The newest number of a viewing given to a room or a thread
    /// (`TimelineSnapshot.viewing`), so that no two of the account share one.
    viewings: u64,
    /// The shared settings read for `prefs_rev`.
    prefs: Option<(u64, Prefs)>,
    /// The edits begun, and how their messages were shown then (`actions`).
    pub(super) edits: super::actions::Edits,
    /// The messages chosen to be forwarded (`actions`).
    pub(super) forwards: super::actions::Forwards,
    /// The read marks and "mark unread" requests, one after another in each
    /// room (`unread`).
    turns: unread::Turns,
    /// Numbers `Room.mark_unread` calls (`Handle::left`).
    next_unread: u64,
    /// The account's uploads, by room and thread (`uploads`).
    uploads: uploads::Uploads,
    /// Opens, creations and joins whose request runs (`targets`).
    targets: targets::Targets,
    /// The room actions running and waiting (`room_actions`).
    actions: room_actions::Actions,
    /// The reading rule the open rooms last followed
    /// (`ui.mark_read_on_open`), to act when it changes.
    rule: Option<bool>,
    /// Replies and `on_closed` calls held until the batch is published.
    answers: Vec<Answer>,
    /// Grows at every start of a catch-up ([`start_catch_up`]).
    catch_up: u64,
    /// The newest start of a catch-up no sync has ended yet: a room opened
    /// meanwhile catches up too.
    catching_up: Option<u64>,
    /// Grows at every start of a sync ([`sync_started`]).
    syncs: u64,
    /// Numbers rule B's questions (`Question::asking`) and the thread
    /// read rule's (`threads::ask`).
    next_question: u64,
    /// Numbers row (e)'s grace periods (`Grace::seq`), also of threads.
    next_grace: u64,
    /// Row (e)'s grace period; [`UNEXPLAINED_GRACE`] unless the tests set
    /// one (`RoomCmd::TestClock`).
    grace: Option<Duration>,
    /// How far the tests moved the rooms' clock ahead ([`now`]).
    clock: Duration,
    /// Orders the thread read rule's states, first pages and questions
    /// (`threads::stamp`).
    stamps: u64,
    /// The running `Room.reveal` seeks (`reveal`).
    reveals: reveal::Reveals,
    /// The lists `Room.suggest` keeps and the calls waiting (`suggest`).
    suggest: suggest::Suggest,
    /// The slash commands running and waiting, by room (`commands`).
    commands: commands::Commands,
    /// The reports running (`reports`).
    reports: reports::Reports,
    /// The `Account.block_person` calls running (`person_block`).
    blocks: person_block::Blocks,
}

/// What a handle number names.
#[derive(Clone)]
enum HandleOf {
    Room(String),
    Thread { rid: String, tmid: String },
}

struct Handle {
    shared: Arc<RoomShared>,
    visible: bool,
    seq: u64,
    /// Nothing was published to it yet.
    fresh: bool,
    /// The `Room.mark_unread` (its number) since which this handle's viewing
    /// is over: it shows the room and reads nothing (`unread`).
    left: Option<u64>,
}

impl Handle {
    /// On screen before a person who reads the room.
    fn views(&self) -> bool {
        self.visible && self.left.is_none()
    }
}

/// What a timeline snapshot was last built from.
#[derive(Clone, PartialEq, Eq)]
struct Key {
    epoch: u64,
    timeline: Option<((u64, u64), u64)>,
    /// `SETTINGS`, `PERMISSIONS`, `ROLES`, `EMOJI`, `ME`, each on its own
    /// (see `view.rs`).
    revisions: [u64; 5],
    /// The `PRESENCE` revision in a direct room (its header shows the
    /// partner's presence), 0 elsewhere.
    presence: u64,
    /// The room's typing line.
    typing: Option<TypingLabel>,
    room_rev: u64,
    failed_rev: u64,
    history_error: Option<ErrorInfo>,
    real_names: Option<bool>,
    reading: dto::RoomReading,
    first_unread_id: Option<String>,
    /// `ReadState::viewing`: a new number is published by itself.
    viewing: u64,
    /// The indicator scheme (rows' thread marks, the header's threads mark).
    scheme: IndicatorScheme,
    /// `OpenRoom::threads_rev`.
    threads_rev: u64,
    /// `E2eState::rev`: the header's encryption and send state.
    e2e_rev: u64,
    /// `CallsState::rev`: the rows' call cards.
    calls_rev: u64,
    threads_unsent: ThreadsUnsent,
}

/// An open room. One with no room handle is "kept": it stays open for its
/// threads and thread lists (watch, timeline, sync mark), builds no
/// snapshot, is never visible and never marked read.
#[derive(Default)]
struct OpenRoom {
    handles: BTreeMap<u64, Handle>,
    /// Its open threads, by `tmid`.
    threads: BTreeMap<String, OpenThread>,
    /// Its open thread lists, by handle.
    lists: BTreeMap<u64, lists::OpenList>,
    /// The watch and the session generation it belongs to.
    watch: Option<(u64, RoomWatch)>,
    /// Ends (its sender goes) once the watch asked last was answered.
    watch_answered: Option<watch::Receiver<()>>,
    /// A watch is being obtained under this session generation.
    watching: Option<u64>,
    /// The error of the last history page, while the timeline shows it failed.
    history_error: Option<ErrorInfo>,
    /// `load_older` callers waiting for the page in flight.
    older: Vec<Reply<bool>>,
    /// Grows whenever the room's entry (room, subscription) changed.
    room_rev: u64,
    /// Grows with every change of the room's failed sends.
    failed_rev: u64,
    /// Grows when a thread parent of this room changed, or an open thread
    /// of it: a `tshow` row's excerpt reads a parent that may live outside
    /// the room's timeline.
    threads_rev: u64,
    /// The `in_thread` excerpts of the room's `tshow` rows.
    excerpts: dto::Excerpts,
    key: Option<Key>,
    /// The last published snapshot, shared with the handles' slots.
    last: Option<Arc<TimelineSnapshot>>,
    /// The timeline epoch at the first open: history loaded under it counts
    /// as seen by the read mark of the open.
    open_epoch: Option<(u64, u64)>,
    /// `RoomsState::syncs` when the first page of the current timeline was
    /// requested: a page requested before a sync started may miss what a
    /// catch-up missed ([`sync_filled`]).
    page_at: Option<u64>,
    /// History pages asked in a row by a page that showed nothing
    /// ([`PAGES_BY_THEMSELVES`]).
    chain: u32,
    read: ReadState,
}

/// The desktop's read-mark bookkeeping (`RoomView`), without a viewport.
#[derive(Default)]
struct ReadState {
    /// The number of the request in flight.
    in_flight: Option<u64>,
    /// Callers of the request in flight.
    waiters: Vec<Reply<()>>,
    /// An automatic mark was asked for meanwhile.
    again: bool,
    /// An explicit mark asked for meanwhile (with threads when any caller
    /// asked so) and its callers.
    queued: Option<(bool, Vec<Reply<()>>)>,
    /// The room was unread when a handle was opened and not marked since.
    on_show: bool,
    /// Newest message from others (ms) counted as read.
    marked_upto: MarkedUpto,
    /// What the last read mark sent from here covered (ms), until the
    /// subscription's `ls` reaches it: rule B measures the first unread from
    /// it meanwhile (`reading::first_unread`), from `ls` alone afterwards.
    ls_due: Option<i64>,
    /// The subscription's unread state when the mark of `ls_due` was sent:
    /// while it is still the current one, the mark's own subscription change
    /// is what the room waits for ([`reading_of`]).
    due_state: Option<reading::UnreadState>,
    /// `marked_upto`, `on_show`, `ls_due` and `due_state` before the request
    /// in flight.
    undo: Option<Undo>,
    /// The positions visible handles reported on screen during the room's
    /// current viewing (`Room.message_shown`): rule B's evidence
    /// (`reading`).
    seen: reading::Seen,
    /// The number of the current viewing (`TimelineSnapshot.viewing`): a
    /// report made in another one counts nothing ([`message_shown`]).
    viewing: u64,
    /// The timeline the current viewing belongs to ([`timeline_mark`]).
    timeline: Option<TimelineMark>,
    /// The subscription's last seen time (ms) when the first unread was last
    /// followed ([`Self::marked_unread`]).
    ls: Option<i64>,
    /// What was in the room when `mark_read` was called: rule B waits for
    /// nothing of it until `ls` changes.
    dismissed: Option<reading::Dismissed>,
    /// A catch-up that can still bring rows into the timeline is
    /// outstanding since this start (`RoomsState::catch_up`): rule B waits
    /// (row (a)) until a sync that began after it was applied
    /// ([`sync_filled`]).
    catching_up: Option<u64>,
    /// Rule B's question to the server about an unread state no loaded row
    /// explains (row (e), [`ask`]).
    question: Question,
}

/// A room's timeline as a viewing belongs to it: its epoch, whether it shows
/// saved rows, whether its first page is in.
type TimelineMark = ((u64, u64), bool, bool);

impl ReadState {
    /// Up to where nothing is unread for rule B besides the subscription's
    /// last seen time `ls` (ms): what a mark sent from here covers until
    /// `ls` reaches it, and what was there when `mark_read` was called.
    fn covered(&self, ls: Option<i64>) -> Option<i64> {
        self.ls_due.max(self.dismissed.and_then(|d| d.upto(ls)))
    }

    /// Follows the subscription's last seen time to `ls` (ms); `counted`: it
    /// has a number of unread messages. Whether that is a "mark unread" made
    /// elsewhere: `ls` went back, or it changed and still lies below what a
    /// mark sent from here covered, whose own change came in the same batch
    /// or was lost, or below what counts as seen here. A "mark unread" always leaves a number, so without one
    /// the latter is a read (another device's, or an earlier mark of this
    /// one) that the server took before the mark: nothing is due but the
    /// mark's change. With one it can be such a read and a counted message;
    /// that costs a new viewing and no mark (`marked_upto` stays).
    ///
    /// What the marks sent from here covered is unread again then, also for
    /// one in flight that fails.
    fn marked_unread(&mut self, ls: i64, counted: bool) -> bool {
        let before = self.ls.replace(ls);
        let back = before.is_some_and(|b| ls < b);
        let below = before != Some(ls)
            && (self.ls_due.is_some_and(|due| ls < due) || self.seen.counts_after(ls));
        if !(back || below && counted) {
            return false;
        }
        self.ls_due = None;
        self.due_state = None;
        if let Some((_, _, due, state)) = &mut self.undo {
            *due = None;
            *state = None;
        }
        true
    }
}

/// `ReadState::undo`.
type Undo = (MarkedUpto, bool, Option<i64>, Option<reading::UnreadState>);

/// Row (e) of rule B (`reading`): what the server was asked, and answered,
/// about the room's unread states.
#[derive(Default)]
struct Question {
    /// The question in flight: its number (`RoomsState::next_question`) and
    /// the unread state it asks about.
    asking: Option<(u64, reading::UnreadState)>,
    /// The unread state the server answered for: while the subscription
    /// stays in it and no loaded row explains it, nothing was left to load,
    /// and it counts as explained.
    answered: Option<reading::UnreadState>,
    /// The unread state whose question failed: asked again only at the next
    /// occasion (a sync applied, a new viewing), not at every batch.
    failed: Option<reading::UnreadState>,
    /// The grace period of the unread state the room would ask about.
    waiting: Option<Grace>,
}

/// Row (e) waits [`UNEXPLAINED_GRACE`] from when an unread state was first
/// seen unexplained in a room that could ask about it before it asks: the
/// message normally arrives meanwhile, and row (c) or (d) takes over. One
/// per room; a new unread state restarts it, and it goes (its timer with
/// it) once the room could no longer ask about it ([`ask`]: hidden, not
/// unexplained any more, a catch-up after a reconnect or a suspension) or
/// the room goes (closed, signed out).
struct Grace {
    state: reading::UnreadState,
    /// When the state was first seen unexplained (the rooms' clock, [`now`]).
    since: Instant,
    /// The number of the period (`RoomsState::next_grace`).
    seq: u64,
    /// Its timer fired.
    over: bool,
    timer: AbortHandle,
}

impl Drop for Grace {
    fn drop(&mut self) {
        self.timer.abort();
    }
}

impl OpenRoom {
    /// Over room handles only: a thread handle never makes its room visible.
    fn visible(&self) -> bool {
        self.handles.values().any(Handle::views)
    }

    /// The callers waiting for a page and for read marks.
    fn take_waiters(&mut self) -> (Vec<Reply<bool>>, Vec<Reply<()>>) {
        let mut reads = std::mem::take(&mut self.read.waiters);
        if let Some((_, w)) = self.read.queued.take() {
            reads.extend(w);
        }
        (std::mem::take(&mut self.older), reads)
    }
}

pub(super) fn answer<T: Send + 'static>(
    actor: &mut Actor,
    reply: Reply<T>,
    result: Result<T, FfiError>,
) {
    actor.rooms.answers.push(Box::new(move || {
        let _ = reply.send(result);
    }));
}

/// Answers a send or a retry: once the message is on the disk too, when the
/// host keeps what is unsent.
fn answer_kept<T: Send + 'static>(actor: &mut Actor, reply: Reply<T>, r: Result<T, FfiError>) {
    let gate = if r.is_ok() { unsent::gate(actor) } else { None };
    if gate.is_none() {
        return answer(actor, reply, r);
    }
    let (tx, published) = oneshot::channel();
    later(actor, move || {
        let _ = tx.send(());
    });
    tokio::spawn(async move {
        if published.await.is_ok() {
            unsent::passed(gate).await;
            let _ = reply.send(r);
        }
    });
}

fn draft(actor: &mut Actor, handle: u64, reply: Reply<String>) {
    let r = handle_of(actor, handle).map(|(rid, kind)| {
        actor
            .ws
            .draft(&rid, kind.tmid())
            .unwrap_or_default()
            .to_owned()
    });
    answer(actor, reply, r);
}

/// Runs `f` once the batch is published, with the held replies (an
/// `on_closed` of another area).
pub(super) fn later(actor: &mut Actor, f: impl FnOnce() + Send + 'static) {
    actor.rooms.answers.push(Box::new(f));
}

pub(super) fn handle(actor: &mut Actor, cmd: RoomCmd) {
    match cmd {
        RoomCmd::Quick(cmd) => quick::handle(actor, cmd),
        RoomCmd::Open {
            rid,
            handle,
            shared,
            reply,
        } => {
            let r = open(actor, rid, handle, shared);
            answer(actor, reply, r);
        }
        RoomCmd::OpenThread {
            rid,
            id,
            handle,
            shared,
            reply,
        } => threads::open(actor, rid, id, handle, shared, reply),
        RoomCmd::OpenList {
            room,
            handle,
            filter,
            text,
            shared,
            reply,
        } => lists::open(actor, room, handle, filter, &text, shared, reply),
        RoomCmd::MoreThreads { handle, reply } => lists::more(actor, handle, reply),
        RoomCmd::Close { handle } => {
            // Sent before the room was left.
            send_early(actor);
            close_handle(actor, handle);
        }
        RoomCmd::Visible { handle, visible } => match actor.rooms.handles.get(&handle) {
            Some(HandleOf::Thread { .. }) => threads::set_visible(actor, handle, visible),
            _ => set_visible(actor, handle, visible),
        },
        RoomCmd::RenewViewing { handle } => renew_viewing(actor, handle),
        RoomCmd::Older { handle, reply } => match actor.rooms.handles.get(&handle) {
            Some(HandleOf::Thread { .. }) => threads::older(actor, handle, reply),
            _ => older(actor, handle, reply),
        },
        cmd @ RoomCmd::Send { .. } => {
            if waits_for_saved(actor, &cmd) {
                actor.rooms.early.push(cmd);
            } else {
                send_now(actor, cmd);
            }
        }
        RoomCmd::Retry {
            handle,
            id,
            only_encrypted,
            reply,
        } => {
            let r = retry(actor, handle, &id, only_encrypted);
            answer_kept(actor, reply, r);
        }
        RoomCmd::WriteUnencrypted { handle, why, reply } => {
            let r = write_unencrypted(actor, handle, why);
            answer(actor, reply, r);
        }
        RoomCmd::Discard { handle, id } => {
            if let Ok((rid, _)) = handle_of(actor, handle) {
                discard(actor, &rid, &id);
            }
        }
        RoomCmd::SendFile {
            handle,
            file,
            options,
            reply,
        } => uploads::send_file(actor, handle, file, options, reply),
        RoomCmd::Upload {
            handle,
            id,
            op,
            reply,
        } => uploads::op(actor, handle, &id, op, reply),
        RoomCmd::CancelUploads { reply } => uploads::cancel_all(actor, reply),
        RoomCmd::TakeCutUploads { reply } => unsent::take_cut(actor, reply),
        RoomCmd::Unsent { reply } => unsent::ask(actor, reply),
        RoomCmd::KeptMessages { reply } => unsent::ask_kept(actor, reply),
        RoomCmd::Read {
            handle,
            threads,
            reply,
        } => match actor.rooms.handles.get(&handle) {
            // `include_threads` means nothing for one thread.
            Some(HandleOf::Thread { .. }) => threads::explicit_read(actor, handle, reply),
            _ => explicit_read(actor, handle, threads, reply),
        },
        RoomCmd::Shown {
            handle,
            id,
            viewing,
        } => match actor.rooms.handles.get(&handle) {
            Some(HandleOf::Thread { .. }) => threads::message_shown(actor, handle, &id, viewing),
            _ => message_shown(actor, handle, &id, viewing),
        },
        RoomCmd::Draft { handle, reply } => match unsent::opened(actor, |k| k.drafts) {
            None => draft(actor, handle, reply),
            // A stored draft is still to be read.
            opened => {
                let tx = actor.done_tx.clone();
                tokio::spawn(async move {
                    unsent::passed(opened).await;
                    let _ = tx.send(Done::Room(RoomDone::Draft { handle, reply }));
                });
            }
        },
        RoomCmd::SetDraft { handle, text } => {
            if let Ok((rid, kind)) = handle_of(actor, handle) {
                actor.ws.set_draft(&rid, kind.tmid(), &text);
            }
        }
        RoomCmd::RecoverThread(ask) => {
            match unsent::opened(actor, |k| k.drafts || k.messages) {
                None => threads::recover(actor, ask),
                // The room's stored draft is still to be read.
                opened => {
                    let tx = actor.done_tx.clone();
                    tokio::spawn(async move {
                        unsent::passed(opened).await;
                        let _ = tx.send(Done::Room(RoomDone::RecoverThread(ask)));
                    });
                }
            }
        }
        RoomCmd::Act { handle, cmd } => super::actions::handle(actor, handle, cmd),
        RoomCmd::BlockPerson(ask) => person_block::start(actor, ask),
        RoomCmd::ReportUser {
            user_id,
            description,
            reply,
        } => {
            if !actor.is_signed_in() {
                answer(actor, reply, Err(FfiError::NotSignedIn));
            } else if !rustket_core::moderation::can_report(&actor.ws, &user_id) {
                answer(
                    actor,
                    reply,
                    Err(FfiError::Refused {
                        refusal: Refusal::NotAllowed,
                    }),
                );
            } else {
                reports::start(actor, reports::Target::User(user_id), description, reply);
            }
        }
        RoomCmd::OpenTarget {
            target,
            rooms,
            handle,
            shared,
            reply,
        } => targets::open_target(actor, target, rooms, handle, shared, reply),
        RoomCmd::Create { room, reply } => targets::create(actor, room, reply),
        RoomCmd::DiscussionDraft {
            handle,
            message,
            reply,
        } => discussions::draft(actor, handle, message.as_deref(), reply),
        RoomCmd::CreateDiscussion { handle, new, reply } => {
            discussions::create(actor, handle, new, reply);
        }
        RoomCmd::Join {
            handle,
            code,
            reply,
        } => targets::join(actor, handle, code, reply),
        RoomCmd::TestWait { wait } => targets::set_wait(actor, wait),
        RoomCmd::Action { handle, job } => room_actions::start(actor, handle, job),
        RoomCmd::ActionIn { rid, job } => room_actions::start_in(actor, rid, job),
        RoomCmd::TestActionWait { wait } => room_actions::set_wait(actor, wait),
        RoomCmd::ResetEncryptionKey { handle, reply } => {
            super::e2e::keys::reset_room_key(actor, handle, reply);
        }
        RoomCmd::TestClock { grace, advance } => {
            if grace.is_some() {
                actor.rooms.grace = grace;
            }
            actor.rooms.clock += advance;
        }
        RoomCmd::Search {
            handle,
            text,
            offset,
            reply,
        } => search::start(actor, handle, &text, offset, reply),
        RoomCmd::Details(cmd) => details::handle(actor, cmd),
        RoomCmd::Suggest {
            handle,
            asked,
            ask_server,
            reply,
        } => suggest::start(actor, handle, asked, ask_server, reply),
        RoomCmd::RunCommand {
            handle,
            text,
            reply,
        } => commands::start(actor, handle, text, reply),
        RoomCmd::Reveal {
            handle,
            id,
            ts_ms,
            reply,
        } => reveal::start(actor, handle, id, ts_ms, reply),
        RoomCmd::LinkTarget { url, reply } => {
            let _ = reply.send(Ok(links::link_target(actor, &url)));
        }
        RoomCmd::QuoteTarget {
            handle,
            message_id,
            quoted,
            reply,
        } => {
            let r = links::quote_target(actor, handle, &message_id, &quoted);
            answer(actor, reply, r);
        }
        RoomCmd::Locate { handle, id, reply } => {
            let _ = reply.send(links::locate_step(actor, handle, &id));
        }
        RoomCmd::ThreadIsGone {
            handle,
            tmid,
            reply,
        } => {
            let _ = reply.send(links::thread_gone_step(actor, handle, &tmid));
        }
        RoomCmd::Rest { reply } => {
            let r = asset_client(actor);
            answer(actor, reply, r);
        }
        RoomCmd::Transfer { reply } => {
            let r = super::download::grant(actor);
            answer(actor, reply, r);
        }
    }
}

pub(super) fn done(actor: &mut Actor, done: RoomDone) {
    match done {
        RoomDone::Quick(done) => quick::done(actor, done),
        RoomDone::Draft { handle, reply } => draft(actor, handle, reply),
        RoomDone::RecoverThread(ask) => threads::recover(actor, ask),
        RoomDone::Kept(ask) => unsent::tell_kept(actor, ask),
        RoomDone::Early => send_early(actor),
        RoomDone::Unsent { reply } => unsent::tell(actor, reply),
        RoomDone::Watched {
            generation,
            rid,
            result,
        } => watched(actor, generation, &rid, *result),
        RoomDone::Page {
            epoch,
            rid,
            ticket,
            cursor,
            result,
        } => {
            if epoch == actor.epoch {
                page_done(actor, &rid, ticket, cursor, result);
            }
        }
        RoomDone::Sent {
            epoch,
            number,
            rid,
            id,
            result,
        } => {
            // Given up, settled or discarded meanwhile: only the server's word
            // on the message still counts.
            if epoch == actor.epoch {
                sends::ended(actor, &rid, &id, &result);
            }
            let current = actor.rooms.sends.is_current(&id, number)
                || matches!(*result, Ok(_) | Err(SendError::Deleted));
            if epoch == actor.epoch && current {
                sent(actor, &rid, &id, *result);
            }
        }
        RoomDone::MarkedRead {
            epoch,
            rid,
            read,
            result,
        } => {
            if epoch == actor.epoch {
                marked_read(actor, &rid, read, result);
            }
        }
        RoomDone::Answered {
            epoch,
            rid,
            question,
            result,
        } => {
            if epoch == actor.epoch {
                answered(actor, &rid, question, *result);
            }
        }
        RoomDone::Act(done) => super::actions::done(actor, done),
        RoomDone::Unseen { epoch, answer } => {
            if epoch == actor.epoch {
                actor.ws.unseen_answered(answer);
            }
        }
        RoomDone::Unread(done) => unread::done(actor, done),
        RoomDone::Upload(done) => uploads::done(actor, done),
        RoomDone::Target(done) => targets::done(actor, done),
        RoomDone::Action(done) => room_actions::done(actor, done),
        RoomDone::Search(done) => search::done(actor, done),
        RoomDone::Details(done) => details::done(actor, *done),
        RoomDone::Suggest(done) => suggest::done(actor, *done),
        RoomDone::Command(done) => commands::done(actor, done),
        RoomDone::Report(done) => reports::done(actor, done),
        RoomDone::BlockPerson(done) => person_block::done(actor, done),
        RoomDone::Resolved {
            epoch,
            handle,
            fetch,
            result,
        } => {
            if epoch == actor.epoch {
                threads::resolved(actor, handle, fetch, *result);
            }
        }
        RoomDone::ThreadPage {
            epoch,
            rid,
            tmid,
            ticket,
            result,
        } => {
            if epoch == actor.epoch {
                threads::page_done(actor, &rid, &tmid, ticket, result);
            }
        }
        RoomDone::Parent {
            epoch,
            rid,
            tmid,
            fetch,
            result,
        } => {
            if epoch == actor.epoch {
                threads::parent_done(actor, &rid, &tmid, fetch, *result);
            }
        }
        RoomDone::ThreadMarked {
            epoch,
            rid,
            tmid,
            read,
            result,
        } => {
            if epoch == actor.epoch {
                threads::marked(actor, &rid, &tmid, read, result);
            }
        }
        RoomDone::ThreadAsked {
            epoch,
            rid,
            tmid,
            question,
            result,
        } => {
            if epoch == actor.epoch {
                threads::asked(actor, &rid, &tmid, question, result);
            }
        }
        RoomDone::FirstPageAgain {
            epoch,
            rid,
            tmid,
            failed,
        } => {
            if epoch == actor.epoch {
                first_page_again(actor, &rid, tmid.as_deref(), failed);
            }
        }
        RoomDone::ListPage {
            epoch,
            rid,
            handle,
            ticket,
            result,
        } => {
            if epoch == actor.epoch {
                lists::page_done(actor, &rid, handle, ticket, *result);
            }
        }
        RoomDone::ThreadGraceOver {
            epoch,
            rid,
            tmid,
            seq,
        } => {
            if epoch == actor.epoch {
                threads::grace_over(actor, &rid, &tmid, seq);
            }
        }
        RoomDone::GraceOver { epoch, rid, seq } => {
            let waiting = actor
                .rooms
                .rooms
                .get_mut(&rid)
                .and_then(|r| r.read.question.waiting.as_mut())
                .filter(|g| g.seq == seq);
            if epoch == actor.epoch
                && let Some(g) = waiting
            {
                // Asked by `ask` after this batch.
                g.over = true;
            }
        }
    }
}

/// Whether room `rid` is open (watched).
pub(super) fn is_open(actor: &Actor, rid: &str) -> bool {
    actor.rooms.rooms.contains_key(rid)
}

/// The rids of the open rooms (a resync brings their timelines up to date).
pub(super) fn open_rids(actor: &Actor) -> Vec<String> {
    actor.rooms.rooms.keys().cloned().collect()
}

/// A session became ready, reconnected or finished a sync: open rooms get
/// their watch back, reopen a timeline the workspace dropped, and load the
/// first page again when it is missing or failed (`RoomView::on_reconnect`).
/// A visible room that is unread is marked read (an automatic mark that
/// failed offline is retried), under rule B only once its first unread was
/// seen, after the reconnect or before it, and nothing came since (`readable`).
/// `reconnected`: a new connection (a session ready, except the first one
/// after a resume, `lifecycle::take_resume_ready`, whose suspension already
/// started the ranges over; a reconnect after a loss), where what was
/// reported before counts no more (rule B); not at the end of a sync, which
/// keeps the range unless it filled it in ([`sync_filled`]).
pub(super) fn on_reconnect(actor: &mut Actor, reconnected: bool) {
    for rid in open_rids(actor) {
        if reconnected {
            new_viewing(actor, &rid);
        } else {
            follow_first(actor, &rid);
        }
        ensure_watch(actor, &rid);
        let needs_history = !permissions::preview_blocked(&actor.ws, &rid)
            && actor
                .ws
                .timeline(&rid)
                .is_none_or(|t| !t.pagination.loaded || t.pagination.error.is_some());
        if actor.ws.timeline(&rid).is_none() {
            actor.ws.open_room(&rid);
        }
        if needs_history {
            let _ = start_page(actor, &rid);
        }
        if readable(actor, &rid) && (show_due(actor, &rid) || wants_auto_read(actor, &rid)) {
            auto_read(actor, &rid, if reconnected { "reconnect" } else { "sync" });
        }
        threads::on_reconnect(actor, &rid, reconnected);
    }
}

/// Events may have been missed (the connection was lost, a stream other
/// than a room's own was degraded, a resync was asked for, a new session is
/// ready, the app was suspended): every open room catches up until a sync
/// that starts after this applied its room sync, or the full load (rule B
/// waits meanwhile, [`sync_filled`]).
pub(super) fn start_catch_up(actor: &mut Actor) {
    actor.rooms.catch_up += 1;
    let at = actor.rooms.catch_up;
    actor.rooms.catching_up = Some(at);
    for room in actor.rooms.rooms.values_mut() {
        room.read.catching_up = Some(at);
    }
}

/// A catch-up was started that no sync has ended yet ([`start_catch_up`]).
pub(super) fn is_catching_up(actor: &Actor) -> bool {
    actor.rooms.catching_up.is_some()
}

/// When a sync starts: the catch-ups it ends and its number.
#[derive(Clone, Copy, Default)]
pub(crate) struct SyncStart {
    /// The catch-ups started so far ([`start_catch_up`]).
    catch_up: u64,
    /// This sync's number (`RoomsState::syncs`).
    sync: u64,
}

/// A sync starts now: it ends the catch-ups started so far ([`sync_filled`]).
pub(super) fn sync_started(actor: &mut Actor) -> SyncStart {
    actor.rooms.syncs += 1;
    SyncStart {
        catch_up: actor.rooms.catch_up,
        sync: actor.rooms.syncs,
    }
}

/// What the open rooms' timelines held before a sync is applied, to tell
/// afterwards what it filled in ([`sync_filled`]), and the catch-ups the
/// sync ends.
pub(super) struct SyncBefore {
    rooms: Vec<RoomBefore>,
    started: SyncStart,
}

struct RoomBefore {
    rid: String,
    /// `Timeline::epoch`: it changes when the sync replaces the timeline.
    epoch: Option<(u64, u64)>,
    /// The messages applied that were no row the timeline showed (not
    /// loaded, or not shown then; pending rows are held).
    new: Vec<String>,
    /// The sync brought the room's messages (a room sync of a resync).
    covered: bool,
    /// The room's sync failed: what it missed is not in the timeline.
    failed: bool,
    /// The room's open threads.
    threads: Vec<threads::ThreadBefore>,
}

/// What the timeline of open room `rid` and its open threads hold before
/// `messages` of that room are applied.
fn room_before<'a>(
    actor: &Actor,
    rid: String,
    messages: impl IntoIterator<Item = &'a Message> + Clone,
) -> RoomBefore {
    let threads = threads::before(actor, &rid, messages.clone());
    let t = actor.ws.timeline(&rid);
    let held = |id: &str| {
        t.and_then(|t| t.get(id)).is_some_and(|i| {
            i.is_pending() || reading::shown_position(&actor.ws, &rid, id).is_some()
        })
    };
    let new = messages
        .into_iter()
        // A longer id is never shown.
        .filter(|m| m.id.len() <= MAX_ID_LEN && !held(&m.id))
        .map(|m| m.id.clone())
        .collect();
    RoomBefore {
        epoch: t.map(|t| t.epoch()),
        rid,
        new,
        covered: false,
        failed: false,
        threads,
    }
}

/// Takes [`SyncBefore`] for every open room, before `syncs` (the room syncs
/// of a resync, in the order of `synced`, their rooms; none for the full
/// load) are applied. `started`: [`sync_started`] when the sync started.
pub(super) fn before_sync(
    actor: &Actor,
    synced: &[String],
    syncs: &[rocketchat::Result<RoomSync>],
    started: SyncStart,
) -> SyncBefore {
    let rooms = open_rids(actor)
        .into_iter()
        .map(|rid| {
            let messages = syncs
                .iter()
                .filter_map(|r| r.as_ref().ok())
                .filter(|rs| rs.rid == rid)
                .flat_map(|rs| &rs.updated);
            let mut b = room_before(actor, rid.clone(), messages);
            let mut results = synced.iter().zip(syncs).filter(|(r, _)| **r == b.rid);
            b.covered = results.clone().next().is_some();
            b.failed = results.any(|(_, result)| result.is_err());
            b
        })
        .collect();
    SyncBefore { rooms, started }
}

/// Rule B, after a sync was applied:
/// - The catch-ups that started before the sync end for every open room
///   (row (a)), and a question to the server that failed is asked again
///   (row (e)).
/// - A room whose room sync failed, or that the sync did not cover while
///   its first page was requested before the sync started, during a
///   catch-up the sync ends (that page may lack what the catch-up missed),
///   loads its timeline again; until that page arrives unread messages may
///   be older than the loaded history (row (b)).
/// - A room whose timeline the sync replaced (or that loads it again)
///   starts a new viewing: what was reported belonged to the old one, and
///   the page loaded again may bring what was missing.
/// - A room where it filled in a row starts a new viewing, reported rows or
///   none ([`room_filled`]). A sync that only changed or deleted rows the
///   timeline held keeps the range (a first unread it moves was held, so the
///   reports passed over it or not, as for any deletion).
pub(super) fn sync_filled(actor: &mut Actor, before: SyncBefore) {
    let SyncBefore { rooms, started } = before;
    if actor
        .rooms
        .catching_up
        .is_some_and(|c| c <= started.catch_up)
    {
        actor.rooms.catching_up = None;
    }
    for b in rooms {
        let Some(room) = actor.rooms.rooms.get_mut(&b.rid) else {
            continue;
        };
        let r = &mut room.read;
        let ends = r.catching_up.is_some_and(|c| c <= started.catch_up);
        if ends {
            r.catching_up = None;
        }
        r.question.failed = None;
        let stale = ends && !b.covered && room.page_at.is_some_and(|p| p < started.sync);
        if b.failed || stale {
            actor.ws.reset_room_timelines(&b.rid);
            room_reset(actor, &b.rid);
        }
        room_filled(actor, &b);
    }
}

/// Open room `b.rid` after messages were applied to its timeline: rows filled
/// in (a sync, the answer to a question, a page) start a new viewing, also
/// when the first unread is an older one and stays. The host's reports of a
/// layout without them may be on their way still, and a report made before
/// together with a later one would cover them. What counts as seen stays, and
/// the rows filled in do not. Replies filled into an open
/// thread are its own business ([`threads::filled`]).
fn room_filled(actor: &mut Actor, b: &RoomBefore) {
    for t in &b.threads {
        threads::filled(actor, &b.rid, t);
    }
    if follow_timeline(actor, &b.rid) {
        return;
    }
    let filled = b
        .new
        .iter()
        .any(|id| reading::shown_position(&actor.ws, &b.rid, id).is_some());
    if !filled {
        return;
    }
    // One of the new rows that became the first unread ends the ranges here.
    follow_first(actor, &b.rid);
    new_viewing(actor, &b.rid);
}

/// The session goes (the app is suspended): every open room drops its
/// watch, which unsubscribes; the next session's [`on_reconnect`] watches
/// again. What was reported before counts no more (rule B), and every open
/// room catches up ([`start_catch_up`]). A creation or a join waiting for
/// its subscription answers its read's error (`targets::suspended`); a room
/// action waiting for its change applies it (`room_actions::suspended`); a
/// suggestion waiting for a load answers `NotConnected` (`suggest::suspended`),
/// and so does a slash command not sent yet (`commands::suspended`).
pub(super) fn drop_watches(actor: &mut Actor) {
    // No session brings a subscription now.
    targets::suspended(actor);
    room_actions::suspended(actor);
    suggest::suspended(actor);
    commands::suspended(actor);
    start_catch_up(actor);
    threads::suspended(actor);
    for rid in open_rids(actor) {
        new_viewing(actor, &rid);
        if let Some(room) = actor.rooms.rooms.get_mut(&rid) {
            room.watch = None;
            room.watching = None;
        }
    }
}

/// The history of `rid` was replaced: an open room reloads its first page.
pub(super) fn room_reset(actor: &mut Actor, rid: &str) {
    if !actor.rooms.rooms.contains_key(rid) {
        return;
    }
    if actor.ws.timeline(rid).is_none() {
        actor.ws.open_room(rid);
    }
    if start_page(actor, rid) != PageStart::Started {
        release_older(actor, rid);
    }
    threads::room_reset(actor, rid);
}

/// The workspace is about to be replaced (sign-in, sign-out, a session the
/// server ended): every open room ends with `on_closed(SignedOut)`, and the
/// failed sends of the old workspace go with it.
pub(super) fn workspace_replaced(actor: &mut Actor) {
    let rooms = std::mem::take(&mut actor.rooms.rooms);
    actor.rooms.handles.clear();
    actor.rooms.lists.clear();
    actor.rooms.failed.clear();
    actor.rooms.edits = super::actions::Edits::default();
    actor.rooms.forwards = super::actions::Forwards::default();
    actor.rooms.turns.clear();
    actor.rooms.sends = sends::Sends::default();
    for cmd in std::mem::take(&mut actor.rooms.early) {
        if let RoomCmd::Send { reply, .. } = cmd {
            answer(actor, reply, Err(FfiError::NotSignedIn));
        }
    }
    quick::workspace_replaced(actor);
    uploads::clear(actor);
    targets::workspace_replaced(actor);
    person_block::workspace_replaced(actor);
    room_actions::workspace_replaced(actor);
    suggest::workspace_replaced(actor);
    commands::workspace_replaced(actor);
    reports::workspace_replaced(actor);
    reveal::end_all(actor, &FfiError::NotSignedIn);
    // A dropped reply would reach its caller as `AccountStopped`.
    for (_, o) in std::mem::take(&mut actor.rooms.opening) {
        answer(actor, o.reply, Err(FfiError::NotSignedIn));
    }
    for (_, mut room) in rooms {
        for h in room.handles.values() {
            h.shared.uploads.put_changed(Vec::new());
            end_later(actor, &h.shared, RoomClosedReason::SignedOut);
        }
        for t in room.threads.values() {
            for h in t.handles.values() {
                h.shared.uploads.put_changed(Vec::new());
            }
        }
        let (older, reads) = room.take_waiters();
        for w in older {
            answer(actor, w, Err(FfiError::NotSignedIn));
        }
        for w in reads {
            answer(actor, w, Err(FfiError::NotSignedIn));
        }
        for (_, t) in std::mem::take(&mut room.threads) {
            threads::end(actor, t, RoomClosedReason::SignedOut, FfiError::NotSignedIn);
        }
        for (_, l) in std::mem::take(&mut room.lists) {
            lists::end(actor, l, RoomClosedReason::SignedOut, FfiError::NotSignedIn);
        }
    }
}

/// The account's uploads for the state about to be published
/// (`uploads::summarize`).
pub(super) fn uploads_active(actor: &Actor) -> u32 {
    uploads::summarize(actor)
}

/// The app is about to be suspended, before the session stops
/// (`uploads::suspending`, `sends::suspending`).
pub(super) fn suspending(actor: &mut Actor) {
    sends::suspending(actor);
    uploads::suspending(actor);
}

/// The actor ends: its uploads stop and their lists empty with the last
/// batch.
pub(super) fn stop_uploads(actor: &mut Actor) {
    uploads::clear(actor);
}

/// After each batch: rooms that left the workspace end, the room changes
/// are applied, visible rooms are marked read, failed-send records of
/// messages no longer failed go, and timelines are published.
pub(super) fn after_changes(actor: &mut Actor, changes: &Changes) {
    uploads::rooms_gone(actor);
    uploads::arrived(actor);
    let gone: Vec<String> = actor
        .rooms
        .rooms
        .keys()
        .filter(|rid| actor.ws.room(rid).is_none())
        .cloned()
        .collect();
    for rid in gone {
        end_room(actor, &rid, RoomClosedReason::Gone);
    }
    threads::openings_gone(actor);
    for rid in open_rids(actor) {
        follow_timeline(actor, &rid);
        follow_first(actor, &rid);
        room_changed(actor, &rid, changes);
        ask(actor, &rid);
        threads::changed(actor, &rid);
        lists::changed(actor, &rid, changes);
    }
    if changes.areas.contains(Dirty::TIMELINES) || !changes.rooms.is_empty() {
        prune_failed(actor);
    }
    targets::check_waits(actor);
    room_actions::check(actor);
    reveal::step(actor);
    publish(actor);
    uploads::publish(actor);
}

/// The last step of a batch, after the account state and the room list are
/// published: the held replies and `on_closed` calls go out.
pub(super) fn flush(actor: &mut Actor) {
    for a in std::mem::take(&mut actor.rooms.answers) {
        a();
    }
}

/// The room kept in the Unread section after it was read (the room of the
/// most recently opened visible handle).
pub(super) fn kept_unread(actor: &Actor) -> Option<String> {
    actor
        .rooms
        .rooms
        .iter()
        .flat_map(|(rid, r)| {
            r.handles
                .values()
                .filter(|h| h.views())
                .map(move |h| (h.seq, rid))
        })
        .max()
        .map(|(_, rid)| rid.clone())
}

// --- open and close ---------------------------------------------------------

fn open(
    actor: &mut Actor,
    rid: String,
    handle: u64,
    shared: Arc<RoomShared>,
) -> Result<(), FfiError> {
    if !actor.is_signed_in() {
        return Err(FfiError::NotSignedIn);
    }
    if actor.ws.room(&rid).is_none() {
        return Err(FfiError::UnknownRoom);
    }
    actor.rooms.next_seq += 1;
    let seq = actor.rooms.next_seq;
    ensure_room(actor, &rid, true);
    // A handle that joins an open room (also one kept for its threads) arms
    // the mark on show again, as a desktop open does.
    let unread = actor.ws.subscription(&rid).is_some_and(mark_clears);
    if let Some(room) = actor.rooms.rooms.get_mut(&rid) {
        room.read.on_show |= unread;
        room.handles.insert(
            handle,
            Handle {
                shared,
                visible: false,
                seq,
                fresh: true,
                left: None,
            },
        );
    }
    actor.rooms.handles.insert(handle, HandleOf::Room(rid));
    Ok(())
}

/// Opens room `rid` in the actor unless it is open: its timeline, its watch
/// and its first page. `on_show`: arm the mark on show (a room handle's
/// open); a room kept for a thread arms nothing.
fn ensure_room(actor: &mut Actor, rid: &str, on_show: bool) {
    if actor.rooms.rule.is_none() {
        actor.rooms.rule = Some(mark_on_open(actor));
    }
    if actor.rooms.rooms.contains_key(rid) {
        return;
    }
    let epoch = actor.ws.open_room(rid).epoch();
    let room = OpenRoom {
        open_epoch: Some(epoch),
        read: ReadState {
            on_show: on_show && actor.ws.subscription(rid).is_some_and(mark_clears),
            // Opened during a catch-up: it catches up too (its first
            // page may come before the streams are back).
            catching_up: actor.rooms.catching_up,
            ..ReadState::default()
        },
        ..OpenRoom::default()
    };
    actor.rooms.rooms.insert(rid.to_owned(), room);
    new_viewing(actor, rid);
    ensure_watch(actor, rid);
    // A channel the server does not let non-members read: no history.
    if !permissions::preview_blocked(&actor.ws, rid) {
        let _ = start_page(actor, rid);
    }
}

/// Removes `handle`; a room closes once it has no handle, no open thread
/// and no thread list (G3, G4). A handle of an `open_thread` still resolving drops it.
fn close_handle(actor: &mut Actor, handle: u64) {
    if let Some(rid) = actor.rooms.lists.remove(&handle) {
        lists::close(actor, &rid, handle);
        close_if_unused(actor, &rid);
        return;
    }
    let Some(of) = actor.rooms.handles.remove(&handle) else {
        // The caller stopped waiting: its answer, when it comes, opens
        // nothing.
        actor.rooms.opening.remove(&handle);
        targets::forget(actor, handle);
        return;
    };
    let rid = match of {
        HandleOf::Room(rid) => {
            if let Some(room) = actor.rooms.rooms.get_mut(&rid) {
                room.handles.remove(&handle);
                room.read.seen.forget(handle);
            }
            rid
        }
        HandleOf::Thread { rid, tmid } => {
            threads::close_handle(actor, &rid, &tmid, handle);
            rid
        }
    };
    close_if_unused(actor, &rid);
}

/// Closes room `rid` when it has no room handle, open thread or thread list.
fn close_if_unused(actor: &mut Actor, rid: &str) {
    if actor
        .rooms
        .rooms
        .get(rid)
        .is_some_and(|r| r.handles.is_empty() && r.threads.is_empty() && r.lists.is_empty())
    {
        close_room(actor, rid);
    }
}

/// Drops the watch and the timeline (as `RoomView::close`); pending sends
/// stay in the workspace's outbox and still settle. Its threads and lists
/// are closed first (their waiters answered `UnknownRoom`), so that
/// `forget_preview` never runs under an open thread. Returns the room with
/// its remaining handles and its closed threads' handles and lists.
fn close_room(actor: &mut Actor, rid: &str) -> Option<OpenRoom> {
    let mut room = actor.rooms.rooms.remove(rid)?;
    for h in room.handles.keys() {
        actor.rooms.handles.remove(h);
    }
    for (tmid, t) in &mut room.threads {
        threads::close(actor, tmid, t);
    }
    for (handle, l) in &mut room.lists {
        actor.rooms.lists.remove(handle);
        lists::release(actor, l);
    }
    room.watch = None;
    super::calls::room_closed(actor);
    actor.ws.close_room(rid);
    // A previewed room (never joined) leaves no trace in the workspace.
    actor.ws.forget_preview(rid);
    let (older, reads) = room.take_waiters();
    for w in older {
        answer(actor, w, Err(FfiError::UnknownRoom));
    }
    for w in reads {
        answer(actor, w, Err(FfiError::UnknownRoom));
    }
    Some(room)
}

/// The room left the workspace: its handles end with `reason`.
fn end_room(actor: &mut Actor, rid: &str, reason: RoomClosedReason) {
    if let Some(room) = close_room(actor, rid) {
        // Its uploads go (`uploads::rooms_gone`): the lists empty first.
        for h in room.handles.values() {
            h.shared.uploads.put_changed(Vec::new());
            end_later(actor, &h.shared, reason);
        }
        for t in room.threads.values() {
            for h in t.handles.values() {
                h.shared.uploads.put_changed(Vec::new());
                end_later(actor, &h.shared, reason);
            }
        }
        for l in room.lists.values() {
            lists::end_later(actor, l, reason);
        }
    }
    threads::openings_of_room_end(actor, rid);
    actor.rooms.failed.remove(rid);
}

/// Ends a handle with `on_closed(reason)` once the batch is published.
fn end_later(actor: &mut Actor, shared: &Arc<RoomShared>, reason: RoomClosedReason) {
    let shared = shared.clone();
    actor
        .rooms
        .answers
        .push(Box::new(move || shared.end(reason)));
}

// --- the watch --------------------------------------------------------------

/// Starts obtaining the watch of `rid` when there is a session, the room has
/// no watch of this session and none is being obtained.
fn ensure_watch(actor: &mut Actor, rid: &str) {
    let Some(session) = actor.session.handle.clone() else {
        return;
    };
    let generation = actor.session.generation;
    let Some(room) = actor.rooms.rooms.get_mut(rid) else {
        return;
    };
    if room.watch.as_ref().is_some_and(|(g, _)| *g == generation)
        || room.watching == Some(generation)
    {
        return;
    }
    room.watching = Some(generation);
    let (answering, answered) = watch::channel(());
    room.watch_answered = Some(answered);
    let (tx, rid) = (actor.done_tx.clone(), rid.to_owned());
    tokio::spawn(async move {
        let result = Box::new(session.session().watch_room(&rid).await);
        drop(answering);
        let _ = tx.send(Done::Room(RoomDone::Watched {
            generation,
            rid,
            result,
        }));
    });
}

/// Asks the watch of every open room that has none, and is over once every
/// watch being obtained was answered, at most after 2 s
/// (`driver::watches_ready`): what a resync's room syncs wait for.
pub(super) fn watches_ready(actor: &mut Actor) -> impl Future<Output = ()> + Send + 'static {
    for rid in open_rids(actor) {
        ensure_watch(actor, &rid);
    }
    let generation = actor.session.generation;
    let rooms = actor.rooms.rooms.values();
    driver::watches_ready(
        rooms
            .filter(|r| r.watching == Some(generation))
            .filter_map(|r| r.watch_answered.clone())
            .collect(),
    )
}

fn watched(actor: &mut Actor, generation: u64, rid: &str, result: rocketchat::Result<RoomWatch>) {
    let current = actor.session.generation;
    // A watch nobody needs any more is dropped here, which unsubscribes.
    let Some(room) = actor.rooms.rooms.get_mut(rid) else {
        return;
    };
    if room.watching == Some(generation) {
        room.watching = None;
    }
    if generation != current {
        return;
    }
    match result {
        Ok(w) => room.watch = Some((generation, w)),
        Err(e) => {
            tracing::warn!(server = %actor.sid, rid, error = %log_safe(&e), "room watch failed");
        }
    }
}

// --- history ----------------------------------------------------------------

/// Pages that follow one another by themselves, in a row, because the one
/// before showed nothing (hidden thread replies or system messages): at
/// most this many, then the chain ends as a page that loaded something
/// does, and the next `load_older` or seek starts a new one. 200 pages are
/// about 10,000 hidden messages in a row, more than honest rooms hold (a
/// long run of thread replies, join messages after a bulk add of users):
/// a bound against a history that never ends, not a pace.
pub(super) const PAGES_BY_THEMSELVES: u32 = 200;

#[derive(PartialEq, Eq)]
enum PageStart {
    Started,
    /// Loading already, or the start of the room was reached.
    Nothing,
    NoRest,
}

/// Requests the next older page of `rid` on the account's REST client; a
/// new chain of pages asked by themselves starts with it.
fn start_page(actor: &mut Actor, rid: &str) -> PageStart {
    start_page_as(actor, rid, false)
}

/// [`start_page`]; `by_itself`: asked because the page before showed
/// nothing (one more of its chain).
fn start_page_as(actor: &mut Actor, rid: &str, by_itself: bool) -> PageStart {
    let Some(rest) = actor.rest.clone() else {
        return PageStart::NoRest;
    };
    let first = actor.ws.timeline(rid).is_some_and(|t| !t.pagination.loaded);
    let Some((mut cursor, ticket)) = actor.ws.begin_load_older_ticket(rid) else {
        return PageStart::Nothing;
    };
    if let Some(room) = actor.rooms.rooms.get_mut(rid) {
        if first {
            room.page_at = Some(actor.rooms.syncs);
        }
        room.chain = if by_itself {
            room.chain.saturating_add(1)
        } else {
            0
        };
    }
    reveal::count(actor, rid, None);
    let (tx, epoch, rid) = (actor.done_tx.clone(), actor.epoch, rid.to_owned());
    tokio::spawn(async move {
        let result = cursor.next_page(&rest).await;
        let _ = tx.send(Done::Room(RoomDone::Page {
            epoch,
            rid,
            ticket,
            cursor,
            result,
        }));
    });
    PageStart::Started
}

fn older(actor: &mut Actor, handle: u64, reply: Reply<bool>) {
    let Some(HandleOf::Room(rid)) = actor.rooms.handles.get(&handle).cloned() else {
        return answer(actor, reply, Err(FfiError::UnknownRoom));
    };
    match start_page(actor, &rid) {
        PageStart::NoRest => answer(actor, reply, Err(FfiError::NotConnected)),
        PageStart::Nothing => answer(actor, reply, Ok(false)),
        PageStart::Started => {
            if let Some(room) = actor.rooms.rooms.get_mut(&rid) {
                room.older.push(reply);
            }
        }
    }
}

/// Answers the `load_older` callers of `rid` with `false` when no page is
/// in flight for them any more.
fn release_older(actor: &mut Actor, rid: &str) {
    let loading = actor
        .ws
        .timeline(rid)
        .is_some_and(|t| t.pagination.loading_before);
    if loading {
        return;
    }
    let waiters = actor
        .rooms
        .rooms
        .get_mut(rid)
        .map(|r| std::mem::take(&mut r.older))
        .unwrap_or_default();
    for w in waiters {
        answer(actor, w, Ok(false));
    }
}

fn page_done(
    actor: &mut Actor,
    rid: &str,
    ticket: PageTicket,
    cursor: HistoryCursor,
    result: rocketchat::Result<Vec<Message>>,
) {
    let (result, error) = match result {
        Ok(ms) => (Ok(ms), None),
        Err(e) => {
            // Not the server's text (as for a send).
            let error = FfiError::of_action(&e);
            let kind = ErrorInfo::from(&error).kind;
            tracing::warn!(server = %actor.sid, rid, kind = ?kind, "history page failed");
            (Err("loading the page failed".to_owned()), Some(error))
        }
    };
    let shown_before = dto::shown_count(&actor.ws, rid);
    let first = actor.ws.timeline(rid).is_some_and(|t| !t.pagination.loaded);
    // A page asks for the oldest row's millisecond again: a message of it may
    // take its place below that row.
    let oldest = actor
        .ws
        .timeline(rid)
        .and_then(|t| t.iter().find(|i| !i.is_pending()))
        .map(|i| dto::ts_ms(&i.message));
    let brought: Vec<String> = if first {
        result.iter().flatten().map(|m| m.id.clone()).collect()
    } else {
        Vec::new()
    };
    let same_ms = result
        .iter()
        .flatten()
        .filter(|m| oldest.is_some_and(|o| dto::ts_ms(m) >= o));
    let before = room_before(actor, rid.to_owned(), same_ms);
    // A page of an earlier timeline (reset, closed, reopened) is dropped.
    if !actor
        .ws
        .finish_load_older_ticket(rid, ticket, cursor, result)
    {
        release_older(actor, rid);
        return;
    }
    room_filled(actor, &before);
    let shown_after = dto::shown_count(&actor.ws, rid);
    let epoch_now = actor.ws.timeline(rid).map(|t| t.epoch());
    let newest = newest_from_others(&actor.ws, rid);
    let sub = actor
        .ws
        .subscription(rid)
        .map(|s| (mark_clears(s), s.ls.map(|d| d.timestamp_millis())));
    let Some(room) = actor.rooms.rooms.get_mut(rid) else {
        return;
    };
    room.history_error = error.as_ref().map(ErrorInfo::from);
    // As `RoomView`: history loaded under the open's epoch counts as seen
    // once the open's read mark went out (or nothing was unread, until the
    // server says otherwise); while the room is unread and no mark is in
    // flight, only up to `ls`.
    if !room.read.on_show
        && room.open_epoch.is_some()
        && room.open_epoch == epoch_now
        && let Some((clears, ls)) = sub
    {
        let marking = room.read.in_flight.is_some();
        room.read.marked_upto.loaded(newest, ls, clears, marking);
    }
    if let Some(e) = error {
        let waiters = std::mem::take(&mut room.older);
        for w in waiters {
            answer(actor, w, Err(e.clone()));
        }
        reveal::fail(actor, rid, None, &e);
        first_page_later(actor, rid, None);
        return;
    }
    if first {
        first_page_in(actor, rid);
    }
    // A page that shows nothing new (thread replies, hidden system
    // messages): the next one at once, up to the end of the chain. The first
    // one replaces what was shown before it, but for rows sent meanwhile:
    // its own messages tell.
    let nothing_new = if first {
        let shown = dto::shown_filter(&actor.ws, rid);
        !actor.ws.timeline(rid).is_some_and(|t| {
            let mut rows = brought.iter().filter_map(|id| t.get(id));
            rows.any(|i| shown(&i.message))
        })
    } else {
        shown_after <= shown_before
    };
    let empty = nothing_new
        && actor
            .ws
            .timeline(rid)
            .is_some_and(|t| t.pagination.has_more_before);
    let chain = actor.rooms.rooms.get(rid).map_or(0, |r| r.chain);
    if empty && chain < PAGES_BY_THEMSELVES && start_page_as(actor, rid, true) == PageStart::Started
    {
        return;
    }
    let waiters = actor
        .rooms
        .rooms
        .get_mut(rid)
        .map(|r| std::mem::take(&mut r.older))
        .unwrap_or_default();
    for w in waiters {
        answer(actor, w, Ok(true));
    }
}

/// The timeline of open room `rid`, or of its open thread `tmid`, whose
/// first page failed over rows that are not trusted.
fn failed_first_page(actor: &Actor, rid: &str, tmid: Option<&str>) -> Option<FailedFirstPage> {
    let room = actor.rooms.rooms.get(rid)?;
    let t = match tmid {
        Some(tmid) if room.threads.contains_key(tmid) => actor.ws.thread(tmid),
        Some(_) => None,
        None => actor.ws.timeline(rid),
    };
    t?.failed_first_page()
}

/// A first page that failed over rows that are not trusted is asked again
/// after the backoff of the syncs: messages may be missing among those rows,
/// and nothing is read from them.
fn first_page_later(actor: &mut Actor, rid: &str, tmid: Option<&str>) {
    let Some(failed) = failed_first_page(actor, rid, tmid) else {
        return;
    };
    let (tx, epoch) = (actor.done_tx.clone(), actor.epoch);
    let (rid, tmid) = (rid.to_owned(), tmid.map(str::to_owned));
    actor.timers.spawn(async move {
        tokio::time::sleep(driver::backoff(failed.times)).await;
        let _ = tx.send(Done::Room(RoomDone::FirstPageAgain {
            epoch,
            rid,
            tmid,
            failed,
        }));
    });
}

/// Asks that page again unless somebody did meanwhile. Without a connection
/// the next one does ([`on_reconnect`]).
fn first_page_again(actor: &mut Actor, rid: &str, tmid: Option<&str>, failed: FailedFirstPage) {
    if failed_first_page(actor, rid, tmid) != Some(failed)
        || *actor.ws.connection() != ConnectionState::Connected
    {
        return;
    }
    let _ = match tmid {
        Some(tmid) => threads::start_page(actor, rid, tmid),
        None => start_page(actor, rid),
    };
}

/// The first page of `rid` is in: the mark its opening asked for, held until
/// now ([`readable`]), goes out also when no loaded message asks for one
/// ([`wants_auto_read`], read at the end of the batch).
fn first_page_in(actor: &mut Actor, rid: &str) {
    follow_timeline(actor, rid);
    follow_first(actor, rid);
    if show_due(actor, rid) && !wants_auto_read(actor, rid) && readable(actor, rid) {
        auto_read(actor, rid, "first page");
    }
}

// --- sending ----------------------------------------------------------------

/// The room of `handle` and what it is a handle of.
pub(super) fn handle_of(actor: &Actor, handle: u64) -> Result<(String, HandleKind), FfiError> {
    match actor.rooms.handles.get(&handle) {
        Some(HandleOf::Room(rid)) => Ok((rid.clone(), HandleKind::Room)),
        Some(HandleOf::Thread { rid, tmid }) => Ok((rid.clone(), HandleKind::Thread(tmid.clone()))),
        None => Err(FfiError::UnknownRoom),
    }
}

/// The room of thread list `handle`, when it is one.
pub(super) fn list_rid(actor: &Actor, handle: u64) -> Option<String> {
    actor.rooms.lists.get(&handle).cloned()
}

/// Whether thread list `handle` of room `rid` shows thread `tmid` (at most
/// `MAX_ID_LEN` bytes).
pub(super) fn list_holds(actor: &Actor, rid: &str, handle: u64, tmid: &str) -> bool {
    actor
        .rooms
        .rooms
        .get(rid)
        .and_then(|r| r.lists.get(&handle))
        .is_some_and(|l| l.holds(tmid))
}

/// `open_thread`'s room refusals (signed in, the room, threads on, not
/// omnichannel), for the other thread calls.
pub(super) fn thread_checks(actor: &Actor, rid: &str) -> Result<(), FfiError> {
    threads::room_checks(actor, rid)
}

/// A follow of thread `tmid` of `rid` that the server took: the rows of the
/// room's lists that show it. `parent`: the newest copy the facade holds,
/// already patched.
pub(super) fn lists_followed(
    actor: &mut Actor,
    rid: &str,
    tmid: &str,
    follow: bool,
    parent: Option<&Message>,
) {
    lists::followed(actor, rid, tmid, follow, parent);
}

/// The keys of `rooms` (every room for `None`) or the account's state
/// changed: the rows of their thread lists whose parent was not decrypted
/// are read again.
pub(super) fn lists_reread(actor: &mut Actor, rooms: Option<&std::collections::BTreeSet<String>>) {
    lists::reread(actor, rooms);
}

/// The room of room handle `handle` (`UnknownRoom` for a thread handle).
fn handle_rid(actor: &Actor, handle: u64) -> Result<String, FfiError> {
    match actor.rooms.handles.get(&handle) {
        Some(HandleOf::Room(rid)) => Ok(rid.clone()),
        _ => Err(FfiError::UnknownRoom),
    }
}

/// Whether `cmd` waits until the saved data was read (at most as long as a
/// draft): the message with its id may stand there. What is sent after it
/// waits behind it.
fn waits_for_saved(actor: &mut Actor, cmd: &RoomCmd) -> bool {
    if !actor.rooms.early.is_empty() {
        return true;
    }
    if !matches!(cmd, RoomCmd::Send { id: Some(_), .. }) {
        return false;
    }
    let opened = unsent::opened(actor, |k| k.messages);
    if opened.is_none() {
        return false;
    }
    let tx = actor.done_tx.clone();
    tokio::spawn(async move {
        unsent::passed(opened).await;
        let _ = tx.send(Done::Room(RoomDone::Early));
    });
    true
}

/// Sends what waited for the saved data: in the batch that read it, so that a
/// suspension that waits for that batch finds the messages made.
pub(super) fn send_early(actor: &mut Actor) {
    for cmd in std::mem::take(&mut actor.rooms.early) {
        send_now(actor, cmd);
    }
}

fn send_now(actor: &mut Actor, cmd: RoomCmd) {
    if let RoomCmd::Send {
        handle,
        text,
        quoting,
        forwarding,
        also_to_room,
        id,
        only_encrypted,
        reply,
    } = cmd
    {
        let r = send(
            actor,
            handle,
            &text,
            &quoting,
            &forwarding,
            also_to_room,
            id,
            only_encrypted,
        );
        answer_kept(actor, reply, r);
    }
}

/// Whether this device holds the user's message `id` in room `rid` already.
/// Refused: an id of another form than `new_message_id`'s, or of a message
/// that is somebody else's or in another room.
fn is_held(actor: &Actor, rid: &str, id: &str) -> Result<bool, FfiError> {
    let refused = Err(FfiError::Refused {
        refusal: Refusal::MessageIdRefused,
    });
    if !rocketchat::ids::is_random_id(id) {
        return refused;
    }
    if let Some(i) = actor.ws.outbox_item(id) {
        return if i.message.rid == rid {
            Ok(true)
        } else {
            refused
        };
    }
    let me = actor.credentials.as_ref().map(|c| c.user_id.as_str());
    match actor.ws.loaded_messages().find(|m| m.id == id) {
        None => Ok(false),
        Some(m) if m.rid == rid && Some(m.u.id.as_str()) == me => Ok(true),
        Some(_) => refused,
    }
}

/// Sends `raw` as the composer's rules make it (`rustket_core::compose`):
/// trimmed, an unclosed code block closed, a slash command refused, the
/// links of the quoted messages before it and the limit checked on the whole
/// text. The text checks come first, so that a command is refused (and the
/// host keeps its text) whatever the room's state. On a thread handle the
/// message is a reply (`tmid`, and `tshow` with `also_to_room`). Forwarded
/// messages go before the quoted ones and may go without a text
/// (`super::actions::forwarded`). `id`: the host's own for the message; when
/// it is held already, nothing is made ([`is_held`]). `only_encrypted`: the
/// person saw it go out encrypted ([`check_seen`]).
#[allow(clippy::too_many_arguments)]
fn send(
    actor: &mut Actor,
    handle: u64,
    raw: &str,
    quoting: &[String],
    forwarding: &[dto::ForwardedMessage],
    also_to_room: bool,
    id: Option<String>,
    only_encrypted: bool,
) -> Result<String, FfiError> {
    let (rid, kind) = handle_of(actor, handle)?;
    if !actor.is_signed_in() {
        return Err(FfiError::NotSignedIn);
    }
    // Before every other check: it was accepted already.
    if let Some(id) = &id
        && is_held(actor, &rid, id)?
    {
        return Ok(id.clone());
    }
    let typed = compose::typed(raw);
    if typed.is_empty() && forwarding.is_empty() {
        return Err(FfiError::invalid_argument("the message is empty"));
    }
    if compose::parse_slash(&typed).is_some() {
        return Err(command_refused());
    }
    let tmid = kind.tmid();
    if let Some(tmid) = tmid {
        threads::accepts_reply(actor, &rid, tmid)?;
    }
    let how = send_how(actor, &rid)?;
    check_seen(&how, only_encrypted)?;
    let mut links = super::actions::forwarded(actor, &rid, tmid, forwarding)?;
    links.extend(quote_links(actor, &rid, tmid, quoting)?);
    let max = actor.ws.settings().max_message_size();
    let text = compose::quoting_text(raw, &links, max).map_err(|r| match r {
        compose::Refused::Empty => FfiError::invalid_argument("the message is empty"),
        compose::Refused::Command => command_refused(),
        compose::Refused::TooLong { max } => FfiError::MessageTooLong {
            max: u32::try_from(max).unwrap_or(u32::MAX),
        },
    })?;
    fits_encrypted(actor, &rid, &how, &text)?;
    let Some(rest) = actor.rest.clone() else {
        return Err(FfiError::NotConnected);
    };
    let mut m = actor.ws.new_local_message(&rid, &text, tmid, also_to_room);
    if let Some(id) = id {
        actor.rooms.sends.given.insert(id.clone());
        m.id = id;
    }
    let id = m.id.clone();
    let gate = unsent::gate(actor);
    let waits = sends::waits(actor, &m);
    // Sealed there in a room that encrypts (`Workspace::is_sealed`).
    actor.ws.add_pending(m.clone());
    if let Some((waiting, ahead)) = waits {
        if let Some(ahead) = ahead {
            actor.ws.note_behind(&id, &ahead);
        }
        // `sends::pass` sends it.
        actor.ws.mark_pending_waiting(&rid, tmid, &id, waiting);
    } else {
        spawn_send(actor, rest, &m, how, false, gate, None);
    }
    // Written with the message in one step: the text is never both.
    let kept = unsent::wanted(actor);
    if kept.messages
        && kept.drafts
        && actor
            .ws
            .draft(&rid, tmid)
            .is_some_and(|d| d.trim() == raw.trim())
    {
        actor.ws.set_draft(&rid, tmid, "");
    }
    if let Some(tmid) = tmid {
        threads::sent_here(actor, &rid, tmid);
    }
    Ok(id)
}

pub(super) fn command_refused() -> FfiError {
    FfiError::Refused {
        refusal: Refusal::CommandNotSent,
    }
}

/// The permalinks of the quoted messages `ids` (duplicates dropped, order
/// kept): each must be a sent message this room's timeline shows (not
/// pending, system, removed, ephemeral or undecrypted), or on a thread
/// handle (`tmid`) a reply of the thread or its parent.
fn quote_links(
    actor: &Actor,
    rid: &str,
    tmid: Option<&str>,
    ids: &[String],
) -> Result<Vec<String>, FfiError> {
    let not_quotable =
        || FfiError::invalid_argument("a quoted message is not a sent message shown in this room");
    // Longer than any shown message's id: unknown, before any lookup.
    if ids.iter().any(|id| id.len() > MAX_ID_LEN) {
        return Err(not_quotable());
    }
    let mut wanted = std::collections::HashSet::new();
    let ids: Vec<&str> = ids
        .iter()
        .map(String::as_str)
        .filter(|id| wanted.insert(*id))
        .collect();
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let ws = &actor.ws;
    let shown = dto::shown_filter(ws, rid);
    let thread = tmid.and_then(|t| ws.thread(t)).filter(|t| t.rid() == rid);
    let sent = DeliveryState::Sent;
    // One pass over the timelines, whatever the number of ids.
    let quotable: std::collections::HashSet<&str> = ws
        .timeline(rid)
        .into_iter()
        .chain(thread)
        .flat_map(|t| t.iter().map(|i| (&i.state, &i.message)))
        .chain(thread.and_then(|t| t.parent()).map(|p| (&sent, p)))
        .filter(|(state, m)| {
            wanted.contains(m.id.as_str())
                && matches!(state, DeliveryState::Sent)
                && shown(m)
                && !m.is_system()
                && m.t.as_deref() != Some("rm")
                && crate::dto::encryption::readable(&actor.e2e.shown, m)
                && !ws.is_ephemeral(rid, &m.id)
        })
        .map(|(_, m)| m.id.as_str())
        .collect();
    ids.into_iter()
        .map(|id| {
            if quotable.contains(id) {
                super::actions::link(ws, &actor.url, rid, id).ok_or_else(not_quotable)
            } else {
                Err(not_quotable())
            }
        })
        .collect()
}

/// The rule of the uploads and the commands: the room accepts posts from
/// this user and is not end-to-end encrypted (files and commands are never
/// sent into one by this version, also where unencrypted messages are
/// allowed).
fn room_accepts(actor: &Actor, rid: &str) -> Result<(), FfiError> {
    room_writable(actor, rid)?;
    if !matches!(outgoing::mode(&actor.ws, rid), Mode::Plain) {
        return Err(FfiError::EncryptionRequired);
    }
    Ok(())
}

/// The room accepts posts from this user.
fn room_writable(actor: &Actor, rid: &str) -> Result<(), FfiError> {
    if permissions::post_block(&actor.ws, rid).is_some() {
        return Err(FfiError::Refused {
            refusal: Refusal::RoomNotWritable,
        });
    }
    Ok(())
}

/// How a text goes out of a room now (`Room.send`, `retry_send`).
pub(super) enum SendHow {
    /// As typed: not an encrypted room, or one without a usable key where
    /// the server allows unencrypted messages and the account's keys have
    /// settled (`dto::encryption::send_mode`; the header says so).
    Plain,
    /// Encrypted in the send's task with the room's key of that moment.
    Encrypt(E2eManager),
}

/// The rule of the header's `SendAvailability` for a text: the room accepts
/// posts from this user, and an end-to-end encrypted room can be written to
/// encrypted (or, where the server allows it, unencrypted); never plain
/// text into an encrypted room otherwise (`EncryptionRequired`).
pub(super) fn send_how(actor: &Actor, rid: &str) -> Result<SendHow, FfiError> {
    room_writable(actor, rid)?;
    match crate::dto::encryption::send_mode(&actor.ws, rid) {
        Mode::Plain | Mode::Unencrypted => Ok(SendHow::Plain),
        Mode::Encrypt(m) => Ok(SendHow::Encrypt(m)),
        Mode::Blocked => Err(FfiError::EncryptionRequired),
    }
}

/// A text the person saw go out encrypted (`only_encrypted`) never goes out
/// readable, whatever was agreed to since they tapped.
fn check_seen(how: &SendHow, only_encrypted: bool) -> Result<(), FfiError> {
    if only_encrypted && matches!(how, SendHow::Plain) {
        return Err(FfiError::Refused {
            refusal: Refusal::EncryptionChanged,
        });
    }
    Ok(())
}

/// `Room.write_unencrypted` on `handle`: the person agreed to write readable
/// text into the room for `why`, the reason they were shown
/// (`Workspace::agree_to_readable`; kept over a restart by `super::kept`).
/// Refused when that question is not the open one. Files accepted as they
/// are that the question stopped go on; a message that waits under it goes out
/// with the queue's next pass, one that was refused by the person's
/// `retry_send`.
fn write_unencrypted(
    actor: &mut Actor,
    handle: u64,
    why: UnencryptedReason,
) -> Result<(), FfiError> {
    let (rid, _) = handle_of(actor, handle)?;
    if !actor.is_signed_in() {
        return Err(FfiError::NotSignedIn);
    }
    let asked = crate::dto::encryption::question(&actor.ws, &rid);
    // A second tap: this very yes was given and holds.
    if asked.is_none()
        && outgoing::readable_by_answer(&actor.ws, &rid)
        && actor.ws.encryption_memory().answered(&rid, why.why())
    {
        return Ok(());
    }
    if asked != Some(why) || !actor.ws.agree_to_readable(&rid, why.why()) {
        return Err(FfiError::Refused {
            refusal: Refusal::EncryptionChanged,
        });
    }
    uploads::agreed(actor, &rid);
    Ok(())
}

/// Message `id` of `rid` is settled: nothing is kept of its sends.
fn forget_send(actor: &mut Actor, rid: &str, id: &str) {
    actor.rooms.sends.forget(id);
    set_failed(actor, rid, id, None);
}

/// `EncryptedTooLarge` when `text`, encrypted for `rid` now, would be
/// larger than a client keeps of a message: refused before anything is
/// sent, so the host keeps the text.
fn fits_encrypted(actor: &Actor, rid: &str, how: &SendHow, text: &str) -> Result<(), FfiError> {
    if matches!(how, SendHow::Encrypt(_)) && outgoing::too_large(&actor.ws, rid, text) {
        return Err(FfiError::Refused {
            refusal: Refusal::EncryptedTooLarge,
        });
    }
    Ok(())
}

/// Why a send failed.
pub(crate) enum SendError {
    /// The request failed (the server's refusal, the network).
    Server(rocketchat::Error),
    /// The server refused a message that may have arrived before, and
    /// answered that it has none with this id ([`look_up`]).
    NotStored(rocketchat::Error),
    /// The server refused a message that may have arrived before, and whether
    /// it has it could not be found out ([`look_up`]).
    Unclear(rocketchat::Error),
    /// An earlier send arrived, and the message was deleted since.
    Deleted,
    /// The text could not be encrypted when its turn came (the keys went
    /// away: a suspension, a sign-out, a new session; the room's key
    /// changed): nothing was sent.
    NotEncrypted,
    /// The server's word on the room was too old when its turn came, or the
    /// call that sent it had ended (`quick::Leave`): nothing was sent.
    NotYet,
    /// What it answers is not where it goes (`quick::Answers`): nothing was
    /// sent.
    NotThere,
    /// The app was suspended while the task asked: nothing was sent.
    Suspended,
}

/// What a send's task sends.
enum Job {
    Plain(OutgoingMessage),
    /// The text to encrypt (held only by this task until it is encrypted),
    /// with the thread fields that stay plain beside it.
    Encrypt {
        mgr: E2eManager,
        groups: rustket_core::mention_groups::MentionGroups,
        text: Zeroizing<String>,
        tmid: Option<String>,
        tshow: bool,
    },
}

/// Sends `m` with its own id; the result settles the pending row. In an
/// encrypted room (`SendHow::Encrypt`) the task encrypts the text with the
/// room's key when it runs and sends `t: 'e2e'` with `content` only (no
/// `msg`, no `md`); when it cannot encrypt, nothing goes out and the row
/// fails. A message that may have arrived before is asked for first
/// ([`arrived`]; `by_user`: sent on the person's word), and a refusal of it is
/// looked into ([`look_up`]), as is that of one whose id the host gave or that
/// was read from the disk: an earlier process may have sent it. Nothing leaves before `gate`
/// ([`unsent::passed`]), nor once the row went or the app was suspended while
/// the task asked ([`sends::Going`]), nor against `leave` (a reply from a
/// notification, whose send never asks). One whose room and thread
/// were not looked at yet (`sends::Sends::looks`) looks first.
#[allow(clippy::too_many_arguments)]
fn spawn_send(
    actor: &mut Actor,
    rest: RestClient,
    m: &Message,
    how: SendHow,
    by_user: bool,
    gate: Option<oneshot::Receiver<()>>,
    leave: Option<Arc<quick::Leave>>,
) {
    let look = actor.rooms.sends.looks.get(&m.id).cloned();
    let answered = m.tmid.clone();
    let job = match how {
        SendHow::Plain => Job::Plain(OutgoingMessage {
            id: Some(m.id.clone()),
            rid: m.rid.clone(),
            msg: m.msg.clone(),
            tmid: m.tmid.clone(),
            tshow: m.tshow,
            ..OutgoingMessage::default()
        }),
        SendHow::Encrypt(mgr) => Job::Encrypt {
            mgr,
            groups: actor.ws.mention_groups().clone(),
            text: Zeroizing::new(m.msg.clone()),
            tmid: m.tmid.clone(),
            tshow: m.tshow == Some(true),
        },
    };
    let (tx, epoch) = (actor.done_tx.clone(), actor.epoch);
    let (rid, id) = (m.rid.clone(), m.id.clone());
    let (me, ts) = (m.u.id.clone(), m.ts);
    let unsure = actor.rooms.sends.unsure(&id);
    let given = actor.rooms.sends.given.contains(&id);
    let number = actor.rooms.sends.number();
    let connection = actor.ws.connection_number();
    let going = Arc::new(());
    let wanted = Arc::downgrade(&going);
    let mid = id.clone();
    let asks = unsure || look.is_some();
    let task = tokio::spawn(async move {
        unsent::passed(gate).await;
        if unsure && let Some(result) = arrived(&rest, &rid, &id, &me, ts, by_user).await {
            let _ = tx.send(Done::Room(RoomDone::Sent {
                epoch,
                number,
                rid,
                id,
                result: Box::new(result),
            }));
            return;
        }
        let mut held = None;
        if let Some(look) = look {
            let found = look.found(&rest, &rid, answered.as_deref());
            held = match tokio::time::timeout(LOOK_UP_WAIT, found).await {
                Ok(Ok(true)) => None,
                Ok(Ok(false)) => Some(SendError::NotThere),
                Ok(Err(e)) => Some(SendError::Server(e)),
                Err(_) => Some(SendError::NotYet),
            };
        }
        if wanted.strong_count() == 0 {
            // Heard only of one whose entry is still there.
            held = held.or(Some(SendError::Suspended));
        }
        if held.is_none() && leave.is_some_and(|l| !l.leaves()) {
            held = Some(SendError::NotYet);
        }
        if let Some(e) = held {
            let _ = tx.send(Done::Room(RoomDone::Sent {
                epoch,
                number,
                rid,
                id,
                result: Box::new(Err(e)),
            }));
            return;
        }
        let mut result = match job {
            Job::Plain(out) => rest.send_message(&out).await.map_err(SendError::Server),
            Job::Encrypt {
                mgr,
                groups,
                text,
                tmid,
                tshow,
            } => {
                let enc = outgoing::encrypt_text(&mgr, &rid, &text, &|n| groups.get(n).is_some());
                drop(text);
                match enc {
                    Ok(enc) => rest
                        .e2e_send_message(
                            &rid,
                            &id,
                            tmid.as_deref(),
                            tshow,
                            &enc.content,
                            enc.mentions.as_ref(),
                        )
                        .await
                        .map_err(SendError::Server),
                    Err(_) => Err(SendError::NotEncrypted),
                }
            }
        };
        if unsure || given {
            result = match result {
                Err(SendError::Server(e)) if is_refusal(&e) => {
                    look_up(&rest, &rid, &id, &me, e).await
                }
                other => other,
            };
        }
        let _ = tx.send(Done::Room(RoomDone::Sent {
            epoch,
            number,
            rid,
            id,
            result: Box::new(result),
        }));
    });
    let going = sends::Going {
        _wanted: Some(going),
        asks,
        number,
        connection,
        task: task.abort_handle(),
    };
    actor.rooms.sends.going.insert(mid, going);
}

/// How long [`look_up`] and [`arrived`] wait for an answer: the row stays
/// `Sending` meanwhile.
const LOOK_UP_WAIT: Duration = Duration::from_secs(10);

/// A refusal of a message (HTTP 4xx, neither a rate limit nor a rejected
/// session): Rocket.Chat's own, which is also its answer to an id that is
/// stored already, without a code of its own, or the page of a filter in
/// front of it. Not a proxy's 408: the server may still be at work.
fn is_refusal(e: &rocketchat::Error) -> bool {
    use rocketchat::Error as E;
    match e {
        E::Api { status, .. } => (400..500).contains(status) && !matches!(status, 401 | 429),
        E::Status { status, .. } => (400..500).contains(status) && *status != 408,
        _ => false,
    }
}

/// Before message `id`, which may have arrived, is sent again
/// ([`send_queue::look_up`]): the stored message when the server has it,
/// `Deleted` when it was deleted since (sent again it would come back), the
/// error when the server cannot be asked now. `None`: it goes out.
async fn arrived(
    rest: &RestClient,
    rid: &str,
    id: &str,
    me: &str,
    ts: Option<rocketchat::RcDate>,
    by_user: bool,
) -> Option<Result<Message, SendError>> {
    let how = LookUp {
        me: Some(me),
        wait: Some(LOOK_UP_WAIT),
        now: Some(chrono::Utc::now().timestamp_millis()),
        by_user,
    };
    let earlier = send_queue::look_up(rest, rid, id, ts, how).await?;
    Some(match earlier {
        Earlier::Stored(m) => Ok(*m),
        Earlier::Deleted => Err(SendError::Deleted),
        Earlier::Unknown(e) => Err(SendError::Server(e)),
    })
}

/// Whether message `id`, an earlier send of which may have arrived, is on the
/// server although it answered this one with `refusal`: the stored message
/// when it is this user's in this room (hidden when it was deleted since on a
/// server that keeps deleted messages), `NotStored` when the server has none,
/// else (no answer in time, not allowed, a rate limit) `Unclear`.
async fn look_up(
    rest: &RestClient,
    rid: &str,
    id: &str,
    me: &str,
    refusal: rocketchat::Error,
) -> Result<Message, SendError> {
    let how = LookUp {
        me: Some(me),
        wait: Some(LOOK_UP_WAIT),
        ..LookUp::default()
    };
    match send_queue::stored(rest, rid, id, how).await {
        Ok(Some(m)) => Ok(m),
        Err(e) if is_message_gone(&e) => Err(SendError::NotStored(refusal)),
        _ => Err(SendError::Unclear(refusal)),
    }
}

/// The pending (sending or failed) message `id` of `rid`.
struct Pending {
    tmid: Option<String>,
    failed: bool,
    waiting: Option<WaitFor>,
    message: Message,
}

fn pending(actor: &Actor, rid: &str, id: &str) -> Option<Pending> {
    actor
        .ws
        .pending_messages(rid)
        .into_iter()
        .find(|i| i.message.id == id)
        .map(|i| Pending {
            tmid: i.message.tmid.clone(),
            failed: matches!(i.state, DeliveryState::Failed { .. }),
            waiting: i.waiting(),
            message: i.message.clone(),
        })
}

/// Message `id` of `rid` was unsent when an earlier process ended, and is
/// back; `maybe`: it may have arrived; `waits`: it waits to be sent by itself,
/// else it is back as failed.
/// `look`: what it answers is still to be looked for.
pub(super) fn came_back(
    actor: &mut Actor,
    rid: &str,
    id: &str,
    maybe: bool,
    waits: bool,
    look: Option<quick::Answers>,
) {
    if let Some(look) = look {
        actor.rooms.sends.looks.insert(id.to_owned(), look);
    }
    if maybe {
        actor.rooms.sends.queue.unconfirmed.insert(id.to_owned());
    }
    // Whose id it is was not saved.
    actor.rooms.sends.given.insert(id.to_owned());
    let record = FailedSend {
        error: ErrorInfo::from(&FfiError::Refused {
            refusal: Refusal::NotSent,
        }),
        maybe_sent: maybe,
    };
    set_failed(actor, rid, id, (!waits || maybe).then_some(record));
}

/// Whether an attempt to send the pending message `id` may have arrived.
pub(super) fn may_have_arrived(rooms: &RoomsState, id: &str) -> bool {
    rooms.sends.unsure(id)
}

/// The uploads that would go with the process now.
pub(super) fn unfinished_uploads(rooms: &RoomsState) -> impl Iterator<Item = unsent::Cut> + '_ {
    uploads::unfinished(&rooms.uploads)
}

/// Records (`Some`) or forgets a failed send; of one that waits only its
/// `maybe_sent` is shown.
fn set_failed(actor: &mut Actor, rid: &str, id: &str, record: Option<FailedSend>) {
    let failed = &mut actor.rooms.failed;
    let changed = match record {
        Some(f) => {
            failed
                .entry(rid.to_owned())
                .or_default()
                .insert(id.to_owned(), f);
            true
        }
        None => {
            let removed = failed.get_mut(rid).is_some_and(|m| m.remove(id).is_some());
            if failed.get(rid).is_some_and(HashMap::is_empty) {
                failed.remove(rid);
            }
            removed
        }
    };
    if changed && let Some(room) = actor.rooms.rooms.get_mut(rid) {
        room.failed_rev += 1;
    }
}

/// Keeps only the failed-send records whose message is still failed (one
/// confirmed by a page or the stream, or dropped with its room, goes), and
/// the unsure ids whose message is still pending.
fn prune_failed(actor: &mut Actor) {
    let ws = &actor.ws;
    actor.rooms.sends.prune(ws);
    if actor.rooms.failed.is_empty() {
        return;
    }
    let rs = &mut actor.rooms;
    rs.failed.retain(|rid, records| {
        let failed: Vec<&str> = ws
            .pending_messages(rid)
            .into_iter()
            .filter(|i| matches!(i.state, DeliveryState::Failed { .. }))
            .map(|i| i.message.id.as_str())
            .collect();
        let before = records.len();
        records.retain(|id, _| failed.contains(&id.as_str()));
        if records.len() != before
            && let Some(room) = rs.rooms.get_mut(rid)
        {
            room.failed_rev += 1;
        }
        !records.is_empty()
    });
}

fn sent(actor: &mut Actor, rid: &str, id: &str, result: Result<Message, SendError>) {
    actor.rooms.sends.going.remove(id);
    match result {
        // It arrived and was deleted since.
        Ok(echo) if echo.hidden == Some(true) => {
            quick::ended(actor, id, quick::Ended::Sent);
            actor.ws.settle_gone(id);
            discard(actor, rid, id);
        }
        Err(SendError::Deleted) => {
            quick::ended(actor, id, quick::Ended::Sent);
            actor.ws.settle_gone(id);
            discard(actor, rid, id);
        }
        Ok(echo) => {
            let now = sends::now_ms(actor);
            let queue = &mut actor.rooms.sends.queue;
            if queue.sending.contains_key(id) {
                queue.sent(id, now);
            }
            forget_send(actor, rid, id);
            // An encrypted echo replaces the pending row and is decrypted
            // by the batch's pass before anything is published.
            actor.ws.apply_message(echo);
            quick::ended(actor, id, quick::Ended::Sent);
        }
        Err(e) => {
            // Neither the server's text nor the message's: the server's
            // refusal may repeat what the user typed.
            let info = ErrorInfo::from(&match &e {
                SendError::Server(e) | SendError::NotStored(e) | SendError::Unclear(e) => {
                    FfiError::of_action(e)
                }
                SendError::NotEncrypted | SendError::Deleted => FfiError::EncryptionRequired,
                SendError::NotYet | SendError::Suspended => FfiError::NotConnected,
                SendError::NotThere => FfiError::Refused {
                    refusal: Refusal::MessageGone,
                },
            });
            tracing::warn!(server = %actor.sid, rid, kind = ?info.kind, "sending a message failed");
            // Discarded meanwhile: nothing to mark.
            let Some(p) = pending(actor, rid, id) else {
                return;
            };
            let tmid = p.tmid.as_deref();
            let waits = sends::failed(actor, rid, tmid, id, &e);
            if !waits {
                actor
                    .ws
                    .mark_pending_failed(rid, tmid, id, "sending failed");
            }
            let how = if waits {
                quick::Ended::Waits
            } else {
                let signed_out = matches!(&e, SendError::Server(e)
                    | SendError::NotStored(e)
                    | SendError::Unclear(e)
                    if e.is_not_logged_in());
                quick::Ended::Refused {
                    error: info.clone(),
                    signed_out,
                }
            };
            quick::ended(actor, id, how);
            let record = FailedSend {
                error: info,
                // An earlier attempt may have arrived all the same.
                maybe_sent: may_have_arrived(&actor.rooms, id),
            };
            set_failed(actor, rid, id, Some(record));
        }
    }
}

fn retry(actor: &mut Actor, handle: u64, id: &str, only_encrypted: bool) -> Result<(), FfiError> {
    let (rid, _) = handle_of(actor, handle)?;
    if !actor.is_signed_in() {
        return Err(FfiError::NotSignedIn);
    }
    // Longer than any message's id: unknown, before any lookup.
    let Some(p) = (id.len() <= MAX_ID_LEN)
        .then(|| pending(actor, &rid, id))
        .flatten()
    else {
        return Err(FfiError::invalid_argument(
            "no message of this room waits to be sent with this id",
        ));
    };
    if !p.failed {
        // Still on its way.
        return Ok(());
    }
    // Only `send` makes pending messages, and it refuses commands; this
    // checks the stored text again as a guard. It sees the whole text: a
    // quote reply's command line after its links was refused by `send`.
    if compose::parse_slash(&compose::typed(&p.message.msg)).is_some() {
        return Err(command_refused());
    }
    // Saved rooms do not know yet whether this one was encrypted since.
    if !rustket_core::cache::account::live(&actor.ws) {
        return Err(FfiError::Network {
            reason: "the rooms are not up to date yet".to_owned(),
        });
    }
    // The room may have changed since the first attempt; the row stays
    // failed when it refuses. A reply keeps its thread, whichever handle
    // retries it.
    if let Some(tmid) = p.tmid.as_deref() {
        threads::accepts_reply(actor, &rid, tmid)?;
    }
    let how = send_how(actor, &rid)?;
    // Accepted for encryption once: never as plain text, also where the
    // server allows unencrypted messages and the key is now missing.
    if matches!(how, SendHow::Plain) && actor.ws.is_sealed(id) {
        return Err(FfiError::EncryptionRequired);
    }
    check_seen(&how, only_encrypted)?;
    fits_encrypted(actor, &rid, &how, &p.message.msg)?;
    if actor.rest.is_none() {
        return Err(FfiError::NotConnected);
    }
    // `sends::pass` sends it with this batch, or once the message of the room
    // that is on its way has its answer.
    let plain = matches!(how, SendHow::Plain);
    if !plain {
        // The room may be another by its turn.
        actor.ws.seal_encrypted(id);
    }
    // The person sees the room it goes into.
    actor.rooms.sends.looks.remove(id);
    actor.ws.note_send_now(id, plain);
    let waiting = p.waiting.unwrap_or(WaitFor::Connection);
    actor
        .ws
        .mark_pending_waiting(&rid, p.tmid.as_deref(), id, waiting);
    set_failed(actor, &rid, id, None);
    Ok(())
}

/// The server deleted messages `ids` of `rid`, told by an event or a sync that
/// is about to be applied. One that still waits here had arrived: it goes with
/// the others, or it would be offered for another send when the room is opened
/// again.
pub(super) fn deleted<'a>(actor: &mut Actor, rid: &str, ids: impl IntoIterator<Item = &'a String>) {
    for id in ids {
        discard(actor, rid, id);
    }
}

pub(in crate::account) fn discard(actor: &mut Actor, rid: &str, id: &str) {
    if id.len() > MAX_ID_LEN {
        return;
    }
    let Some(p) = pending(actor, rid, id) else {
        return;
    };
    actor.ws.discard_pending(rid, p.tmid.as_deref(), id);
    quick::ended(actor, id, quick::Ended::Discarded);
    forget_send(actor, rid, id);
    // Written also while a failed write holds the writes: one left on the disk
    // would go out by itself in the next process.
    drop(unsent::gate(actor));
}

// --- reading ----------------------------------------------------------------

/// `RoomView::wants_auto_read`: the room is unread and a message from someone
/// else newer than the last read mark arrived, or only the alert is set
/// without unread threads. Under rule B also an unread count the server
/// answered with nothing to load for (row (e), `Question::answered`) while
/// the subscription is still in that state: the room is marked whenever it
/// can be, not only when the answer arrives.
fn wants_auto_read(actor: &Actor, rid: &str) -> bool {
    let Some(sub) = actor.ws.subscription(rid) else {
        return false;
    };
    if sub.unread == 0 {
        return sub.alert && !sub.has_unread_threads();
    }
    let room = actor.rooms.rooms.get(rid);
    let upto = room.and_then(|r| r.read.marked_upto.get());
    newest_from_others(&actor.ws, rid) > upto
        || !mark_on_open(actor)
            && room.is_some_and(|r| {
                r.read.question.answered.is_some()
                    && r.read.question.answered == reading::unread_state(&actor.ws, rid)
            })
}

/// The mark a handle's opening asked for is still due: the flag is armed and
/// a read still clears the subscription (it was not read elsewhere meanwhile).
fn show_due(actor: &Actor, rid: &str) -> bool {
    actor.rooms.rooms.get(rid).is_some_and(|r| r.read.on_show)
        && actor.ws.subscription(rid).is_some_and(mark_clears)
}

/// Rule B's evidence of `rid` starts over (`reading::Seen::restart`): a new
/// viewing.
fn new_viewing(actor: &mut Actor, rid: &str) {
    let now = first_unread(actor, rid);
    let mark = timeline_mark(actor, rid);
    if let Some(room) = actor.rooms.rooms.get_mut(rid) {
        room.read.seen.restart(now);
        room.read.timeline = mark;
        // An occasion to ask again (row (e)).
        room.read.question.failed = None;
    }
    next_viewing(actor, rid);
}

/// A new number for the viewing of `rid`, published with the batch
/// (`TimelineSnapshot.viewing`): reports of rows laid out before count
/// nothing, and the host reports the rows on screen again.
fn next_viewing(actor: &mut Actor, rid: &str) {
    actor.rooms.viewings += 1;
    let viewing = actor.rooms.viewings;
    if let Some(room) = actor.rooms.rooms.get_mut(rid) {
        room.read.viewing = viewing;
    }
}

fn timeline_mark(actor: &Actor, rid: &str) -> Option<TimelineMark> {
    let t = actor.ws.timeline(rid)?;
    Some((t.epoch(), t.has_seeded(), t.pagination.loaded))
}

/// A new viewing of `rid` when its timeline is no longer the one its viewing
/// belongs to: replaced, saved rows shown or replaced by the first page, or
/// that page in (it may bring rows between those that arrived before it).
/// Returns whether it is.
fn follow_timeline(actor: &mut Actor, rid: &str) -> bool {
    let mark = timeline_mark(actor, rid);
    let Some(room) = actor.rooms.rooms.get(rid) else {
        return false;
    };
    let other = room.read.timeline != mark;
    if other {
        new_viewing(actor, rid);
    }
    other
}

/// Follows the first unread of `rid`, before the snapshot that shows it is
/// published and before any mark or report is judged by it. Another one that
/// the reports do not cover makes a new number of the viewing: the host may
/// still report rows of a layout without it, and the next report from below it
/// would bracket it. One that took its place among the rows shown (a message
/// sent late, a row unhidden) starts the ranges over first. A page of older
/// messages does neither: every layout without its rows holds newer ones only.
///
/// A "mark unread" made elsewhere ([`ReadState::marked_unread`]) starts a new
/// viewing, and nothing stays counted as seen: the user wants to be
/// reminded of what was on screen or passed over before. An older change that
/// comes after a newer one is dropped by the workspace.
fn follow_first(actor: &mut Actor, rid: &str) {
    let ls = last_seen(actor, rid);
    let counted = actor.ws.subscription(rid).is_some_and(|s| s.unread > 0);
    if let Some(ls) = ls
        && let Some(room) = actor.rooms.rooms.get_mut(rid)
        && room.read.marked_unread(ls, counted)
    {
        room.read.seen.unseen();
        return new_viewing(actor, rid);
    }
    loop {
        let now = first_unread(actor, rid);
        let Some(room) = actor.rooms.rooms.get_mut(rid) else {
            return;
        };
        let seen = &mut room.read.seen;
        let mut other = false;
        if let Some(at) = now.at().filter(|_| seen.moved(&now)) {
            let rows = room.last.as_ref().map_or(&[][..], |t| &t.rows);
            let paged = rows
                .first()
                .is_some_and(|r| (at.0, at.1.as_str()) < (r.ts_ms, r.id.as_str()));
            if !paged && !rows.iter().any(|r| r.id == at.1) {
                seen.filled(at);
            }
            other = !paged;
        }
        seen.follow(&now);
        if seen.covers(&now) {
            // The next first unread is one that came since, if any.
            count_seen(actor, rid, &now);
            continue;
        }
        if other {
            next_viewing(actor, rid);
        }
        return;
    }
}

/// The first unread `now` of `rid` was on screen: what the published rows
/// hold after it counts as seen with it (`reading::Seen::count`), so a mark
/// that has to wait, or fails, never reaches a message that came later. One
/// that this batch brought is not published yet.
fn count_seen(actor: &mut Actor, rid: &str, now: &reading::FirstUnread) {
    let (Some(at), Some(room)) = (now.at(), actor.rooms.rooms.get(rid)) else {
        return;
    };
    let published: HashSet<&str> = room
        .last
        .iter()
        .flat_map(|t| &t.rows)
        .map(|r| r.id.as_str())
        .collect();
    let mut rows = vec![at.clone()];
    if let Some(t) = actor.ws.timeline(rid) {
        let me = actor.ws.user_id().unwrap_or_default();
        let shown = dto::shown_filter(&actor.ws, rid);
        rows.extend(
            t.unread_after(now.from(), me, |m| {
                published.contains(m.id.as_str()) && shown(m)
            })
            .map(|i| reading::position(&i.message)),
        );
    }
    let number = SeenCount::of_loaded(&actor.ws, rid);
    if let Some(room) = actor.rooms.rooms.get_mut(rid) {
        room.read.seen.count(rows, number);
    }
}

/// The last seen time (ms) of `rid`'s subscription.
fn last_seen(actor: &Actor, rid: &str) -> Option<i64> {
    let ls = actor.ws.subscription(rid)?.ls?;
    Some(ls.timestamp_millis())
}

/// [`ReadState::covered`] of open room `rid` now.
fn covered(actor: &Actor, rid: &str) -> Option<i64> {
    let room = actor.rooms.rooms.get(rid)?;
    room.read.covered(last_seen(actor, rid))
}

/// The first unread message of open room `rid` as rule B sees it now.
fn first_unread(actor: &Actor, rid: &str) -> reading::FirstUnread {
    let none = reading::Seen::default();
    let seen = actor.rooms.rooms.get(rid).map_or(&none, |r| &r.read.seen);
    reading::first_unread(&actor.ws, rid, covered(actor, rid), seen)
}

/// Moves the unread divider of `rid`, shown again or hidden (in a room on
/// screen it stays where it is), to the last seen time, or below what
/// counts as seen here while its mark has not gone through (not while older
/// unread messages may be missing: none of them was seen).
fn move_divider(actor: &mut Actor, rid: &str) {
    let now = first_unread(actor, rid);
    let room = actor.rooms.rooms.get(rid).filter(|_| !now.not_loaded());
    let seen = room.and_then(|r| r.read.seen.counted_before(&now));
    actor.ws.refresh_unread_since_past(rid, seen);
}

/// A handle of the room is visible, the user is a member, the workspace is
/// not the offline cache, the timeline shows no saved rows ([`saved_rows`])
/// nor may still get them (its first page not loaded while the account is
/// not connected: the core's condition for reading them, which come a batch
/// after the open) and, under rule B, the room does not wait for its first
/// page or for its first unread message to be seen (`reading`). Every
/// automatic mark asks this first.
fn readable(actor: &Actor, rid: &str) -> bool {
    let Some(room) = actor.rooms.rooms.get(rid).filter(|r| r.visible()) else {
        return false;
    };
    !actor.ws.from_cache()
        && !saved_rows(actor, rid)
        && !(*actor.ws.connection() != ConnectionState::Connected
            && actor.ws.timeline(rid).is_some_and(|t| !t.pagination.loaded))
        && actor.ws.subscription(rid).is_some()
        && (mark_on_open(actor) || wait(actor, rid, room) == reading::Wait::No)
}

/// The timeline of `rid` shows rows that its first page will replace, saved
/// on this device or from before a reload (`TimelineSnapshot::saved_rows`):
/// nothing is read from them, also
/// when the account was live and lost its connection (the workspace is not
/// the offline cache then).
fn saved_rows(actor: &Actor, rid: &str) -> bool {
    actor.ws.timeline(rid).is_some_and(|t| t.has_seeded())
}

/// Rule B's wait of open room `rid` (`reading`'s table).
fn wait(actor: &Actor, rid: &str, room: &OpenRoom) -> reading::Wait {
    reading::awaiting_first_unread(
        &actor.ws,
        rid,
        &first_unread(actor, rid),
        &room.read.seen,
        room.read.dismissed.as_ref(),
        room.read.catching_up.is_some(),
        room.read.question.answered,
    )
}

/// The row of `reading`'s table that decides rule B for open room `rid`.
fn judge(actor: &Actor, rid: &str, room: &OpenRoom) -> reading::Row {
    reading::judge(
        &actor.ws,
        rid,
        &first_unread(actor, rid),
        &room.read.seen,
        room.read.dismissed.as_ref(),
        room.read.catching_up.is_some(),
        room.read.question.answered,
    )
}

/// The rooms' clock: the monotonic one, moved ahead by the tests
/// (`RoomCmd::TestClock`).
fn now(actor: &Actor) -> Instant {
    Instant::now() + actor.rooms.clock
}

/// The wall clock, moved ahead with the rooms' clock by the tests: what the
/// edit and delete time limits are measured with.
pub(super) fn wall_now(actor: &Actor) -> chrono::DateTime<chrono::Utc> {
    let ahead = chrono::Duration::from_std(actor.rooms.clock).unwrap_or_default();
    chrono::Utc::now() + ahead
}

/// The real-names preference the open rooms follow.
pub(super) fn real_names(actor: &mut Actor) -> Option<bool> {
    prefs(actor).real_names
}

/// The unread state open room `rid` would ask the server about (row (e) of
/// rule B, `reading`): rule B, not the offline cache, a REST client, the
/// room visible, no mark sent from here outstanding (in flight, or its `ls`
/// not arrived: the subscription change it brings explains the state), the
/// table at row (e) (so never while (a), (b) or (c) holds), and not the
/// state whose question failed until the next occasion ([`Question`]).
fn unexplained(actor: &Actor, rid: &str) -> Option<reading::UnreadState> {
    if mark_on_open(actor) || actor.ws.from_cache() || actor.rest.is_none() {
        return None;
    }
    let room = actor.rooms.rooms.get(rid).filter(|r| r.visible())?;
    let r = &room.read;
    if r.in_flight.is_some() || r.ls_due.is_some() {
        return None;
    }
    if wait(actor, rid, room) != reading::Wait::Unexplained {
        return None;
    }
    let state = reading::unread_state(&actor.ws, rid)?;
    (Some(state) != r.question.failed).then_some(state)
}

/// Row (e) of rule B (`reading`), after every batch: a visible room whose
/// unread state no loaded row explains ([`unexplained`]) waits its grace
/// period ([`Grace`]) from when that state was first seen, then asks the
/// server for its messages since the read position
/// (`rustket_core::sync::sync_room`, the room sync of a resync), if the
/// state is still current and still unexplained. One question at a time;
/// a state seen while one runs is asked about after it, once its own
/// period is over.
fn ask(actor: &mut Actor, rid: &str) {
    let state = unexplained(actor, rid);
    let now = now(actor);
    let grace = actor.rooms.grace.unwrap_or(UNEXPLAINED_GRACE);
    let Some(room) = actor.rooms.rooms.get_mut(rid) else {
        return;
    };
    let Some(state) = state else {
        room.read.question.waiting = None;
        return;
    };
    let asking = room.read.question.asking.map(|(_, s)| s);
    if asking == Some(state) {
        // Asked already: its answer decides.
        room.read.question.waiting = None;
        return;
    }
    let current = room
        .read
        .question
        .waiting
        .as_ref()
        .filter(|g| g.state == state)
        .map(|g| (g.since, g.over, !g.timer.is_finished()));
    let (since, over, alive) = match current {
        Some(c) => c,
        None => {
            room.read.question.waiting = None;
            tracing::debug!(server = %actor.sid, rid, "the unread state waits for its message");
            (now, false, false)
        }
    };
    if !over && now < since + grace {
        if !alive {
            // A new period, or its timer went (`Actor::timers` aborted).
            arm_grace(actor, rid, state, since, since + grace - now);
        }
        return;
    }
    if asking.is_some() {
        return;
    }
    if let Some(room) = actor.rooms.rooms.get_mut(rid) {
        room.read.question.waiting = None;
    }
    let from = reading::first_unread(&actor.ws, rid, None, &reading::Seen::default()).from();
    let (Some(rest), Some(since)) = (actor.rest.clone(), RcDate::from_millis(from)) else {
        return;
    };
    actor.rooms.next_question += 1;
    let question = actor.rooms.next_question;
    if let Some(room) = actor.rooms.rooms.get_mut(rid) {
        room.read.question.asking = Some((question, state));
    }
    let (tx, epoch, rid) = (actor.done_tx.clone(), actor.epoch, rid.to_owned());
    tokio::spawn(async move {
        let result = Box::new(rustket_core::sync::sync_room(&rest, &rid, since).await);
        let _ = tx.send(Done::Room(RoomDone::Answered {
            epoch,
            rid,
            question,
            result,
        }));
    });
}

/// Starts (or restarts) the grace period of `state` in open room `rid`, seen
/// unexplained since `since`, with `left` of it to run.
fn arm_grace(
    actor: &mut Actor,
    rid: &str,
    state: reading::UnreadState,
    since: Instant,
    left: Duration,
) {
    actor.rooms.next_grace += 1;
    let seq = actor.rooms.next_grace;
    let (tx, epoch, r) = (actor.done_tx.clone(), actor.epoch, rid.to_owned());
    let timer = actor.timers.spawn(async move {
        tokio::time::sleep(left).await;
        let _ = tx.send(Done::Room(RoomDone::GraceOver { epoch, rid: r, seq }));
    });
    let grace = Grace {
        state,
        since,
        seq,
        over: false,
        timer,
    };
    match actor.rooms.rooms.get_mut(rid) {
        Some(room) => room.read.question.waiting = Some(grace),
        None => drop(grace),
    }
}

/// The server answered question `question` of `rid` ([`ask`]), taken only
/// by the room that asked it. Its messages are applied as a room sync's
/// are, and `reading`'s table is read again: a loaded row that explains
/// the unread state now makes it row (c) or (d); otherwise the state
/// counts as explained (`Question::answered`, which matters only while no
/// loaded row explains it) and the room is marked. A failure leaves it
/// waiting until the next occasion.
fn answered(actor: &mut Actor, rid: &str, question: u64, result: rocketchat::Result<RoomSync>) {
    let Some(room) = actor.rooms.rooms.get_mut(rid) else {
        return;
    };
    let Some((_, state)) = room.read.question.asking.filter(|(q, _)| *q == question) else {
        return;
    };
    room.read.question.asking = None;
    let rs = match result {
        Ok(rs) => rs,
        Err(e) => {
            room.read.question.failed = Some(state);
            tracing::debug!(server = %actor.sid, rid, error = %log_safe(&e), "the unread state could not be checked");
            return;
        }
    };
    tracing::debug!(
        server = %actor.sid,
        rid,
        messages = rs.updated.len(),
        "the unread state was checked"
    );
    let b = room_before(actor, rid.to_owned(), &rs.updated);
    deleted(actor, rid, &rs.deleted);
    actor.ws.apply_room_sync(rs);
    if actor.ws.timeline(rid).map(|t| t.epoch()) != b.epoch {
        // The sync replaced the timeline: its first page again.
        room_reset(actor, rid);
    }
    room_filled(actor, &b);
    if let Some(room) = actor.rooms.rooms.get_mut(rid) {
        room.read.question.answered = Some(state);
    }
    // Asked only while the room was unread: marked if a read still clears
    // it and nothing else waits (`answered` also makes `wants_auto_read`
    // true while the subscription stays in this state).
    if readable(actor, rid) && actor.ws.subscription(rid).is_some_and(mark_clears) {
        auto_read(actor, rid, "answer");
    }
}

/// Sends `subscriptions.read` for `rid`, answered to `waiters`.
fn send_read(actor: &mut Actor, rid: &str, threads: bool, waiters: Vec<Reply<()>>) {
    let Some(rest) = actor.rest.clone() else {
        for w in waiters {
            answer(actor, w, Err(FfiError::NotConnected));
        }
        return;
    };
    let newest = newest_from_others(&actor.ws, rid);
    let state = reading::unread_state(&actor.ws, rid);
    if !actor.rooms.rooms.contains_key(rid) {
        return;
    }
    let mut place = unread::read_place(actor, rid);
    let Some(room) = actor.rooms.rooms.get_mut(rid) else {
        return;
    };
    actor.rooms.next_read += 1;
    let read = actor.rooms.next_read;
    let r = &mut room.read;
    r.in_flight = Some(read);
    r.waiters = waiters;
    r.undo = Some((r.marked_upto, r.on_show, r.ls_due, r.due_state));
    r.on_show = false;
    r.marked_upto.sent(newest);
    r.ls_due = r.marked_upto.get();
    r.due_state = state;
    let (tx, epoch, rid) = (actor.done_tx.clone(), actor.epoch, rid.to_owned());
    tokio::spawn(async move {
        place.come().await;
        let result = rest.subscriptions_read_with(&rid, threads).await;
        let _ = tx.send(Done::Room(RoomDone::MarkedRead {
            epoch,
            rid,
            read,
            result,
        }));
    });
}

/// The automatic mark (unread threads stay): one request at a time.
/// `cause`: what asked for it, for the debug line ([`log_auto_mark`]).
fn auto_read(actor: &mut Actor, rid: &str, cause: &'static str) {
    let Some(room) = actor.rooms.rooms.get_mut(rid) else {
        return;
    };
    if room.read.in_flight.is_some() {
        room.read.again = true;
        tracing::debug!(server = %actor.sid, rid, cause, "automatic mark: after the one in flight");
        return;
    }
    log_auto_mark(actor, rid, cause);
    send_read(actor, rid, false, Vec::new());
}

/// The debug line of an automatic mark of open room `rid` about to go out:
/// what asked for it, the rule, the row of `reading`'s table that let it
/// through (`-` under rule A, which marks without it), and the positions
/// that row judged by (the first unread's id and time, the oldest and
/// newest row reported in this viewing, up to where messages count as seen, the
/// last seen time and what a mark sent from here covers). Ids and times
/// only: no text, no name.
fn log_auto_mark(actor: &Actor, rid: &str, cause: &'static str) {
    if !tracing::enabled!(tracing::Level::DEBUG) {
        return;
    }
    let Some(room) = actor.rooms.rooms.get(rid) else {
        return;
    };
    let r = &room.read;
    // The one the mark is for: whatever counts as seen since.
    let unseen = reading::Seen::default();
    let now = reading::first_unread(&actor.ws, rid, covered(actor, rid), &unseen);
    let rule_a = mark_on_open(actor);
    // Rule A marks without the table: no row let it through.
    let row = if rule_a {
        "-"
    } else {
        judge(actor, rid, room).label()
    };
    let range = r.seen.reported();
    let ls = last_seen(actor, rid);
    tracing::debug!(
        server = %actor.sid,
        rid,
        cause,
        rule = if rule_a { "A" } else { "B" },
        row,
        first_unread = ?now.at().map(|a| a.1.as_str()),
        first_unread_at = ?now.at().map(|a| a.0),
        oldest_reported = ?range.map(|r| r.0.1.as_str()),
        oldest_reported_at = ?range.map(|r| r.0.0),
        newest_reported = ?range.map(|r| r.1.1.as_str()),
        newest_reported_at = ?range.map(|r| r.1.0),
        counted_upto = ?r.seen.counted_before(&first_unread(actor, rid)),
        ls = ?ls,
        ls_due = ?r.ls_due,
        on_show = r.on_show,
        "automatic mark"
    );
}

fn explicit_read(actor: &mut Actor, handle: u64, threads: bool, reply: Reply<()>) {
    let rid = match handle_rid(actor, handle) {
        Ok(rid) => rid,
        Err(e) => return answer(actor, reply, Err(e)),
    };
    if !actor.is_signed_in() {
        return answer(actor, reply, Err(FfiError::NotSignedIn));
    }
    // A previewed room has nothing to mark.
    if actor.ws.subscription(&rid).is_none() {
        return answer(actor, reply, Ok(()));
    }
    if actor.rest.is_none() {
        return answer(actor, reply, Err(FfiError::NotConnected));
    }
    let dismissed = reading::Dismissed::now(&actor.ws, &rid);
    let Some(room) = actor.rooms.rooms.get_mut(&rid) else {
        return answer(actor, reply, Err(FfiError::UnknownRoom));
    };
    // Asked for: rule B waits for nothing of what is there now until `ls`
    // changes (also when the mark fails; the automatic one then tries again,
    // unless something came since: a mark reaches over it, so it waits for
    // that to be seen).
    room.read.dismissed = dismissed;
    // Also when the room was marked unread here before.
    for h in room.handles.values_mut() {
        h.left = None;
    }
    tracing::debug!(server = %actor.sid, rid, handle, threads, "explicit mark");
    if room.read.in_flight.is_some() {
        let queued = room.read.queued.get_or_insert_with(|| (false, Vec::new()));
        queued.0 |= threads;
        queued.1.push(reply);
        return;
    }
    send_read(actor, &rid, threads, vec![reply]);
}

fn marked_read(actor: &mut Actor, rid: &str, read: u64, result: rocketchat::Result<()>) {
    // A "mark unread" elsewhere may have come earlier in this batch.
    follow_first(actor, rid);
    let result = result.map_err(|e| {
        let error = FfiError::of_action(&e);
        let kind = ErrorInfo::from(&error).kind;
        tracing::debug!(server = %actor.sid, rid, kind = ?kind, "subscriptions.read failed");
        actor.ws.reading_failed(rid);
        error
    });
    let ls = actor
        .ws
        .subscription(rid)
        .and_then(|s| s.ls)
        .map(|d| d.timestamp_millis());
    // A request of a room closed meanwhile settles nothing of a reopened one.
    let Some(room) = actor
        .rooms
        .rooms
        .get_mut(rid)
        .filter(|r| r.read.in_flight == Some(read))
    else {
        return;
    };
    let r = &mut room.read;
    r.in_flight = None;
    let undo = r.undo.take();
    if result.is_err()
        && let Some((upto, on_show, due, due_state)) = undo
    {
        // Not marked: the next change or reconnect tries again (not right
        // away, the network may be down).
        r.marked_upto = upto;
        r.on_show |= on_show;
        // What an earlier mark covered, unless the server's `ls` reached it
        // meanwhile (`room_changed` drops it then).
        r.ls_due = due.filter(|d| ls < Some(*d));
        r.due_state = r.ls_due.and(due_state);
    }
    let waiters = std::mem::take(&mut r.waiters);
    let queued = r.queued.take();
    let again = std::mem::take(&mut r.again);
    for w in waiters {
        answer(actor, w, result.clone());
    }
    if let Some((threads, waiters)) = queued {
        send_read(actor, rid, threads, waiters);
    } else if again && result.is_ok() && readable(actor, rid) && wants_auto_read(actor, rid) {
        // A message that arrived meanwhile may have been counted after the
        // mark.
        log_auto_mark(actor, rid, "again");
        send_read(actor, rid, false, Vec::new());
    }
}

/// Visibility of `handle`. A room that becomes visible moves its unread
/// divider to the subscription's `ls`, then is marked read when it was
/// unread when a handle was opened or is unread now. A handle shown while
/// another already shows the room marks only what its own opening asked for.
/// The mark asks `readable`: under rule A (`mark_read_on_open`) a visible
/// room counts as seen; under rule B it waits until its first unread
/// message was seen in this viewing (`reading`, `message_shown`), or counts as
/// seen since an earlier one and nothing came after it: other reports from
/// before the room was hidden count no more.
fn set_visible(actor: &mut Actor, handle: u64, visible: bool) {
    show(actor, handle, visible, false);
}

/// `Room.renew_viewing`: visible `handle` hidden and shown again by a host
/// whose user did not leave the room, so the divider stays where it is.
fn renew_viewing(actor: &mut Actor, handle: u64) {
    let rid = match actor.rooms.handles.get(&handle) {
        Some(HandleOf::Room(rid)) => rid,
        Some(HandleOf::Thread { .. }) => return threads::renew_viewing(actor, handle),
        _ => return,
    };
    let room = actor.rooms.rooms.get(rid);
    let h = room.and_then(|r| r.handles.get(&handle));
    if h.is_some_and(|h| h.visible) {
        show(actor, handle, false, true);
        show(actor, handle, true, true);
    }
}

/// [`set_visible`]; `renewed`: for [`renew_viewing`].
fn show(actor: &mut Actor, handle: u64, visible: bool, renewed: bool) {
    let Some(HandleOf::Room(rid)) = actor.rooms.handles.get(&handle).cloned() else {
        return;
    };
    let Some(room) = actor.rooms.rooms.get_mut(&rid) else {
        return;
    };
    let was = room.visible();
    let Some(h) = room.handles.get_mut(&handle) else {
        return;
    };
    let shown = visible && !h.visible && h.left.is_none();
    let changed = visible != h.visible;
    h.visible = visible;
    if changed {
        tracing::debug!(
            server = %actor.sid,
            rid,
            handle,
            visible,
            room_was_visible = was,
            room_visible = room.visible(),
            "handle visibility"
        );
    }
    if !shown {
        return;
    }
    // As in `message_shown`: a change may have come earlier in this batch.
    follow_first(actor, &rid);
    if !was {
        // Shown again: a new viewing (rule B; reports of hidden handles
        // never count).
        new_viewing(actor, &rid);
        if !renewed {
            move_divider(actor, &rid);
        }
    } else {
        // Another handle shows the room already: what that one reported stays.
        // This one starts over (a jump hides and shows it), and its host has
        // to report again.
        if let Some(room) = actor.rooms.rooms.get_mut(&rid) {
            room.read.seen.forget(handle);
        }
        next_viewing(actor, &rid);
    }
    let due = show_due(actor, &rid);
    if !due && let Some(room) = actor.rooms.rooms.get_mut(&rid) {
        // Read elsewhere since the handle was opened: nothing is due.
        room.read.on_show = false;
    }
    if !readable(actor, &rid) {
        return;
    }
    if due || (!was && wants_auto_read(actor, &rid)) {
        auto_read(actor, &rid, if due { "open" } else { "shown" });
    }
}

/// `Room.message_shown`: `handle` had message `id` of its room on screen.
/// Counted only while that handle is visible and for a row it can show
/// (`reading::shown_position`): it widens the range of what was seen
/// (`reading::Seen`); an unknown message changes nothing. Under rule B a
/// room that waited for this is marked now, as `set_visible` marks it
/// under rule A; rule A only records it. Ignored while the timeline shows
/// saved rows ([`saved_rows`]), and when `viewing` is not the number of the
/// room's current viewing: the rows were laid out from an earlier timeline,
/// which may lack messages between them. The host reports again once it laid
/// out the snapshot of the current one. A report that counts asks for the
/// row's call (`calls::shown`).
fn message_shown(actor: &mut Actor, handle: u64, id: &str, viewing: u64) {
    let Some(HandleOf::Room(rid)) = actor.rooms.handles.get(&handle).cloned() else {
        return;
    };
    // The timeline may have been replaced, or the first unread have come,
    // earlier in this batch.
    follow_timeline(actor, &rid);
    follow_first(actor, &rid);
    if actor.rooms.rooms.get(&rid).map(|r| r.read.viewing) != Some(viewing) {
        tracing::trace!(server = %actor.sid, rid, handle, "row reported: another viewing");
        return;
    }
    if saved_rows(actor, &rid) {
        tracing::trace!(server = %actor.sid, rid, handle, "row reported: saved rows shown");
        return;
    }
    if id.len() > MAX_ID_LEN {
        // Longer than any shown row's id: unknown, before any lookup.
        tracing::trace!(server = %actor.sid, rid, handle, "row reported: not a shown row");
        return;
    }
    let Some(at) = reading::shown_position(&actor.ws, &rid, id) else {
        // Not a row the facade knows: the id is the host's input, not logged.
        tracing::trace!(server = %actor.sid, rid, handle, "row reported: not a shown row");
        return;
    };
    let visible = actor
        .rooms
        .rooms
        .get(&rid)
        .and_then(|r| r.handles.get(&handle))
        .is_some_and(Handle::views);
    if !visible {
        tracing::trace!(server = %actor.sid, rid, handle, id, at = at.0, "row reported: handle hidden");
        return;
    }
    tracing::trace!(server = %actor.sid, rid, handle, id, at = at.0, "row reported");
    let now = first_unread(actor, &rid);
    // Only a report that ends the wait marks: a mark that failed is tried
    // again at the next change or reconnect, as under rule A.
    let waited = !readable(actor, &rid);
    if let Some(room) = actor.rooms.rooms.get_mut(&rid) {
        room.read.seen.report(&now, handle, at);
    }
    follow_first(actor, &rid);
    if waited
        && !mark_on_open(actor)
        && readable(actor, &rid)
        && (show_due(actor, &rid) || wants_auto_read(actor, &rid))
    {
        auto_read(actor, &rid, "report");
    }
    super::calls::shown(actor, &rid, None, id);
}

/// The shared settings changed (`ViewCmd::PrefsChanged`): when the reading
/// rule became rule A, the visible rooms that waited under rule B are
/// marked now, as rule A would have marked them.
pub(super) fn prefs_changed(actor: &mut Actor) {
    let rule = mark_on_open(actor);
    let before = actor.rooms.rule.replace(rule);
    if !rule || before != Some(false) {
        return;
    }
    for rid in open_rids(actor) {
        if readable(actor, &rid) && (show_due(actor, &rid) || wants_auto_read(actor, &rid)) {
            auto_read(actor, &rid, "rule switched");
        }
    }
}

/// The desktop's `RoomView::on_changes` and the automatic mark of
/// `after_update`, for one open room.
fn room_changed(actor: &mut Actor, rid: &str, changes: &Changes) {
    let entry_changed = changes.rooms.contains(rid);
    // A parent of this room, or a thread of it, changed: the excerpts of
    // its `tshow` rows may read it (`OpenRoom::excerpts`).
    let threads_changed = changes.parents.values().any(|m| m.rid == rid)
        || changes
            .threads
            .iter()
            .any(|t| t.len() <= MAX_ID_LEN && actor.ws.thread(t).is_some_and(|th| th.rid() == rid));
    if threads_changed && let Some(room) = actor.rooms.rooms.get_mut(rid) {
        room.threads_rev += 1;
    }
    let visible = actor.rooms.rooms.get(rid).is_some_and(OpenRoom::visible);
    if entry_changed {
        let sub = actor.ws.subscription(rid);
        let unread = sub.is_some_and(|s| s.unread > 0 || s.alert);
        let ls = sub.and_then(|s| s.ls).map(|d| d.timestamp_millis());
        let (known, clears) = (sub.is_some(), sub.is_some_and(mark_clears));
        if let Some(room) = actor.rooms.rooms.get_mut(rid) {
            room.room_rev += 1;
            if known {
                // Read: everything up to `ls` was seen.
                let counted = || counted_since(&actor.ws, rid, ls);
                room.read.marked_upto.follow(ls, !unread, clears, counted);
            }
            // The server's `ls` came after the mark sent from here: the
            // first unread is measured from `ls` again (a "mark unread"
            // elsewhere moves it back).
            if ls >= room.read.ls_due {
                room.read.ls_due = None;
                room.read.due_state = None;
            }
            if let Some(sub) = actor.ws.subscription(rid) {
                room.read.seen.follow_subscription(sub);
            }
        }
        // While nobody looks at the room, the unread divider follows `ls`.
        if !visible && unread {
            move_divider(actor, rid);
        }
        // Joined after a preview the server refused to show: the history.
        let unloaded = actor.ws.timeline(rid).is_some_and(|t| {
            !t.pagination.loaded && !t.pagination.loading_before && t.pagination.error.is_none()
        });
        if unloaded && !permissions::preview_blocked(&actor.ws, rid) {
            let _ = start_page(actor, rid);
        }
    }
    if (entry_changed || changes.timelines.contains(rid))
        && readable(actor, rid)
        && wants_auto_read(actor, rid)
    {
        auto_read(actor, rid, "change");
    }
}

// --- publishing -------------------------------------------------------------

/// The shared settings the open rooms follow (`UiPrefs` fields).
#[derive(Clone, Copy, Default)]
struct Prefs {
    real_names: Option<bool>,
    /// `mark_read_on_open`: rule A (`reading`).
    mark_read_on_open: bool,
    /// `indicator_scheme` (thread marks of rows and header).
    scheme: IndicatorScheme,
}

/// The shared settings, read again when they changed.
fn prefs(actor: &mut Actor) -> Prefs {
    let rev = actor
        .with_app(|app| app.prefs_rev.load(Ordering::Acquire))
        .unwrap_or_default();
    match actor.rooms.prefs {
        Some((r, p)) if r == rev => p,
        _ => {
            // Read under the config lock, used outside it.
            let p = actor
                .with_app(|app| {
                    app.config
                        .read(|c| Prefs {
                            real_names: c.ui.use_real_names,
                            mark_read_on_open: c.ui.mark_read_on_open,
                            scheme: c.ui.indicator_scheme,
                        })
                        .ok()
                })
                .flatten()
                .unwrap_or_default();
            actor.rooms.prefs = Some((rev, p));
            p
        }
    }
}

/// The reading rule (`reading`): `true` for rule A. Read with the other
/// shared settings while they are current, otherwise from the config.
fn mark_on_open(actor: &Actor) -> bool {
    let rev = actor
        .with_app(|app| app.prefs_rev.load(Ordering::Acquire))
        .unwrap_or_default();
    match actor.rooms.prefs {
        Some((r, p)) if r == rev => p.mark_read_on_open,
        _ => actor
            .with_app(|app| app.mark_read_on_open())
            .unwrap_or(false),
    }
}

/// The reading state of open room `rid` for its timeline snapshot: the row
/// of `reading`'s table as a [`dto::RoomReading`] (always `NotWaiting` under
/// rule A), and the first unread row while the subscription is unread as the
/// table counts it (not by its threads alone) and no unread message may be
/// older than the loaded page (row (b)). Row (e) while a mark sent from here
/// is in flight, or done and the subscription still in the unread state it
/// was sent at, is no wait: the mark's subscription change explains the
/// state, and nothing is asked ([`unexplained`]). Once that state changed
/// without a new `ls` (a count that rose before its message came) the room
/// shows that it waits, so a host offers its mark.
fn reading_of(actor: &Actor, rid: &str, room: &OpenRoom) -> (dto::RoomReading, Option<String>) {
    let row = judge(actor, rid, room);
    let unread = !matches!(row, reading::Row::NoSubscription | reading::Row::NotUnread);
    let now = first_unread(actor, rid);
    let first = (unread && !now.not_loaded())
        .then(|| now.at().map(|a| a.1.clone()))
        .flatten();
    let marked =
        room.read.ls_due.is_some() && room.read.due_state == reading::unread_state(&actor.ws, rid);
    let marking = room.read.in_flight.is_some() || marked;
    let sub = actor.ws.subscription(rid);
    // All that is known was seen or marked: the mark waits, not the user.
    let seen = now.at().is_none()
        && !now.not_loaded()
        && (marked || sub.is_some_and(|s| room.read.seen.all(&now, s)));
    let state = if mark_on_open(actor) {
        dto::RoomReading::NotWaiting
    } else {
        match row.wait() {
            // The user asked for the mark: no bar for its retry.
            _ if matches!(row, reading::Row::DismissedMissing(_)) => dto::RoomReading::NotWaiting,
            reading::Wait::No => dto::RoomReading::NotWaiting,
            reading::Wait::FirstUnread => dto::RoomReading::FirstUnread,
            reading::Wait::NotLoaded => dto::RoomReading::OlderMessages,
            reading::Wait::CatchingUp if seen => dto::RoomReading::NotWaiting,
            reading::Wait::CatchingUp => dto::RoomReading::CatchingUp,
            reading::Wait::Unexplained if marking => dto::RoomReading::NotWaiting,
            reading::Wait::Unexplained => dto::RoomReading::AskingServer,
        }
    };
    (state, first)
}

/// Publishes the timeline of every open room whose input changed, and the
/// current one to handles that have none yet.
fn publish(actor: &mut Actor) {
    if actor.rooms.rooms.is_empty() {
        return;
    }
    // A kept room (no room handle) has no reading state to show.
    let readings: HashMap<String, (dto::RoomReading, Option<String>)> = actor
        .rooms
        .rooms
        .iter()
        .filter(|(_, room)| !room.handles.is_empty())
        .map(|(rid, room)| (rid.clone(), reading_of(actor, rid, room)))
        .collect();
    let Prefs {
        real_names, scheme, ..
    } = prefs(actor);
    let revisions = [
        Dirty::SETTINGS,
        Dirty::PERMISSIONS,
        Dirty::ROLES,
        Dirty::EMOJI,
        Dirty::ME,
    ]
    .map(|area| actor.ws.revision(area));
    let presence = actor.ws.revision(Dirty::PRESENCE);
    let list_names = actor.ws.use_real_names(real_names);
    let e2e_rev = actor.e2e.rev;
    let calls_rev = actor.calls.rev;
    let empty = HashMap::new();
    let now = Instant::now();
    let connecting = matches!(
        session::connection(actor),
        Connection::Connecting | Connection::Reconnecting { .. }
    );
    let ws = &actor.ws;
    let unsent = &actor.cache.unsent;
    let on_disk = |id: &str| unsent.holds(id);
    let mut threads_unsent = threads_unsent(ws);
    let rs = &mut actor.rooms;
    for (rid, room) in &mut rs.rooms {
        let direct = ws
            .room(rid)
            .is_some_and(|e| e.room_type() == RoomType::Direct);
        let failed = rs.failed.get(rid).unwrap_or(&empty);
        let common = threads::Common {
            epoch: actor.epoch,
            e2e_rev,
            shown: &actor.e2e.shown,
            calls_rev,
            calls: &actor.calls.cards,
            on_disk: &on_disk,
            revisions,
            presence: if direct { presence } else { 0 },
            real_names,
            scheme,
            now,
            connecting,
        };
        threads::publish(ws, &actor.url, rid, room, failed, &common);
        let unsent_here = threads_unsent.remove(rid).unwrap_or_default();
        lists::publish(ws, rid, room, scheme, list_names, &unsent_here.all);
        if room.handles.is_empty() {
            // Kept for its threads: no snapshot; the next room handle gets a
            // fresh one.
            room.key = None;
            room.last = None;
            room.excerpts.clear();
            continue;
        }
        let key = Key {
            epoch: actor.epoch,
            timeline: ws.timeline(rid).map(|t| (t.epoch(), t.version())),
            revisions,
            presence: if direct { presence } else { 0 },
            typing: ws.typing().label(rid, None, now, ws.username()),
            room_rev: room.room_rev,
            failed_rev: room.failed_rev,
            history_error: room.history_error.clone(),
            real_names,
            reading: readings
                .get(rid)
                .map_or(dto::RoomReading::NotWaiting, |r| r.0),
            first_unread_id: readings.get(rid).and_then(|r| r.1.clone()),
            viewing: room.read.viewing,
            scheme,
            threads_rev: room.threads_rev,
            e2e_rev,
            calls_rev,
            threads_unsent: unsent_here.hidden,
        };
        if room.key.as_ref() != Some(&key) {
            let snapshot = dto::snapshot(
                &TimelineInput {
                    ws: &actor.ws,
                    url: &actor.url,
                    rid,
                    failed,
                    history_error: room.history_error.as_ref(),
                    real_names,
                    now,
                    reading: key.reading,
                    first_unread_id: key.first_unread_id.clone(),
                    viewing: key.viewing,
                    scheme,
                    shown: &actor.e2e.shown,
                    calls: &actor.calls.cards,
                    on_disk: &on_disk,
                    threads_unsent: &key.threads_unsent,
                },
                &mut room.excerpts,
            );
            room.key = Some(key);
            if let Some(s) = snapshot
                && room.last.as_deref() != Some(&s)
            {
                let s = Arc::new(s);
                for h in room.handles.values_mut() {
                    h.fresh = false;
                    h.shared.timeline.put(s.clone());
                }
                room.last = Some(s);
            }
        }
        if let Some(s) = &room.last {
            for h in room.handles.values_mut().filter(|h| h.fresh) {
                h.fresh = false;
                h.shared.timeline.put(s.clone());
            }
        }
    }
}

// --- assets -----------------------------------------------------------------

/// The account's REST client for an asset or a download: `NotSignedIn` when
/// signed out. An asset is new traffic: refused for a cleartext server the
/// host does not allow (now), also during a running session.
pub(super) fn asset_client(actor: &Actor) -> Result<RestClient, FfiError> {
    let checked = if actor.is_signed_in() {
        actor.check_cleartext()
    } else {
        Ok(())
    };
    checked.and_then(|()| actor.rest.clone().ok_or(FfiError::NotSignedIn))
}

/// `raw` without credential parameters, when it is one of this server's
/// file or image routes. The URL is never echoed: it may carry credentials.
pub(crate) fn asset_url(server: &ServerUrl, raw: &str) -> Result<String, FfiError> {
    let refused = || FfiError::invalid_argument("not a file or image address of this server");
    let mut u = url::Url::parse(raw.trim()).map_err(|_| refused())?;
    let all: Vec<(String, String)> = u
        .query_pairs()
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    let kept: Vec<&(String, String)> = all
        .iter()
        .filter(|(k, _)| !CREDENTIAL_PARAMS.contains(&k.as_str()))
        .collect();
    if kept.len() != all.len() {
        if kept.is_empty() {
            u.set_query(None);
        } else {
            u.query_pairs_mut()
                .clear()
                .extend_pairs(kept.iter().map(|(k, v)| (k, v)));
        }
    }
    let url = u.to_string();
    if !server.is_credentialed_asset(&url) {
        return Err(refused());
    }
    Ok(url)
}

/// A download error without the URL (reqwest's texts quote it).
pub(super) fn asset_error(e: &rocketchat::Error) -> FfiError {
    let failed = || "the download failed".to_owned();
    match FfiError::from(e) {
        FfiError::Network { .. } => FfiError::Network { reason: failed() },
        FfiError::Internal { .. } => FfiError::Internal { reason: failed() },
        FfiError::Tls { .. } => FfiError::Tls { reason: failed() },
        // A missing file, not a missing server.
        FfiError::NotRocketChat => FfiError::Server {
            reason: "the server has no such file".to_owned(),
        },
        FfiError::InvalidUrl { .. } => FfiError::InvalidUrl {
            reason: "the download was redirected to an address that is not allowed".to_owned(),
        },
        other => other,
    }
}

fn too_large() -> FfiError {
    FfiError::Unsupported {
        reason: format!(
            "the file is larger than {} MiB",
            MAX_ASSET_BYTES / 1024 / 1024
        ),
    }
}

/// A download's `Content-Type` as `Asset.content_type`: bounded as an
/// attachment's type is, without its parameters (`; charset=…`).
pub(super) fn asset_type(raw: &str) -> Option<String> {
    crate::dto::attachment::clean_mime(cut_at(raw, 1024).split(';').next()?)
}

async fn download(rest: &RestClient, url: &str) -> Result<Asset, FfiError> {
    let dl = rest.download(url).await.map_err(|e| asset_error(&e))?;
    if dl.content_length.is_some_and(|n| n > MAX_ASSET_BYTES) {
        return Err(too_large());
    }
    let content_type = dl.content_type.as_deref().and_then(asset_type);
    let mut bytes = Vec::new();
    let mut stream = std::pin::pin!(dl.stream());
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| asset_error(&e))?;
        if (bytes.len() + chunk.len()) as u64 > MAX_ASSET_BYTES {
            return Err(too_large());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(Asset {
        letter: LetterAvatar::read(&bytes),
        bytes,
        content_type,
    })
}

// --- the exported calls -----------------------------------------------------

/// For the facade's own tests (Rust only, not exported to the apps).
impl Account {
    /// Sets rule B's grace period before row (e) asks the server (three
    /// seconds by default) for this account's actor; zero asks at once.
    #[doc(hidden)]
    pub fn set_unexplained_grace_for_tests(&self, grace: Duration) {
        let _ = self.send(Cmd::Room(RoomCmd::TestClock {
            grace: Some(grace),
            advance: Duration::ZERO,
        }));
    }

    /// Moves the clock of rule B's grace periods ahead by `by`; a period
    /// that ends by it asks at the end of the actor's batch. The wall clock
    /// of the edit and delete time limits (`wall_now`) moves with it.
    #[doc(hidden)]
    pub fn advance_reading_clock_for_tests(&self, by: Duration) {
        let _ = self.send(Cmd::Room(RoomCmd::TestClock {
            grace: None,
            advance: by,
        }));
    }
}

#[uniffi::export]
impl Account {
    /// Opens room `rid` (a room of the room list) and returns a handle of it;
    /// `observer` gets its timelines and, at most once, `on_closed` (see
    /// `RoomObserver`). The first timeline is published (`Room.snapshot`)
    /// before this returns; the first page of history follows. `NotSignedIn`
    /// when signed out, `UnknownRoom` for a room the account does not have.
    /// Several handles may be open on one room.
    pub async fn open_room(
        &self,
        rid: String,
        observer: Arc<dyn RoomObserver>,
    ) -> Result<Arc<Room>, FfiError> {
        let shared = RoomShared::new(self.shared.notify.clone(), observer);
        // Made first: when the caller stops waiting, dropping it closes the
        // handle the actor may have opened meanwhile.
        let room = Arc::new(Room::new(rid.clone(), self.shared.clone(), shared.clone()));
        let handle = room.handle();
        self.ask(|reply| {
            Cmd::Room(RoomCmd::Open {
                rid,
                handle,
                shared,
                reply,
            })
        })
        .await?;
        Ok(room)
    }

    /// Opens the thread of message `message_id` of room `rid` and returns a
    /// handle of it: a `Room` whose `tmid()` is the thread's id, whose
    /// timeline holds the replies (`TimelineSnapshot.thread` carries the
    /// parent) and whose calls act on the thread (see the guide, Rooms,
    /// Threads). `message_id` may name the parent or a reply: a reply opens
    /// its parent's thread. An id the facade does not hold costs one
    /// `chat.getMessage` before this returns. The first thread timeline is
    /// published before this returns; the first page and, when not held,
    /// the parent follow. Refused, with nothing opened: `NotSignedIn`;
    /// `UnknownRoom`; `Refused { ThreadsOff }` when the server has threads
    /// off; `Refused { NotAllowed }` in an omnichannel room or when the
    /// server refuses access; `Refused { MessageGone }` for a message that
    /// does not exist, is of another room or has an id longer than 255
    /// bytes; `Refused { NotSent }` for a pending, failed or ephemeral
    /// message; `NotConnected` when the id must be fetched without a
    /// client; the transport errors of that fetch. Cancelling the call
    /// (Kotlin) leaves nothing open; Swift cannot cancel it: detach the
    /// returned handle at once when the user gave up.
    pub async fn open_thread(
        &self,
        rid: String,
        message_id: String,
        observer: Arc<dyn RoomObserver>,
    ) -> Result<Arc<Room>, FfiError> {
        let shared = RoomShared::new(self.shared.notify.clone(), observer);
        // Made first: when the caller stops waiting, dropping it closes the
        // handle (or the open still resolving).
        let room = Arc::new(Room::new(rid.clone(), self.shared.clone(), shared.clone()));
        let handle = room.handle();
        self.ask(|reply| {
            Cmd::Room(RoomCmd::OpenThread {
                rid,
                id: message_id,
                handle,
                shared,
                reply,
            })
        })
        .await?;
        Ok(room)
    }

    /// Downloads an image or file of this server (an avatar, an upload, a
    /// custom emoji: the URLs of timelines, headers and room lists) with the
    /// account's credentials, which never leave Rust. Any other URL is
    /// `InvalidArgument`; the `rc_uid`, `rc_token`, `rc_rid` and
    /// `rc_room_type` parameters are removed first. At most 8 MiB: a larger
    /// file is `Unsupported`. An encrypted file's address (an attachment of
    /// a message shown decrypted, `Attachment.encrypted`) is fetched and
    /// decrypted in memory, its hash checked (`Refused { FileHashMismatch }`),
    /// with its decrypted type; larger than 8 MiB is `Refused {
    /// ImageTooLarge }`, an address whose key this account does not hold
    /// `Refused { FileKeyMissing }` (no request). `NotSignedIn` when signed
    /// out. `Timeout` when
    /// the download takes longer than 120 s in all (besides the limit on a
    /// server that stops sending). Cancelling the call (Kotlin) stops the
    /// download.
    pub async fn fetch_asset(&self, url: String) -> Result<Asset, FfiError> {
        let (reply, rx) = oneshot::channel();
        self.send(Cmd::Room(RoomCmd::Rest { reply }))?;
        let shared = self.shared.clone();
        runtime::run(async move {
            let rest = rx.await.map_err(|_| FfiError::AccountStopped)??;
            let url = asset_url(rest.server(), &url)?;
            let Some(d) = super::e2e::files::decryptor(&shared, &url)? else {
                return tokio::time::timeout(ASSET_DEADLINE, download(&rest, &url))
                    .await
                    .map_err(|_| FfiError::Timeout)?;
            };
            // An encrypted picture: decrypted in memory, never on the disk.
            let request = super::e2e::files::request_url(&url);
            let fetched = tokio::time::timeout(ASSET_DEADLINE, download(&rest, request))
                .await
                .map_err(|_| FfiError::Timeout)?;
            let asset = match fetched {
                Err(FfiError::Unsupported { .. }) => {
                    return Err(FfiError::Refused {
                        refusal: Refusal::ImageTooLarge,
                    });
                }
                other => other?,
            };
            let bytes = super::e2e::files::decrypt_asset(d, asset.bytes)?;
            Ok(Asset {
                letter: LetterAvatar::read(&bytes),
                bytes,
                content_type: super::e2e::files::decrypted_type(&shared, &url, None),
            })
        })
        .await
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::account::restore::StartMode;
    use crate::{HostDirs, Rustket};

    struct Quiet;

    impl RoomObserver for Quiet {
        fn on_timeline(&self, _: TimelineSnapshot) -> Result<(), FfiError> {
            Ok(())
        }
        fn on_closed(&self, _: RoomClosedReason) -> Result<(), FfiError> {
            Ok(())
        }
        fn on_uploads(&self, _: Vec<crate::dto::upload::UploadRow>) -> Result<(), FfiError> {
            Ok(())
        }
    }

    fn wait(f: impl Fn() -> bool) {
        let deadline = Instant::now() + std::time::Duration::from_secs(10);
        while !f() {
            assert!(Instant::now() < deadline, "timed out");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    /// Polls `fut` from a plain thread, as a foreign executor would.
    fn block_on<T: Send + 'static>(fut: impl Future<Output = T> + Send + 'static) -> T {
        std::thread::spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .build()
                .unwrap()
                .block_on(fut)
        })
        .join()
        .unwrap()
    }

    /// A send is answered only once the batch is published (`answer` holds
    /// the reply until `flush`), also when it is refused.
    #[test]
    fn a_send_is_answered_after_the_flush() {
        use crate::account::actor::tests::{app, bare_actor};
        let (_rk, app, listener) = app();
        let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let (mut actor, _cmd_tx) = bare_actor(&app, rustket_core::ServerId("s1".into()), &url);
        let (reply, mut rx) = oneshot::channel();
        handle(
            &mut actor,
            RoomCmd::Send {
                handle: 7,
                text: "x".into(),
                quoting: Vec::new(),
                forwarding: Vec::new(),
                also_to_room: false,
                id: None,
                only_encrypted: false,
                reply,
            },
        );
        assert!(rx.try_recv().is_err(), "answered before the publish");
        flush(&mut actor);
        assert!(rx.try_recv().unwrap().is_err());
    }

    /// A send's task that cannot encrypt (the manager stopped, or never had
    /// the keys, after the call chose encryption) sends nothing and reports
    /// `NotEncrypted`: never the plain text. A listener at the client's
    /// address that never answers must see no connection, also one whose
    /// result the task would ignore.
    #[test]
    fn a_task_that_cannot_encrypt_sends_nothing() {
        use crate::account::actor::tests::{app, bare_actor, next_done};
        use rustket_core::e2e::{E2eConfig, E2eSettings};
        let (_rk, app, _listener) = app();
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        server.set_nonblocking(true).unwrap();
        let url = format!("http://127.0.0.1:{}", server.local_addr().unwrap().port());
        let (mut actor, _cmd_tx) = bare_actor(&app, rustket_core::ServerId("s1".into()), &url);
        let _rt = runtime::runtime().unwrap().enter();
        let tls = rocketchat::TlsConfig::new().build().unwrap();
        let rest = RestClient::new(ServerUrl::parse(&url).unwrap(), &tls).unwrap();
        let mgr = E2eManager::new(
            rest.clone(),
            Arc::new(rustket_core::secrets::MemoryStore::new()),
            &actor.sid,
            "u1",
            E2eSettings {
                enabled: true,
                ..Default::default()
            },
            E2eConfig::default(),
        );
        mgr.stop();
        let m = actor
            .ws
            .new_local_message("r1", "never in plain", None, false);
        spawn_send(
            &mut actor,
            rest,
            &m,
            SendHow::Encrypt(mgr),
            false,
            None,
            None,
        );
        let Done::Room(RoomDone::Sent { id, result, .. }) = next_done(&mut actor) else {
            panic!("not a send's result");
        };
        assert_eq!(id, m.id);
        assert!(matches!(*result, Err(SendError::NotEncrypted)));
        // A window in which no connection must come.
        let until = Instant::now() + std::time::Duration::from_millis(300);
        while Instant::now() < until {
            match server.accept() {
                Ok(_) => panic!("the task connected to the server"),
                Err(e) => assert_eq!(e.kind(), std::io::ErrorKind::WouldBlock),
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    /// A first send whose keys went away before it could encrypt waits as one
    /// that the queue sent does; when it cannot be sent too often, it is the
    /// person's. Seen red with only the queue's own waiting.
    #[test]
    fn a_first_send_that_cannot_encrypt_waits() {
        use crate::account::actor::tests::{app, bare_actor};
        let (_rk, app, listener) = app();
        let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let (mut actor, _cmd_tx) = bare_actor(&app, rustket_core::ServerId("s1".into()), &url);
        let m = actor.ws.new_local_message("r1", "text", None, false);
        actor.ws.add_pending(m.clone());
        let waiting = |actor: &Actor| actor.ws.outbox_item(&m.id).unwrap().is_waiting();
        for n in 0..rustket_core::send_queue::MAX_SEND_TRIES {
            sent(&mut actor, "r1", &m.id, Err(SendError::NotEncrypted));
            assert!(waiting(&actor), "failure {n}");
            assert!(!may_have_arrived(&actor.rooms, &m.id));
            let due = actor.rooms.sends.queue.due(&m.id);
            assert!(due > Some(sends::now_ms(&actor)), "not at once");
        }
        sent(&mut actor, "r1", &m.id, Err(SendError::NotEncrypted));
        assert!(!waiting(&actor));
    }

    /// What is known of a pending message over its attempts: a text that
    /// cannot be encrypted any more leaves an earlier uncertain attempt open,
    /// and nothing is kept once the message is settled.
    #[test]
    fn an_unsure_message_stays_unsure_until_it_is_settled() {
        use crate::account::actor::tests::{app, bare_actor};
        let (_rk, app, listener) = app();
        let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let (mut actor, _cmd_tx) = bare_actor(&app, rustket_core::ServerId("s1".into()), &url);
        let refused = || rocketchat::Error::from_response(400, None, br#"{"success":false}"#);
        let maybe = |actor: &Actor, id: &str| may_have_arrived(&actor.rooms, id);
        let new = |actor: &mut Actor| {
            let m = actor.ws.new_local_message("r1", "text", None, false);
            actor.ws.add_pending(m.clone());
            m
        };
        let m = new(&mut actor);
        let id = m.id.clone();
        sent(&mut actor, "r1", &id, Err(SendError::NotEncrypted));
        assert!(!maybe(&actor, &id));
        let lost = || SendError::Server(rocketchat::Error::Timeout("send"));
        sent(&mut actor, "r1", &id, Err(lost()));
        assert!(maybe(&actor, &id));
        sent(&mut actor, "r1", &id, Err(SendError::NotEncrypted));
        assert!(maybe(&actor, &id));
        sent(&mut actor, "r1", &id, Err(SendError::Server(refused())));
        assert!(maybe(&actor, &id));
        // On its way again: the error goes, the mark does not.
        actor.ws.mark_pending_sending("r1", None, &id);
        set_failed(&mut actor, "r1", &id, None);
        prune_failed(&mut actor);
        assert!(maybe(&actor, &id));
        sent(&mut actor, "r1", &id, Err(SendError::NotStored(refused())));
        assert!(!maybe(&actor, &id));
        assert!(actor.rooms.sends.queue.unconfirmed.is_empty());

        // Settled by its copy, by a copy that came another way, discarded.
        sent(&mut actor, "r1", &id, Err(lost()));
        sent(&mut actor, "r1", &id, Ok(m));
        assert!(actor.rooms.sends.queue.unconfirmed.is_empty() && actor.rooms.failed.is_empty());
        let m = new(&mut actor);
        sent(&mut actor, "r1", &m.id, Err(lost()));
        actor.ws.apply_message(m.clone());
        prune_failed(&mut actor);
        assert!(actor.rooms.sends.queue.unconfirmed.is_empty() && actor.rooms.failed.is_empty());
        let m = new(&mut actor);
        sent(&mut actor, "r1", &m.id, Err(lost()));
        discard(&mut actor, "r1", &m.id);
        assert!(actor.rooms.sends.queue.unconfirmed.is_empty() && actor.rooms.failed.is_empty());
        // An answer after the discard marks nothing.
        sent(&mut actor, "r1", &m.id, Err(lost()));
        assert!(actor.rooms.sends.queue.unconfirmed.is_empty() && actor.rooms.failed.is_empty());
    }

    /// The answer that a message was deleted since says that it had arrived,
    /// also once its room went: it is not named any more.
    #[test]
    fn a_deleted_message_of_a_gone_room_is_settled() {
        use crate::account::actor::tests::{app, bare_actor};
        let (_rk, app, _listener) = app();
        let sid = rustket_core::ServerId("s1".into());
        let (mut actor, _cmd_tx) = bare_actor(&app, sid, "http://127.0.0.1:1");
        let mut gone = || {
            let m = actor.ws.new_local_message("r1", "text", None, false);
            actor.ws.add_pending(m.clone());
            actor.ws.drop_unsent_of_unknown_rooms();
            m
        };
        let (a, b, c) = (gone(), gone(), gone());
        let hidden = Message {
            hidden: Some(true),
            ..a.clone()
        };
        sent(&mut actor, "r1", &a.id, Ok(hidden));
        sent(&mut actor, "r1", &b.id, Err(SendError::Deleted));
        let left = actor.ws.gone_unsent().iter().map(|g| &g.id);
        assert!(left.eq([&c.id]));
    }

    #[test]
    fn asset_types_are_bounded() {
        assert_eq!(asset_type("image/png").as_deref(), Some("image/png"));
        assert_eq!(
            asset_type(" Text/Plain; charset=utf-8").as_deref(),
            Some("text/plain")
        );
        assert_eq!(asset_type(&format!("image/{}", "p".repeat(200))), None);
        assert_eq!(asset_type(&"x".repeat(1 << 20)), None);
        assert_eq!(asset_type("not a type"), None);
    }

    /// A handle the running actor never opened (as one of an actor that
    /// stopped and was restarted) answers `UnknownRoom`; while the account
    /// is stopped, `AccountStopped`. Only a unit test can make the actor
    /// panic (`Cmd::Panic`).
    #[test]
    fn stale_handle_after_restart_is_unknown_room() {
        let base = crate::test_dirs::base("rooms");
        let dir = |n: &str| base.join(n).to_string_lossy().into_owned();
        let rk = Rustket::with_memory_secrets(HostDirs {
            config_dir: dir("config"),
            data_dir: dir("data"),
            cache_dir: dir("cache"),
        })
        .unwrap();
        let app = rk.shared.clone();
        runtime::runtime()
            .unwrap()
            .block_on(app.config.load())
            .unwrap();
        // Accepts connections and never answers.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let sid = app
            .config
            .edit(|c| c.add_server(rustket_core::config::ServerEntry::new(url, "Chat")))
            .unwrap();
        let account = app
            .spawn_account(
                sid,
                StartMode::SignedOut {
                    meta: rustket_core::login::LoginMeta::default(),
                    version: None,
                },
            )
            .unwrap();
        let stale = || {
            Arc::new(Room::new(
                "r1".into(),
                account.shared.clone(),
                RoomShared::new(account.shared.notify.clone(), Arc::new(Quiet)),
            ))
        };
        let older = |room: &Arc<Room>| {
            let room = room.clone();
            block_on(async move { room.load_older().await })
        };
        let room = stale();
        assert_eq!(older(&room), Err(FfiError::UnknownRoom));

        account.send(Cmd::Panic).unwrap();
        wait(|| account.shared.is_stopped());
        assert_eq!(older(&room), Err(FfiError::AccountStopped));
        account.reconnect();
        wait(|| !account.shared.is_stopped());
        for room in [room, stale()] {
            assert_eq!(older(&room), Err(FfiError::UnknownRoom));
            let r = room.clone();
            assert_eq!(
                block_on(async move { r.send("hi".into(), Default::default()).await }),
                Err(FfiError::UnknownRoom)
            );
            let r = room.clone();
            assert_eq!(
                block_on(async move { r.mark_read(true).await }),
                Err(FfiError::UnknownRoom)
            );
            let r = room.clone();
            assert_eq!(
                block_on(async move { r.retry_send("m".into(), false).await }),
                Err(FfiError::UnknownRoom)
            );
            room.set_visible(true);
            room.discard("m".into());
            room.detach();
            assert_eq!(older(&room), Err(FfiError::UnknownRoom));
        }
        drop(listener);
    }

    /// A failed pending message whose text is a command (whatever made it:
    /// `send` refuses one) is not posted by a retry. Seen to catch: the
    /// retry's command check removed (review B's mutation M2).
    #[test]
    fn a_retry_never_posts_a_command() {
        use crate::account::actor::tests::{app, bare_actor};
        use crate::dto::account::AccountPhase;

        let (_rk, app, listener) = app();
        let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let (mut actor, _cmd_tx) = bare_actor(&app, rustket_core::ServerId("s1".into()), &url);
        actor.credentials = Some(rocketchat::Credentials::new("u1", "token-1"));
        actor.phase = AccountPhase::SignedIn;
        let _rt = runtime::runtime().unwrap().enter();
        actor.ws.open_room("r1");
        actor.rooms.handles.insert(7, HandleOf::Room("r1".into()));
        let m = actor.ws.new_local_message("r1", "  /leave", None, false);
        let id = m.id.clone();
        actor.ws.add_pending(m);
        actor
            .ws
            .mark_pending_failed("r1", None, &id, "sending failed");
        assert_eq!(
            retry(&mut actor, 7, &id, false),
            Err(FfiError::Refused {
                refusal: Refusal::CommandNotSent
            })
        );
        drop(listener);
    }

    /// The full load (which has no room syncs) ends the catch-up of every
    /// open room that started before it, not one that started after it.
    /// Seen to catch: no `before_sync`/`sync_filled` around the full load
    /// (an open room waits through row (a) until the next delta, which may
    /// never come before the user leaves).
    #[test]
    fn full_load_ends_the_catch_up_of_an_open_room() {
        use crate::account::actor::tests::{app, bare_actor};
        use crate::account::session::{self, SessionDone};
        use crate::dto::account::AccountPhase;

        let (_rk, app, listener) = app();
        let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let (mut actor, _cmd_tx) = bare_actor(&app, rustket_core::ServerId("s1".into()), &url);
        actor.credentials = Some(rocketchat::Credentials::new("u1", "token-1"));
        actor.phase = AccountPhase::SignedIn;
        let _rt = runtime::runtime().unwrap().enter();
        for rid in ["r1", "r2"] {
            actor.rooms.rooms.insert(rid.into(), OpenRoom::default());
        }
        start_catch_up(&mut actor);
        let started = sync_started(&mut actor);
        let load = |actor: &mut Actor, started| {
            let generation = actor.session.generation;
            session::done(
                actor,
                SessionDone::InitialLoaded {
                    generation,
                    link: 0,
                    started,
                    result: Box::new(Ok(rustket_core::sync::InitialData::default())),
                },
            );
        };
        load(&mut actor, started);
        let flags = |actor: &Actor| {
            actor
                .rooms
                .rooms
                .values()
                .map(|r| r.read.catching_up.is_some())
                .collect::<Vec<_>>()
        };
        assert_eq!(flags(&actor), [false, false]);
        assert!(actor.rooms.catching_up.is_none());
        // A catch-up that started after the load began outlives it.
        let started = sync_started(&mut actor);
        start_catch_up(&mut actor);
        load(&mut actor, started);
        assert_eq!(flags(&actor), [true, true]);
        assert!(actor.rooms.catching_up.is_some());
        drop(listener);
    }

    /// A sync that was applied (here the full load) is an occasion to ask a
    /// failed question again: it clears `Question::failed` of every open
    /// room. Seen to catch: `failed` kept at a sync (only a new viewing
    /// clears it; no facade test separates the two, as a reconnect makes
    /// both).
    #[test]
    fn applied_sync_clears_a_failed_question() {
        use crate::account::actor::tests::{app, bare_actor};
        use crate::account::session::{self, SessionDone};
        use crate::dto::account::AccountPhase;

        let (_rk, app, listener) = app();
        let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let (mut actor, _cmd_tx) = bare_actor(&app, rustket_core::ServerId("s1".into()), &url);
        actor.credentials = Some(rocketchat::Credentials::new("u1", "token-1"));
        actor.phase = AccountPhase::SignedIn;
        let _rt = runtime::runtime().unwrap().enter();
        for rid in ["r1", "r2"] {
            let mut room = OpenRoom::default();
            room.read.question.failed = Some(reading::UnreadState::default());
            actor.rooms.rooms.insert(rid.into(), room);
        }
        let started = sync_started(&mut actor);
        let generation = actor.session.generation;
        session::done(
            &mut actor,
            SessionDone::InitialLoaded {
                generation,
                link: 0,
                started,
                result: Box::new(Ok(rustket_core::sync::InitialData::default())),
            },
        );
        assert!(
            actor
                .rooms
                .rooms
                .values()
                .all(|r| r.read.question.failed.is_none())
        );
        drop(listener);
    }

    /// A `GraceOver` of an earlier period, or of another workspace, ends
    /// nothing; the current one does. Seen to catch: the timer's number or
    /// the epoch not checked.
    #[test]
    fn stale_grace_over_is_ignored() {
        use crate::account::actor::tests::{app, bare_actor};

        let (_rk, app, listener) = app();
        let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let (mut actor, _cmd_tx) = bare_actor(&app, rustket_core::ServerId("s1".into()), &url);
        let rt = runtime::runtime().unwrap();
        let _g = rt.enter();
        let timer = rt.spawn(std::future::pending::<()>()).abort_handle();
        let mut room = OpenRoom::default();
        room.read.question.waiting = Some(Grace {
            state: reading::UnreadState::default(),
            since: Instant::now(),
            seq: 2,
            over: false,
            timer,
        });
        actor.rooms.rooms.insert("r1".into(), room);
        let epoch = actor.epoch;
        let over = |a: &Actor| {
            a.rooms.rooms["r1"]
                .read
                .question
                .waiting
                .as_ref()
                .unwrap()
                .over
        };
        let rid = || "r1".to_string();
        done(
            &mut actor,
            RoomDone::GraceOver {
                epoch,
                rid: rid(),
                seq: 1,
            },
        );
        assert!(!over(&actor), "an earlier period's timer ended this one");
        done(
            &mut actor,
            RoomDone::GraceOver {
                epoch: epoch + 1,
                rid: rid(),
                seq: 2,
            },
        );
        assert!(!over(&actor), "another workspace's timer ended it");
        done(
            &mut actor,
            RoomDone::GraceOver {
                epoch,
                rid: rid(),
                seq: 2,
            },
        );
        assert!(over(&actor));
        drop(listener);
    }

    /// While room `r1` shows saved rows (a live
    /// account that is not connected, so not the offline cache), a report of
    /// a shown row records nothing and the room is not readable; once the
    /// first page replaced them, it is and a report counts. Seen to catch:
    /// either guard removed, or keyed on `from_cache()`; the viewing not
    /// grown when the page came.
    #[test]
    fn reports_of_saved_rows_change_nothing() {
        use crate::account::actor::tests::{app, next_done};
        use crate::account::cache;
        use crate::account::cache::tests::{live_actor, message, save_rows};

        let (_rk, app, _listener) = app();
        let mut actor = live_actor(&app, "seen-saved");
        save_rows(&actor, &["m1", "m2"]);
        let shared = RoomShared::new(actor.shared.notify_handle(), Arc::new(Quiet));
        {
            let _rt = runtime::runtime().unwrap().enter();
            assert_eq!(open(&mut actor, "r1".into(), 1, shared), Ok(()));
            cache::pass(&mut actor);
        }
        let Done::Cache(seed) = next_done(&mut actor) else {
            panic!("not the seed");
        };
        cache::done(&mut actor, seed);
        assert!(!actor.ws.from_cache());
        assert!(saved_rows(&actor, "r1"));
        let seen = |a: &Actor| format!("{:?}", a.rooms.rooms["r1"].read.seen);
        let _rt = runtime::runtime().unwrap().enter();
        set_visible(&mut actor, 1, true);
        let before = seen(&actor);
        let viewing = |a: &Actor| a.rooms.rooms["r1"].read.viewing;
        let saved = viewing(&actor);
        message_shown(&mut actor, 1, "m2", saved);
        assert_eq!(seen(&actor), before, "a saved row was recorded as seen");
        assert!(!readable(&actor, "r1"), "readable while saved rows show");

        // The first page replaces them.
        let cursor = actor.ws.begin_load_older("r1").unwrap();
        actor
            .ws
            .finish_load_older("r1", cursor, Ok(vec![message("m1"), message("m2")]));
        assert!(!saved_rows(&actor, "r1"));
        assert!(readable(&actor, "r1"));
        // Laid out from the saved rows, handled after the page: nothing.
        message_shown(&mut actor, 1, "m2", saved);
        assert_eq!(seen(&actor), before, "a report of the saved layout counted");
        assert!(viewing(&actor) > saved);
        let now = viewing(&actor);
        message_shown(&mut actor, 1, "m2", now);
        assert_ne!(seen(&actor), before, "a report after the page was ignored");
    }

    /// An older page that also brings a message of the oldest row's millisecond
    /// puts it between that row and the next one: a new viewing. A page of
    /// older rows alone keeps the number and what was reported. Seen to catch:
    /// `page_done` without `room_filled`.
    #[test]
    fn a_page_that_fills_in_below_the_oldest_row_starts_a_viewing() {
        use crate::account::actor::tests::app;
        use crate::account::cache::tests::{live_actor, message};

        let (_rk, app, _listener) = app();
        let mut actor = live_actor(&app, "page-same-ms");
        let shared = RoomShared::new(actor.shared.notify_handle(), Arc::new(Quiet));
        let _rt = runtime::runtime().unwrap().enter();
        assert_eq!(open(&mut actor, "r1".into(), 1, shared), Ok(()));
        let at = |id: &str, ms: i64| {
            let mut m = message(id);
            m.ts = RcDate::from_millis(ms);
            m.updated_at = m.ts;
            m
        };
        let page = |actor: &mut Actor, messages: Vec<Message>| {
            let (cursor, ticket) = actor.ws.begin_load_older_ticket("r1").unwrap();
            page_done(actor, "r1", ticket, cursor, Ok(messages));
        };
        page(&mut actor, vec![at("b", 5_000), at("d", 6_000)]);
        set_visible(&mut actor, 1, true);
        let state = |a: &Actor| {
            let read = &a.rooms.rooms["r1"].read;
            (read.viewing, format!("{:?}", read.seen))
        };
        let viewing = state(&actor).0;
        message_shown(&mut actor, 1, "b", viewing);
        message_shown(&mut actor, 1, "d", viewing);
        let reported = state(&actor);

        page(&mut actor, vec![at("z", 4_000)]);
        assert_eq!(state(&actor), reported, "older rows ended the viewing");

        page(&mut actor, vec![at("x", 3_000), at("zz", 4_000)]);
        let (now, seen) = state(&actor);
        assert!(now > viewing, "a row between two others kept the number");
        assert_ne!(seen, reported.1, "the range covers a row filled in");
    }

    /// Room `r1` of [`ReadRoom`] as a test looks at it after a batch.
    #[derive(Debug, PartialEq)]
    struct Looks {
        reading: dto::RoomReading,
        first: Option<String>,
        marks: u64,
        new_viewing: bool,
    }

    /// Room `r1` on screen under rule B: `ls` 2500, the messages `m1` to
    /// `m4` of someone else at 1000 to 4000, all reported, and the mark they
    /// brought in flight. Its change (`ls` 4500) did not come yet.
    struct ReadRoom {
        actor: Actor,
        viewing: u64,
        /// Marks sent, and the number of the last one.
        marks: u64,
        read: Option<u64>,
        updated: i64,
        _listener: std::net::TcpListener,
        _rk: Arc<Rustket>,
    }

    impl ReadRoom {
        fn new(name: &str) -> Self {
            use crate::account::actor::tests::app;
            use crate::account::cache::tests::live_actor;

            let (rk, app, listener) = app();
            let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
            // Its requests go unanswered: the test answers the marks.
            let tls = rocketchat::TlsConfig::new().build().unwrap();
            let mut actor = live_actor(&app, name);
            let shared = RoomShared::new(actor.shared.notify_handle(), Arc::new(Quiet));
            assert_eq!(open(&mut actor, "r1".into(), 1, shared), Ok(()));
            let mut r = Self {
                actor,
                viewing: 0,
                marks: 0,
                read: None,
                updated: 10_000,
                _listener: listener,
                _rk: rk,
            };
            r.change(2_500, 0, true);
            let page = (1..=4).map(|i| Self::message(&format!("m{i}"), i * 1_000));
            let (cursor, ticket) = r.actor.ws.begin_load_older_ticket("r1").unwrap();
            page_done(&mut r.actor, "r1", ticket, cursor, Ok(page.collect()));
            r.actor.rest = Some(RestClient::new(ServerUrl::parse(&url).unwrap(), &tls).unwrap());
            r.actor.ws.apply_connection(ConnectionState::Connected);
            set_visible(&mut r.actor, 1, true);
            r.batch();
            r.report(&["m1", "m2", "m3", "m4"]);
            assert_eq!(r.batch().marks, 1);
            assert_eq!(r.actor.rooms.rooms["r1"].read.ls_due, Some(4_000));
            r
        }

        fn message(id: &str, ms: i64) -> Message {
            let mut m = crate::account::cache::tests::message(id);
            m.u.id = "u2".into();
            m.ts = RcDate::from_millis(ms);
            m.updated_at = m.ts;
            m
        }

        /// A change of the subscription, applied in the batch that runs.
        fn change(&mut self, ls: i64, unread: i64, alert: bool) {
            self.updated += 1;
            let mut sub = self.actor.ws.subscription("r1").unwrap().clone();
            sub.ls = RcDate::from_millis(ls);
            sub.unread = unread.try_into().unwrap();
            sub.alert = alert;
            sub.updated_at = RcDate::from_millis(self.updated);
            let change = rustket_core::workspace::Change::Updated;
            self.actor.ws.apply_subscription(change, sub);
        }

        fn report(&mut self, ids: &[&str]) {
            for id in ids {
                message_shown(&mut self.actor, 1, id, self.viewing);
            }
        }

        fn answer(&mut self, ok: bool) {
            let result = if ok {
                Ok(())
            } else {
                Err(rocketchat::Error::Timeout("the test"))
            };
            marked_read(&mut self.actor, "r1", self.read.unwrap(), result);
        }

        /// The server answers row (e)'s question about the current state.
        fn answer_question(&mut self, updated: Vec<Message>) {
            let state = reading::unread_state(&self.actor.ws, "r1").unwrap();
            let room = self.actor.rooms.rooms.get_mut("r1").unwrap();
            room.read.question.asking = Some((99, state));
            let rs = RoomSync {
                rid: "r1".into(),
                updated,
                ..RoomSync::default()
            };
            answered(&mut self.actor, "r1", 99, Ok(rs));
        }

        /// The batch ends and is published.
        fn batch(&mut self) -> Looks {
            self.actor.after_batch();
            let room = &self.actor.rooms.rooms["r1"];
            let read = room.read.in_flight;
            if read.is_some() && read != self.read {
                self.read = read;
                self.marks += 1;
            }
            let before = std::mem::replace(&mut self.viewing, room.read.viewing);
            let (reading, first) = reading_of(&self.actor, "r1", room);
            Looks {
                reading,
                first,
                marks: self.marks,
                new_viewing: self.viewing > before,
            }
        }
    }

    fn waits_for(id: &str, marks: u64, new_viewing: bool) -> Looks {
        Looks {
            reading: dto::RoomReading::FirstUnread,
            first: Some(id.into()),
            marks,
            new_viewing,
        }
    }

    fn settled(marks: u64) -> Looks {
        Looks {
            reading: dto::RoomReading::NotWaiting,
            first: None,
            marks,
            new_viewing: false,
        }
    }

    /// The change of a mark sent from here comes in one batch with the
    /// "mark unread" made elsewhere after it, or never: the room waits for
    /// the row it was marked from, also when a message comes, whether the
    /// mark was answered before, after or failed. Seen to catch:
    /// `follow_first` comparing with the last seen time it followed alone
    /// (the server asked, a mark with the message), and without
    /// `Seen::unseen`.
    #[test]
    fn a_mark_unread_that_hides_the_own_marks_change_waits_for_its_row() {
        let _rt = runtime::runtime().unwrap().enter();
        // From above the last seen time known here, also from the first
        // unread counted as seen, and from below it.
        for (ls, first) in [(3_999, "m4"), (2_999, "m3"), (1_999, "m2")] {
            for merged in [true, false] {
                for answered in ["before", "after", "failed"] {
                    let case = format!("from {first}, merged {merged}, answered {answered}");
                    let mut r = ReadRoom::new("unread-over-own");
                    if answered == "before" {
                        r.answer(true);
                        r.batch();
                    }
                    if merged {
                        r.change(4_500, 0, false);
                    }
                    r.change(ls, 1, true);
                    assert_eq!(r.batch(), waits_for(first, 1, true), "{case}");
                    if answered != "before" {
                        r.answer(answered == "after");
                        assert_eq!(r.batch(), waits_for(first, 1, false), "{case}");
                    }
                    r.actor.ws.apply_message(ReadRoom::message("m5", 5_000));
                    r.change(ls, 2, true);
                    assert_eq!(r.batch(), waits_for(first, 1, false), "{case}");
                    r.report(&["m5"]);
                    assert_eq!(r.batch(), waits_for(first, 1, false), "{case}");
                    r.report(&[first]);
                    assert_eq!(r.batch().marks, 2, "{case}");
                }
            }
        }
    }

    /// As above while a second mark is in flight that then fails: what the
    /// first one covered does not come back. Seen to catch: `undo` keeping
    /// the `ls_due` of the earlier mark.
    #[test]
    fn a_failed_mark_does_not_bring_back_what_an_earlier_one_covered() {
        let _rt = runtime::runtime().unwrap().enter();
        let mut r = ReadRoom::new("unread-over-two");
        r.answer(true);
        r.batch();
        r.actor.ws.apply_message(ReadRoom::message("m5", 5_000));
        r.batch();
        r.report(&["m5"]);
        assert_eq!(r.batch().marks, 2);
        r.change(2_999, 1, true);
        assert_eq!(r.batch(), waits_for("m3", 2, true));
        r.answer(false);
        assert_eq!(r.batch(), waits_for("m3", 2, false));
        r.report(&["m4", "m5"]);
        assert_eq!(r.batch(), waits_for("m3", 2, false));
        r.report(&["m3"]);
        assert_eq!(r.batch().marks, 3);
    }

    /// A mark that failed (as one that has to wait) stands for what was there
    /// when the first unread was seen, and for nothing else: not for a later
    /// message, wherever its time lies, also with the newest one it stood for
    /// deleted; the report of any handle counts for it. A "mark unread" made
    /// elsewhere above the last seen time known here ends it, and so does a
    /// read there. Seen to catch: what counts as seen kept as the newest time
    /// (the late message), and `ReadState::marked_unread` without
    /// `Seen::counts_after`.
    #[test]
    fn a_failed_mark_stands_for_what_was_there_when_it_was_seen() {
        let _rt = runtime::runtime().unwrap().enter();
        let failed = |name: &str| {
            let mut r = ReadRoom::new(name);
            r.answer(false);
            assert_eq!(r.batch(), settled(1));
            r
        };

        let mut r = failed("failed-late");
        r.actor.ws.apply_message(ReadRoom::message("late", 3_500));
        assert_eq!(r.batch(), waits_for("late", 1, true));
        r.report(&["m4"]);
        assert_eq!(r.batch(), waits_for("late", 1, false));
        r.report(&["late"]);
        assert_eq!(r.batch().marks, 2);

        // A message and the report of the rows before it in one batch: it was
        // not published yet.
        let mut r = ReadRoom::new("failed-same-batch");
        r.answer(false);
        r.actor
            .rooms
            .rooms
            .get_mut("r1")
            .unwrap()
            .read
            .seen
            .unseen();
        r.actor.ws.apply_message(ReadRoom::message("m5", 5_000));
        r.report(&["m3"]);
        assert_eq!(r.batch(), waits_for("m5", 1, true));

        let mut r = failed("failed-deleted");
        r.actor.ws.apply_message_deleted("r1", "m4");
        r.actor.ws.apply_message(ReadRoom::message("m5", 5_000));
        assert_eq!(r.batch(), waits_for("m5", 1, true));
        let shared = RoomShared::new(r.actor.shared.notify_handle(), Arc::new(Quiet));
        assert_eq!(open(&mut r.actor, "r1".into(), 2, shared), Ok(()));
        set_visible(&mut r.actor, 2, true);
        assert_eq!(r.batch(), waits_for("m5", 1, true));
        message_shown(&mut r.actor, 2, "m5", r.viewing);
        assert_eq!(r.batch().marks, 2);

        let mut r = failed("failed-unread");
        r.change(2_999, 1, true);
        assert_eq!(r.batch(), waits_for("m3", 1, true));

        let mut r = failed("failed-read");
        r.change(6_000, 0, false);
        assert_eq!(r.batch(), settled(1));
        // Nothing is kept of what the server knows to be read.
        assert!(!r.actor.rooms.rooms["r1"].read.seen.counts_after(i64::MIN));
        r.change(3_999, 1, true);
        assert_eq!(r.batch(), waits_for("m4", 1, true));
    }

    /// The number of unread messages rises before the message comes: a failed
    /// mark waits for it, and one read elsewhere meanwhile does not hide the
    /// next. While the room catches up nothing waits for the user once all was
    /// seen, until a message is announced. Seen to catch: `judge` and
    /// `reading_of` without [`SeenCount`].
    #[test]
    fn a_failed_mark_waits_for_a_message_that_was_counted() {
        let _rt = runtime::runtime().unwrap().enter();
        let asks = |marks| Looks {
            reading: dto::RoomReading::AskingServer,
            ..settled(marks)
        };
        let mut r = ReadRoom::new("announced");
        r.change(2_500, 2, true);
        r.batch();
        r.answer(false);
        assert_eq!(r.batch().reading, dto::RoomReading::AskingServer);
        r.answer_question(Vec::new());
        assert_eq!(r.batch(), settled(2));
        r.answer(false);
        r.batch();
        r.actor.ws.apply_message(ReadRoom::message("m5", 5_000));
        assert_eq!(r.batch(), waits_for("m5", 2, true));
        r.report(&["m5"]);
        assert_eq!(r.batch().marks, 3);
        r.answer(false);
        assert_eq!(r.batch(), settled(3));
        r.change(2_500, 3, true);
        assert_eq!(r.batch(), asks(3));
        r.answer_question(vec![ReadRoom::message("m6", 6_000)]);
        assert_eq!(r.batch(), waits_for("m6", 3, true));

        let mut r = ReadRoom::new("announced-cut");
        r.answer(false);
        assert_eq!(r.batch(), settled(1));
        start_catch_up(&mut r.actor);
        assert_eq!(r.batch().reading, dto::RoomReading::NotWaiting);
        r.change(2_500, 1, true);
        assert_eq!(r.batch().reading, dto::RoomReading::CatchingUp);
    }

    /// More than a page is unread and the loaded page was seen: the room hidden
    /// and shown again keeps its divider above the page, as older unread
    /// messages stand above it. Seen to catch: `move_divider` going below what
    /// was seen while older messages may be missing.
    #[test]
    fn a_room_with_older_unread_messages_keeps_its_divider() {
        let _rt = runtime::runtime().unwrap().enter();
        let mut r = ReadRoom::new("older-unread");
        close_handle(&mut r.actor, 1);
        r.change(100, 99, true);
        r.actor.after_batch();
        let shared = RoomShared::new(r.actor.shared.notify_handle(), Arc::new(Quiet));
        assert_eq!(open(&mut r.actor, "r1".into(), 1, shared), Ok(()));
        r.actor.after_batch();
        let ids: Vec<String> = (0..50).map(|i| format!("p{i:02}")).collect();
        let page = ids.iter().zip(10i64..);
        let page = page.map(|(id, i)| ReadRoom::message(id, i * 1_000));
        let cursor = HistoryCursor::new("r1", 50);
        r.actor
            .ws
            .finish_load_older("r1", cursor, Ok(page.collect()));
        set_visible(&mut r.actor, 1, true);
        r.batch();
        let divider = |r: &ReadRoom| {
            let t = r.actor.rooms.rooms["r1"].last.clone().unwrap();
            t.unread_divider_id.clone()
        };
        assert_eq!(divider(&r).as_deref(), Some("p00"));
        let marks = r.marks;
        r.report(&ids.iter().map(String::as_str).rev().collect::<Vec<_>>());
        assert_eq!(r.batch().reading, dto::RoomReading::OlderMessages);
        set_visible(&mut r.actor, 1, false);
        r.batch();
        set_visible(&mut r.actor, 1, true);
        assert_eq!(r.batch().marks, marks);
        assert_eq!(divider(&r).as_deref(), Some("p00"));
    }

    /// A room with a message each second, read along, whose marks fail at times
    /// and are often still on their way when the next message comes: every
    /// report marks it, unless a mark failed just then, which the next change
    /// tries again.
    #[test]
    fn a_busy_room_read_along_ends_read() {
        let _rt = runtime::runtime().unwrap().enter();
        let mut r = ReadRoom::new("busy");
        let mut ls = 2_500;
        for i in 5..25 {
            let id = format!("m{i}");
            let marks = r.marks;
            r.change(ls, 0, true);
            r.actor.ws.apply_message(ReadRoom::message(&id, i * 1_000));
            assert_eq!(r.batch(), waits_for(&id, marks, true));
            r.report(&[&id]);
            // At once, or after the answer of the one on its way.
            r.batch();
            r.answer(i % 3 > 0);
            let looks = r.batch();
            assert!(looks.marks > marks || i % 3 == 0, "{looks:?} at {id}");
            assert_eq!(looks.first, None);
            if i % 3 > 0 {
                ls = i * 1_000;
                r.change(ls, 0, false);
                r.batch();
            }
        }
        let marks = r.marks;
        r.change(ls, 0, true);
        assert_eq!(r.batch(), settled(marks + 1));
    }

    /// Another device's read that the server took before the own mark lies
    /// below it: no wait and no second mark, whether its change says read,
    /// unread by an alert, or unread by a count, and the own mark's change
    /// settles the room. Seen to catch: every last seen time below the own
    /// mark taken for a "mark unread" (a second mark with an alert).
    #[test]
    fn a_read_elsewhere_below_the_own_mark_brings_no_second_mark() {
        let _rt = runtime::runtime().unwrap().enter();
        for (unread, alert) in [(0, false), (0, true), (1, true)] {
            for answered in [true, false] {
                let case = format!("unread {unread}, alert {alert}, answered {answered}");
                let mut r = ReadRoom::new("read-below-own");
                if answered {
                    r.answer(true);
                    r.batch();
                }
                r.change(3_500, unread, alert);
                let looks = r.batch();
                assert_eq!(looks.marks, 1, "{case}");
                if unread == 0 {
                    assert!(!looks.new_viewing, "{case}");
                }
                // The rows on screen, as a host reports them.
                r.report(&["m2", "m3", "m4"]);
                assert_eq!(r.batch().marks, 1, "{case}");
                if !answered {
                    r.answer(true);
                    assert_eq!(r.batch().marks, 1, "{case}");
                }
                r.change(4_500, 0, false);
                assert_eq!(r.batch(), settled(1), "{case}");
                let read = &r.actor.rooms.rooms["r1"].read;
                assert_eq!(read.ls_due, None, "{case}");
            }
        }
    }

    /// A change that leaves the last seen time alone (a count, a favourite)
    /// says nothing about the mark sent from here: what it covered stays.
    #[test]
    fn a_change_without_a_new_last_seen_time_keeps_what_the_own_mark_covered() {
        let _rt = runtime::runtime().unwrap().enter();
        let mut r = ReadRoom::new("same-ls");
        r.answer(true);
        r.batch();
        r.change(2_500, 3, true);
        let looks = r.batch();
        assert_eq!((looks.marks, looks.new_viewing), (1, false));
        let read = &r.actor.rooms.rooms["r1"].read;
        assert_eq!(read.ls_due, Some(4_000));
        r.change(4_500, 0, false);
        assert_eq!(r.batch(), settled(1));
    }

    /// The published rows of a room exist once: its handles' slots and
    /// the actor's last snapshot share them, also for a handle opened later;
    /// an unchanged snapshot is not published again. Seen to catch: a copy
    /// per handle, and a publish of an equal snapshot.
    #[test]
    fn the_handles_of_a_room_share_the_published_rows() {
        use crate::account::actor::tests::app;
        use crate::account::cache::tests::{live_actor, message};

        let (_rk, app, _listener) = app();
        let mut actor = live_actor(&app, "rows-shared");
        let _rt = runtime::runtime().unwrap().enter();
        let handle = |actor: &mut Actor, n| {
            let shared = RoomShared::new(actor.shared.notify_handle(), Arc::new(Quiet));
            assert_eq!(open(actor, "r1".into(), n, shared.clone()), Ok(()));
            publish(actor);
            shared
        };
        let first = handle(&mut actor, 1);
        let second = handle(&mut actor, 2);
        let cursor = actor.ws.begin_load_older("r1").unwrap();
        actor
            .ws
            .finish_load_older("r1", cursor, Ok(vec![message("m1"), message("m2")]));
        publish(&mut actor);
        let third = handle(&mut actor, 3);
        let shared = |actor: &Actor| {
            let last = actor.rooms.rooms["r1"].last.clone().unwrap();
            for h in [&first, &second, &third] {
                assert!(Arc::ptr_eq(&last, &h.timeline.get().unwrap()), "a copy");
            }
            last
        };
        let last = shared(&actor);
        assert_eq!(last.rows.len(), 2);

        // Made again under a new key, equal: not published.
        actor.rooms.rooms.get_mut("r1").unwrap().room_rev += 1;
        publish(&mut actor);
        assert!(Arc::ptr_eq(&last, &shared(&actor)), "published unchanged");
    }

    /// A memory of encrypted rooms that is read late ends the question in a
    /// room that is open, though nothing else changes there. Seen red without
    /// the new `rev` in `kept::done`: the room asked until something else came.
    #[test]
    fn an_open_room_hears_of_a_memory_read_late() {
        use crate::SendAvailability::{Allowed, AskUnencrypted};
        use crate::account::actor::tests::{app, next_done};
        use crate::account::cache::tests::{end_batch, live_actor};
        use crate::account::kept;

        let (_rk, app, _listener) = app();
        let mut actor = live_actor(&app, "kept-late");
        actor.ws.restore_encryption_memory("u1", None);
        let room = RoomShared::new(actor.shared.notify_handle(), Arc::new(Quiet));
        {
            let _rt = runtime::runtime().unwrap().enter();
            assert_eq!(open(&mut actor, "r1".into(), 1, room.clone()), Ok(()));
        }
        // Its end begins the read.
        end_batch(&mut actor);
        let send = || room.timeline.get().unwrap().header.send;
        assert!(matches!(send(), AskUnencrypted { .. }), "{:?}", send());
        let read = loop {
            if let Done::Kept(d) = next_done(&mut actor) {
                break d;
            }
        };
        kept::done(&mut actor, read);
        end_batch(&mut actor);
        assert_eq!(send(), Allowed);
    }

    #[test]
    fn asset_url_strips_credentials_and_refuses_other_routes() {
        let server = ServerUrl::parse("https://chat.example.com/sub").unwrap();
        assert_eq!(
            asset_url(
                &server,
                "https://chat.example.com/sub/file-upload/f1/a.png?rc_uid=u&rc_token=t&download"
            )
            .unwrap(),
            "https://chat.example.com/sub/file-upload/f1/a.png?download="
        );
        assert_eq!(
            asset_url(
                &server,
                "https://chat.example.com/sub/avatar/bob?rc_rid=r&rc_room_type=d"
            )
            .unwrap(),
            "https://chat.example.com/sub/avatar/bob"
        );
        assert_eq!(
            asset_url(&server, "https://chat.example.com/sub/avatar/bob?etag=1").unwrap(),
            "https://chat.example.com/sub/avatar/bob?etag=1"
        );
        for bad in [
            "https://chat.example.com/sub/api/v1/logout",
            "https://other.example.com/sub/avatar/bob",
            "https://u:p@chat.example.com/sub/avatar/bob",
            "/sub/avatar/bob",
            "not a url",
        ] {
            let e = asset_url(&server, bad).unwrap_err();
            assert!(matches!(e, FfiError::InvalidArgument { .. }), "{bad}");
            assert!(!e.to_string().contains("example"), "{e}");
        }
    }
}
