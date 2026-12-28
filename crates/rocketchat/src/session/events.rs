//! Typed realtime events and their decoding from stream data messages.
//!
//! Argument shapes follow `packages/ddp-client/src/types/streams.ts` of Rocket.Chat 8.9
//! and were checked against the dev server (fixtures in `tests/fixtures/ddp/`).

use std::time::Duration;

use meteor_ddp::DataMessage;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::omnichannel::OmnichannelEvent;
use crate::bound::Bounded;
use crate::models::{
    CustomEmoji, CustomUserStatus, Message, Permission, Role, Room, RoomType, Setting,
    Subscription, User, UserRef, UserStatus, lenient,
};
use crate::uikit::ServerInteraction;
use crate::uikit::interaction::UI_INTERACTION_LIMIT;
use crate::{RcDate, bound};

/// Stream (publication) names.
pub mod streams {
    pub const ROOM_MESSAGES: &str = "stream-room-messages";
    pub const NOTIFY_USER: &str = "stream-notify-user";
    pub const NOTIFY_LOGGED: &str = "stream-notify-logged";
    pub const NOTIFY_ALL: &str = "stream-notify-all";
    pub const NOTIFY_ROOM: &str = "stream-notify-room";
    pub const ROLES: &str = "stream-roles";
    /// Apps-engine changes; delivered as [`SessionEvent::Unknown`] and decoded with
    /// [`AppsStreamEvent::from_session_event`](crate::models::AppsStreamEvent::from_session_event).
    pub const APPS: &str = "stream-apps";
    /// Event name of the `stream-room-messages` subscription that delivers new and
    /// edited messages of every room the user can access: joined rooms *and* public
    /// channels the user never joined (see [`SessionEvent::Message`]).
    pub const MY_MESSAGES: &str = "__my_messages__";
    /// Omnichannel queue: keys `public`, `agent/{uid}`, `department/{id}`
    /// (subscribed on demand with `Session::watch_streams`).
    pub const INQUIRY_QUEUE: &str = "stream-livechat-inquiry-queue-observer";
    /// EE canned responses: key `canned-responses`.
    pub const CANNED_RESPONSES: &str = "stream-canned-responses";
    /// Full room document on every change; key = rid.
    pub const ROOM_DATA: &str = "stream-room-data";
}

/// Connection state of a [`Session`](super::Session).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectionState {
    /// Connecting or logging in.
    Connecting,
    /// Logged in; events flow.
    Connected,
    /// Connection lost; the next attempt starts after `retry_in`.
    Reconnecting {
        attempt: u32,
        retry_in: Duration,
        reason: String,
        /// Why the last attempt failed, when it is known as an error: set
        /// by the start of a session (`rustket_core::session::runner`); by
        /// the reconnects of a running one only where the server refuses
        /// every sign-in ([`crate::ConnectFailureKind::SignInsRefused`]) or the
        /// proxy ended the attempt ([`crate::ConnectFailureKind::Proxy`]).
        failure: Option<crate::ConnectFailure>,
    },
    /// Stopped reconnecting (e.g. the server rejected the protocol version).
    /// [`Session::reconnect_now`](super::Session::reconnect_now) retries.
    Failed { reason: String },
    /// The session was closed.
    Closed,
}

impl ConnectionState {
    pub fn is_connected(&self) -> bool {
        matches!(self, Self::Connected)
    }
}

impl From<&meteor_ddp::ConnectionState> for ConnectionState {
    fn from(s: &meteor_ddp::ConnectionState) -> Self {
        use meteor_ddp::ConnectionState as D;
        match s {
            D::Connecting => Self::Connecting,
            D::Connected { .. } => Self::Connected,
            D::Reconnecting {
                attempt,
                retry_in,
                reason,
                hook_code,
                proxy,
            } => Self::Reconnecting {
                attempt: *attempt,
                retry_in: *retry_in,
                reason: reason.clone(),
                failure: match proxy {
                    Some(failure) => Some(crate::ConnectFailure::of_proxy(*failure)),
                    None => hook_code
                        .as_deref()
                        .and_then(crate::ConnectFailure::of_login_code),
                },
            },
            D::Failed { reason } => Self::Failed {
                reason: reason.clone(),
            },
            D::Closed => Self::Closed,
        }
    }
}

/// Why the consumer should re-synchronise its state over REST.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResyncReason {
    /// The connection was re-established; events in between were missed.
    Reconnected,
    /// A subscription queue overflowed and dropped this many events.
    Lagged { stream: String, dropped: u64 },
    /// The session event channel was full and events were dropped.
    Overflow,
    /// A stream subscription that the server had stopped (e.g. rate limited) is
    /// back; events in between were missed.
    StreamsRestored,
    /// The `/me` re-read after a `userData` hint got Rocket.Chat's own 401
    /// ([`Error::is_not_logged_in`](crate::Error::is_not_logged_in)): the
    /// token may be gone while the socket lives (the server closes none when
    /// it deletes the user). Nothing was missed: the sync's own answer tells.
    /// May come while reconnecting: the re-read goes on over REST.
    /// At most one per
    /// [`SessionOptions::token_refused_interval`](super::SessionOptions::token_refused_interval).
    TokenRefused,
}

/// `inserted` / `updated` / `removed` of `*-changed` streams. Rocket.Chat also
/// sends `changed`, which is mapped to [`Updated`](Self::Updated).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChangeKind {
    Inserted,
    Updated,
    Removed,
}

impl ChangeKind {
    fn parse(s: &str) -> Option<Self> {
        match s {
            "inserted" | "added" => Some(Self::Inserted),
            "updated" | "changed" => Some(Self::Updated),
            "removed" => Some(Self::Removed),
            _ => None,
        }
    }
}

/// `INotificationDesktop`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DesktopNotification {
    pub title: String,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// Seconds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub require_interaction: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub actions: Option<Vec<NotificationAction>>,
    pub payload: NotificationPayload,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct NotificationAction {
    pub action: String,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct NotificationPayload {
    /// Message id.
    #[serde(rename = "_id")]
    pub id: String,
    pub rid: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tmid: Option<String>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt"
    )]
    pub sender: Option<UserRef>,
    /// Room type; absent for notifications that are not about an openable room.
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    pub room_type: Option<RoomType>,
    /// Room name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conference_id: Option<String>,
    pub message: NotificationMessage,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio_notification_value: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct NotificationMessage {
    pub msg: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub t: Option<String>,
    /// E2E encrypted content.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<Value>,
}

/// Arguments of `{rid}/deleteMessageBulk`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct BulkDelete {
    pub rid: String,
    pub exclude_pinned: bool,
    pub ignore_discussion: bool,
    /// Time range of deleted messages (ignored when `ids` is set).
    pub ts: TimeRange,
    /// Only messages of these usernames (empty: all users).
    pub users: Vec<String>,
    /// Deleted message ids; take priority over `ts`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ids: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub show_deleted_status: Option<bool>,
    /// Only file attachments were removed (messages stay).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub files_only: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replace_file_attachments_with: Option<Value>,
}

/// Mongo-style range `{"$gt"|"$gte": date, "$lt"|"$lte": date}`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TimeRange {
    #[serde(rename = "$gt", skip_serializing_if = "Option::is_none")]
    pub gt: Option<RcDate>,
    #[serde(rename = "$gte", skip_serializing_if = "Option::is_none")]
    pub gte: Option<RcDate>,
    #[serde(rename = "$lt", skip_serializing_if = "Option::is_none")]
    pub lt: Option<RcDate>,
    #[serde(rename = "$lte", skip_serializing_if = "Option::is_none")]
    pub lte: Option<RcDate>,
}

impl TimeRange {
    /// Whether `ts` falls inside the range.
    pub fn contains(&self, ts: RcDate) -> bool {
        let t = ts.timestamp_millis();
        let ms = |d: &Option<RcDate>| d.map(|d| d.timestamp_millis());
        ms(&self.gt).is_none_or(|g| t > g)
            && ms(&self.gte).is_none_or(|g| t >= g)
            && ms(&self.lt).is_none_or(|l| t < l)
            && ms(&self.lte).is_none_or(|l| t <= l)
    }
}

/// `replaceByUser` of `Users:Deleted`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReplaceBy {
    pub id: String,
    pub username: Option<String>,
    pub alias: Option<String>,
}

/// `ICustomSound`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomSound {
    #[serde(rename = "_id")]
    pub id: String,
    pub name: String,
    pub extension: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub src: Option<String>,
}

/// `roles-change`: a user gained or lost a role (globally or in a room).
#[derive(Debug, Clone, PartialEq)]
pub struct RoleAssignment {
    /// `added`, `removed` or `changed`.
    pub kind: String,
    /// Role id (e.g. `moderator`).
    pub role: String,
    pub user: Option<UserRef>,
    /// Room id for room-scoped roles.
    pub scope: Option<String>,
}

/// A realtime event of a [`Session`](super::Session).
#[derive(Debug, Clone, PartialEq)]
pub enum SessionEvent {
    Connection(ConnectionState),
    /// The first login finished.
    Ready {
        me: Box<User>,
    },
    /// [`Self::Ready`], but `/me` was refused for asking too often. The user is
    /// the one of the credentials (the live login said so); the record comes
    /// with [`Self::MeChanged`] once the server allows it.
    ReadyWithoutUser,
    /// Re-synchronise over REST (`subscriptions.get`/`rooms.get` with
    /// `updatedSince`, `chat.syncMessages` for open rooms). Sent after every
    /// reconnect (once every subscription is renewed, or after `resync_wait` and
    /// then again once they are), when a stopped stream is back, when events
    /// were dropped, and when `/me` was refused. Only sent while connected, but
    /// for [`ResyncReason::TokenRefused`].
    Resync {
        reason: ResyncReason,
        /// `false` only for the `Resync` sent after `resync_wait` while some
        /// stream subscriptions are not renewed yet (down or still pending):
        /// events of those streams may still be missed until the next
        /// `Resync`, which follows once they are. Room streams that wait for
        /// the server's rate limiter do not make it `false`: `Degraded` names
        /// them, and their own `Resync` follows. A `Lagged` or `Overflow`
        /// `Resync` (dropped events) and a `TokenRefused` one say nothing
        /// about the subscriptions; they are always `true`.
        complete: bool,
    },
    /// The token was rejected (revoked, expired, user deactivated). The session
    /// stopped; log in again. Always the last event.
    LoggedOut {
        reason: String,
    },
    /// Stream subscriptions the server stopped or refused (`"<stream>:<event>"`),
    /// retried in the background. Sent whenever the set changes; an empty list
    /// means every stream is back (a `Resync` follows) or no longer asked for.
    Degraded {
        streams: Vec<String>,
    },

    /// New or edited message (`__my_messages__`). The server sends these for every
    /// room the user can access, including public channels the user has not
    /// joined: then `room_participant` is `false`, and the consumer should ignore
    /// the message unless that room is open (previewed) or watched.
    Message {
        message: Box<Message>,
        room_participant: bool,
    },
    /// Ephemeral message for the current user only (`{uid}/message`), e.g. a
    /// slash-command reply or "you are not in this room".
    EphemeralMessage(Box<Message>),
    MessageDeleted {
        rid: String,
        id: String,
    },
    MessagesDeletedBulk(Box<BulkDelete>),
    /// Typing / recording / uploading. An empty `activities` list means stopped.
    /// `username` is the sender's username, or the real name when the sender's
    /// server uses `UI_Use_Real_Name`.
    UserActivity {
        rid: String,
        username: String,
        activities: Vec<String>,
        tmid: Option<String>,
    },
    MessagesRead {
        rid: String,
        until: Option<RcDate>,
        tmid: Option<String>,
    },
    /// `{rid}/videoconf`: a conference in the room changed.
    RoomVideoConference {
        rid: String,
        call_id: String,
    },
    /// `{rid}/messagesImported`: an import added messages anywhere in the room's
    /// history; reload it. Also what a `deleteMessageBulk` over its bounds
    /// becomes (an entry of `users` or `ids` over its bound or not a string, or
    /// more than [`MAX_BULK_ENTRIES`] entries): it is not applied, the room's
    /// timelines reset and reload.
    MessagesImported {
        rid: String,
    },

    SubscriptionChanged {
        kind: ChangeKind,
        /// Removed payloads may only carry `_id`, `rid`, `u` and `t`.
        sub: Box<Subscription>,
    },
    RoomChanged {
        kind: ChangeKind,
        /// Removed payloads may only carry `_id`.
        room: Box<Room>,
    },
    Notification(Box<DesktopNotification>),

    UserStatus {
        uid: String,
        username: String,
        status: UserStatus,
        status_text: Option<String>,
        /// `status_text` was cut to its bound (an "…" ends it): saving it
        /// back would replace the whole text with the kept part.
        status_text_cut: bool,
        /// When the server clears the status (`None`: it does not, or a
        /// server before 8.6).
        status_expires_at: Option<RcDate>,
    },
    UserNameChanged {
        uid: String,
        /// `None` when absent or when `username_over`.
        username: Option<String>,
        name: Option<String>,
        /// The new username was over its bound: the user's username is
        /// cleared (never the old one kept: another user may take it).
        username_over: bool,
        /// `name` was cut at its bound.
        name_cut: bool,
    },
    UserDeleted {
        uid: String,
        /// `Delete` or `Unlink`.
        message_erasure_type: Option<String>,
        /// With `Unlink`: the user the messages now belong to.
        replace_by_user: Option<ReplaceBy>,
    },
    /// A user (`username`) or room (`rid`) avatar changed.
    AvatarUpdated {
        username: Option<String>,
        rid: Option<String>,
        etag: Option<String>,
    },
    EmojiCustomUpdated(Box<CustomEmoji>),
    EmojiCustomDeleted(Box<CustomEmoji>),
    CustomUserStatusUpdated(Box<CustomUserStatus>),
    CustomUserStatusDeleted(Box<CustomUserStatus>),
    CustomSoundUpdated(Box<CustomSound>),
    CustomSoundDeleted(Box<CustomSound>),
    /// `roles-change`: role membership of a user changed. `user.name` is cleared
    /// (the server puts the acting user's name there).
    RolesChanged(Box<RoleAssignment>),
    /// `stream-roles`: a role definition changed.
    RoleChanged {
        kind: ChangeKind,
        role: Box<Role>,
    },
    PermissionChanged {
        kind: ChangeKind,
        permission: Box<Permission>,
    },
    SettingChanged {
        kind: ChangeKind,
        setting: Box<Setting>,
        public: bool,
    },

    /// UIKit interaction from an app (`{uid}/uiInteraction`). Accept it only
    /// for a trigger id this client issued (docs/uikit.md §4.2).
    UiInteraction(Box<ServerInteraction>),
    /// `{uid}/video-conference` after shape validation
    /// ([`VideoConfSignal::parse`](crate::models::VideoConfSignal::parse));
    /// malformed payloads become [`SessionEvent::Unknown`]. Still untrusted
    /// (docs/teams-videoconf.md §7.5): confirm with `video-conference.info`.
    VideoConference(crate::models::VideoConfSignal),
    /// Another member asks for the room's E2E key.
    E2EKeyRequest {
        rid: String,
        key_id: String,
    },
    /// Changes of the user's own document: `{id, type: inserted|updated|removed, data|diff, unset}`.
    /// `services` (hashed login tokens, 2FA data) is removed. Produced by
    /// [`decode_event`] only: a [`Session`](super::Session) never delivers it,
    /// because any member of a shared room can publish a forged one
    /// (`stream-notify-room-users` relays `{rid}/userData` verbatim). The
    /// session treats it as a hint, re-reads `/me` and sends
    /// [`SessionEvent::MeChanged`] instead.
    UserData(Value),
    /// The user's own document as re-read from `GET /api/v1/me` after a
    /// `userData` hint, a reconnect or a change of the user's own roles or
    /// name, also when nothing differs. With when `/me` was asked: what was
    /// told since is newer than this user.
    MeChanged(Box<User>, std::time::Instant),
    /// The server ended this login (`{uid}/force_logout`).
    ForceLogout {
        session_id: Option<String>,
    },
    /// `{uid}/banners` (payload: `IBanner`).
    Banner(Value),
    /// `banner-changed` / `new-banner`.
    BannerChanged {
        banner_id: String,
    },
    /// `{uid}/calendar` (payload: `ICalendarNotification`).
    Calendar(Value),
    /// `{uid}/webdav`.
    Webdav(Value),

    /// An omnichannel stream event (the inquiry queue, canned responses,
    /// `stream-room-data`, `{uid}/departmentAgentData`, priority changes),
    /// its records through their gates.
    Omnichannel(OmnichannelEvent),

    /// An event this crate does not model, or one that failed to decode.
    Unknown {
        collection: String,
        event_name: String,
        args: Value,
    },
}

/// Decodes one stream data message into an event. `None` when the gate
/// refused the record the payload carries (a message, room or subscription
/// with an own or placing id over 255 bytes, a notification about one), the
/// event name is over [`MAX_EVENT_NAME`] or an identifier of the event is
/// over its bound: nothing is delivered for it.
/// Unknown or malformed payloads become [`SessionEvent::Unknown`] (logged at
/// debug level), their arguments `Null` past [`UNKNOWN_ARGS_LIMIT`].
///
/// Every value is weighed on the borrowed frame before anything of it is
/// copied (design §3.2.6).
pub fn decode_event(msg: &DataMessage) -> Option<SessionEvent> {
    decode_weighed(msg).map(|(event, _)| event)
}

/// What a decoded event is charged in the session's event queue: an event
/// without a record or a raw value (ids, names, small typed payloads).
pub(crate) const EVENT_BASE_WEIGHT: u64 = 1024;

/// [`decode_event`], and the weight the event queue charges for it: what
/// the records it carries cost to keep ([`bound::from_ref_held`]), else
/// [`EVENT_BASE_WEIGHT`] plus the weight of the raw value it keeps.
pub(crate) fn decode_weighed(msg: &DataMessage) -> Option<(SessionEvent, u64)> {
    let event_name = msg.event_name().unwrap_or_default();
    if !name_within(event_name) {
        return None;
    }
    let args = msg.args().unwrap_or_default();
    // `stream-apps` events stay `Unknown` (no dedicated variant yet) without
    // the "undecoded" log line.
    if msg.collection == streams::APPS {
        let event = SessionEvent::Unknown {
            collection: msg.collection.clone(),
            event_name: event_name.to_owned(),
            args: apps_args(args),
        };
        return Some(weighed(event, 0, args));
    }
    // The typed omnichannel decode comes before `Unknown` and its cap: a
    // livechat room whose raw last message is megabytes is light once gated.
    let mut gate_weight = 0;
    let gated = match decode_gated(&msg.collection, event_name, args, &mut gate_weight) {
        Gated::Other => {
            super::omnichannel::decode_typed(&msg.collection, event_name, args, &mut gate_weight)
        }
        g => g,
    };
    match gated {
        Gated::Event(ev) => return Some(weighed(ev, gate_weight, args)),
        Gated::Refused => return None,
        Gated::Other => {}
    }
    let event = match decode_known(&msg.collection, event_name, args) {
        Ok(Some(ev)) => Some(ev),
        Err(Over) => {
            tracing::debug!(
                collection = %msg.collection,
                event_len = event_name.len(),
                "stream event dropped: a value is over its bound"
            );
            None
        }
        Ok(None) => {
            // The name may carry an id (`{rid}/…`): quoted only up to 64
            // bytes (decision 20), its length always.
            let shown = if event_name.len() <= 64 {
                event_name
            } else {
                ""
            };
            tracing::debug!(
                collection = %msg.collection,
                event = %shown,
                event_len = event_name.len(),
                "undecoded stream event"
            );
            Some(SessionEvent::Unknown {
                collection: msg.collection.clone(),
                event_name: event_name.to_owned(),
                args: unknown_args(args),
            })
        }
    };
    event.map(|ev| weighed(ev, 0, args))
}

/// `event` with its weight: `gate_weight` when a gate made its record,
/// otherwise [`EVENT_BASE_WEIGHT`] plus the weight of the raw value it keeps
/// (for `uiInteraction` the frame's payload it was read from, at most 4 MiB
/// of JSON; for a notification its strings and `content` after their
/// bounds).
fn weighed(event: SessionEvent, gate_weight: u64, args: &[Value]) -> (SessionEvent, u64) {
    if gate_weight > 0 {
        return (event, gate_weight);
    }
    let value = match &event {
        SessionEvent::Unknown { args, .. } => bound::held_weight(args),
        SessionEvent::UserData(v)
        | SessionEvent::Banner(v)
        | SessionEvent::Calendar(v)
        | SessionEvent::Webdav(v) => bound::held_weight(v),
        SessionEvent::UiInteraction(_) => args.first().map_or(0, bound::held_weight),
        SessionEvent::Notification(n) => notification_held(n),
        _ => 0,
    };
    (event, EVENT_BASE_WEIGHT.saturating_add(value))
}

/// [`decode_event`] of one stream data message given by its parts (tests and
/// probes of the consumers).
pub fn decode_stream(collection: &str, event_name: &str, args: Value) -> Option<SessionEvent> {
    if !name_within(event_name) {
        return None;
    }
    let mut fields = serde_json::Map::new();
    fields.insert("eventName".into(), Value::String(event_name.to_owned()));
    fields.insert("args".into(), args);
    decode_event(&DataMessage {
        kind: meteor_ddp::DataKind::Changed,
        collection: collection.to_owned(),
        id: "id".into(),
        fields: Some(fields),
        cleared: Vec::new(),
        before: None,
    })
}

/// Bytes of a stream event's name past which the event is dropped before
/// anything of it is read or copied: an id and a suffix (`{rid}/{event}`,
/// `{uid}/{event}`, `department/{id}`). The longest the server passes is
/// 21 bytes of suffix (`subscriptions-changed`) or 28 of a bare name
/// (`omnichannel.priority-changed`).
pub const MAX_EVENT_NAME: usize = bound::MAX_ID + 64;

/// Whether an event name is within [`MAX_EVENT_NAME`] (a debug line with its
/// length only when not).
pub(super) fn name_within(event_name: &str) -> bool {
    if event_name.len() <= MAX_EVENT_NAME {
        return true;
    }
    tracing::debug!(
        event_len = event_name.len(),
        "stream event dropped: its name is over its bound"
    );
    false
}

/// JSON bytes up to which the arguments of an [`SessionEvent::Unknown`]
/// are kept (`Null` past it).
pub const UNKNOWN_ARGS_LIMIT: usize = 1 << 20;
/// JSON bytes of a `stream-apps` event's arguments past which only its key
/// is kept (`[[key]]`: the refetch it triggers still happens).
const APPS_ARGS_LIMIT: usize = 1 << 20;
/// JSON bytes of `userData`, `banners`, `calendar` and `webdav` payloads
/// (`Null` past it: their content is not read).
const EVENT_VALUE_LIMIT: usize = 64 << 10;
/// JSON bytes of a bulk deletion's `replaceFileAttachmentsWith`.
const REPLACE_FILE_LIMIT: usize = 16 << 10;
/// Entries of `users` or `ids` of a bulk deletion past which it resets the room.
pub const MAX_BULK_ENTRIES: usize = 10_000;
/// Activities of one `user-activity` event read, and the bytes of each.
const MAX_ACTIVITIES: usize = 8;
const MAX_ACTIVITY_BYTES: usize = 64;
/// Characters of a typing identity: a username, or the real name under
/// `UI_Use_Real_Name` (kept exact; a longer one is ignored, never cut, since
/// a cut name would never match a user).
const MAX_ACTIVITY_NAME: usize = bound::MAX_LABEL;
/// Bytes of a presence status text (USER's `statusText` rule).
const STATUS_TEXT_BYTES: usize = 512;

/// Whether `v` is at most `limit` bytes of JSON and [`bound::MAX_VALUE_DEPTH`]
/// deep, weighed without a copy.
fn fits(v: &Value, limit: usize) -> bool {
    bound::json_size(v, limit, bound::MAX_VALUE_DEPTH).is_some()
}

/// [`fits`] for the argument list of a data message.
fn args_fit(args: &[Value], limit: usize) -> bool {
    let mut left = limit.saturating_sub(2);
    for a in args {
        match bound::json_size(a, left, bound::MAX_VALUE_DEPTH - 1) {
            Some(n) => left = left.saturating_sub(n + 1),
            None => return false,
        }
    }
    true
}

/// A copy of `v`, or `Null` when it is over `limit` (a debug line with the
/// limit only).
fn capped(v: &Value, limit: usize) -> Value {
    if fits(v, limit) {
        v.clone()
    } else {
        tracing::debug!(limit, "event value over its bound: Null");
        Value::Null
    }
}

/// The arguments of an `Unknown` event, `Null` past [`UNKNOWN_ARGS_LIMIT`].
fn unknown_args(args: &[Value]) -> Value {
    if args_fit(args, UNKNOWN_ARGS_LIMIT) {
        Value::Array(args.to_vec())
    } else {
        tracing::debug!(
            limit = UNKNOWN_ARGS_LIMIT,
            "unknown event arguments over their bound: Null"
        );
        Value::Null
    }
}

/// The arguments of a `stream-apps` event (`[[key, [args]]]`): past
/// [`APPS_ARGS_LIMIT`] only `[[key]]`, `Null` when the key itself is not a
/// string of at most [`bound::MAX_TOKEN`] bytes.
fn apps_args(args: &[Value]) -> Value {
    if args_fit(args, APPS_ARGS_LIMIT) {
        return Value::Array(args.to_vec());
    }
    tracing::debug!(
        limit = APPS_ARGS_LIMIT,
        "apps event over its bound: key only"
    );
    match args
        .first()
        .and_then(|p| p.get(0))
        .and_then(Value::as_str)
        .filter(|k| k.len() <= bound::MAX_TOKEN)
    {
        Some(key) => Value::Array(vec![Value::Array(vec![Value::String(key.to_owned())])]),
        None => Value::Null,
    }
}

/// An identifier of an event over its bound: the event is dropped (no
/// event, never [`SessionEvent::Unknown`] with a copy of the frame).
#[derive(Debug)]
pub(super) struct Over;

/// What an arm made of its payload: `Ok(None)` is malformed (`Unknown`).
type Decoded = Result<Option<SessionEvent>, Over>;

/// A string identifier of at most `max` bytes, `Ok(None)` when absent or not
/// a string, [`Over`] past `max`.
pub(super) fn id(v: Option<&Value>, max: usize) -> Result<Option<String>, Over> {
    match v.and_then(Value::as_str) {
        Some(s) if s.len() > max => Err(Over),
        s => Ok(s.map(str::to_owned)),
    }
}

/// A string field of at most `max` bytes, `None` past it (its event stays).
fn short(v: Option<&Value>, max: usize) -> Option<String> {
    v.and_then(Value::as_str)
        .filter(|s| s.len() <= max)
        .map(str::to_owned)
}

/// A LABEL (a name) cut at [`bound::MAX_LABEL`] characters with "…", and
/// whether it was cut. Copies at most the bound.
pub(super) fn label(v: Option<&Value>) -> (Option<String>, bool) {
    match v.and_then(Value::as_str) {
        Some(s) => match bound::text::label_cut_chars(s, bound::MAX_LABEL) {
            Some(at) => (
                Some(bound::text::cut_copy(s, at, Some(bound::text::ELLIPSIS))),
                true,
            ),
            None => (Some(s.to_owned()), false),
        },
        None => (None, false),
    }
}

/// What a payload that carries a gated record became.
pub(super) enum Gated {
    Event(SessionEvent),
    /// Refused by the gate, or an identifier over its bound: no event.
    Refused,
    /// Not such a payload, or malformed: decoded as before (an invalid one
    /// becomes `Unknown`).
    Other,
}

/// The payloads that carry a gated record: `stream-room-messages`, the
/// ephemeral `{uid}/message`, the `{uid}/notification` event and the rooms
/// and subscriptions of `{uid}/rooms-changed` and `{uid}/subscriptions-changed`.
/// A record goes through the gate on the borrowed frame ([`bound::from_ref`],
/// which copies only what it keeps).
///
/// `weight` gains what each record kept costs.
fn decode_gated(collection: &str, event: &str, args: &[Value], weight: &mut u64) -> Gated {
    let kind = event.split_once('/').map(|(_, k)| k);
    match (collection, kind) {
        (streams::ROOM_MESSAGES, _) => {
            let Some(first) = args.first() else {
                return Gated::Other;
            };
            let room_participant = args
                .get(1)
                .and_then(|meta| meta.get("roomParticipant"))
                .and_then(Value::as_bool)
                .unwrap_or(true);
            match gate::<Message>(first, &bound::MESSAGE, weight) {
                Ok(m) => Gated::Event(SessionEvent::Message {
                    message: Box::new(m),
                    room_participant,
                }),
                Err(g) => g,
            }
        }
        (streams::NOTIFY_USER, Some("message")) => {
            match args
                .first()
                .map(|v| gate::<Message>(v, &bound::MESSAGE, weight))
            {
                Some(Ok(m)) => Gated::Event(SessionEvent::EphemeralMessage(Box::new(m))),
                Some(Err(g)) => g,
                None => Gated::Other,
            }
        }
        (streams::NOTIFY_USER, Some("notification")) => match args.first() {
            Some(first) => notification(first),
            None => Gated::Other,
        },
        (streams::NOTIFY_USER, Some("rooms-changed")) => {
            changed::<Room>(args, &bound::ROOM, weight, |kind, room| {
                SessionEvent::RoomChanged {
                    kind,
                    room: Box::new(room),
                }
            })
        }
        (streams::NOTIFY_USER, Some("subscriptions-changed")) => {
            changed::<Subscription>(args, &bound::SUBSCRIPTION, weight, |kind, sub| {
                SessionEvent::SubscriptionChanged {
                    kind,
                    sub: Box::new(sub),
                }
            })
        }
        _ => Gated::Other,
    }
}

/// `[clientAction, record]` of a `*-changed` event, the record through its
/// gate (the change kind is read first).
fn changed<T: Bounded>(
    args: &[Value],
    p: &bound::Profile,
    weight: &mut u64,
    event: impl FnOnce(ChangeKind, T) -> SessionEvent,
) -> Gated {
    let kind = args
        .first()
        .and_then(Value::as_str)
        .and_then(ChangeKind::parse);
    let (Some(kind), Some(v)) = (kind, args.get(1)) else {
        return Gated::Other;
    };
    match gate::<T>(v, p, weight) {
        Ok(t) => Gated::Event(event(kind, t)),
        Err(g) => g,
    }
}

/// A streamed record through the gate, its weight added to `weight`; `Err`
/// is what its event becomes when it is not kept ([`Gated::Refused`] or
/// [`Gated::Other`]).
pub(super) fn gate<T: Bounded>(
    v: &Value,
    p: &bound::Profile,
    weight: &mut u64,
) -> Result<T, Gated> {
    let (t, w) = bound::from_ref_held::<T>(v, p).map_err(|e| match e {
        bound::GateError::Refused(_) => Gated::Refused,
        bound::GateError::Invalid(e) => {
            tracing::debug!(
                error = %crate::SafeJsonError(&e),
                ty = std::any::type_name::<T>(),
                "invalid record payload"
            );
            Gated::Other
        }
    })?;
    *weight = weight.saturating_add(w);
    Ok(t)
}

/// Characters of a notification's `title`, its room `name` and an action's
/// `title`.
const NOTIFICATION_LABEL: usize = bound::MAX_LABEL;
/// Bytes of a notification's `text` and of its message's `msg`.
const NOTIFICATION_TEXT: usize = 4 * 1024;
/// JSON size up to which a notification's encrypted `content` is kept.
const NOTIFICATION_CONTENT: usize = 64 << 10;
/// Actions of a notification kept: the first ones whose `action` is within
/// [`bound::MAX_TOKEN`].
const NOTIFICATION_ACTIONS: usize = 8;
/// Characters a message type over [`bound::MAX_TOKEN`] is cut to (MESSAGE's
/// rule for `t`).
const NOTIFICATION_TYPE_CHARS: usize = 64;

/// [`DesktopNotification`] as it is read: the same keys, defaults and types,
/// its strings borrowed from the frame. `payload.sender` (lenient: anything
/// that is not a user reference is no sender) and `payload.message.content`
/// (any value) are read apart from the borrowed value.
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct RawNotification<'a> {
    title: &'a str,
    text: &'a str,
    icon: Option<&'a str>,
    duration: Option<f64>,
    require_interaction: Option<bool>,
    #[serde(borrow)]
    actions: Option<FirstActions<'a>>,
    #[serde(borrow)]
    payload: RawPayload<'a>,
}

/// [`NotificationPayload`] as it is read. The fields keep their order: a
/// struct may come as an array of its fields (serde's sequence form), and
/// [`field`] reads `sender` and `message` by their place then.
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct RawPayload<'a> {
    #[serde(rename = "_id")]
    id: &'a str,
    rid: &'a str,
    tmid: Option<&'a str>,
    sender: serde::de::IgnoredAny,
    #[serde(rename = "type")]
    room_type: Option<RoomType>,
    name: Option<&'a str>,
    conference_id: Option<&'a str>,
    #[serde(borrow)]
    message: RawMessage<'a>,
    audio_notification_value: Option<&'a str>,
}

/// [`NotificationMessage`] as it is read (`content` read apart, by
/// [`field`]).
#[derive(Default, Deserialize)]
#[serde(default)]
struct RawMessage<'a> {
    msg: &'a str,
    t: Option<&'a str>,
    content: serde::de::IgnoredAny,
}

/// [`NotificationAction`] as it is read.
#[derive(Default, Deserialize)]
#[serde(default)]
struct RawAction<'a> {
    action: &'a str,
    title: &'a str,
}

/// [`UserRef`] as it is read.
#[derive(Default, Deserialize)]
#[serde(default)]
struct RawUserRef<'a> {
    #[serde(rename = "_id")]
    id: &'a str,
    username: Option<&'a str>,
    name: Option<&'a str>,
}

/// The first [`NOTIFICATION_ACTIONS`] actions whose `action` is within
/// [`bound::MAX_TOKEN`]. Every entry is still read as an action, so a list
/// the derived `Vec<NotificationAction>` refused is refused here too.
struct FirstActions<'a>(Vec<RawAction<'a>>);

impl<'de: 'a, 'a> Deserialize<'de> for FirstActions<'a> {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Actions<'a>(std::marker::PhantomData<&'a ()>);
        impl<'de: 'a, 'a> serde::de::Visitor<'de> for Actions<'a> {
            type Value = FirstActions<'a>;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a sequence")
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> Result<Self::Value, A::Error> {
                let mut kept = Vec::new();
                while let Some(a) = seq.next_element::<RawAction<'a>>()? {
                    if kept.len() < NOTIFICATION_ACTIONS && a.action.len() <= bound::MAX_TOKEN {
                        kept.push(a);
                    }
                }
                Ok(FirstActions(kept))
            }
        }
        d.deserialize_seq(Actions(std::marker::PhantomData))
    }
}

/// Field `key` of a struct read from `v`, or the field at place `at` when
/// `v` is an array (serde's sequence form of a struct).
fn field<'a>(v: &'a Value, key: &str, at: usize) -> Option<&'a Value> {
    match v {
        Value::Array(a) => a.get(at),
        _ => v.get(key),
    }
}

/// A copy of a LABEL cut at [`bound::MAX_LABEL`] characters with "…" (at
/// most the bound is read and copied).
fn cut_label(s: &str) -> String {
    match bound::text::label_cut_chars(s, NOTIFICATION_LABEL) {
        Some(at) => bound::text::cut_copy(s, at, Some(bound::text::ELLIPSIS)),
        None => s.to_owned(),
    }
}

/// A copy of a TEXT cut at `max` bytes.
fn cut_text(s: &str, max: usize) -> String {
    match bound::text::text_cut(s, max) {
        Some(at) => bound::text::cut_copy(s, at, None),
        None => s.to_owned(),
    }
}

/// `s` when it is within `max` bytes.
fn within(s: Option<&str>, max: usize) -> Option<String> {
    s.filter(|s| s.len() <= max).map(str::to_owned)
}

/// `{uid}/notification` under its bounds (design §3.4), built field by field
/// from the borrowed frame, each string cut before it is copied: a payload id
/// over [`bound::MAX_ID`] drops the notification; the title, the room name
/// and an action's title are cut as labels, the text and the message's `msg`
/// to 4 KiB, a message type over [`bound::MAX_TOKEN`] to 64 characters; an
/// encrypted `content` over 64 KiB is `None` (never copied); the sender
/// follows the user reference rules (an id over its bound: no sender; a
/// username over its bound: none; the name cut); a conference id, a sound or
/// an `icon` over its bound (8 KiB) is `None`; the first 8 `actions` whose
/// `action` is within its bound are kept. What the derived
/// [`DesktopNotification`] refused is refused (then `Unknown`), and an
/// ordinary notification decodes equal to it.
fn notification(v: &Value) -> Gated {
    let payload = v.get("payload");
    let over = ["_id", "rid", "tmid"].iter().any(|k| {
        payload
            .and_then(|p| p.get(*k))
            .and_then(Value::as_str)
            .is_some_and(|s| s.len() > bound::MAX_ID)
    });
    if over {
        tracing::debug!("notification refused: an id is over its bound");
        return Gated::Refused;
    }
    let Some(raw) = parse::<RawNotification>(v) else {
        return Gated::Other;
    };
    let p = &raw.payload;
    // The same ids of a payload in sequence form.
    if [Some(p.id), Some(p.rid), p.tmid]
        .into_iter()
        .flatten()
        .any(|s| s.len() > bound::MAX_ID)
    {
        tracing::debug!("notification refused: an id is over its bound");
        return Gated::Refused;
    }
    let payload = field(v, "payload", 6);
    let message = payload.and_then(|p| field(p, "message", 7));
    let sender = payload
        .and_then(|p| field(p, "sender", 3))
        .filter(|s| !s.is_null())
        .and_then(|s| RawUserRef::deserialize(s).ok())
        .filter(|s| s.id.len() <= bound::MAX_ID)
        .map(|s| UserRef {
            id: s.id.to_owned(),
            username: within(s.username, bound::MAX_USERNAME),
            name: s.name.map(cut_label),
        });
    let content = message
        .and_then(|m| field(m, "content", 2))
        .filter(|c| !c.is_null() && fits(c, NOTIFICATION_CONTENT))
        .cloned();
    let t = p.message.t.map(|t| {
        match bound::text::chars_cut(t, bound::MAX_TOKEN, NOTIFICATION_TYPE_CHARS) {
            Some(at) => bound::text::cut_copy(t, at, Some(bound::text::ELLIPSIS)),
            None => t.to_owned(),
        }
    });
    let n = DesktopNotification {
        title: cut_label(raw.title),
        text: cut_text(raw.text, NOTIFICATION_TEXT),
        icon: within(raw.icon, bound::MAX_URL),
        duration: raw.duration,
        require_interaction: raw.require_interaction,
        actions: raw.actions.map(|a| {
            a.0.into_iter()
                .map(|a| NotificationAction {
                    action: a.action.to_owned(),
                    title: cut_label(a.title),
                })
                .collect()
        }),
        payload: NotificationPayload {
            id: p.id.to_owned(),
            rid: p.rid.to_owned(),
            tmid: p.tmid.map(str::to_owned),
            sender,
            room_type: p.room_type,
            name: p.name.map(cut_label),
            conference_id: within(p.conference_id, bound::MAX_ID),
            message: NotificationMessage {
                msg: cut_text(p.message.msg, NOTIFICATION_TEXT),
                t,
                content,
            },
            audio_notification_value: within(p.audio_notification_value, bound::MAX_TOKEN),
        },
    };
    Gated::Event(SessionEvent::Notification(Box::new(n)))
}

/// The bytes a notification holds after its bounds: its strings and the
/// weight of its `content` (what the event queue charges beside
/// [`EVENT_BASE_WEIGHT`]).
fn notification_held(n: &DesktopNotification) -> u64 {
    let p = &n.payload;
    let opt = |s: &Option<String>| s.as_ref().map_or(0, String::len);
    let strings = n.title.len()
        + n.text.len()
        + opt(&n.icon)
        + n.actions
            .iter()
            .flatten()
            .map(|a| a.action.len() + a.title.len())
            .sum::<usize>()
        + p.id.len()
        + p.rid.len()
        + opt(&p.tmid)
        + p.sender
            .as_ref()
            .map_or(0, |s| s.id.len() + opt(&s.username) + opt(&s.name))
        + opt(&p.name)
        + opt(&p.conference_id)
        + p.message.msg.len()
        + opt(&p.message.t)
        + opt(&p.audio_notification_value);
    (strings as u64).saturating_add(p.message.content.as_ref().map_or(0, bound::held_weight))
}

fn parse<'a, T: Deserialize<'a>>(v: &'a Value) -> Option<T> {
    match T::deserialize(v) {
        Ok(t) => Some(t),
        Err(e) => {
            tracing::debug!(
                error = %crate::SafeJsonError(&e),
                ty = std::any::type_name::<T>(),
                "invalid event payload"
            );
            None
        }
    }
}

/// Removes `services` (hashed login tokens, 2FA data) from a `userData` payload.
fn strip_services(mut v: Value) -> Value {
    for key in ["data", "diff", "unset"] {
        if let Some(Value::Object(o)) = v.get_mut(key) {
            o.retain(|k, _| k != "services" && !k.starts_with("services."));
        }
    }
    v
}

fn opt_str(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str).map(str::to_owned)
}

fn decode_known(collection: &str, event: &str, args: &[Value]) -> Decoded {
    match collection {
        streams::NOTIFY_USER => match event.split_once('/') {
            Some((_, kind)) => decode_notify_user(kind, args),
            None => Ok(None),
        },
        streams::NOTIFY_ROOM => match event.split_once('/') {
            // The room id of the event name places every event of the room.
            Some((rid, _)) if rid.len() > bound::MAX_ID => Err(Over),
            Some((rid, kind)) => decode_notify_room(rid, kind, args),
            None => Ok(None),
        },
        streams::NOTIFY_LOGGED => decode_notify_logged(event, args),
        streams::NOTIFY_ALL => Ok(decode_notify_all(event, args)),
        streams::ROLES => Ok(decode_role(args)),
        _ => Ok(None),
    }
}

fn decode_role(args: &[Value]) -> Option<SessionEvent> {
    let v = args.first()?;
    let kind = ChangeKind::parse(v.get("type")?.as_str()?)?;
    let role: Role = parse(v)?;
    Some(SessionEvent::RoleChanged {
        kind,
        role: Box::new(role),
    })
}

fn change<T: DeserializeOwned>(args: &[Value]) -> Option<(ChangeKind, T)> {
    let kind = ChangeKind::parse(args.first()?.as_str()?)?;
    Some((kind, parse(args.get(1)?)?))
}

/// A changed setting; one a list of settings would leave out for its weight
/// is ignored (what was known stays until the next list).
fn setting_change(args: &[Value]) -> Option<(ChangeKind, Setting)> {
    if args.get(1).map_or(0, bound::value_weight) > crate::rest::LISTED_WEIGHT_MAX as u64 {
        tracing::debug!("a changed setting over its bound");
        return None;
    }
    change(args)
}

fn decode_notify_user(kind: &str, args: &[Value]) -> Decoded {
    let first = args.first();
    Ok(Some(match (kind, first) {
        ("uiInteraction", Some(v)) => {
            let si = if fits(v, UI_INTERACTION_LIMIT) {
                ServerInteraction::from_value(v.clone())
            } else {
                // Ignored by the UIKit glue: an open view stays.
                tracing::debug!(limit = UI_INTERACTION_LIMIT, "uiInteraction over its bound");
                ServerInteraction::Unknown(Value::Null)
            };
            SessionEvent::UiInteraction(Box::new(si))
        }
        ("video-conference", Some(v)) => match crate::models::VideoConfSignal::parse(v) {
            Some(s) => SessionEvent::VideoConference(s),
            None => return Ok(None),
        },
        ("e2ekeyRequest", _) => {
            let Some(rid) = id(first, bound::MAX_ID)? else {
                return Ok(None);
            };
            SessionEvent::E2EKeyRequest {
                rid,
                key_id: id(args.get(1), bound::MAX_KEY_ID)?.unwrap_or_default(),
            }
        }
        ("userData", Some(v)) => {
            SessionEvent::UserData(strip_services(capped(v, EVENT_VALUE_LIMIT)))
        }
        // No session id means every session: an id over its bound is no
        // event, never `None`.
        ("force_logout", _) => SessionEvent::ForceLogout {
            session_id: id(first, bound::MAX_ID)?,
        },
        ("banners", Some(v)) => SessionEvent::Banner(capped(v, EVENT_VALUE_LIMIT)),
        ("calendar", Some(v)) => SessionEvent::Calendar(capped(v, EVENT_VALUE_LIMIT)),
        ("webdav", Some(v)) => SessionEvent::Webdav(capped(v, EVENT_VALUE_LIMIT)),
        _ => return Ok(None),
    }))
}

fn decode_notify_room(rid: &str, kind: &str, args: &[Value]) -> Decoded {
    let rid = rid.to_owned();
    let first = args.first();
    Ok(Some(match kind {
        "deleteMessage" => {
            let Some(id) = id(first.and_then(|v| v.get("_id")), bound::MAX_ID)? else {
                return Ok(None);
            };
            SessionEvent::MessageDeleted { rid, id }
        }
        "deleteMessageBulk" => match first {
            Some(v) => return bulk_delete(rid, v),
            None => return Ok(None),
        },
        "user-activity" => {
            let Some(username) = activity_name(first)? else {
                return Ok(None);
            };
            SessionEvent::UserActivity {
                rid,
                username,
                activities: match args.get(1) {
                    // Legacy clients publish `[username, typing: bool]` here too.
                    Some(Value::Bool(true)) => vec!["user-typing".to_owned()],
                    Some(Value::Array(a)) => a
                        .iter()
                        .take(MAX_ACTIVITIES)
                        .filter_map(|v| short(Some(v), MAX_ACTIVITY_BYTES))
                        .collect(),
                    _ => Vec::new(),
                },
                tmid: id(args.get(2).and_then(|e| e.get("tmid")), bound::MAX_ID)?,
            }
        }
        "typing" => {
            let Some(username) = activity_name(first)? else {
                return Ok(None);
            };
            let Some(typing) = args.get(1).and_then(Value::as_bool) else {
                return Ok(None);
            };
            SessionEvent::UserActivity {
                rid,
                username,
                activities: if typing {
                    vec!["user-typing".to_owned()]
                } else {
                    Vec::new()
                },
                tmid: None,
            }
        }
        "messagesRead" => SessionEvent::MessagesRead {
            rid,
            until: first
                .and_then(|v| v.get("until"))
                .and_then(|u| RcDate::deserialize(u).ok()),
            tmid: id(first.and_then(|v| v.get("tmid")), bound::MAX_ID)?,
        },
        "videoconf" => {
            let Some(call_id) = id(first, bound::MAX_ID)? else {
                return Ok(None);
            };
            SessionEvent::RoomVideoConference { rid, call_id }
        }
        "messagesImported" => SessionEvent::MessagesImported { rid },
        _ => return Ok(None),
    }))
}

/// The typing identity: exact up to [`MAX_ACTIVITY_NAME`] characters (a
/// real name may be long in bytes), [`Over`] past it.
fn activity_name(v: Option<&Value>) -> Result<Option<String>, Over> {
    match v.and_then(Value::as_str) {
        Some(s) if bound::text::char_index(s, MAX_ACTIVITY_NAME).is_some() => Err(Over),
        s => Ok(s.map(str::to_owned)),
    }
}

/// What a bulk deletion reads apart from its lists, `rid` and replacement
/// (an unknown key is skipped without a copy).
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct BulkHead {
    exclude_pinned: bool,
    ignore_discussion: bool,
    ts: TimeRange,
    show_deleted_status: Option<bool>,
    files_only: Option<bool>,
}

/// `{rid}/deleteMessageBulk`, read on the borrowed payload. Its lists are
/// exact: an entry over its bound or not a string, or more than
/// [`MAX_BULK_ENTRIES`] entries, makes it the room's reset
/// ([`SessionEvent::MessagesImported`]): it is never applied with a
/// shortened list (an empty `users` means every user).
fn bulk_delete(rid: String, v: &Value) -> Decoded {
    let reset = |rid: String| {
        tracing::debug!("bulk deletion over its bounds: the room resets");
        Ok(Some(SessionEvent::MessagesImported { rid }))
    };
    let users = match v.get("users") {
        None => Vec::new(),
        Some(u) => match exact_list(u) {
            Ok(Some(l)) => l,
            Ok(None) => return Ok(None),
            Err(Over) => return reset(rid),
        },
    };
    let ids = match v.get("ids") {
        None | Some(Value::Null) => None,
        Some(l) => match exact_list(l) {
            Ok(Some(l)) => Some(l),
            Ok(None) => return Ok(None),
            Err(Over) => return reset(rid),
        },
    };
    let Some(head) = parse::<BulkHead>(v) else {
        return Ok(None);
    };
    let rid = match v.get("rid").and_then(Value::as_str) {
        Some(r) if !r.is_empty() && r.len() <= bound::MAX_ID => r.to_owned(),
        _ => rid,
    };
    Ok(Some(SessionEvent::MessagesDeletedBulk(Box::new(
        BulkDelete {
            rid,
            exclude_pinned: head.exclude_pinned,
            ignore_discussion: head.ignore_discussion,
            ts: head.ts,
            users,
            ids,
            show_deleted_status: head.show_deleted_status,
            files_only: head.files_only,
            replace_file_attachments_with: v
                .get("replaceFileAttachmentsWith")
                .filter(|r| !r.is_null() && fits(r, REPLACE_FILE_LIMIT))
                .cloned(),
        },
    ))))
}

/// The entries of an exact list of ids or usernames: `Ok(None)` when it is
/// not an array (malformed), [`Over`] when an entry is over
/// [`bound::MAX_ID`] or not a string, or past [`MAX_BULK_ENTRIES`].
fn exact_list(v: &Value) -> Result<Option<Vec<String>>, Over> {
    let Some(a) = v.as_array() else {
        return Ok(None);
    };
    if a.len() > MAX_BULK_ENTRIES {
        return Err(Over);
    }
    a.iter()
        .map(|e| match e.as_str() {
            Some(s) if s.len() <= bound::MAX_ID => Ok(s.to_owned()),
            _ => Err(Over),
        })
        .collect::<Result<Vec<_>, _>>()
        .map(Some)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EmojiData {
    emoji_data: CustomEmoji,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UserStatusData {
    user_status_data: CustomUserStatus,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SoundData {
    sound_data: CustomSound,
}

/// Rocket.Chat `PresenceStatusCode`.
pub fn status_from_code(code: i64) -> UserStatus {
    match code {
        0 => UserStatus::Offline,
        1 => UserStatus::Online,
        2 => UserStatus::Away,
        3 => UserStatus::Busy,
        _ => UserStatus::Unknown,
    }
}

fn decode_notify_logged(event: &str, args: &[Value]) -> Decoded {
    let Some(v) = args.first() else {
        return Ok(None);
    };
    Ok(match event {
        "user-status" => user_status(v)?,
        "Users:NameChanged" => {
            let Some(uid) = id(v.get("_id"), bound::MAX_ID)? else {
                return Ok(None);
            };
            // An over-long username clears the username (`username_over`).
            let username = v.get("username").and_then(Value::as_str);
            let username_over = username.is_some_and(|u| u.len() > bound::MAX_USERNAME);
            let (name, name_cut) = label(v.get("name"));
            Some(SessionEvent::UserNameChanged {
                uid,
                username: username.filter(|_| !username_over).map(str::to_owned),
                name,
                username_over,
                name_cut,
            })
        }
        "Users:Deleted" => {
            let Some(uid) = id(v.get("userId"), bound::MAX_ID)? else {
                return Ok(None);
            };
            let replace_by_user = match v.get("replaceByUser") {
                Some(r) => id(r.get("_id"), bound::MAX_ID)?.map(|id| ReplaceBy {
                    id,
                    username: short(r.get("username"), bound::MAX_USERNAME),
                    alias: label(r.get("alias")).0,
                }),
                None => None,
            };
            Some(SessionEvent::UserDeleted {
                uid,
                message_erasure_type: short(v.get("messageErasureType"), bound::MAX_TOKEN),
                replace_by_user,
            })
        }
        "updateAvatar" => {
            let username = id(v.get("username"), bound::MAX_USERNAME)?;
            let rid = id(v.get("rid"), bound::MAX_ID)?;
            if username.is_none() && rid.is_none() {
                return Ok(None);
            }
            Some(SessionEvent::AvatarUpdated {
                username,
                rid,
                etag: short(v.get("etag"), bound::MAX_TOKEN),
            })
        }
        "roles-change" => role_change(v)?,
        _ => decode_notify_logged_admin(event, args),
    })
}

/// `user-status`: `[[uid, username, statusCode, statusText, name, roles,
/// statusSource, statusExpiresAt]]`.
fn user_status(v: &Value) -> Result<Option<SessionEvent>, Over> {
    let Some(t) = v.as_array() else {
        return Ok(None);
    };
    let Some(uid) = id(t.first(), bound::MAX_ID)? else {
        return Ok(None);
    };
    let Some(code) = t.get(2).and_then(Value::as_i64) else {
        return Ok(None);
    };
    let mut status_text_cut = false;
    let status_text =
        t.get(3).and_then(Value::as_str).map(|s| {
            match bound::text::label_cut_bytes(s, STATUS_TEXT_BYTES) {
                Some(at) => {
                    status_text_cut = true;
                    bound::text::cut_copy(s, at, Some(bound::text::ELLIPSIS))
                }
                None => s.to_owned(),
            }
        });
    Ok(Some(SessionEvent::UserStatus {
        uid,
        username: short(t.get(1), bound::MAX_USERNAME).unwrap_or_default(),
        status: status_from_code(code),
        status_text,
        status_text_cut,
        status_expires_at: t.get(7).and_then(|v| RcDate::deserialize(v).ok()),
    }))
}

/// `roles-change`; `user.name` is cleared (the server puts the acting user's
/// name there), so only the id and the username are read.
fn role_change(v: &Value) -> Result<Option<SessionEvent>, Over> {
    let (Some(kind), Some(role)) = (
        id(v.get("type"), bound::MAX_TOKEN)?,
        id(v.get("_id"), bound::MAX_TOKEN)?,
    ) else {
        return Ok(None);
    };
    let user = match v.get("u") {
        Some(u) if u.is_object() => match u.get("_id") {
            None => Some(String::new()),
            Some(_) => id(u.get("_id"), bound::MAX_ID)?,
        }
        .map(|id| UserRef {
            id,
            username: short(u.get("username"), bound::MAX_USERNAME),
            name: None,
        }),
        _ => None,
    };
    Ok(Some(SessionEvent::RolesChanged(Box::new(RoleAssignment {
        kind,
        role,
        user,
        scope: id(v.get("scope"), bound::MAX_ID)?,
    }))))
}

/// The admin- and server-set events of `stream-notify-logged` (EXEMPT from
/// the bounds: design §3.4, "the rest of `fields.tsv`").
fn decode_notify_logged_admin(event: &str, args: &[Value]) -> Option<SessionEvent> {
    let first = args.first();
    Some(match event {
        "updateEmojiCustom" => {
            SessionEvent::EmojiCustomUpdated(Box::new(parse::<EmojiData>(first?)?.emoji_data))
        }
        "deleteEmojiCustom" => {
            SessionEvent::EmojiCustomDeleted(Box::new(parse::<EmojiData>(first?)?.emoji_data))
        }
        "updateCustomUserStatus" => SessionEvent::CustomUserStatusUpdated(Box::new(
            parse::<UserStatusData>(first?)?.user_status_data,
        )),
        "deleteCustomUserStatus" => SessionEvent::CustomUserStatusDeleted(Box::new(
            parse::<UserStatusData>(first?)?.user_status_data,
        )),
        "permissions-changed" => {
            let (kind, permission) = change::<Permission>(args)?;
            SessionEvent::PermissionChanged {
                kind,
                permission: Box::new(permission),
            }
        }
        "private-settings-changed" => {
            let (kind, setting) = setting_change(args)?;
            SessionEvent::SettingChanged {
                kind,
                setting: Box::new(setting),
                public: false,
            }
        }
        "banner-changed" | "new-banner" => SessionEvent::BannerChanged {
            banner_id: opt_str(first?.get("bannerId"))?,
        },
        _ => return None,
    })
}

fn decode_notify_all(event: &str, args: &[Value]) -> Option<SessionEvent> {
    Some(match event {
        "public-settings-changed" => {
            let (kind, setting) = setting_change(args)?;
            SessionEvent::SettingChanged {
                kind,
                setting: Box::new(setting),
                public: true,
            }
        }
        "updateCustomSound" => SessionEvent::CustomSoundUpdated(Box::new(
            parse::<SoundData>(args.first()?)?.sound_data,
        )),
        "deleteCustomSound" => SessionEvent::CustomSoundDeleted(Box::new(
            parse::<SoundData>(args.first()?)?.sound_data,
        )),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// An event payload that does not parse is logged without its text.
    #[test]
    fn invalid_payloads_are_logged_without_their_text() {
        let logged = crate::json_error::captured_logs(|| {
            assert_eq!(parse::<u32>(&json!("SECRETMARK")), None);
        });
        assert!(logged.contains("invalid event payload"), "{logged}");
        assert!(!logged.contains("SECRETMARK"), "{logged}");
    }

    /// A `user-status` text past its bound arrives cut and says so; one
    /// within it arrives whole and unmarked.
    #[test]
    fn long_stream_status_marks_cut() {
        let event = |text: String| user_status(&json!(["u1", "bob", 1, text, "Bob"]));
        let Ok(Some(SessionEvent::UserStatus {
            status_text: Some(t),
            status_text_cut,
            ..
        })) = event("x".repeat(600))
        else {
            panic!("no status event")
        };
        assert!(status_text_cut);
        assert!(
            t.len() <= STATUS_TEXT_BYTES && t.ends_with('…'),
            "{}",
            t.len()
        );
        let Ok(Some(SessionEvent::UserStatus {
            status_text: Some(t),
            status_text_cut,
            ..
        })) = event("y".repeat(100))
        else {
            panic!("no status event")
        };
        assert!(!status_text_cut);
        assert_eq!(t, "y".repeat(100));
    }
}
