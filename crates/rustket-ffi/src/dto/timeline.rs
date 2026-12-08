//! The timeline of an open room: a whole snapshot (header, message rows,
//! pagination, unread divider, typing line) built from the workspace by
//! [`snapshot`], and the values the `Room` object passes besides it.

use std::collections::HashMap;
use std::fmt;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::Instant;

use rocketchat::ServerUrl;
use rocketchat::models::{Message, MessageAttachment};
use rustket_core::Workspace;
use rustket_core::e2e::outgoing::{self, Mode};
use rustket_core::e2e::shown;
use rustket_core::emoji::ResolvedEmoji;
use rustket_core::own_state::{self, OwnState};
use rustket_core::permissions::{self, PostBlock};
use rustket_core::room_list::{self as core_list, Avatar, RoomListOptions};
use rustket_core::system_text::{self, Arg};
use rustket_core::timeline::{DeliveryState, Timeline, TimelineItem};
use rustket_core::typing::TypingLabel;

use super::account::PresenceStatus;
use super::rich::{RichContext, RichText, rich_text};
use super::room_list::{AVATAR_PX, PreviewKind, RoomKind, avatar_url};
use super::text::{LocalizedText, TextValue, sanitize_bidi};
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
    /// Loading the last older page failed; `Room.load_older` retries.
    pub history_error: Option<ErrorInfo>,
    /// Draw the "new messages" divider above the row with this id.
    pub unread_divider_id: Option<String>,
    /// "alice is typing…" under the timeline; `None` when nobody is.
    pub typing: Option<LocalizedText>,
}

/// The top bar of an open room.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RoomHeader {
    /// The display name, as the room list shows it.
    pub name: String,
    pub kind: RoomKind,
    /// Same-origin; needs the account's credentials (`Account.fetch_asset`).
    pub avatar_url: String,
    /// The room topic on one line.
    pub topic: Option<String>,
    /// Whether the composer may send, and why not.
    pub send: SendAvailability,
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
    /// `key`).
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
    /// Files and other attachments, one stub each, in order.
    pub attachments: Vec<AttachmentStub>,
    /// Attachments past the client's bounds that the row does not have: say
    /// "N more attachments are hidden" after the others (0: none).
    pub more_attachments: u32,
    /// A part of the message the client would show (files, link previews,
    /// interactive blocks) was too large and is missing: add a note.
    pub part_hidden: bool,
    /// Reactions, sorted by shortcode.
    pub reactions: Vec<ReactionStub>,
    pub delivery: Delivery,
}

/// Who sent a message.
#[derive(Debug, Clone, PartialEq, Eq, Hash, uniffi::Record)]
pub struct Author {
    /// Open the author's profile by this id.
    pub user_id: String,
    /// For display only: cleaned of bidi controls, so not an exact
    /// identifier.
    pub username: Option<String>,
    /// The name to show: an integration's alias, else the real name or the
    /// user name as configured. May be empty (a sender known only by id).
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
    /// Message text. `text_cut`: the text was longer than the client keeps
    /// and this is its beginning; add a note under it.
    Rich { text: RichText, text_cut: bool },
    /// A system message ("alice joined the room"): one line, drawn centred or
    /// dimmed, without the author header.
    System { text: LocalizedText },
    /// End-to-end encrypted and not decrypted, or with nothing to decrypt
    /// (its encrypted part was too large to keep): show a placeholder.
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

/// An attachment of a message (an upload, a quote, an integration's card).
#[derive(Debug, Clone, PartialEq, Eq, Hash, uniffi::Record)]
pub struct AttachmentStub {
    /// What it is (the host may draw an icon): `Image`, `Video`, `Audio`,
    /// `File` or `Attachment` (a quote or an integration's card).
    pub kind: PreviewKind,
    /// Its title or file name on one line.
    pub title: Option<String>,
}

/// One reaction under a message.
#[derive(Debug, Clone, PartialEq, Eq, Hash, uniffi::Record)]
pub struct ReactionStub {
    /// The Unicode emoji, or the `:shortcode:` of a custom emoji of the
    /// server or of an unknown one.
    pub emoji: String,
    /// How many users reacted with it.
    pub count: u32,
    /// The signed-in user is one of them.
    pub mine: bool,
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
    /// The server's `Content-Type`, if it sent one.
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
    let rows: Vec<MessageRow> = t
        .iter()
        .filter(|i| shown(&i.message))
        .map(|i| message_row(i, &cx))
        .collect();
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
        history_error,
        typing: ws
            .typing()
            .label(input.rid, None, input.now, ws.username())
            .map(|l| typing_text(&l)),
    })
}

/// Whether the timeline of `rid` shows a message: not a system message the
/// server's or the room's settings hide, nor a `command` message.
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
        m.t.as_deref() != Some("command")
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
            name: sanitize_bidi(rid).into_owned(),
            kind: RoomKind::Channel,
            avatar_url: avatar_url(
                url,
                &Avatar::Room {
                    rid: rid.to_owned(),
                    etag: None,
                },
            ),
            topic: None,
            send,
            dm_status: None,
        };
    };
    let opts = RoomListOptions {
        use_real_names: real_names,
        ..RoomListOptions::default()
    };
    let item = core_list::item(ws, entry, &opts);
    RoomHeader {
        name: sanitize_bidi(&item.display_name).into_owned(),
        kind: item.kind.into(),
        avatar_url: avatar_url(url, &item.avatar),
        topic: entry
            .room
            .as_ref()
            .and_then(|r| r.topic.as_deref())
            .map(|t| cut_line(t, HEADER_TOPIC_MAX_CHARS))
            .filter(|t| !t.is_empty()),
        send,
        dm_status: item.dm_status.map(Into::into),
    }
}

/// The longest topic a header carries, in characters (with "…").
const HEADER_TOPIC_MAX_CHARS: usize = 1_000;

/// `s` on one line, without bidi controls.
fn one_line(s: &str) -> String {
    sanitize_bidi(s)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// [`one_line`], cut to the room list's preview length.
fn short_line(s: &str) -> String {
    cut_line(s, core_list::PREVIEW_MAX_CHARS)
}

/// [`one_line`], cut to `max` characters with "…".
fn cut_line(s: &str, max: usize) -> String {
    let flat = one_line(s);
    if flat.chars().count() <= max {
        flat
    } else {
        let mut t: String = flat.chars().take(max - 1).collect();
        t.push('…');
        t
    }
}

/// What every row needs besides its item.
struct RowContext<'a> {
    ws: &'a Workspace,
    url: &'a ServerUrl,
    failed: &'a HashMap<String, ErrorInfo>,
    real_names: bool,
}

fn message_row(item: &TimelineItem, cx: &RowContext<'_>) -> MessageRow {
    let m = &item.message;
    let body = body(m, cx);
    let rich = matches!(body, MessageBody::Rich { .. });
    let mut row = MessageRow {
        id: m.id.clone(),
        revision: 0,
        ts_ms: ts_ms(m),
        author: author(m, cx),
        edited: m.is_edited() && cx.ws.settings().show_edited_status(),
        thread_replies: m.tcount.filter(|n| *n > 0),
        // A system or removed message shows none; an undecrypted one may
        // carry plaintext next to its envelope that must not be shown.
        attachments: if rich { attachments(m) } else { Vec::new() },
        more_attachments: if rich { m.bounded.more_attachments } else { 0 },
        part_hidden: rich && m.bounded.part_hidden,
        reactions: if matches!(body, MessageBody::System { .. }) {
            Vec::new()
        } else {
            reactions(m, cx.ws)
        },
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
    let mut h = DefaultHasher::new();
    row.hash(&mut h);
    row.revision = h.finish();
    row
}

fn body(m: &Message, cx: &RowContext<'_>) -> MessageBody {
    if m.t.as_deref() == Some("rm") {
        MessageBody::Removed
    } else if m.is_system() {
        MessageBody::System {
            text: system_text(m, cx.real_names),
        }
    } else if m.is_encrypted() && (!shown::is_decrypted(m) || shown::is_stub(m)) {
        MessageBody::Encrypted
    } else {
        let rich = RichContext {
            emoji: cx.ws.emoji(),
            url: cx.url,
            real_names: cx.real_names,
        };
        MessageBody::Rich {
            text: rich_text(m, &rich),
            text_cut: m.bounded.text_cut.is_some(),
        }
    }
}

/// The text of a system message: the core's key and arguments; server text
/// loses its bidi controls.
pub(crate) fn system_text(m: &Message, real_names: bool) -> LocalizedText {
    let d = system_text::describe(m, real_names);
    d.args
        .into_iter()
        .fold(LocalizedText::new(d.key), |t, (name, arg)| match arg {
            Arg::Text(s) => t.text(name, sanitize_bidi(&s)),
            Arg::Key(k) => t.localized(name, LocalizedText::new(k)),
        })
}

fn author(m: &Message, cx: &RowContext<'_>) -> Author {
    let u = &m.u;
    let name = m
        .alias
        .as_deref()
        .filter(|a| !a.trim().is_empty())
        .or_else(|| {
            cx.real_names
                .then_some(u.name.as_deref())
                .flatten()
                .filter(|n| !n.trim().is_empty())
        })
        .or(u.username.as_deref())
        .unwrap_or_default();
    let username = u.username.as_deref().filter(|n| !n.is_empty());
    // An integration's own avatar, when it is an image of this server.
    let own = m
        .avatar
        .as_deref()
        .filter(|a| !a.is_empty())
        .map(|a| cx.url.absolute(a))
        .filter(|a| cx.url.is_credentialed_asset(a));
    let avatar = own.or_else(|| match username {
        Some(n) => Some(cx.url.avatar_user(n, Some(AVATAR_PX))),
        None => (!u.id.is_empty()).then(|| cx.url.avatar_user_id(&u.id, Some(AVATAR_PX))),
    });
    Author {
        user_id: u.id.clone(),
        username: username.map(|n| sanitize_bidi(n).into_owned()),
        name: sanitize_bidi(name).into_owned(),
        avatar_url: avatar,
        is_me: cx.ws.user_id().is_some_and(|id| id == u.id),
    }
}

/// One stub per attachment; an upload without attachments gives one per
/// file. Classified as the room list's preview classifies the first one.
fn attachments(m: &Message) -> Vec<AttachmentStub> {
    let title = |s: Option<&str>| s.map(short_line).filter(|t| !t.is_empty());
    if let Some(list) = m.attachments.as_ref().filter(|l| !l.is_empty()) {
        return list
            .iter()
            .map(|a: &MessageAttachment| AttachmentStub {
                kind: if a.image_url.is_some() {
                    PreviewKind::Image
                } else if a.video_url.is_some() {
                    PreviewKind::Video
                } else if a.audio_url.is_some() {
                    PreviewKind::Audio
                } else if a.kind.as_deref() == Some("file") {
                    PreviewKind::File
                } else {
                    PreviewKind::Attachment
                },
                title: title(
                    a.title
                        .as_deref()
                        .or(a.text.as_deref())
                        .or(a.description.as_deref()),
                ),
            })
            .collect();
    }
    let files = match (&m.files, &m.file) {
        (Some(list), _) if !list.is_empty() => list.iter().collect::<Vec<_>>(),
        (_, Some(f)) => vec![f],
        _ => Vec::new(),
    };
    files
        .into_iter()
        .map(|f| {
            let mime = f.mime.as_deref().unwrap_or_default();
            AttachmentStub {
                kind: if mime.starts_with("image/") {
                    PreviewKind::Image
                } else if mime.starts_with("video/") {
                    PreviewKind::Video
                } else if mime.starts_with("audio/") {
                    PreviewKind::Audio
                } else {
                    PreviewKind::File
                },
                title: title(Some(&f.name)),
            }
        })
        .collect()
}

/// A custom emoji of the server wins over a Unicode emoji of the same name,
/// as on the desktop. The count of a list the gate cut is its original one;
/// `mine` is set only when the user is known to be in it.
fn reactions(m: &Message, ws: &Workspace) -> Vec<ReactionStub> {
    let me = ws.username();
    m.reactions
        .iter()
        .flatten()
        .filter(|(_, r)| !r.usernames.is_empty())
        .map(|(code, _)| ReactionStub {
            emoji: match ws.emoji().resolve(code) {
                Some(ResolvedEmoji::Unicode(u)) => u.to_owned(),
                _ => sanitize_bidi(code).into_owned(),
            },
            count: u32::try_from(own_state::reaction_count(m, code)).unwrap_or(u32::MAX),
            mine: own_state::reaction(m, code, me) == OwnState::Yes,
        })
        .collect()
}

/// The desktop's typing line as keys: `typing.<activity>` for one user,
/// `typing.<activity>_many` for several (the `_many` keys are separate
/// strings, not a plural group), with `names` a name, `typing.and` or the
/// plural group `typing.and_others`.
pub(crate) fn typing_text(l: &TypingLabel) -> LocalizedText {
    let names: Vec<String> = l
        .usernames
        .iter()
        .map(|n| sanitize_bidi(n).into_owned())
        .collect();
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
        let MessageBody::Rich { text: rich, .. } = &edited.body else {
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
    fn attachments_and_reactions_stubs() {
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
        let stub = |kind, title: Option<&str>| AttachmentStub {
            kind,
            title: title.map(Into::into),
        };
        assert_eq!(
            row(&s, "att").attachments,
            vec![
                stub(PreviewKind::Image, Some("pic .png")),
                stub(PreviewKind::Video, Some("clip")),
                stub(PreviewKind::Audio, Some("voice")),
                stub(PreviewKind::File, Some("report.pdf")),
                stub(PreviewKind::Attachment, Some("a quoted message")),
                stub(PreviewKind::Attachment, None),
            ]
        );
        assert_eq!(
            row(&s, "upload").attachments,
            vec![
                stub(PreviewKind::File, Some("a.zip")),
                stub(PreviewKind::Audio, Some("b.mp3")),
            ]
        );
        assert_eq!(
            row(&s, "att").reactions,
            vec![
                ReactionStub {
                    emoji: ":evil:".into(),
                    count: 1,
                    mine: false
                },
                ReactionStub {
                    emoji: ":no_such_emoji_zz:".into(),
                    count: 1,
                    mine: true
                },
                ReactionStub {
                    emoji: ":parrot:".into(),
                    count: 1,
                    mine: false
                },
                ReactionStub {
                    emoji: rustket_core::emoji::to_unicode("thumbsup").unwrap().into(),
                    count: 2,
                    mine: true
                },
            ]
        );
    }

    /// What the gate shortened is said on the row: a cut text, hidden
    /// attachments and parts, the original count of a cut reaction, and a
    /// stub (an encrypted message whose envelope was removed) as encrypted.
    #[test]
    fn degraded_message_rows() {
        let mut ws = open();
        let long = "x".repeat((1 << 20) + 10);
        ws.apply_message(msg("long", 0, "bob", json!({ "msg": long })));
        let atts: Vec<Value> = (0..200)
            .map(|i| json!({"title": format!("a{i}")}))
            .collect();
        let big_id = "f".repeat(300);
        ws.apply_message(msg(
            "many",
            100,
            "bob",
            json!({"attachments": atts, "file": {"_id": big_id, "name": "n"}}),
        ));
        let mut head: Vec<String> = (0..30_000).map(|i| format!("u{i:05}")).collect();
        let mut tail = head.clone();
        head.insert(0, "me".into());
        tail.push("me".into());
        ws.apply_message(msg(
            "react",
            200,
            "bob",
            json!({"reactions": {":a:": {"usernames": head}, ":b:": {"usernames": tail}}}),
        ));
        let mut stub = msg(
            "stub",
            300,
            "bob",
            json!({"t": "e2e", "msg": "", "content": {"algorithm": "rc.v2.aes-sha2", "kid": "k",
                    "iv": "aXY=", "ciphertext": "x".repeat((1 << 20) + 8192)}}),
        );
        assert!(stub.content.is_none() && stub.bounded.encrypted_too_large);
        // Even shown as processed by an app that decrypts in place.
        shown::set_marker(&mut stub, shown::DECRYPTED);
        ws.apply_message(stub);
        let s = snap(&ws);

        let MessageBody::Rich { text_cut, .. } = &row(&s, "long").body else {
            panic!("not rich");
        };
        assert!(*text_cut);
        assert!(!row(&s, "long").part_hidden);
        let many = row(&s, "many");
        assert_eq!(many.attachments.len(), 128);
        assert_eq!(many.more_attachments, 72);
        assert!(many.part_hidden);
        let MessageBody::Rich { text_cut, .. } = &many.body else {
            panic!("not rich");
        };
        assert!(!*text_cut);
        let reactions = &row(&s, "react").reactions;
        assert_eq!(reactions[0].count, 30_001);
        assert!(!reactions[0].mine, "the own entry is in the dropped head");
        assert_eq!(reactions[1].count, 30_001);
        assert!(reactions[1].mine);
        assert_eq!(row(&s, "stub").body, MessageBody::Encrypted);
        assert!(row(&s, "stub").attachments.is_empty());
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
        // The permalinks are left out; the forwarded messages are the stubs.
        assert_eq!(
            r.body,
            MessageBody::Rich {
                text: RichText { blocks: Vec::new() },
                text_cut: false,
            }
        );
        assert_eq!(
            r.attachments,
            vec![
                AttachmentStub {
                    kind: PreviewKind::Attachment,
                    title: Some("first forwarded".into())
                },
                AttachmentStub {
                    kind: PreviewKind::Attachment,
                    title: Some("second forwarded".into())
                },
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

    /// A topic of 64 KiB on many lines reaches the header as one cut line.
    #[test]
    fn facade_header_topic_cut() {
        let topic = "word\n".repeat(13_000);
        let mut room = room_json();
        room["topic"] = json!(topic);
        let mut ws = workspace(Some(room), Some(sub_json()));
        ws.open_room("r");
        let t = snap(&ws).header.topic.unwrap();
        assert_eq!(t.chars().count(), HEADER_TOPIC_MAX_CHARS);
        assert!(t.starts_with("word word ") && t.ends_with('…'));
        assert!(!t.contains('\n'));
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
            out.extend(r.attachments.iter().filter_map(|a| a.title.clone()));
            match &r.body {
                MessageBody::System { text } => args(text, &mut out),
                // Every span's text (mentions, link-host hints), link and
                // emoji image.
                MessageBody::Rich { text, .. } => {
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
