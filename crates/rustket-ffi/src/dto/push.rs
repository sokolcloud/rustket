//! Push notifications: the device token's service (`Rustket.set_push_token`),
//! an account's registration state (`AccountSnapshot.push`) and an incoming
//! push read for the host (`Rustket.push_note`).

use super::room_list::RoomKind;
use crate::error::ErrorInfo;

/// The push service of the device's token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum PushTokenKind {
    /// Firebase Cloud Messaging (Android).
    Fcm,
    /// Apple Push Notification service (iOS).
    Apns,
}

impl From<PushTokenKind> for rocketchat::rest::PushTokenKind {
    fn from(k: PushTokenKind) -> Self {
        match k {
            PushTokenKind::Fcm => Self::Gcm,
            PushTokenKind::Apns => Self::Apn,
        }
    }
}

/// Where an account's registration of the device's push token stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum PushStatus {
    /// The host gave no token (`set_push_token`), or cleared it.
    NoToken,
    /// The server does not send pushes (`Push_enable` is off): nothing is
    /// registered.
    ServerOff,
    /// The server sends through Rocket.Chat's own gateway, which delivers
    /// only to Rocket.Chat's own apps: nothing is registered, and this app
    /// gets no push from it. As the server last said under this login; asked
    /// again at every session start.
    OfficialGateway,
    /// A token, but no session yet, or a registration (or the question
    /// before it, which gateway the server uses) under way or due.
    Waiting,
    /// The server holds the token for this login.
    Registered,
    /// The last attempt failed (the registration, or the question before
    /// it); the next one comes once, 60 s later, while the session lives,
    /// otherwise at the next session start. A failed question replaces
    /// neither `OfficialGateway` nor, while no registration is due,
    /// `Registered`.
    Failed,
}

/// An account's push registration (`AccountSnapshot.push`). Nothing of the
/// token itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct PushState {
    pub status: PushStatus,
    /// `Some(true)`: the server sends through Rocket.Chat's own gateway,
    /// which delivers only to Rocket.Chat's own apps, so this app gets no
    /// push from it and nothing is registered (`OfficialGateway`). `None`:
    /// not known (asked once per session before a registration; an older
    /// server cannot say).
    pub official_gateway: Option<bool>,
}

impl Default for PushState {
    fn default() -> Self {
        Self {
            status: PushStatus::NoToken,
            official_gateway: None,
        }
    }
}

/// What an incoming push is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum PushNoteKind {
    /// A message, with its room, sender, title and text as the server sent
    /// them.
    Message,
    /// A message whose text the server left out (`message-id-only`: the
    /// server's setting, or a gateway that shortened a large push): only the
    /// account, the message id and the room id when sent.
    IdOnly,
    /// A push without a message (the server's test push): only the title and
    /// the text; no account.
    Plain,
}

/// An incoming push, read for display (`Rustket.push_note`). Every text is
/// bounded: names and the title as labels of at most 300 characters, the
/// text as one line of at most 1000, without the links of quoted messages
/// (absent when nothing else is in it); an id longer than 255 bytes is absent.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PushNote {
    /// The account (`Account.server_id`) the push is for; absent for
    /// `Plain`.
    pub account_id: Option<String>,
    /// That account's workspace name as the app lists it: the server's name,
    /// or its address when it has none or another server here has the same
    /// one. Present with `account_id`; also before `start`, when there is no
    /// `AccountInfo` to ask.
    pub account_name: Option<String>,
    pub kind: PushNoteKind,
    pub room_id: Option<String>,
    pub room_kind: Option<RoomKind>,
    pub room_name: Option<String>,
    /// The thread's root message when the message is a thread reply.
    pub thread_id: Option<String>,
    pub message_id: Option<String>,
    pub sender_name: Option<String>,
    pub sender_username: Option<String>,
    /// The message is of an end-to-end encrypted room: its text is not
    /// readable here (the push's text is the server's placeholder).
    pub encrypted: bool,
    pub title: Option<String>,
    pub text: Option<String>,
    /// The server's notification id: the same for every push of one room
    /// (the place to group or replace them); 0 when absent.
    pub group: i32,
    /// A call that rings: its notification ends with the ringing or by the
    /// person, not because the room was read.
    #[uniffi(default = false)]
    pub call: bool,
    /// A thread's reply, also one sent to the channel and one whose
    /// `thread_id` is absent for its length. Its unread mark can go without
    /// anybody reading it: that its room was read does not say it was seen.
    #[uniffi(default = false)]
    pub in_thread: bool,
    /// The user of `account_id` the push is for: whoever acts on its
    /// notification later says it (`QuickNote`).
    #[uniffi(default = None)]
    pub user_id: Option<String>,
    /// When the server made the push, in milliseconds since 1970 by its own
    /// clock, the one of `RoomRow.last_seen_ms`; made after the message was
    /// saved. Only of `push_note_apple`, and absent when the push does not
    /// say it (an older gateway, one that left it out for its size) or says
    /// what is no time. On Android the platform names a time itself.
    #[uniffi(default = None)]
    pub sent_ms: Option<i64>,
}

/// What a notification's button acts on (`Account.quick_reply`,
/// `Account.quick_read`), as the pushes it shows said it. No `Debug`: it names
/// people and rooms.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct QuickNote {
    /// `PushNote.user_id`: another user who signed in here meanwhile answers
    /// `NotSignedIn`.
    pub user_id: String,
    pub room_id: String,
    pub thread_id: Option<String>,
    /// For a reply the last message of a push the notification shows; for a
    /// mark its last message, one of the person's own included.
    pub message_id: String,
    /// `sender_username`, `room_kind` and `room_name` of that push: a reply is
    /// refused where the server says otherwise.
    #[uniffi(default = None)]
    pub sender_username: Option<String>,
    #[uniffi(default = None)]
    pub room_kind: Option<RoomKind>,
    #[uniffi(default = None)]
    pub room_name: Option<String>,
}

/// How `Account.quick_reply` ended.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum QuickReply {
    /// The server has it.
    Sent { id: String },
    /// The server has not confirmed it. It stands in its room, on the disk too,
    /// and goes out by the rules of a message that waits: when the app is
    /// opened and the rooms are up to date.
    Kept { id: String },
    /// As `Kept`, but its request left and nobody answered, so it may have
    /// arrived (it is looked for before it goes again), or the phone did not
    /// confirm that it is on the disk: with the end of the process it may be
    /// gone.
    Unsure { id: String },
    /// The server, or a gateway before it, refused it (no right, muted, the
    /// room is gone). It stands in its room as not sent.
    Refused { id: String, error: ErrorInfo },
    /// Not sent. The text is in the message field of the room or thread,
    /// behind what was there: a slash command, too long, a room that is
    /// encrypted, no time left, or the notification's message is not where it
    /// said. While the account is still being read the text comes into the
    /// field with it (in this process). A host
    /// whose own field of that room is alive puts the text there too. In an
    /// encrypted room the field is kept in memory only.
    InField,
    /// Not sent, and the text is to be written again: nobody is signed in, or
    /// the sign-in is over, the room takes no message, or the phone's secrets
    /// could not be read (the text then comes into the message field with
    /// them, while the process lives).
    NotSent { error: ErrorInfo },
}

impl QuickReply {
    pub(crate) fn name(&self) -> &'static str {
        match self {
            Self::Sent { .. } => "sent",
            Self::Kept { .. } => "kept",
            Self::Unsure { .. } => "unsure",
            Self::Refused { .. } => "refused",
            Self::InField => "in the field",
            Self::NotSent { .. } => "not sent",
        }
    }
}

/// How `Account.quick_read` ended.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum QuickRead {
    /// The room or thread is read on the server.
    Read,
    /// Nothing was marked: something came after what the notification showed,
    /// or that cannot be told, or the person marked the room unread.
    LeftUnread,
    /// Not marked.
    Failed { error: ErrorInfo },
}

impl QuickRead {
    pub(crate) fn name(&self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::LeftUnread => "left unread",
            Self::Failed { .. } => "failed",
        }
    }
}
