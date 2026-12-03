//! The timeline of an open room: a whole snapshot (header, message rows,
//! pagination, unread divider, typing line) built from the workspace by
//! [`snapshot`], and the values the `Room` object passes besides it.

use std::cell::Cell;
use std::collections::HashMap;
use std::fmt;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::Instant;

use rocketchat::ServerUrl;
use rocketchat::models::Message;
use rustket_core::Workspace;
use rustket_core::e2e::outgoing::{self, Mode};
use rustket_core::emoji::ResolvedEmoji;
use rustket_core::permissions::{self, PostBlock};
use rustket_core::room_list::{self as core_list, Avatar};
use rustket_core::system_text::{self, Arg};
use rustket_core::timeline::{DeliveryState, Timeline, TimelineItem};
use rustket_core::typing::TypingLabel;
use rustket_core::workspace::RoomEntry;

use super::account::PresenceStatus;
use super::attachment::{self, Attachment, AttachmentContext};
use super::rich::{MAX_TEXT_WEIGHT, MAX_URL_LEN, RichContext, RichText, rich_text_charged};
use super::room_list::{AVATAR_PX, RoomKind, avatar_url};
use super::text::{
    LocalizedText, MAX_ID_LEN, MAX_LABEL, MAX_LINE, TextValue, cut_at, label, sanitize_bidi,
};
use crate::error::{ErrorInfo, ErrorKind};

/// Everything an open room shows, published whole on every change.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TimelineSnapshot {
    pub rid: String,
    /// Changes when the timeline is replaced (reloaded from scratch, or the
    /// room was closed and opened again): drop scroll anchors and per-row
    /// state then. The core's `(timeline id, resets)` pair folded into one
    /// number: `id << 32` plus `resets`.
    pub epoch: u64,
    /// The timeline's change counter within one epoch. The header, the typing
    /// line and names may change without it: compare rows by `revision`.
    pub version: u64,
    pub header: RoomHeader,
    /// Oldest first. `id` is stable for the life of a message, from pending
    /// to sent.
    pub rows: Vec<MessageRow>,
    /// Older messages exist on the server: offer `Room.load_older` at the top.
    pub has_more_before: bool,
    /// An older page is being loaded.
    pub loading_before: bool,
    /// The room's first page of history is in (this epoch). Until then the
    /// rows are what arrived meanwhile (a live message, the user's own
    /// send), not the room: show no unread bar while it is false and
    /// `loading_before` is true.
    pub first_page_loaded: bool,
    /// Loading the last older page failed; `Room.load_older` retries.
    pub history_error: Option<ErrorInfo>,
    /// Draw the "new messages" divider above the row with this id. It stays
    /// on the row where the user began to read while the room stays visible
    /// (after a mark it may name a row that is read now): the first unread
    /// row is `first_unread_id`.
    pub unread_divider_id: Option<String>,
    /// "alice is typing…" under the timeline; `None` when nobody is. At
    /// most three names, each on one line and at most 300 characters (a
    /// longer one ends with `…`), and a count of the others.
    pub typing: Option<LocalizedText>,
    /// What the room waits for before it is marked read by itself, as the
    /// guide's table (Rooms, Marking read) sees it now. A visible room shows
    /// an unread bar under `OlderMessages`, and under `FirstUnread` while the
    /// row of `first_unread_id` is neither on screen nor below the rows on
    /// screen (as the desktop's bar shows); none while the first page loads,
    /// `loading_before` and not `first_page_loaded` (the state is
    /// `OlderMessages` until that page is in, also when a live message or an
    /// own send already gave the room rows). `CatchingUp` (until the
    /// reconnect's resync is in) and `AskingServer` (a message's
    /// subscription change comes before the message) are short waits as a
    /// rule: a bar that is not on screen yet shows only after a moment, and a
    /// bar already on screen stays; see `Room.message_shown`.
    pub reading: RoomReading,
    /// The row the reading rule takes for the first unread message, when it
    /// is loaded and shown: the oldest shown message from someone else after
    /// the last seen time (or after what a mark sent from here covered, until
    /// the server's new last seen time arrives). `None` when the room is not
    /// unread (or unread by its threads only), has no last seen time, or no
    /// such row is loaded. Unlike `unread_divider_id`, it follows marks and
    /// new messages at once: a "jump to the first unread" scrolls here.
    pub first_unread_id: Option<String>,
}

/// What a room waits for before it is marked read by itself (rule B of the
/// guide's table, `Rustket.mark_read_on_open` off); `NotWaiting` under rule
/// A, which never waits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum RoomReading {
    /// Nothing: the room is read, or is marked as soon as it is visible (and
    /// a mark can go out: a mark that failed offline is tried again at the
    /// next change). Also a room unread only by its threads, a room whose
    /// unread state the user dismissed with `mark_read`, and a room without
    /// a last seen time.
    NotWaiting,
    /// Row (c): the first unread message (`first_unread_id`) has not been on
    /// screen in this viewing: report rows with `message_shown`.
    FirstUnread,
    /// Row (b): unread messages may be older than the loaded page: page back
    /// with `load_older`.
    OlderMessages,
    /// Row (a): the room catches up after a reconnect or a resume (at every
    /// lost connection). Short as a rule (until the resync is in): a bar not
    /// on screen yet shows only after a moment, one on screen stays
    /// (`reading`).
    CatchingUp,
    /// Row (e): no loaded row explains the unread state; the room waits for
    /// the message or asks the server (`mark_read` always works). Also a
    /// room whose unread state changed after a mark sent from here, before
    /// that mark's last seen time arrived (a "mark unread" elsewhere): it
    /// asks nothing then and waits for the next change or `mark_read`.
    /// Short as a rule (the message follows its subscription change): a bar
    /// not on screen yet shows only after a moment, one on screen stays
    /// (`reading`).
    AskingServer,
}

/// The top bar of an open room.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RoomHeader {
    /// The display name, as the room list shows it: on one line, at most
    /// 300 characters (a longer one ends with `…`).
    pub name: String,
    pub kind: RoomKind,
    /// Same-origin; needs the account's credentials (`Account.fetch_asset`).
    /// Empty when the room id is longer than 255 bytes: show the
    /// placeholder.
    pub avatar_url: String,
    /// The room topic on one line, at most 1000 characters (a longer one
    /// ends with `…`); `None` when empty.
    pub topic: Option<String>,
    /// Whether the composer may send, and why not.
    pub send: SendAvailability,
    /// Whether the user may react to messages here (a member, not muted,
    /// and in a read-only room only where reacting is allowed): whether
    /// reaction chips can be tapped.
    pub can_react: bool,
    /// Presence of the other user of a one-to-one conversation.
    pub dm_status: Option<PresenceStatus>,
}

/// Whether the user can send into the room; anything but `Allowed` disables
/// the composer and explains why.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SendAvailability {
    Allowed,
    /// An end-to-end encrypted room: this app cannot encrypt yet, and never
    /// sends plain text into one.
    EncryptionRequired,
    /// The user is not a member (desktop key `composer.join_to_post`).
    NotJoined,
    /// The room is archived (`composer.archived`).
    Archived,
    /// The user is muted in the room (`composer.muted`).
    Muted,
    /// The room is read-only for this user (`composer.read_only`).
    ReadOnly,
    /// A direct message whose partner the user blocked (`composer.you_blocked`).
    YouBlocked,
    /// A direct message whose partner blocked the user (`composer.blocked`).
    BlockedByPartner,
}

impl From<PostBlock> for SendAvailability {
    fn from(b: PostBlock) -> Self {
        match b {
            PostBlock::NotSubscribed => Self::NotJoined,
            PostBlock::Archived => Self::Archived,
            PostBlock::Muted => Self::Muted,
            PostBlock::ReadOnly => Self::ReadOnly,
            PostBlock::Blocker => Self::YouBlocked,
            PostBlock::Blocked => Self::BlockedByPartner,
        }
    }
}

/// One message of the timeline.
#[derive(Debug, Clone, PartialEq, Eq, Hash, uniffi::Record)]
pub struct MessageRow {
    /// The message id; the row's stable key (SwiftUI `ForEach`, Compose
    /// `key`). At most 255 bytes: a message with a longer id is not shown.
    pub id: String,
    /// A hash of every other field: re-render the row when it changes. Only
    /// comparable within one run of the app.
    pub revision: u64,
    /// When the message was sent (Unix milliseconds); rows are ordered by it.
    pub ts_ms: i64,
    pub author: Author,
    pub body: MessageBody,
    /// Show an "edited" mark.
    pub edited: bool,
    /// Replies in the message's thread; `None` when it starts no thread.
    pub thread_replies: Option<u64>,
    /// Pictures, files, quoted messages, cards and link previews, in the
    /// order the desktop shows them (nested ones flattened with their
    /// `depth`); none for a system, removed or undecrypted message. They
    /// weigh at most half of the row's bound without their texts: past it
    /// they are left out from the first that does not fit.
    pub attachments: Vec<Attachment>,
    /// Reactions, sorted by their key. At most 50 are listed: the signed-in
    /// user's own (up to 50), then the others in key order until there are
    /// 50.
    pub reactions: Vec<ReactionStub>,
    /// How many reactions of the message `reactions` does not list (past
    /// the 50, or with a key longer than 255 bytes); 0 for nearly every
    /// message. Show it as "+N" after the chips.
    pub more_reactions: u32,
    pub delivery: Delivery,
    /// The message exists only on this device (an ephemeral message of the
    /// server, such as a refusal or a command's answer): it is not in the
    /// room's history, so offer no actions for it.
    pub ephemeral: bool,
}

/// Who sent a message.
#[derive(Debug, Clone, PartialEq, Eq, Hash, uniffi::Record)]
pub struct Author {
    /// Open the author's profile by this id. At most 255 bytes: a message
    /// whose sender's id is longer is not shown.
    pub user_id: String,
    /// For display only: on one line, cleaned of bidi controls, at most 300
    /// characters (a longer one ends with `…`), so not an exact identifier.
    pub username: Option<String>,
    /// The name to show: an integration's alias, else the real name or the
    /// user name as configured; on one line, at most 300 characters (a
    /// longer one ends with `…`). May be empty (a sender known only by id).
    pub name: String,
    /// Same-origin; needs the account's credentials (`Account.fetch_asset`).
    /// `None`: draw initials of `name`.
    pub avatar_url: Option<String>,
    /// The signed-in user sent it.
    pub is_me: bool,
}

/// What a row shows as its content.
#[derive(Debug, Clone, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum MessageBody {
    /// Message text.
    Rich { text: RichText },
    /// A system message ("alice joined the room"): one line, drawn centred or
    /// dimmed, without the author header. Each text argument from the
    /// server (a name, a topic) is on one line and at most 1000 characters
    /// (a longer one ends with `…`).
    System { text: LocalizedText },
    /// End-to-end encrypted and not decrypted: show a placeholder.
    Encrypted,
    /// The message was deleted: show a placeholder.
    Removed,
}

/// Whether a message reached the server. Only messages sent from this device
/// are ever `Sending` or `Failed`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum Delivery {
    Sent,
    /// On its way: draw it dimmed.
    Sending,
    /// Sending failed: offer `Room.retry_send` and `Room.discard`.
    Failed {
        error: ErrorInfo,
    },
}

/// One reaction under a message.
#[derive(Debug, Clone, PartialEq, Eq, Hash, uniffi::Record)]
pub struct ReactionStub {
    /// The server's own key of the reaction (`:+1:`, `:party_parrot:`),
    /// exactly as stored: what a reaction call passes back. Aliases are
    /// separate keys (`:+1:` and `:thumbsup:` can both be there). Not for
    /// display. At most 255 bytes (a longer key is counted in
    /// `MessageRow.more_reactions`).
    pub key: String,
    /// The Unicode emoji, or the `:shortcode:` of a custom emoji of the
    /// server or of an unknown one (cleaned of bidi controls).
    pub emoji: String,
    /// A custom emoji of the server: its picture (same-origin, loaded with
    /// `Account.fetch_asset`); show `emoji` until it is loaded.
    pub image_url: Option<String>,
    /// How many users reacted with it.
    pub count: u32,
    /// The signed-in user is one of them.
    pub mine: bool,
}

/// What `Room.send` takes besides the text; later versions add fields with
/// defaults.
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct SendOptions {
    /// Ids of messages of this room to quote (a quote reply): sent messages
    /// shown in the timeline. Their permalinks go before the text.
    #[uniffi(default)]
    pub quoting: Vec<String>,
}

/// Why an open room ended (`RoomObserver.on_closed`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum RoomClosedReason {
    /// The room was deleted, or the user left or was removed.
    Gone,
    /// The account signed out.
    SignedOut,
}

/// A downloaded image or file of the server (`Account.fetch_asset`).
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct Asset {
    pub bytes: Vec<u8>,
    /// The server's `Content-Type` without its parameters, lower case, when
    /// it sent a valid one of at most 127 bytes.
    pub content_type: Option<String>,
}

/// Debug output shows the size, not the bytes.
impl fmt::Debug for Asset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Asset")
            .field("bytes", &self.bytes.len())
            .field("content_type", &self.content_type)
            .finish()
    }
}

/// What a timeline snapshot is built from besides the workspace.
pub(crate) struct TimelineInput<'a> {
    pub ws: &'a Workspace,
    pub url: &'a ServerUrl,
    pub rid: &'a str,
    /// Failed sends of this room: message id to the error.
    pub failed: &'a HashMap<String, ErrorInfo>,
    /// The error of the last history page, if it failed. Shown only while
    /// the timeline records that page as failed (`Pagination::error`); without
    /// it, the timeline's text becomes an `Internal` error.
    pub history_error: Option<&'a ErrorInfo>,
    /// The "use real names" override of the room-list settings.
    pub real_names: Option<bool>,
    /// For the typing line (activities expire).
    pub now: Instant,
    /// The room's reading state (`rooms::reading_of`).
    pub reading: RoomReading,
    pub first_unread_id: Option<String>,
}

/// The snapshot of room `input.rid`; `None` when the room has no open
/// timeline (`Workspace::open_room`).
pub(crate) fn snapshot(input: &TimelineInput<'_>) -> Option<TimelineSnapshot> {
    let ws = input.ws;
    let t = ws.timeline(input.rid)?;
    let real_names = ws.use_real_names(input.real_names);
    let cx = RowContext {
        ws,
        url: input.url,
        failed: input.failed,
        real_names,
    };
    let shown = shown_filter(ws, input.rid);
    let items: Vec<&TimelineItem> = t.iter().filter(|i| shown(&i.message)).collect();
    // The newest rows, which a room shows first, draw on the pool first.
    let pool = Cell::new(PUBLISH_POOL);
    let mut rows: Vec<MessageRow> = items
        .iter()
        .rev()
        .map(|i| message_row(i, &cx, &pool))
        .collect();
    rows.reverse();
    let (id, resets) = t.epoch();
    let pagination = &t.pagination;
    let history_error = pagination.error.as_deref().map(|e| {
        input
            .history_error
            .cloned()
            .unwrap_or_else(|| generic_error(e))
    });
    Some(TimelineSnapshot {
        rid: input.rid.to_owned(),
        epoch: id.wrapping_shl(32).wrapping_add(resets),
        version: t.version(),
        header: header(ws, input.url, input.rid, real_names),
        unread_divider_id: unread_divider(t, ws.user_id().unwrap_or_default(), shown),
        rows,
        has_more_before: pagination.has_more_before,
        loading_before: pagination.loading_before,
        first_page_loaded: pagination.loaded,
        history_error,
        typing: ws
            .typing()
            .label(input.rid, None, input.now, ws.username())
            .map(|l| typing_text(&l)),
        reading: input.reading,
        first_unread_id: input.first_unread_id.clone(),
    })
}

/// The heaviest a row's content (its text and its attachments, as UniFFI
/// writes them) may be: a body of [`MAX_TEXT_WEIGHT`] and as much again for
/// its attachments.
pub(crate) const MAX_ROW_WEIGHT: usize = 2 * MAX_TEXT_WEIGHT;

/// What every row's content may weigh, whatever the other rows weigh: more
/// than an ordinary message with a long quote and a few pictures needs.
pub(crate) const ROW_ALLOWANCE: usize = 32 * 1024;

/// What the rows of one snapshot may weigh above their allowance together;
/// newer rows draw on it first. Every publish copies every row, so one
/// snapshot's rows weigh at most `rows * ROW_ALLOWANCE + PUBLISH_POOL`
/// besides their fixed fields, whatever the messages hold.
pub(crate) const PUBLISH_POOL: usize = 4 * 1024 * 1024;

/// Whether the timeline of `rid` shows a message: not a system message the
/// server's or the room's settings hide, nor a `command` message, nor one
/// whose id or sender's id is longer than [`MAX_ID_LEN`] (an id cannot be
/// cut, and a row carries it in every publish).
pub(crate) fn shown_filter<'a>(ws: &'a Workspace, rid: &str) -> impl Fn(&Message) -> bool + 'a {
    let hidden = ws.settings().hide_system_messages();
    let room_sys = ws
        .room(rid)
        .and_then(|e| e.room.as_ref())
        .and_then(|r| r.sys_mes.as_ref());
    move |m: &Message| {
        // `command` messages (omnichannel signalling) are never shown, in any
        // room; the desktop's rule lives outside the core
        // (`omnichannel::system::hidden`), so it is repeated here.
        m.id.len() <= MAX_ID_LEN
            && m.u.id.len() <= MAX_ID_LEN
            && m.t.as_deref() != Some("command")
            && !(m.is_system()
                && system_text::is_hidden(m.t.as_deref().unwrap_or_default(), &hidden, room_sys))
    }
}

/// The number of rows the snapshot of `rid` shows (0 without a timeline).
pub(crate) fn shown_count(ws: &Workspace, rid: &str) -> usize {
    let shown = shown_filter(ws, rid);
    ws.timeline(rid)
        .map_or(0, |t| t.iter().filter(|i| shown(&i.message)).count())
}

/// An error known only by the core's text (a page or send that failed
/// before this process, or without a structured error).
fn generic_error(reason: &str) -> ErrorInfo {
    ErrorInfo {
        kind: ErrorKind::Internal,
        reason: Some(reason.to_owned()),
    }
}

/// The row above which the unread divider goes: the oldest shown message
/// after the last-seen time that is neither the user's own nor pending.
fn unread_divider(t: &Timeline, me: &str, shown: impl Fn(&Message) -> bool) -> Option<String> {
    let since = t.unread_since()?.timestamp_millis();
    t.first_unread_after(since, me, shown)
        .map(|i| i.message.id.clone())
}

/// The order key of the core's timeline.
pub(crate) fn ts_ms(m: &Message) -> i64 {
    m.ts.or(m.updated_at).map_or(0, |d| d.timestamp_millis())
}

/// The header of room `rid`, named and drawn as its room-list row.
fn header(ws: &Workspace, url: &ServerUrl, rid: &str, real_names: bool) -> RoomHeader {
    let send = match permissions::post_block(ws, rid) {
        Some(block) => block.into(),
        None if !matches!(outgoing::mode(ws, rid), Mode::Plain) => {
            SendAvailability::EncryptionRequired
        }
        None => SendAvailability::Allowed,
    };
    let Some(entry) = ws.room(rid) else {
        // Not synced yet (a room opened from a link).
        return RoomHeader {
            name: label(rid, MAX_LABEL),
            kind: RoomKind::Channel,
            avatar_url: avatar_url(
                url,
                &Avatar::Room {
                    rid: rid.to_owned(),
                    etag: None,
                },
                rid,
            ),
            topic: None,
            send,
            can_react: permissions::can_react(ws, rid),
            dm_status: None,
        };
    };
    // Drawn as the room-list row is (`room_list::item`), without the row's
    // preview: that is a pass over the room's last message.
    let kind = core_list::room_kind(entry);
    let partner = (kind == core_list::RoomKind::Direct)
        .then(|| dm_partner(ws, entry))
        .flatten();
    let avatar = match partner {
        Some(u) if u.len() <= MAX_ID_LEN => Avatar::User {
            username: u.to_owned(),
        },
        // As the room list draws it: the room's picture without an etag.
        Some(_) => Avatar::Room {
            rid: rid.to_owned(),
            etag: None,
        },
        None => Avatar::Room {
            rid: rid.to_owned(),
            etag: entry
                .room
                .as_ref()
                .and_then(|r| r.avatar_etag.as_deref())
                .filter(|e| e.len() <= MAX_ID_LEN)
                .map(str::to_owned),
        },
    };
    RoomHeader {
        name: label(&core_list::display_name(ws, entry, real_names), MAX_LABEL),
        kind: kind.into(),
        avatar_url: avatar_url(url, &avatar, rid),
        topic: entry
            .room
            .as_ref()
            .and_then(|r| r.topic.as_deref())
            .map(|t| label(t, MAX_LINE))
            .filter(|t| !t.is_empty()),
        send,
        can_react: permissions::can_react(ws, rid),
        dm_status: partner.map(|u| ws.presence().status_by_username(u).into()),
    }
}

/// The DM partner the room list names and draws a direct room by: the
/// first other user name of the room, else of the subscription's name (the
/// core's `room_list::other_participants`, which it does not export).
fn dm_partner<'e>(ws: &Workspace, e: &'e RoomEntry) -> Option<&'e str> {
    let me = ws.username().unwrap_or_default();
    let listed = e
        .room
        .as_ref()
        .and_then(|r| r.usernames.as_ref())
        .and_then(|l| l.iter().find(|u| *u != me));
    if let Some(u) = listed {
        return Some(u);
    }
    e.name()
        .split(',')
        .map(str::trim)
        .find(|u| !u.is_empty() && *u != me)
}

/// What every row needs besides its item.
struct RowContext<'a> {
    ws: &'a Workspace,
    url: &'a ServerUrl,
    failed: &'a HashMap<String, ErrorInfo>,
    real_names: bool,
}

/// The row of `item`. Its content weighs at most [`MAX_ROW_WEIGHT`] and
/// [`ROW_ALLOWANCE`] plus what is left of `pool`, which takes what it
/// weighs above the allowance. The attachments without their texts come
/// first, within half of that limit; then the body, from what is left (at
/// least the other half); then the attachments' texts.
fn message_row(item: &TimelineItem, cx: &RowContext<'_>, pool: &Cell<usize>) -> MessageRow {
    let m = &item.message;
    let limit = MAX_ROW_WEIGHT.min(ROW_ALLOWANCE.saturating_add(pool.get()));
    let actx = cx.attachment_context();
    // A system or removed message shows none; an undecrypted one may carry
    // plaintext next to its envelope that must not be shown.
    let (shells, fixed) = if shows_text(m) {
        attachment::shells(m, &actx, limit / 2)
    } else {
        (Vec::new(), 0)
    };
    let budget = Cell::new(limit - fixed);
    let body = body(m, cx, &budget);
    let (reactions, more_reactions) = if matches!(body, MessageBody::System { .. }) {
        (Vec::new(), 0)
    } else {
        reactions(m, cx.ws, cx.url)
    };
    let mut row = MessageRow {
        id: m.id.clone(),
        revision: 0,
        ts_ms: ts_ms(m),
        author: author(m, cx),
        edited: m.is_edited() && cx.ws.settings().show_edited_status(),
        thread_replies: m.tcount.filter(|n| *n > 0),
        attachments: attachment::fill(shells, &actx.rich, &budget),
        reactions,
        more_reactions,
        ephemeral: cx.ws.is_ephemeral(&m.rid, &m.id),
        delivery: match &item.state {
            DeliveryState::Sent => Delivery::Sent,
            DeliveryState::Sending => Delivery::Sending,
            DeliveryState::Failed { error } => Delivery::Failed {
                error: cx
                    .failed
                    .get(&m.id)
                    .cloned()
                    .unwrap_or_else(|| generic_error(error)),
            },
        },
        body,
    };
    let used = limit - budget.get();
    pool.set(pool.get() - used.saturating_sub(ROW_ALLOWANCE));
    let mut h = DefaultHasher::new();
    row.hash(&mut h);
    row.revision = h.finish();
    row
}

impl RowContext<'_> {
    fn rich(&self) -> RichContext<'_> {
        RichContext {
            emoji: self.ws.emoji(),
            url: self.url,
            real_names: self.real_names,
        }
    }

    fn attachment_context(&self) -> AttachmentContext<'_> {
        AttachmentContext {
            url: self.url,
            site: self.ws.settings().str("Site_Url"),
            rich: self.rich(),
        }
    }
}

/// Whether `m`'s body is its text ([`MessageBody::Rich`]): not removed,
/// a system message or undecrypted. Only such a message shows attachments.
fn shows_text(m: &Message) -> bool {
    m.t.as_deref() != Some("rm")
        && !m.is_system()
        && !(m.is_encrypted() && !rustket_core::e2e::shown::is_decrypted(m))
}

/// The body of `m`; its text takes its weight from `budget`.
fn body(m: &Message, cx: &RowContext<'_>, budget: &Cell<usize>) -> MessageBody {
    if m.t.as_deref() == Some("rm") {
        MessageBody::Removed
    } else if m.is_system() {
        MessageBody::System {
            text: system_text(m, cx.real_names),
        }
    } else if m.is_encrypted() && !rustket_core::e2e::shown::is_decrypted(m) {
        MessageBody::Encrypted
    } else {
        let (text, charged) = rich_text_charged(m, &cx.rich(), MAX_TEXT_WEIGHT.min(budget.get()));
        budget.set(budget.get().saturating_sub(charged));
        MessageBody::Rich { text }
    }
}

/// The text of a system message: the core's key and arguments; each
/// argument of server text is a [`label`] of at most [`MAX_LINE`]
/// characters.
pub(crate) fn system_text(m: &Message, real_names: bool) -> LocalizedText {
    // The core copies what it describes: it gets only as much of each text
    // as `label` reads (and a little more, so that a cut still shows).
    let head = |s: &str| cut_at(s, 16 * MAX_LINE + 4).to_owned();
    let light = Message {
        // A long type is no type the core knows: the text of an unknown type
        // shows the head of it.
        t: m.t.as_deref().map(head),
        msg: head(&m.msg),
        role: m.role.as_deref().map(head),
        u: rocketchat::models::UserRef {
            id: String::new(),
            username: m.u.username.as_deref().map(head),
            name: m.u.name.as_deref().map(head),
        },
        ..Message::default()
    };
    let d = system_text::describe(&light, real_names);
    d.args
        .into_iter()
        .fold(LocalizedText::new(d.key), |t, (name, arg)| match arg {
            Arg::Text(s) => t.text(name, label(&s, MAX_LINE)),
            Arg::Key(k) => t.localized(name, LocalizedText::new(k)),
        })
}

fn author(m: &Message, cx: &RowContext<'_>) -> Author {
    let u = &m.u;
    let shown = |s: Option<&str>| s.map(|s| label(s, MAX_LABEL)).filter(|s| !s.is_empty());
    let name = shown(m.alias.as_deref())
        .or_else(|| cx.real_names.then(|| shown(u.name.as_deref())).flatten())
        .or_else(|| u.username.as_deref().map(|n| label(n, MAX_LABEL)))
        .unwrap_or_default();
    let username = u.username.as_deref().filter(|n| !n.is_empty());
    // An integration's own avatar, when it is an image of this server.
    let own = m
        .avatar
        .as_deref()
        .filter(|a| !a.is_empty() && a.len() <= MAX_URL_LEN)
        .map(|a| cx.url.absolute(a))
        .filter(|a| cx.url.is_credentialed_asset(a));
    // A user name too long for an address is not used in one.
    let avatar = own.or_else(|| match username.filter(|n| n.len() <= MAX_ID_LEN) {
        Some(n) => Some(cx.url.avatar_user(n, Some(AVATAR_PX))),
        None => (!u.id.is_empty()).then(|| cx.url.avatar_user_id(&u.id, Some(AVATAR_PX))),
    });
    Author {
        user_id: u.id.clone(),
        username: username.map(|n| label(n, MAX_LABEL)),
        name,
        avatar_url: avatar,
        is_me: cx.ws.user_id().is_some_and(|id| id == u.id),
    }
}

/// The most reactions one row lists (`MessageRow.reactions`).
pub(crate) const MAX_REACTIONS: usize = 50;

/// The reactions a row lists and how many more the message has: at most
/// [`MAX_REACTIONS`], the user's own first, then the others by key, listed
/// by key; a key longer than [`MAX_ID_LEN`] is never listed. Only the
/// listed ones are resolved. A custom emoji of the server wins over a
/// Unicode emoji of the same name, as on the desktop.
fn reactions(m: &Message, ws: &Workspace, url: &ServerUrl) -> (Vec<ReactionStub>, u32) {
    let me = ws.username();
    let given: Vec<(&String, &rocketchat::models::Reaction)> = m
        .reactions
        .iter()
        .flatten()
        .filter(|(_, r)| !r.usernames.is_empty())
        .collect();
    let mine =
        |r: &rocketchat::models::Reaction| me.is_some_and(|me| r.usernames.iter().any(|u| u == me));
    // In key order (the map's): the user's own, then the others.
    let mut kept: Vec<(&String, &rocketchat::models::Reaction, bool)> = Vec::new();
    let mut others = Vec::new();
    for (code, r) in &given {
        if code.len() > MAX_ID_LEN {
            continue;
        }
        if mine(r) {
            if kept.len() < MAX_REACTIONS {
                kept.push((code, r, true));
            }
        } else if others.len() < MAX_REACTIONS {
            others.push((*code, *r));
        }
    }
    let room = MAX_REACTIONS - kept.len();
    kept.extend(
        others
            .into_iter()
            .take(room)
            .map(|(code, r)| (code, r, false)),
    );
    kept.sort_unstable_by(|a, b| a.0.cmp(b.0));
    let more = u32::try_from(given.len() - kept.len()).unwrap_or(u32::MAX);
    let listed = kept
        .into_iter()
        .map(|(code, r, mine)| {
            let resolved = ws.emoji().resolve(code);
            ReactionStub {
                key: code.clone(),
                emoji: match &resolved {
                    Some(ResolvedEmoji::Unicode(u)) => (*u).to_owned(),
                    _ => sanitize_bidi(code).into_owned(),
                },
                image_url: resolved.as_ref().and_then(|e| e.custom_url(url)),
                count: u32::try_from(r.usernames.len()).unwrap_or(u32::MAX),
                mine,
            }
        })
        .collect();
    (listed, more)
}

/// The desktop's typing line as keys: `typing.<activity>` for one user,
/// `typing.<activity>_many` for several (the `_many` keys are separate
/// strings, not a plural group), with `names` a name, `typing.and` or the
/// plural group `typing.and_others`.
pub(crate) fn typing_text(l: &TypingLabel) -> LocalizedText {
    let names: Vec<String> = l.usernames.iter().map(|n| label(n, MAX_LABEL)).collect();
    let names = match (names.as_slice(), l.others()) {
        ([one], 0) => TextValue::Text { value: one.clone() },
        ([rest @ .., last], 0) => TextValue::Localized {
            value: LocalizedText::new("typing.and")
                .text("first", rest.join(", "))
                .text("last", last.clone()),
        },
        (list, others) => TextValue::Localized {
            value: LocalizedText::new("typing.and_others")
                .text("first", list.join(", "))
                .count("count", i64::try_from(others).unwrap_or(i64::MAX)),
        },
    };
    let key = l.activity.i18n_key();
    let key = if l.count > 1 {
        format!("{key}_many")
    } else {
        key.to_owned()
    };
    LocalizedText::new(key).arg("names", names)
}

/// One text per system message type and per typing shape, for the test that
/// every emitted key exists in the desktop locales.
#[cfg(test)]
pub(crate) fn locale_samples() -> Vec<LocalizedText> {
    use rustket_core::typing::Activity;
    const TYPES: &[&str] = &[
        "uj",
        "ujt",
        "ut",
        "ul",
        "ult",
        "wm",
        "r",
        "au",
        "ui",
        "uir",
        "ru",
        "added-user-to-team",
        "removed-user-from-team",
        "user-converted-to-team",
        "user-converted-to-channel",
        "user-removed-room-from-team",
        "user-deleted-room-from-team",
        "user-added-room-to-team",
        "rm",
        "user-muted",
        "user-unmuted",
        "mute_unmute",
        "user-banned",
        "user-unbanned",
        "subscription-role-added",
        "subscription-role-removed",
        "new-owner",
        "owner-removed",
        "new-moderator",
        "moderator-removed",
        "new-leader",
        "leader-removed",
        "room-archived",
        "room-unarchived",
        "room-removed-read-only",
        "room-set-read-only",
        "room-allowed-reacting",
        "room-disallowed-reacting",
        "room_changed_privacy",
        "room_changed_topic",
        "room_changed_avatar",
        "room_changed_announcement",
        "room_changed_description",
        "room_e2e_enabled",
        "room_e2e_disabled",
        "message_pinned",
        "message_pinned_e2e",
        "discussion-created",
        "videoconf",
        "command",
        "abac-removed-user-from-room",
        "livechat-started",
        "livechat-close",
        "livechat_video_call",
        "livechat_navigation_history",
        "livechat_transfer_history",
        "livechat_transfer_history_fallback",
        "livechat_transcript_history",
        "omnichannel_placed_chat_on_hold",
        "omnichannel_on_hold_chat_resumed",
        "omnichannel_priority_change_history",
        "omnichannel_sla_change_history",
        "a-type-from-a-newer-server",
    ];
    let mut out = Vec::new();
    for t in TYPES {
        // `msg` variants: a value, none (topic cleared, close without a
        // comment), privacy kinds.
        for msg in ["bob", "", "public", "private"] {
            for role in [
                None,
                Some("owner"),
                Some("moderator"),
                Some("leader"),
                Some("x"),
            ] {
                let m = Message {
                    t: Some((*t).to_owned()),
                    msg: msg.to_owned(),
                    role: role.map(str::to_owned),
                    u: rocketchat::models::UserRef {
                        id: "u1".into(),
                        username: Some("alice".into()),
                        name: Some("Alice".into()),
                    },
                    ..Message::default()
                };
                out.push(system_text(&m, true));
            }
        }
    }
    for activity in [Activity::Typing, Activity::Recording, Activity::Uploading] {
        for (names, count) in [(1, 1), (2, 2), (3, 3), (3, 5)] {
            out.push(typing_text(&TypingLabel {
                usernames: (0..names).map(|i| format!("user{i}")).collect(),
                count,
                activity,
            }));
        }
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::super::attachment::{AttachmentContent, FileMedia};
    use super::super::rich::weight;
    use super::*;
    use rocketchat::RcDate;
    use rocketchat::models::{Room, Setting, Subscription, User};
    use rustket_core::Change;
    use serde_json::{Value, json};

    /// 2026-11-07T16:00:00Z.
    const T0: i64 = 1_794_067_200_000;

    fn ts(offset_ms: i64) -> String {
        RcDate::from_millis(T0 + offset_ms).unwrap().to_iso()
    }

    fn server() -> ServerUrl {
        ServerUrl::parse("https://chat.example.com").unwrap()
    }

    fn room_json() -> Value {
        json!({"_id": "r", "t": "c", "name": "general",
               "topic": "Release \u{202E}notes\nand  plans", "sysMes": ["ul"]})
    }

    fn sub_json() -> Value {
        json!({"_id": "s", "rid": "r", "t": "c", "name": "general",
               "u": {"_id": "me", "username": "me"}, "ls": ts(1_500)})
    }

    fn setting(ws: &mut Workspace, id: &str, value: Value) {
        ws.apply_setting(
            Change::Updated,
            Setting {
                id: id.into(),
                value,
                ..Default::default()
            },
        );
    }

    /// Signed in as `me`; room `r` with `room` and `sub` when given.
    fn workspace(room: Option<Value>, sub: Option<Value>) -> Workspace {
        let mut ws = Workspace::new();
        ws.apply_me(
            serde_json::from_value::<User>(
                json!({"_id": "me", "username": "me", "name": "Me Myself"}),
            )
            .unwrap(),
        );
        if let Some(r) = room {
            ws.apply_room(Change::Inserted, serde_json::from_value::<Room>(r).unwrap());
        }
        if let Some(s) = sub {
            ws.apply_subscription(
                Change::Inserted,
                serde_json::from_value::<Subscription>(s).unwrap(),
            );
        }
        ws
    }

    fn open() -> Workspace {
        let mut ws = workspace(Some(room_json()), Some(sub_json()));
        ws.open_room("r");
        ws
    }

    fn msg(id: &str, offset_ms: i64, user: &str, extra: Value) -> Message {
        let mut v = json!({
            "_id": id, "rid": "r", "msg": format!("text of {id}"), "ts": ts(offset_ms),
            "_updatedAt": ts(offset_ms),
            "u": {"_id": format!("id-{user}"), "username": user,
                  "name": format!("{} Real", user.to_uppercase())}
        });
        if user == "me" {
            v["u"]["_id"] = json!("me");
        }
        for (k, val) in extra.as_object().unwrap() {
            v[k] = val.clone();
        }
        serde_json::from_value(v).unwrap()
    }

    struct Snap<'a> {
        failed: HashMap<String, ErrorInfo>,
        history_error: Option<ErrorInfo>,
        real_names: Option<bool>,
        ws: &'a Workspace,
    }

    impl<'a> Snap<'a> {
        fn new(ws: &'a Workspace) -> Self {
            Self {
                failed: HashMap::new(),
                history_error: None,
                real_names: None,
                ws,
            }
        }

        fn take(&self) -> Option<TimelineSnapshot> {
            let url = server();
            snapshot(&TimelineInput {
                ws: self.ws,
                url: &url,
                rid: "r",
                failed: &self.failed,
                history_error: self.history_error.as_ref(),
                real_names: self.real_names,
                now: Instant::now(),
                reading: RoomReading::NotWaiting,
                first_unread_id: None,
            })
        }
    }

    fn snap(ws: &Workspace) -> TimelineSnapshot {
        Snap::new(ws).take().unwrap()
    }

    fn row<'a>(s: &'a TimelineSnapshot, id: &str) -> &'a MessageRow {
        s.rows.iter().find(|r| r.id == id).unwrap()
    }

    fn ids(s: &TimelineSnapshot) -> Vec<&str> {
        s.rows.iter().map(|r| r.id.as_str()).collect()
    }

    fn text(v: &str) -> TextValue {
        TextValue::Text { value: v.into() }
    }

    #[test]
    fn rows_by_message_kind() {
        let mut ws = open();
        setting(&mut ws, "Hide_System_Messages", json!(["uj"]));
        let encrypted = json!({"t": "e2e", "msg": "", "content": {"algorithm": "rc.v2.aes-sha2", "ciphertext": "xyz"},
                               "attachments": [{"title": "plaintext next to the envelope"}]});
        for m in [
            msg("joined", 0, "alice", json!({"t": "uj", "msg": "alice"})),
            msg("left", 100, "alice", json!({"t": "ul", "msg": "alice"})),
            msg(
                "renamed",
                200,
                "alice",
                json!({"t": "r", "msg": "new\u{202E}name"}),
            ),
            msg("removed", 300, "alice", json!({"t": "rm", "msg": ""})),
            msg("secret", 400, "bob", encrypted),
            msg(
                "edited",
                500,
                "bob",
                json!({"editedAt": ts(600), "tcount": 3}),
            ),
            msg("plain", 700, "me", json!({"tcount": 0})),
            msg(
                "command",
                800,
                "alice",
                json!({"t": "command", "msg": "promptTranscript"}),
            ),
        ] {
            ws.apply_message(m);
        }
        let s = snap(&ws);
        // `uj` hidden by the server, `ul` by the room, `command` everywhere.
        assert_eq!(ids(&s), ["renamed", "removed", "secret", "edited", "plain"]);
        assert_eq!(
            row(&s, "renamed").body,
            MessageBody::System {
                text: LocalizedText::new("room_render.sys.r")
                    .arg("user", text("alice"))
                    .arg("name", text("newname"))
            }
        );
        assert_eq!(row(&s, "removed").body, MessageBody::Removed);
        let secret = row(&s, "secret");
        assert_eq!(secret.body, MessageBody::Encrypted);
        assert!(secret.attachments.is_empty());
        let edited = row(&s, "edited");
        assert!(edited.edited);
        assert_eq!(edited.thread_replies, Some(3));
        assert!(!edited.author.is_me);
        assert_eq!(edited.author.name, "bob");
        assert_eq!(edited.author.username.as_deref(), Some("bob"));
        assert_eq!(
            edited.author.avatar_url.as_deref(),
            Some("https://chat.example.com/avatar/bob?size=128")
        );
        let MessageBody::Rich { text: rich } = &edited.body else {
            panic!("{:?}", edited.body);
        };
        assert_eq!(rich.blocks[0].spans[0].text, "text of edited");
        let plain = row(&s, "plain");
        assert!(plain.author.is_me);
        assert!(!plain.edited);
        assert_eq!(plain.thread_replies, None);
        assert_eq!(plain.ts_ms, T0 + 700);
        assert_eq!(plain.delivery, Delivery::Sent);

        // Real names: system arguments and authors.
        let mut real = Snap::new(&ws);
        real.real_names = Some(true);
        let s = real.take().unwrap();
        assert_eq!(row(&s, "edited").author.name, "BOB Real");
        assert_eq!(
            row(&s, "renamed").body,
            MessageBody::System {
                text: LocalizedText::new("room_render.sys.r")
                    .arg("user", text("ALICE Real"))
                    .arg("name", text("newname"))
            }
        );
        // The edited mark follows the server setting.
        setting(&mut ws, "Message_ShowEditedStatus", json!(false));
        assert!(!row(&snap(&ws), "edited").edited);
    }

    #[test]
    fn authors_aliases_and_avatars() {
        let mut ws = open();
        ws.apply_message(msg(
            "bot",
            0,
            "hook",
            json!({"alias": "Deploy \u{2066}Bot", "avatar": "/avatar/deploy-bot"}),
        ));
        ws.apply_message(msg(
            "outside",
            100,
            "hook",
            json!({"avatar": "https://evil.example/a.png"}),
        ));
        ws.apply_message(msg("noname", 200, "x", json!({"u": {"_id": "u9"}})));
        let s = snap(&ws);
        let bot = &row(&s, "bot").author;
        assert_eq!(bot.name, "Deploy Bot");
        assert_eq!(
            bot.avatar_url.as_deref(),
            Some("https://chat.example.com/avatar/deploy-bot")
        );
        // Not an image of this server: the user's avatar instead.
        assert_eq!(
            row(&s, "outside").author.avatar_url.as_deref(),
            Some("https://chat.example.com/avatar/hook?size=128")
        );
        let noname = &row(&s, "noname").author;
        assert_eq!(noname.username, None);
        assert_eq!(
            noname.avatar_url.as_deref(),
            Some("https://chat.example.com/avatar/uid/u9?size=128")
        );
    }

    #[test]
    fn attachments_and_reactions() {
        let mut ws = open();
        // A custom emoji named like a Unicode one (`:parrot:` is 🦜).
        ws.apply_custom_emoji(
            Change::Inserted,
            rocketchat::models::CustomEmoji {
                id: "e1".into(),
                name: "parrot".into(),
                aliases: Vec::new(),
                extension: "gif".into(),
                etag: None,
                updated_at: None,
            },
        );
        ws.apply_message(msg(
            "att",
            0,
            "bob",
            json!({
                "attachments": [
                    {"title": "pic\n.png", "image_url": "/file-upload/x/pic.png", "type": "file"},
                    {"title": "clip", "video_url": "/file-upload/x/c.mp4"},
                    {"title": "voice", "audio_url": "/file-upload/x/v.ogg"},
                    {"title": "report.pdf", "type": "file", "title_link": "/file-upload/x/r.pdf"},
                    {"text": "a quoted message", "message_link": "https://chat.example.com/x"},
                    {}
                ],
                "reactions": {
                    ":thumbsup:": {"usernames": ["bob", "me"]},
                    ":parrot:": {"usernames": ["bob"]},
                    ":no_such_emoji_zz:": {"usernames": ["me"]},
                    ":ev\u{202E}il:": {"usernames": ["bob"]},
                    ":gone:": {"usernames": []}
                }
            }),
        ));
        ws.apply_message(msg(
            "upload",
            100,
            "bob",
            json!({"files": [{"_id": "f1", "name": "a.zip", "type": "application/zip"},
                             {"_id": "f2", "name": "b.mp3", "type": "audio/mpeg"}]}),
        ));
        let s = snap(&ws);
        let file = |media, url: &str, name: &str| AttachmentContent::File {
            url: format!("https://chat.example.com/file-upload/x/{url}"),
            name: Some(name.into()),
            mime: None,
            size: None,
            media,
            caption: None,
        };
        let top = |content| Attachment { depth: 0, content };
        assert_eq!(
            row(&s, "att").attachments,
            vec![
                top(AttachmentContent::Image {
                    url: "https://chat.example.com/file-upload/x/pic.png".into(),
                    full_url: "https://chat.example.com/file-upload/x/pic.png".into(),
                    width: None,
                    height: None,
                    mime: None,
                    size: None,
                    // A control character in a file name becomes `_`.
                    name: Some("pic_.png".into()),
                    caption: None,
                }),
                top(file(FileMedia::Video, "c.mp4", "clip")),
                top(file(FileMedia::Audio, "v.ogg", "voice")),
                top(file(FileMedia::Other, "r.pdf", "report.pdf")),
                top(AttachmentContent::Quote {
                    author: String::new(),
                    avatar_url: None,
                    ts_ms: None,
                    text: Some(super::super::rich::plain("a quoted message")),
                    // A link of this server, but no message named.
                    message_id: None,
                }),
                top(AttachmentContent::Card {
                    title: None,
                    link: None,
                    author: None,
                    text: None,
                }),
            ]
        );
        // As on the desktop, files show only through their attachments.
        assert_eq!(row(&s, "upload").attachments, Vec::new());
        let reaction = |key: &str, emoji: &str, image: Option<&str>, count, mine| ReactionStub {
            key: key.into(),
            emoji: emoji.into(),
            image_url: image.map(Into::into),
            count,
            mine,
        };
        assert_eq!(
            row(&s, "att").reactions,
            vec![
                reaction(":ev\u{202E}il:", ":evil:", None, 1, false),
                reaction(":no_such_emoji_zz:", ":no_such_emoji_zz:", None, 1, true),
                reaction(
                    ":parrot:",
                    ":parrot:",
                    Some("https://chat.example.com/emoji-custom/parrot.gif"),
                    1,
                    false
                ),
                reaction(
                    ":thumbsup:",
                    rustket_core::emoji::to_unicode("thumbsup").unwrap(),
                    None,
                    2,
                    true
                ),
            ]
        );
    }

    #[test]
    fn forwarded_message_row() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../rocketchat/tests/fixtures/message_forwarded.json");
        let mut v: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        v["rid"] = json!("r");
        let id = v["_id"].as_str().unwrap().to_owned();
        let mut ws = open();
        ws.apply_message(serde_json::from_value(v).unwrap());
        let s = snap(&ws);
        let r = row(&s, &id);
        // The permalinks are left out; the forwarded messages are quotes.
        assert_eq!(
            r.body,
            MessageBody::Rich {
                text: RichText { blocks: Vec::new() }
            }
        );
        let texts: Vec<_> = r
            .attachments
            .iter()
            .map(|a| match &a.content {
                AttachmentContent::Quote { author, text, .. } => {
                    (a.depth, author.clone(), text.clone())
                }
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(
            texts,
            vec![
                (
                    0,
                    "alice".into(),
                    Some(super::super::rich::plain("first forwarded"))
                ),
                (
                    0,
                    "alice".into(),
                    Some(super::super::rich::plain("second forwarded"))
                ),
            ]
        );
    }

    #[test]
    fn unread_divider_skips_own_and_pending_rows() {
        let mut ws = open();
        setting(&mut ws, "Hide_System_Messages", json!(["uj"]));
        // `ls` is T0+1.5 s; the first unread is a hidden join.
        ws.apply_message(msg("a", 0, "alice", json!({})));
        ws.apply_message(msg("j", 2_000, "carol", json!({"t": "uj", "msg": "carol"})));
        let pending = ws.new_local_message("r", "hi", None, false);
        ws.add_pending(pending.clone());
        let s = snap(&ws);
        assert!(s.rows.iter().any(|r| r.id == pending.id));
        assert_eq!(s.unread_divider_id, None, "own pending row");
        // The server's echo: still the user's own.
        let mut echo = pending.clone();
        echo.temp = None;
        echo.updated_at = echo.ts;
        ws.apply_message(echo);
        assert_eq!(snap(&ws).unread_divider_id, None, "own sent row");
        // Someone else's after it: the divider goes there. A `command`
        // message is never shown, so never gets it either.
        let later = ws.timeline("r").unwrap().iter().last().unwrap().message.ts;
        let later = later.unwrap().timestamp_millis() - T0;
        ws.apply_message(msg(
            "cmd",
            later + 500,
            "dave",
            json!({"t": "command", "msg": "promptTranscript"}),
        ));
        ws.apply_message(msg("c", later + 1_000, "carol", json!({})));
        assert_eq!(snap(&ws).unread_divider_id.as_deref(), Some("c"));
    }

    #[test]
    fn delivery_states() {
        let mut ws = open();
        let sending = ws.new_local_message("r", "hello", None, false);
        let failed = ws.new_local_message("r", "fails", None, false);
        let restored = ws.new_local_message("r", "from the outbox", None, false);
        for m in [&sending, &failed, &restored] {
            ws.add_pending(m.clone());
        }
        ws.mark_pending_failed("r", None, &failed.id, "network down");
        ws.mark_pending_failed("r", None, &restored.id, "earlier failure");
        let mut input = Snap::new(&ws);
        let error = ErrorInfo {
            kind: ErrorKind::Network,
            reason: Some("connection reset".into()),
        };
        input.failed.insert(failed.id.clone(), error.clone());
        let s = input.take().unwrap();
        assert_eq!(row(&s, &sending.id).delivery, Delivery::Sending);
        assert_eq!(row(&s, &failed.id).delivery, Delivery::Failed { error });
        assert_eq!(
            row(&s, &restored.id).delivery,
            Delivery::Failed {
                error: ErrorInfo {
                    kind: ErrorKind::Internal,
                    reason: Some("earlier failure".into())
                }
            }
        );
        assert!(row(&s, &sending.id).author.is_me);
    }

    #[test]
    fn revision_follows_content() {
        let mut ws = open();
        let pending = ws.new_local_message("r", "hello", None, false);
        ws.add_pending(pending.clone());
        ws.apply_message(msg("m", 0, "bob", json!({})));
        let rev = |ws: &Workspace, id: &str| row(&snap(ws), id).revision;
        let (p0, m0) = (rev(&ws, &pending.id), rev(&ws, "m"));
        assert_eq!(rev(&ws, &pending.id), p0, "equal content, equal revision");
        assert_eq!(rev(&ws, "m"), m0);
        ws.mark_pending_failed("r", None, &pending.id, "boom");
        let p1 = rev(&ws, &pending.id);
        assert_ne!(p1, p0, "failed");
        // The server's echo: sent.
        let mut echo = pending.clone();
        echo.temp = None;
        echo.updated_at = echo.ts;
        ws.apply_message(echo);
        assert_eq!(row(&snap(&ws), &pending.id).delivery, Delivery::Sent);
        assert_ne!(rev(&ws, &pending.id), p1, "sent");
        // A reaction.
        ws.apply_message(msg(
            "m",
            0,
            "bob",
            json!({"_updatedAt": ts(10), "reactions": {":smile:": {"usernames": ["me"]}}}),
        ));
        let m1 = rev(&ws, "m");
        assert_ne!(m1, m0, "reaction");
        // The author renamed: shown with real names.
        let with_names = |ws: &Workspace| {
            let mut s = Snap::new(ws);
            s.real_names = Some(true);
            row(&s.take().unwrap(), "m").revision
        };
        let named = with_names(&ws);
        ws.apply_message(msg(
            "m",
            0,
            "bob",
            json!({"_updatedAt": ts(20), "reactions": {":smile:": {"usernames": ["me"]}},
                   "u": {"_id": "id-bob", "username": "bob", "name": "Robert"}}),
        ));
        assert_ne!(with_names(&ws), named, "renamed author");
        // Unchanged while names are off (the shown name is still `bob`).
        assert_eq!(rev(&ws, "m"), m1);
    }

    #[test]
    fn snapshot_state() {
        // No open timeline.
        let ws = workspace(Some(room_json()), Some(sub_json()));
        assert!(Snap::new(&ws).take().is_none());

        let mut ws = open();
        setting(&mut ws, "Hide_System_Messages", json!(["uj"]));
        // Arrive out of order; shown oldest first.
        for m in [
            msg("c", 3_000, "alice", json!({})),
            msg("a", 0, "alice", json!({})),
            msg("j", 2_000, "carol", json!({"t": "uj", "msg": "carol"})),
            msg("mine", 1_800, "me", json!({})),
            msg("b", 1_000, "alice", json!({})),
        ] {
            ws.apply_message(m);
        }
        let s = snap(&ws);
        assert_eq!(s.rid, "r");
        assert_eq!(ids(&s), ["a", "b", "mine", "c"]);
        // `ls` is T0+1.5 s: the first unread is the hidden join, so the
        // divider goes above the next shown row (`mine` is the user's own).
        assert_eq!(s.unread_divider_id.as_deref(), Some("c"));
        assert!(s.has_more_before);
        assert!(!s.loading_before);
        assert_eq!(s.history_error, None);
        assert_eq!(s.typing, None);

        let (cursor, ticket) = ws.begin_load_older_ticket("r").unwrap();
        let loading = snap(&ws);
        assert!(loading.loading_before);
        assert_ne!(loading.version, s.version);
        assert_eq!(loading.epoch, s.epoch);
        assert!(ws.finish_load_older_ticket("r", ticket, cursor, Err("timed out".into())));
        let failed = snap(&ws);
        assert!(!failed.loading_before);
        assert_eq!(
            failed.history_error,
            Some(ErrorInfo {
                kind: ErrorKind::Internal,
                reason: Some("timed out".into())
            })
        );
        let mut input = Snap::new(&ws);
        input.history_error = Some(ErrorInfo {
            kind: ErrorKind::Timeout,
            reason: None,
        });
        assert_eq!(
            input.take().unwrap().history_error,
            input.history_error.clone()
        );

        // A reset replaces the timeline: a new epoch.
        ws.reset_room_timelines("r");
        let reset = snap(&ws);
        assert_ne!(reset.epoch, s.epoch);
        assert!(reset.rows.is_empty());
        assert_eq!(reset.unread_divider_id, None);
        // So does closing and opening the room again.
        ws.close_room("r");
        assert!(Snap::new(&ws).take().is_none());
        ws.open_room("r");
        assert_ne!(snap(&ws).epoch, reset.epoch);
    }

    #[test]
    fn epoch_folds_both_parts() {
        let mut ws = open();
        let e0 = snap(&ws).epoch;
        let (id, resets) = ws.timeline("r").unwrap().epoch();
        assert_eq!(e0, (id << 32) + resets);
        ws.reset_room_timelines("r");
        assert_eq!(snap(&ws).epoch, e0 + 1);
    }

    #[test]
    fn header_and_send_availability() {
        let s = snap(&open());
        assert_eq!(
            s.header,
            RoomHeader {
                name: "general".into(),
                kind: RoomKind::Channel,
                avatar_url: "https://chat.example.com/avatar/room/r?size=128".into(),
                topic: Some("Release notes and plans".into()),
                send: SendAvailability::Allowed,
                can_react: true,
                dm_status: None,
            }
        );

        let with = |room: Value, sub: Option<Value>, settings: &[(&str, Value)]| {
            let mut ws = workspace(Some(room), sub);
            for (id, v) in settings {
                setting(&mut ws, id, v.clone());
            }
            ws.open_room("r");
            snap(&ws).header.send
        };
        let patch = |base: Value, extra: Value| {
            let mut v = base;
            for (k, val) in extra.as_object().unwrap() {
                v[k] = val.clone();
            }
            v
        };
        let room = |extra: Value| patch(room_json(), extra);
        let sub = |extra: Value| Some(patch(sub_json(), extra));
        assert_eq!(
            with(room(json!({})), None, &[]),
            SendAvailability::NotJoined
        );
        assert_eq!(
            with(room(json!({"archived": true})), sub(json!({})), &[]),
            SendAvailability::Archived
        );
        assert_eq!(
            with(room(json!({"muted": ["me"]})), sub(json!({})), &[]),
            SendAvailability::Muted
        );
        assert_eq!(
            with(room(json!({"ro": true})), sub(json!({})), &[]),
            SendAvailability::ReadOnly
        );
        assert_eq!(
            with(room(json!({})), sub(json!({"blocker": true})), &[]),
            SendAvailability::YouBlocked
        );
        assert_eq!(
            with(room(json!({})), sub(json!({"blocked": true})), &[]),
            SendAvailability::BlockedByPartner
        );
        // Room state first: an archived encrypted room is archived.
        let e2e_on = [
            ("E2E_Enable", json!(true)),
            ("E2E_Allow_Unencrypted_Messages", json!(false)),
        ];
        assert_eq!(
            with(
                room(json!({"archived": true, "encrypted": true})),
                sub(json!({})),
                &e2e_on
            ),
            SendAvailability::Archived
        );
        assert_eq!(
            with(room(json!({"encrypted": true})), sub(json!({})), &e2e_on),
            SendAvailability::EncryptionRequired
        );
        // Even where the server allows unencrypted messages.
        assert_eq!(
            with(
                room(json!({"encrypted": true})),
                sub(json!({})),
                &[
                    ("E2E_Enable", json!(true)),
                    ("E2E_Allow_Unencrypted_Messages", json!(true)),
                ]
            ),
            SendAvailability::EncryptionRequired
        );
        // E2E off on the server: plain.
        assert_eq!(
            with(
                room(json!({"encrypted": true})),
                sub(json!({})),
                &[("E2E_Enable", json!(false))]
            ),
            SendAvailability::Allowed
        );

        // A direct message: the partner's name, avatar and presence.
        let mut ws = workspace(
            Some(json!({"_id": "r", "t": "d", "usernames": ["me", "bob"]})),
            Some(
                json!({"_id": "s", "rid": "r", "t": "d", "name": "bob", "fname": "Bob B",
                        "u": {"_id": "me", "username": "me"}}),
            ),
        );
        ws.open_room("r");
        let h = snap(&ws).header;
        assert_eq!(h.name, "bob");
        assert_eq!(h.kind, RoomKind::Direct);
        assert_eq!(h.avatar_url, "https://chat.example.com/avatar/bob?size=128");
        assert_eq!(h.dm_status, Some(PresenceStatus::Offline));
        assert_eq!(h.topic, None);
        let mut real = Snap::new(&ws);
        real.real_names = Some(true);
        assert_eq!(real.take().unwrap().header.name, "Bob B");

        // A room not synced yet (opened from a link): its id, as a channel.
        let mut ws = workspace(None, None);
        ws.open_room("r");
        assert_eq!(
            snap(&ws).header,
            RoomHeader {
                name: "r".into(),
                kind: RoomKind::Channel,
                avatar_url: "https://chat.example.com/avatar/room/r?size=128".into(),
                topic: None,
                send: SendAvailability::NotJoined,
                can_react: false,
                dm_status: None,
            }
        );
    }

    #[test]
    fn typing_lines() {
        let mut ws = open();
        let now = Instant::now();
        let mut act = |user: &str, what: &str| {
            ws.apply_user_activity_at("r", user, &[what.to_owned()], None, now);
        };
        act("me", "user-typing");
        act("ali\u{202E}ce", "user-recording");
        let line = |ws: &Workspace| snap(ws).typing;
        assert_eq!(
            line(&ws),
            Some(LocalizedText::new("typing.recording").arg("names", text("alice")))
        );
        ws.apply_user_activity_at("r", "bob", &["user-uploading".into()], None, now);
        // Recording wins over uploading.
        assert_eq!(
            line(&ws),
            Some(
                LocalizedText::new("typing.recording_many").localized(
                    "names",
                    LocalizedText::new("typing.and")
                        .text("first", "alice")
                        .text("last", "bob")
                )
            )
        );
        for u in ["ali\u{202E}ce", "bob"] {
            ws.apply_user_activity_at("r", u, &[], None, now);
        }
        ws.apply_user_activity_at("r", "bob", &["user-uploading".into()], None, now);
        assert_eq!(
            line(&ws),
            Some(LocalizedText::new("typing.uploading").arg("names", text("bob")))
        );
        for u in ["carol", "dave"] {
            ws.apply_user_activity_at("r", u, &["user-typing".into()], None, now);
        }
        assert_eq!(
            line(&ws),
            Some(
                LocalizedText::new("typing.typing_many").localized(
                    "names",
                    LocalizedText::new("typing.and")
                        .text("first", "bob, carol")
                        .text("last", "dave")
                )
            )
        );
        for u in ["erin", "frank"] {
            ws.apply_user_activity_at("r", u, &["user-typing".into()], None, now);
        }
        assert_eq!(
            line(&ws),
            Some(
                LocalizedText::new("typing.typing_many").localized(
                    "names",
                    LocalizedText::new("typing.and_others")
                        .text("first", "bob, carol, dave")
                        .count("count", 2)
                )
            )
        );
    }

    /// Every system key `describe` can return is among the samples the
    /// locale test checks.
    #[test]
    fn locale_samples_cover_every_system_key() {
        let mut keys = std::collections::BTreeSet::new();
        fn walk(t: &LocalizedText, keys: &mut std::collections::BTreeSet<String>) {
            keys.insert(t.key.clone());
            for a in &t.args {
                if let TextValue::Localized { value } = &a.value {
                    walk(value, keys);
                }
            }
        }
        for t in locale_samples() {
            walk(&t, &mut keys);
        }
        for k in system_text::KEYS {
            assert!(keys.contains(*k), "{k} is never emitted by the samples");
        }
        assert!(keys.contains("typing.and_others"));
    }

    /// Every text argument, label and URL of a snapshot, recursively.
    fn labels(s: &TimelineSnapshot) -> Vec<String> {
        fn args(t: &LocalizedText, out: &mut Vec<String>) {
            for a in &t.args {
                match &a.value {
                    TextValue::Text { value } => out.push(value.clone()),
                    TextValue::Localized { value } => args(value, out),
                    TextValue::Count { .. } => {}
                }
            }
        }
        let mut out = vec![s.header.name.clone(), s.header.avatar_url.clone()];
        out.extend(s.header.topic.clone());
        if let Some(t) = &s.typing {
            args(t, &mut out);
        }
        for r in &s.rows {
            out.push(r.author.name.clone());
            out.extend(r.author.username.clone());
            out.extend(r.author.avatar_url.clone());
            for a in &r.attachments {
                match &a.content {
                    AttachmentContent::Image {
                        url,
                        full_url,
                        name,
                        ..
                    } => out.extend(
                        [url.clone(), full_url.clone()]
                            .into_iter()
                            .chain(name.clone()),
                    ),
                    AttachmentContent::File { url, name, .. } => {
                        out.extend(std::iter::once(url.clone()).chain(name.clone()));
                    }
                    AttachmentContent::Quote {
                        author, avatar_url, ..
                    } => out.extend(std::iter::once(author.clone()).chain(avatar_url.clone())),
                    AttachmentContent::Card {
                        title,
                        link,
                        author,
                        ..
                    } => out.extend(title.iter().chain(link).chain(author).cloned()),
                    AttachmentContent::LinkPreview {
                        url,
                        title,
                        description,
                        site,
                    } => out.extend(
                        std::iter::once(url.clone())
                            .chain(title.clone())
                            .chain(description.clone())
                            .chain(site.clone()),
                    ),
                    AttachmentContent::Removed => {}
                }
            }
            match &r.body {
                MessageBody::System { text } => args(text, &mut out),
                // Every span's text (mentions, link-host hints), link and
                // emoji image.
                MessageBody::Rich { text } => {
                    for s in text.blocks.iter().flat_map(|b| &b.spans) {
                        out.push(s.text.clone());
                        out.extend(s.link.clone());
                        out.extend(s.emoji.as_ref().and_then(|e| e.image_url.clone()));
                    }
                }
                _ => {}
            }
        }
        out
    }

    #[test]
    fn labels_carry_no_bidi_controls_or_tokens() {
        const SECRET: &str = "s3cr3t-auth-token";
        let mut ws = workspace(
            Some(
                json!({"_id": "r", "t": "p", "name": "g\u{202E}rp", "fname": "Gr\u{2067}oup",
                        "topic": "\u{202D}topic"}),
            ),
            Some(
                json!({"_id": "s", "rid": "r", "t": "p", "name": "g\u{202E}rp",
                        "fname": "Gr\u{2067}oup", "u": {"_id": "me", "username": "me"}}),
            ),
        );
        setting(
            &mut ws,
            "UI_Allow_room_names_with_special_chars",
            json!(true),
        );
        ws.open_room("r");
        ws.apply_message(msg(
            "sys",
            0,
            "e\u{202E}ve",
            json!({"t": "room_changed_topic", "msg": "\u{2066}new topic"}),
        ));
        ws.apply_message(msg(
            "m",
            100,
            "e\u{202E}ve",
            json!({
                "md": [{"type": "PARAGRAPH", "value": [
                    {"type": "MENTION_USER", "value": {"type": "PLAIN_TEXT", "value": "bob"}},
                    {"type": "LINK", "value": {
                        "src": {"type": "PLAIN_TEXT", "value": "https://example.org/a"},
                        "label": [{"type": "PLAIN_TEXT", "value": "https://bank.example"}]
                    }}
                ]}],
                "mentions": [{"_id": "b", "username": "bob", "name": "B\u{202E}ob"}],
                // A credential the conversion must never carry into a label.
                "attachments": [{
                    "title": "f\u{202E}gnp.exe",
                    "image_url": format!("/file-upload/x/a.png?rc_uid=me&rc_token={SECRET}"),
                    "title_link": format!("/file-upload/x/a.png?rc_token={SECRET}")
                }]
            }),
        ));
        let planted = &ws.timeline("r").unwrap().get("m").unwrap().message;
        assert!(format!("{planted:?}").contains(SECRET));
        ws.apply_user_activity_at(
            "r",
            "m\u{2068}allory",
            &["user-typing".into()],
            None,
            Instant::now(),
        );
        for real_names in [false, true] {
            let mut input = Snap::new(&ws);
            input.real_names = Some(real_names);
            let s = input.take().unwrap();
            let all = labels(&s);
            assert!(all.len() > 8, "{all:?}");
            for l in &all {
                assert!(
                    !l.chars()
                        .any(|c| matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')),
                    "{l:?}"
                );
                for secret in [SECRET, "rc_token", "rc_uid", "X-Auth-Token", "token="] {
                    assert!(!l.contains(secret), "{l:?}");
                }
            }
        }
    }

    /// What a row's content weighs: its text and its attachments.
    fn content_weight(r: &MessageRow) -> usize {
        let body = match &r.body {
            MessageBody::Rich { text } => weight(text),
            _ => 0,
        };
        body + r
            .attachments
            .iter()
            .map(super::super::attachment::attachment_weight)
            .sum::<usize>()
    }

    /// The heaviest message as far as the rendered size goes: a body and
    /// sixteen cards of the re-review's link probe (a target of just under
    /// 8 KiB in each of 2000 label spans: 16.2 MB each before the meter, 63
    /// times a text's bound; 275 MB for the message).
    fn heavy(id: &str, offset_ms: i64) -> Message {
        let label: Vec<Value> = (0..2000)
            .map(|_| json!({"type": "PLAIN_TEXT", "value": "x"}))
            .collect();
        let link = json!([{"type": "PARAGRAPH", "value": [{"type": "LINK", "value": {
            "src": {"type": "PLAIN_TEXT", "value": crate::dto::rich::tests::long_target()},
            "label": label}}]}]);
        let cards: Vec<Value> = (0..16).map(|_| json!({"title": "c", "md": link})).collect();
        msg(
            id,
            offset_ms,
            "mallory",
            json!({"msg": "", "md": link, "attachments": cards}),
        )
    }

    /// One row's content weighs at most `MAX_ROW_WEIGHT` with [`heavy`]
    /// messages; a snapshot of 24 of them and an ordinary long message at
    /// most `rows * ROW_ALLOWANCE + PUBLISH_POOL`, and the ordinary row is
    /// the same as without them.
    #[test]
    fn rows_and_publishes_are_bounded() {
        use crate::dto::lowered;
        let worst = |i: i64| heavy(&format!("w{i:02}"), 10 + i);
        let text = crate::dto::rich::tests::ordinary_long_text();
        let tree = rustket_core::markdown::parse(&text);
        let mut ws = open();
        ws.apply_message(msg(
            "ordinary",
            0,
            "alice",
            json!({"msg": text, "md": tree}),
        ));
        let alone = row(&snap(&ws), "ordinary").clone();
        ws.apply_message(worst(0));
        let s = snap(&ws);
        let one = row(&s, "w00");
        let content = content_weight(one);
        assert!(content <= MAX_ROW_WEIGHT, "{content}");
        let bytes = lowered(one.clone());
        assert!(bytes <= MAX_ROW_WEIGHT + 1024, "{bytes}");
        eprintln!("one worst row: content {content}, row {bytes} bytes");
        for i in 1..24 {
            ws.apply_message(worst(i));
        }
        let s = snap(&ws);
        let rows = s.rows.len();
        assert_eq!(rows, 25);
        let content: usize = s.rows.iter().map(content_weight).sum();
        assert!(content <= rows * ROW_ALLOWANCE + PUBLISH_POOL, "{content}");
        let bytes = lowered(s.clone());
        assert!(
            bytes <= rows * (ROW_ALLOWANCE + 1024) + PUBLISH_POOL + 4096,
            "{bytes}"
        );
        eprintln!("25 rows: content {content}, snapshot {bytes} bytes");
        // The newest rows drew on the pool, every row is cut cleanly, and
        // the ordinary one is whole.
        assert_eq!(content_weight(row(&s, "w23")), content_weight(one));
        // Each row within exactly its own limit: the allowance plus what the
        // newer rows left of the pool (a cut ends before a span whose link
        // does not fit, so the older rows share a few KiB). This guards the
        // pool's rule row by row; the order inside a row is guarded by the
        // C3 tests below.
        let mut pool = PUBLISH_POOL;
        for r in s.rows.iter().rev() {
            let limit = MAX_ROW_WEIGHT.min(ROW_ALLOWANCE + pool);
            let w = content_weight(r);
            assert!(w <= limit, "{}: {w} > {limit}", r.id);
            pool -= w.saturating_sub(ROW_ALLOWANCE);
        }
        assert!(above_allowance(&s) <= PUBLISH_POOL);
        assert_eq!(row(&s, "ordinary"), &alone);
    }

    /// What the rows of `s` weigh above their allowance: what they took from
    /// the pool.
    fn above_allowance(s: &TimelineSnapshot) -> usize {
        s.rows
            .iter()
            .map(|r| content_weight(r).saturating_sub(ROW_ALLOWANCE))
            .sum()
    }

    /// `msg` with an uploaded picture of `bytes` bytes of address (twice:
    /// the thumbnail and the original) named `name`.
    fn picture(name: &str, path_len: usize) -> Value {
        let path = format!("/file-upload/{}", "p".repeat(path_len - 13));
        json!({"type": "file", "title": name, "image_url": path, "title_link": path,
               "image_type": "image/png"})
    }

    /// C3: a dense message (5000 units of emoji and spaces, 81 647 bytes of
    /// text) with one picture, behind 9 newer rows of the most a row may
    /// weigh, which spend the publish's pool: its body is cut to its
    /// allowance with the mark, and its picture is there (the attachments
    /// without their texts are charged before the body).
    #[test]
    fn a_dense_message_behind_heavy_rows_keeps_its_picture() {
        use crate::dto::lowered;
        let (text, tree) = crate::dto::rich::tests::dense();
        let mut ws = open();
        ws.apply_message(msg(
            "dense",
            0,
            "alice",
            json!({"msg": text, "md": tree, "attachments": [picture("cat.png", 40)]}),
        ));
        for i in 1..=9 {
            ws.apply_message(heavy(&format!("h{i}"), 10 + i));
        }
        let s = snap(&ws);
        let r = row(&s, "dense");
        let MessageBody::Rich { text: body } = &r.body else {
            panic!("{:?}", r.body);
        };
        let last = body.blocks.last().and_then(|b| b.spans.last());
        assert_eq!(
            last.map(|s| s.text.as_str()),
            Some("…"),
            "cut with the mark"
        );
        assert!(matches!(
            &r.attachments[..],
            [Attachment {
                depth: 0,
                content: AttachmentContent::Image { name: Some(n), .. }
            }] if n == "cat.png"
        ));
        assert!(above_allowance(&s) <= PUBLISH_POOL);
        eprintln!(
            "dense behind 9 heavy rows: body {} bytes, row {} bytes",
            weight(body),
            lowered(r.clone())
        );
    }

    /// A 5 KB body and 32 pictures whose parts without a text weigh about
    /// 16 KiB each: as the only heavy row, and behind 9 heavy rows, the body
    /// is whole, the pictures kept are the first ones and take at most half
    /// of the row's limit, and the row is within its bound.
    #[test]
    fn attachments_take_at_most_half_a_row() {
        use crate::dto::lowered;
        let body = "word ".repeat(1000);
        let pictures: Vec<Value> = (0..32)
            .map(|i| picture(&format!("p{i:02}"), 8_100))
            .collect();
        let m = || {
            msg(
                "pics",
                0,
                "alice",
                json!({"msg": body, "attachments": pictures}),
            )
        };
        let one = |s: &TimelineSnapshot| {
            let r = row(s, "pics").clone();
            let MessageBody::Rich { text } = &r.body else {
                panic!("{:?}", r.body);
            };
            assert_eq!(text, &crate::dto::rich::plain(&body), "the body is whole");
            let names: Vec<String> = r
                .attachments
                .iter()
                .map(|a| match &a.content {
                    AttachmentContent::Image { name, .. } => name.clone().unwrap(),
                    other => panic!("{other:?}"),
                })
                .collect();
            let prefix: Vec<String> = (0..names.len()).map(|i| format!("p{i:02}")).collect();
            assert_eq!(names, prefix, "the first ones");
            let each = super::super::attachment::attachment_weight(&r.attachments[0]);
            assert!((16_000..16_384).contains(&each), "{each}");
            (r, each)
        };
        let mut ws = open();
        ws.apply_message(m());
        let s = snap(&ws);
        let (alone, each) = one(&s);
        let fixed = alone.attachments.len() * each;
        assert_eq!(alone.attachments.len(), MAX_ROW_WEIGHT / 2 / each);
        assert!(fixed <= MAX_ROW_WEIGHT / 2);
        assert!(content_weight(&alone) <= MAX_ROW_WEIGHT);
        eprintln!(
            "alone: {} pictures of {each} bytes, row {} bytes",
            alone.attachments.len(),
            lowered(alone.clone())
        );
        for i in 1..=9 {
            ws.apply_message(heavy(&format!("h{i}"), 10 + i));
        }
        let s = snap(&ws);
        let (behind, _) = one(&s);
        assert!(behind.attachments.len() * each <= MAX_ROW_WEIGHT / 2);
        assert!(behind.attachments.len() < alone.attachments.len());
        assert!(above_allowance(&s) <= PUBLISH_POOL);
        eprintln!(
            "behind heavy rows: {} pictures, row {} bytes",
            behind.attachments.len(),
            lowered(behind.clone())
        );
    }

    const MIB: usize = 1 << 20;

    /// A message whose id is longer than 255 bytes is not shown; one of
    /// 255 bytes is. Before: a 4 MiB id was 4 194 446 bytes of row in every
    /// publish.
    #[test]
    fn overlong_ids_are_not_shown() {
        use crate::dto::lowered;
        let mut ws = open();
        for (len, at) in [(255, 0), (256, 100), (4 * MIB, 200)] {
            ws.apply_message(msg(&"i".repeat(len), at, "bob", json!({})));
        }
        // A sender whose id is longer than an id may be.
        ws.apply_message(msg(
            "from-long",
            300,
            "bob",
            json!({"u": {"_id": "u".repeat(256), "username": "bob"}}),
        ));
        let s = snap(&ws);
        assert_eq!(ids(&s), ["i".repeat(255)]);
        let bytes = lowered(s.clone());
        assert!(bytes < 2048, "{bytes}");
        eprintln!("snapshot with 4 MiB and 256-byte ids: {bytes} bytes");
    }

    /// Names, an alias and an avatar address of a megabyte each: the names
    /// are cut to 300 characters, the address is ignored.
    #[test]
    fn author_fields_are_bounded() {
        use crate::dto::lowered;
        let mut ws = open();
        let big = "n".repeat(MIB);
        ws.apply_message(msg(
            "real",
            0,
            "bob",
            json!({"u": {"_id": "id-bob", "username": "bob", "name": big}}),
        ));
        ws.apply_message(msg("alias", 100, "bob", json!({"alias": big})));
        ws.apply_message(msg(
            "avatar",
            200,
            "bob",
            json!({"avatar": format!("/avatar/{big}")}),
        ));
        ws.apply_message(msg(
            "username",
            300,
            "x",
            json!({"u": {"_id": "id-x", "username": big}}),
        ));
        let mut real = Snap::new(&ws);
        real.real_names = Some(true);
        let s = real.take().unwrap();
        let cut = format!("{}…", "n".repeat(MAX_LABEL - 1));
        assert_eq!(row(&s, "real").author.name, cut);
        assert_eq!(row(&s, "alias").author.name, cut);
        assert_eq!(
            row(&s, "avatar").author.avatar_url.as_deref(),
            Some("https://chat.example.com/avatar/bob?size=128"),
            "the user's own picture instead"
        );
        let long = &row(&s, "username").author;
        assert_eq!(long.username.as_deref(), Some(cut.as_str()));
        assert_eq!(
            long.avatar_url.as_deref(),
            Some("https://chat.example.com/avatar/uid/id-x?size=128"),
            "by id: the name is too long for an address"
        );
        for id in ["real", "alias", "avatar", "username"] {
            let bytes = lowered(row(&s, id).clone());
            assert!(bytes < 1024, "{id}: {bytes}");
            eprintln!("{id} of a megabyte: row {bytes} bytes");
        }
    }

    /// 6564 reactions, 20 of them the user's own (late in key order) and one
    /// of them with a key longer than 255 bytes: 50 are listed, the user's
    /// own among them, sorted by key, and the rest is counted (the long key
    /// too). Before: 324 856 bytes of row for every known emoji.
    #[test]
    fn reactions_are_bounded() {
        use crate::dto::lowered;
        let mut reactions = serde_json::Map::new();
        for i in 0..6563 {
            let who = if (6100..6500).contains(&i) && i % 20 == 0 {
                "me"
            } else {
                "bob"
            };
            reactions.insert(format!(":e{i:04}:"), json!({"usernames": [who]}));
        }
        reactions.insert(
            format!(":{}:", "k".repeat(300)),
            json!({"usernames": ["me"]}),
        );
        reactions.insert(":nobody:".into(), json!({"usernames": []}));
        let mut ws = open();
        ws.apply_message(msg("m", 0, "bob", json!({"reactions": reactions})));
        let s = snap(&ws);
        let r = row(&s, "m");
        assert_eq!(r.reactions.len(), MAX_REACTIONS);
        assert_eq!(r.more_reactions, 6514);
        let mine: Vec<&str> = r
            .reactions
            .iter()
            .filter(|x| x.mine)
            .map(|x| x.key.as_str())
            .collect();
        assert_eq!(mine.len(), 20, "{mine:?}");
        assert!(r.reactions.windows(2).all(|w| w[0].key < w[1].key));
        assert_eq!(r.reactions[0].key, ":e0000:");
        assert_eq!(r.reactions[29].key, ":e0029:");
        assert!(r.reactions.iter().all(|x| x.key.len() <= 255));
        let bytes = lowered(r.clone());
        assert!(bytes < 4096, "{bytes}");
        eprintln!("6564 reactions: row {bytes} bytes");
    }

    /// A topic changed to 4 MiB of text: the system message's argument is
    /// one line of at most 1000 characters; so is the header's topic.
    #[test]
    fn topics_are_bounded() {
        use crate::dto::lowered;
        let topic = "t ".repeat(2 * MIB);
        let mut ws = workspace(
            Some(json!({"_id": "r", "t": "c", "name": "general", "topic": topic})),
            Some(sub_json()),
        );
        ws.open_room("r");
        ws.apply_message(msg(
            "sys",
            0,
            "bob",
            json!({"t": "room_changed_topic", "msg": topic}),
        ));
        let s = snap(&ws);
        let line: String = "t ".repeat(MAX_LINE).chars().take(MAX_LINE - 1).collect();
        let line = format!("{line}…");
        let MessageBody::System { text } = &row(&s, "sys").body else {
            panic!()
        };
        let value = text
            .args
            .iter()
            .find_map(|a| match &a.value {
                TextValue::Text { value } if a.name == "value" => Some(value.clone()),
                _ => None,
            })
            .unwrap();
        assert_eq!(value.chars().count(), MAX_LINE);
        assert_eq!(value, line);
        assert_eq!(s.header.topic.as_deref(), Some(line.as_str()));
        let bytes = lowered(row(&s, "sys").clone());
        assert!(bytes < 2048, "{bytes}");
        let header = lowered(s.header.clone());
        assert!(header < 2048, "{header}");
        eprintln!("4 MiB topic: system row {bytes} bytes, header {header} bytes");
    }

    /// A system message of a megabyte type no one knows: the unknown-type
    /// text names the type's head (a line of [`MAX_LINE`] characters), cut
    /// before it is copied.
    #[test]
    fn an_overlong_system_type_shows_its_head() {
        let mut ws = open();
        let kind = "k".repeat(MIB);
        ws.apply_message(msg("sys", 0, "bob", json!({"t": kind})));
        let s = snap(&ws);
        let MessageBody::System { text } = &row(&s, "sys").body else {
            panic!()
        };
        assert_eq!(text.key, "room_render.sys.unknown");
        let shown = text
            .args
            .iter()
            .find_map(|a| match &a.value {
                TextValue::Text { value } if a.name == "kind" => Some(value.clone()),
                _ => None,
            })
            .unwrap();
        assert_eq!(shown, label(&kind, MAX_LINE));
        assert_eq!(shown.chars().count(), MAX_LINE);
    }

    /// A direct message with a partner whose user name is a megabyte: the
    /// header's name is cut, its picture is the room's; a typing line with a
    /// megabyte name is cut too.
    #[test]
    fn header_and_typing_names_are_bounded() {
        use crate::dto::lowered;
        let big = "b".repeat(MIB);
        let mut ws = workspace(
            Some(json!({"_id": "r", "t": "d", "usernames": ["me", big]})),
            Some(
                json!({"_id": "s", "rid": "r", "t": "d", "name": big, "fname": big,
                        "u": {"_id": "me", "username": "me"}}),
            ),
        );
        ws.open_room("r");
        ws.apply_user_activity_at("r", &big, &["user-typing".into()], None, Instant::now());
        let s = snap(&ws);
        let cut = format!("{}…", "b".repeat(MAX_LABEL - 1));
        assert_eq!(s.header.name, cut);
        assert_eq!(
            s.header.avatar_url,
            "https://chat.example.com/avatar/room/r?size=128"
        );
        assert_eq!(
            s.typing,
            Some(LocalizedText::new("typing.typing").arg("names", text(&cut)))
        );
        let bytes = lowered(s.clone());
        assert!(bytes < 2048, "{bytes}");
        eprintln!("DM with a megabyte name, typing: snapshot {bytes} bytes");
    }

    /// `ts_far_ascii` of check 4: 32 cards, each a text of 250 001
    /// characters whose tree is one timestamp with the range `[250000,
    /// 250001]`. What a card's tree encodes to reach the range is charged
    /// to the row, so at most `MAX_ROW_WEIGHT / 250 001 + 1` cards read
    /// their range and show its text; the others show the date.
    #[test]
    fn far_timestamp_ranges_are_charged_to_the_row() {
        let tree = json!([{"type": "PARAGRAPH", "value": [{"type": "TIMESTAMP",
            "value": {"timestamp": "1794067677", "format": "t"},
            "fallback": [250_000, 250_001]}]}]);
        let mut text = "a".repeat(250_000);
        text.push('b');
        let cards: Vec<Value> = (0..32)
            .map(|_| json!({"title": "c", "text": text, "md": tree}))
            .collect();
        let mut ws = open();
        ws.apply_message(msg(
            "x",
            100,
            "mallory",
            json!({"msg": "", "attachments": cards}),
        ));
        let s = snap(&ws);
        let r = row(&s, "x");
        let shown: Vec<String> = r
            .attachments
            .iter()
            .filter_map(|a| match &a.content {
                AttachmentContent::Card { text: Some(t), .. } => {
                    Some(t.blocks[0].spans[0].text.clone())
                }
                _ => None,
            })
            .collect();
        let read = shown.iter().filter(|t| *t == "b").count();
        let dates = shown.iter().filter(|t| t.starts_with("2026-")).count();
        assert!(read >= 1, "{shown:?}");
        assert!(read <= MAX_ROW_WEIGHT / 250_001 + 1, "{read}");
        assert_eq!(read + dates, 32, "{shown:?}");
        assert!(content_weight(r) <= MAX_ROW_WEIGHT);
        eprintln!("32 far ranges: {read} read, {dates} dates");
    }

    /// The header is drawn as the room's room-list row (the core's
    /// `room_list::item`) without that row's preview: for each kind of
    /// room, with real names off and on, its name, kind, picture and
    /// presence are the item's. The cases include where the two rules could
    /// part: a DM whose room names another partner than its subscription, a
    /// DM with oneself, a partner who is away, and a partner name too long
    /// for an address in a room with a picture etag. The test sees only the
    /// output: it guards that the header's own rule matches the core's, not
    /// the work left out (a header built through `item` passes it too), so
    /// the last message is short: a heavy one would prove nothing here.
    #[test]
    fn header_is_the_room_list_item_without_its_preview() {
        use rocketchat::models::UserStatus;
        use rustket_core::room_list::RoomListOptions;
        let last = json!({"_id": "l", "rid": "r", "msg": "last", "ts": ts(0),
            "u": {"_id": "id-bob", "username": "bob"}});
        let sub = |t: &str, name: &str, fname: &str| {
            json!({"_id": "s", "rid": "r", "t": t, "name": name, "fname": fname,
                   "u": {"_id": "me", "username": "me"}})
        };
        let long = "l".repeat(300);
        let mut seen = Vec::new();
        let cases = [
            (
                json!({"_id": "r", "t": "c", "name": "general", "fname": "General"}),
                sub("c", "general", "General"),
            ),
            (
                json!({"_id": "r", "t": "p", "name": "secret", "avatarETag": "e1"}),
                sub("p", "secret", "Secret"),
            ),
            (
                json!({"_id": "r", "t": "d", "usernames": ["me", "bob"]}),
                sub("d", "bob", "Bob B"),
            ),
            (
                json!({"_id": "r", "t": "d", "usernames": ["me", "bob"]}),
                sub("d", "robert", "Robert R"),
            ),
            (
                json!({"_id": "r", "t": "d", "usernames": ["me"]}),
                sub("d", "me", "Me M"),
            ),
            (
                json!({"_id": "r", "t": "d", "usernames": ["me", long], "avatarETag": "e1"}),
                sub("d", &long, "Long L"),
            ),
            (
                json!({"_id": "r", "t": "d", "usernames": ["bob", "me", "carol"],
                       "uids": ["id-bob", "me", "id-carol"]}),
                sub("d", "bob, carol", "Bob B, Carol C"),
            ),
            (
                json!({"_id": "r", "t": "d"}),
                sub("d", "me, dave", "Dave D"),
            ),
            (
                json!({"_id": "r", "t": "p", "name": "x", "prid": "p0", "fname": "A talk"}),
                sub("p", "x", "A talk"),
            ),
            (
                json!({"_id": "r", "t": "c", "name": "crew", "teamMain": true, "teamId": "t1"}),
                sub("c", "crew", "Crew"),
            ),
        ];
        for (mut room, sub) in cases {
            room["lastMessage"] = last.clone();
            let mut ws = workspace(Some(room), Some(sub));
            ws.apply_user_status("id-bob", Some("bob"), UserStatus::Away, None);
            ws.apply_user_status("id-dave", Some("dave"), UserStatus::Busy, None);
            ws.open_room("r");
            for real_names in [false, true] {
                let mut snap = Snap::new(&ws);
                snap.real_names = Some(real_names);
                let h = snap.take().unwrap().header;
                let opts = RoomListOptions {
                    use_real_names: real_names,
                    ..RoomListOptions::default()
                };
                let item = core_list::item(&ws, ws.room("r").unwrap(), &opts);
                assert!(item.preview.is_some());
                let want = (
                    label(&item.display_name, MAX_LABEL),
                    RoomKind::from(item.kind),
                    avatar_url(&server(), &item.avatar, "r"),
                    item.dm_status.map(PresenceStatus::from),
                );
                seen.push((h.avatar_url.clone(), h.dm_status));
                assert_eq!((h.name, h.kind, h.avatar_url, h.dm_status), want);
            }
        }
        // The cases reach what they are for.
        assert!(seen.contains(&(
            "https://chat.example.com/avatar/bob?size=128".into(),
            Some(PresenceStatus::Away)
        )));
        assert!(seen.iter().any(|(_, s)| *s == Some(PresenceStatus::Busy)));
        assert!(seen.contains(&(
            "https://chat.example.com/avatar/room/r?size=128".into(),
            Some(PresenceStatus::Offline)
        )));
    }

    /// `msg` with `n` attachments nested one in another.
    fn nested(n: usize) -> String {
        let mut inner = String::from(r#"{"text":"leaf"}"#);
        for _ in 1..n {
            inner = format!(r#"{{"text":"q","attachments":[{inner}]}}"#);
        }
        let ts = serde_json::to_string(&ts(100)).unwrap();
        format!(
            r#"{{"_id":"deep","rid":"r","msg":"x","ts":{ts},"_updatedAt":{ts},
                "u":{{"_id":"id-bob","username":"bob"}},"attachments":[{inner}]}}"#
        )
    }

    /// The deepest message `serde_json` accepts (63 nested attachments; 64
    /// pass its nesting limit) is parsed, as text and through a `Value` as
    /// the DDP client does, published and dropped on a thread of a third of
    /// the runtime's stack size: the runtime keeps at least three times what
    /// it needs. Of the shapes measured it needs the most (see
    /// [`crate::runtime::THREAD_STACK`]).
    #[test]
    fn the_deepest_message_fits_the_runtime_stack() {
        assert!(serde_json::from_str::<Message>(&nested(64)).is_err());
        let json = nested(63);
        std::thread::Builder::new()
            .stack_size(crate::runtime::THREAD_STACK / 3)
            .spawn(move || {
                let direct: Message = serde_json::from_str(&json).unwrap();
                let v: Value = serde_json::from_str(&json).unwrap();
                let m: Message = serde_json::from_value(v).unwrap();
                assert_eq!(m.id, direct.id);
                let mut ws = open();
                ws.apply_message(m);
                let s = snap(&ws);
                assert!(s.rows.iter().any(|r| r.id == "deep"));
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn asset_debug_hides_bytes() {
        let a = Asset {
            bytes: vec![1, 2, 3],
            content_type: Some("image/png".into()),
        };
        assert_eq!(
            format!("{a:?}"),
            "Asset { bytes: 3, content_type: Some(\"image/png\") }"
        );
    }
}
