//! Finding people and rooms: the records of `Account.find`,
//! `Account.directory` and `Account.check_room_name`.
//!
//! Every string a member of a server can make long is bounded here, where
//! the record is built: names and titles with [`label`], a topic as one line
//! of at most [`MAX_LINE`] characters, ids and user names against
//! [`MAX_ID_LEN`] (a row whose id is longer is left out, never cut), and the
//! avatar addresses by [`avatar_url`]. No record carries an e-mail address:
//! the models they are built from have none.

use rocketchat::ServerUrl;
use rocketchat::models::{RoomSummary, RoomType, UserSummary};
use rocketchat::rest::{
    DirectoryItem, DirectoryItemKind, DirectorySort as RcSort, DirectoryType as RcType,
};
use rustket_core::Workspace;
use rustket_core::find::forward_target;
use rustket_core::permissions::post_block;
use rustket_core::room_list::{Avatar, RoomListItem};
use rustket_core::workspace::RoomEntry;

use super::account::PresenceStatus;
use super::room_list::{RoomKind, avatar_url, cut_id};
use super::text::{MAX_ID_LEN, MAX_LABEL, MAX_LINE, label, line, shown_label};
use crate::FfiError;
use crate::error::Refusal;

/// The most rows of each kind `Account.find` answers.
pub(crate) const MAX_FOUND: usize = 50;

/// The most characters a search text (or a room name to check) may have.
pub(crate) const MAX_QUERY_CHARS: usize = 256;

/// A person, as a search shows one.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct UserRow {
    /// At most 255 bytes (a longer one leaves the row out).
    pub user_id: String,
    /// The exact user name (what `@username` and a direct message use); at
    /// most 255 bytes, a longer one leaves the row out.
    pub username: String,
    /// The real name: on one line, at most 300 characters (a longer one
    /// ends with `…`); `None` when the server sent none.
    pub name: Option<String>,
    /// `/avatar/<username>` of this server (load it with
    /// `Account.fetch_asset`).
    pub avatar_url: String,
    /// The presence the server sent with the row, if any.
    pub status: Option<PresenceStatus>,
}

impl UserRow {
    /// `None` for a user without a user name, with an id or user name longer
    /// than an id may be, or with a user name that cannot be shown as it is.
    pub(crate) fn of(u: &UserSummary, server: &ServerUrl) -> Option<Self> {
        let username = u.username.as_deref()?;
        if u.id.len() > MAX_ID_LEN
            || username.len() > MAX_ID_LEN
            || shown_label(username) != username
        {
            return None;
        }
        Some(Self {
            user_id: u.id.clone(),
            username: username.to_owned(),
            name: u
                .name
                .as_deref()
                .map(|n| label(n, MAX_LABEL))
                .filter(|n| !n.is_empty()),
            avatar_url: avatar_url(
                server,
                &Avatar::User {
                    username: username.to_owned(),
                },
                "",
            ),
            status: u.status.map(Into::into),
        })
    }
}

/// A room `Account.find` found.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FoundRoom {
    /// At most 255 bytes (a longer one leaves the row out).
    pub rid: String,
    pub kind: RoomKind,
    /// The name to show (real or user name as configured, as the room
    /// list shows it): on one line, at most 300 characters.
    pub title: String,
    /// The room's own name as the server has it, as `RoomRow.room_name`
    /// (for a direct message the other user's user name); empty when it is
    /// longer than 255 bytes. Not for display.
    pub name: String,
    /// Same-origin; load it with `Account.fetch_asset`.
    pub avatar_url: String,
    /// The user has a subscription to it. True for every room of the
    /// user's own, and for a room the server's search added that the user
    /// has joined (one beyond the 50 of the user's own that match); false
    /// for a room that opens as a preview.
    pub joined: bool,
    /// Joined but not in the room list (`open: false`); opening it shows it
    /// there again.
    pub hidden: bool,
    pub archived: bool,
}

impl FoundRoom {
    /// A room of the user's own (`Candidate::Joined`).
    pub(crate) fn joined(item: &RoomListItem, hidden: bool, server: &ServerUrl) -> Option<Self> {
        if item.rid.len() > MAX_ID_LEN {
            return None;
        }
        Some(Self {
            rid: item.rid.clone(),
            kind: item.kind.into(),
            title: label(&item.display_name, MAX_LABEL),
            name: shown_label(cut_id(&item.name)).into_owned(),
            avatar_url: avatar_url(server, &item.avatar, &item.rid),
            joined: true,
            hidden,
            archived: item.archived,
        })
    }

    /// A room of the server's search (`Candidate::Room`); `joined` as the
    /// workspace says.
    pub(crate) fn remote(r: &RoomSummary, joined: bool, server: &ServerUrl) -> Option<Self> {
        if r.id.len() > MAX_ID_LEN {
            return None;
        }
        let title = r
            .fname
            .as_deref()
            .filter(|f| !f.trim().is_empty())
            .or(r.name.as_deref())
            .unwrap_or(&r.id);
        Some(Self {
            rid: r.id.clone(),
            kind: summary_kind(r),
            title: label(title, MAX_LABEL),
            name: shown_label(cut_id(r.name.as_deref().unwrap_or_default())).into_owned(),
            avatar_url: avatar_url(
                server,
                &Avatar::Room {
                    rid: r.id.clone(),
                    etag: r.avatar_etag.clone(),
                },
                &r.id,
            ),
            joined,
            hidden: false,
            archived: false,
        })
    }
}

/// The kind of a room the server's search sent.
fn summary_kind(r: &RoomSummary) -> RoomKind {
    let private = r.t == RoomType::Private;
    if r.team_main == Some(true) {
        RoomKind::Team { private }
    } else if r.prid.is_some() {
        RoomKind::Discussion
    } else {
        match r.t {
            RoomType::Private => RoomKind::Private,
            RoomType::Direct => RoomKind::Direct,
            RoomType::Livechat | RoomType::Voip => RoomKind::Omnichannel,
            _ => RoomKind::Channel,
        }
    }
}

/// A person `Account.find` found: one the server's search sent who has no
/// direct room among the found rooms or in the room list.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FoundPerson {
    pub user: UserRow,
    /// The user's hidden direct room with this person, when there is one
    /// (opening it shows it in the room list again); `None`: opening the
    /// person starts a direct message.
    pub direct_rid: Option<String>,
}

/// The answer of `Account.find`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FindResults {
    /// The user's rooms that match (hidden and archived ones too), unread
    /// first, then the best match, then the latest activity; after them the
    /// rooms the server's search adds. At most 50.
    pub rooms: Vec<FoundRoom>,
    /// The people the server's search sent, in its order. At most 50.
    pub people: Vec<FoundPerson>,
    /// The server's part is in: false when it could not be had (offline,
    /// a failure, a rate limit). The rooms are then the user's own only;
    /// search again later.
    pub complete: bool,
    /// When the server limited the rate of searches: how long it asked to
    /// wait (milliseconds, from the answer), if it said.
    pub retry_after_ms: Option<u64>,
}

/// What `Account.directory` lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum DirectoryKind {
    /// Public channels and private groups the server lists
    /// (`Abilities.directory_rooms`).
    Channels,
    /// Users (`Abilities.directory_people`).
    People,
    /// Teams (no permission needed).
    Teams,
}

impl From<DirectoryKind> for RcType {
    fn from(k: DirectoryKind) -> Self {
        match k {
            DirectoryKind::Channels => Self::Channels,
            DirectoryKind::People => Self::Users,
            DirectoryKind::Teams => Self::Teams,
        }
    }
}

/// The order of a directory page. People sort by `Name`, `Username` or
/// `Created`; channels and teams by `Name`, `Members` or `Created`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum DirectorySort {
    Name,
    Username,
    Members,
    Created,
}

impl From<DirectorySort> for RcSort {
    fn from(s: DirectorySort) -> Self {
        match s {
            DirectorySort::Name => Self::Name,
            DirectorySort::Username => Self::Username,
            DirectorySort::Members => Self::Members,
            DirectorySort::Created => Self::Created,
        }
    }
}

/// One page of `Account.directory`. No `Debug`: `text` is the user's.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct DirectoryQuery {
    pub kind: DirectoryKind,
    /// Matched against names; empty lists everything. At most 256
    /// characters.
    pub text: String,
    pub sort: DirectorySort,
    pub ascending: bool,
    /// The first row of the page: 0, then the previous page's
    /// `next_offset`.
    pub offset: u64,
}

/// What a directory row is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum DirectoryRowKind {
    Channel { private: bool },
    Team { private: bool },
    User,
}

impl From<DirectoryItemKind> for DirectoryRowKind {
    fn from(k: DirectoryItemKind) -> Self {
        match k {
            DirectoryItemKind::Channel { private } => Self::Channel { private },
            DirectoryItemKind::Team { private } => Self::Team { private },
            DirectoryItemKind::User => Self::User,
        }
    }
}

/// One row of the directory.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DirectoryRow {
    /// The room's or the user's id; at most 255 bytes (a longer one leaves
    /// the row out).
    pub id: String,
    pub kind: DirectoryRowKind,
    /// The name to show: a user's real name, a room's display name, else
    /// `name`; on one line, at most 300 characters.
    pub title: String,
    /// The room's own name as the server has it (as `RoomRow.room_name`),
    /// for a user the user name; empty when it is longer than 255 bytes.
    /// Not for display.
    pub name: String,
    /// A user's exact user name (at most 255 bytes, else `None`); `None`
    /// for a room.
    pub username: Option<String>,
    /// A room's topic: one line, at most 1000 characters.
    pub topic: Option<String>,
    pub users_count: Option<u64>,
    /// A team's number of rooms.
    pub rooms_count: Option<u64>,
    /// When the room or the user was created.
    pub created_ms: Option<i64>,
    /// Same-origin; load it with `Account.fetch_asset`.
    pub avatar_url: String,
    /// A room: the user has a subscription to it. A user: the user has a
    /// direct room with them (possibly hidden).
    pub joined: bool,
}

impl DirectoryRow {
    /// `None` for a row whose id is longer than an id may be.
    pub(crate) fn of(item: &DirectoryItem, joined: bool, server: &ServerUrl) -> Option<Self> {
        if item.id.len() > MAX_ID_LEN {
            return None;
        }
        let username = item
            .username
            .as_deref()
            .filter(|u| u.len() <= MAX_ID_LEN && item.kind == DirectoryItemKind::User);
        let avatar = match (item.kind, username) {
            (DirectoryItemKind::User, Some(u)) => Avatar::User {
                username: u.to_owned(),
            },
            (DirectoryItemKind::User, None) => Avatar::UserId {
                uid: item.id.clone(),
            },
            _ => Avatar::Room {
                rid: item.id.clone(),
                etag: item.avatar_etag.clone(),
            },
        };
        Some(Self {
            id: item.id.clone(),
            kind: item.kind.into(),
            title: label(item.title(), MAX_LABEL),
            name: shown_label(cut_id(&item.name)).into_owned(),
            username: username.map(str::to_owned),
            topic: item
                .topic
                .as_deref()
                .map(|t| line(t, MAX_LINE))
                .filter(|t| !t.is_empty()),
            users_count: item.users_count,
            rooms_count: item.rooms_count,
            created_ms: item.created.map(|t| t.timestamp_millis()),
            avatar_url: avatar_url(server, &avatar, &item.id),
            joined,
        })
    }
}

/// A page of the directory.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DirectoryPage {
    /// At most 25 rows (Rustket's service room is left out, and so is a row
    /// with an id longer than 255 bytes: a page may hold fewer rows than the
    /// server counted).
    pub rows: Vec<DirectoryRow>,
    /// The offset the server answered for.
    pub offset: u64,
    /// How many rows the server has for the query in all (the rows left
    /// out count too).
    pub total: u64,
    /// The `offset` to ask for the next page: counted from the rows the
    /// server sent, not from `rows`, so that no row comes twice. `None`
    /// when the server has no more.
    pub next_offset: Option<u64>,
}

/// The answer of `Account.check_room_name`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum NameCheck {
    /// The name may be used.
    Ok,
    /// Only white space.
    Empty,
    /// The server's name rules refuse it (`UTF8_Channel_Names_Validation`,
    /// `UI_Allow_room_names_with_special_chars`).
    Invalid,
    /// A room of that name exists.
    Taken,
}

/// What `Account.open_target` opens. No `Debug`: names are the user's.
#[derive(Clone, PartialEq, Eq, uniffi::Enum)]
pub enum RoomTarget {
    /// A room by id: one of the room list, a hidden one, or one the user
    /// has not joined (a `FoundRoom`, a `DirectoryRow`, a permalink's room).
    Room { rid: String },
    /// A room by its own name (a link by name). With a leading `#`, as a
    /// `#room` mention is written, a room of the list whose display name it
    /// is opens too when none has it as its own.
    Name { name: String },
    /// The direct message with a user (a `@user` mention, a `FoundPerson`,
    /// a person of the directory); made when there is none. A leading `@`
    /// is ignored.
    User { username: String },
    /// The direct message with these users (a group of up to the server's
    /// limit); made when there is none.
    Users { usernames: Vec<String> },
}

/// Which rooms a picker offers (`Account.forward_targets`,
/// `Account.open_target_for`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum TargetRooms {
    /// Rooms a message can be forwarded to, by the desktop's rule: the user
    /// may post there, the room is not end-to-end encrypted (the server
    /// makes the quote) and is no omnichannel conversation.
    Forward,
    /// Rooms something new can be written into: encrypted ones too, where
    /// this device can encrypt; no omnichannel conversation.
    Write,
}

impl TargetRooms {
    /// Why room `e` is none of these; `None` when it is one.
    pub(crate) fn refusal(self, ws: &Workspace, e: &RoomEntry) -> Option<FfiError> {
        let refused = |refusal| Some(FfiError::Refused { refusal });
        match self {
            Self::Forward if !forward_target(ws, e) => refused(Refusal::ForwardRefused),
            Self::Forward => None,
            Self::Write
                if post_block(ws, e.rid()).is_some()
                    || matches!(e.room_type(), RoomType::Livechat | RoomType::Voip) =>
            {
                refused(Refusal::RoomNotWritable)
            }
            Self::Write => matches!(
                super::encryption::send_mode(ws, e.rid()),
                rustket_core::e2e::outgoing::Mode::Blocked
            )
            .then_some(FfiError::EncryptionRequired),
        }
    }
}

/// A new channel or private group (`Account.create_room`). No `Debug`:
/// the texts are the user's.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct NewRoom {
    /// A private group (`groups.create`, needs `Abilities.create_private`)
    /// instead of a public channel (`channels.create`, needs
    /// `Abilities.create_channel`).
    pub private: bool,
    /// The room's name; the ends' white space is ignored. At most 256
    /// characters.
    pub name: String,
    /// At most 1,000 characters; `None` or blank for none.
    pub topic: Option<String>,
    /// User names to add, at most 100, each at most 255 bytes. Names the
    /// server does not know are left out by the server.
    pub members: Vec<String>,
    /// Only owners, moderators and those allowed may post.
    pub read_only: bool,
    /// A broadcast room: replies go to direct messages.
    pub broadcast: bool,
    /// A private group end-to-end encrypted (where
    /// `Abilities.create_encrypted` offers it; preset it from
    /// `create_encrypted_default`). Set for a public channel, or where it
    /// is not offered: `InvalidArgument`, nothing sent.
    #[uniffi(default = false)]
    pub encrypted: bool,
}

/// The most members `NewRoom.members` and users `RoomTarget::Users` may
/// name.
pub(crate) const MAX_MEMBERS: usize = 100;

/// The most characters `NewRoom.topic` may have.
pub(crate) const MAX_TOPIC_CHARS: usize = 1000;

/// Whether `text` is longer than [`MAX_QUERY_CHARS`]; reads at most one
/// character more.
pub(crate) fn too_long(text: &str) -> bool {
    text.chars().nth(MAX_QUERY_CHARS).is_some()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use rocketchat::models::DirectoryEntry;
    use serde_json::json;

    fn server() -> ServerUrl {
        ServerUrl::parse("https://chat.example.com").unwrap()
    }

    #[test]
    fn long_texts_are_refused_by_characters() {
        assert!(!too_long(&"é".repeat(MAX_QUERY_CHARS)));
        assert!(too_long(&"é".repeat(MAX_QUERY_CHARS + 1)));
        assert!(!too_long(""));
    }

    #[test]
    fn directory_rows_are_bounded() {
        let entry: DirectoryEntry = serde_json::from_value(json!({
            "_id": "r1", "t": "c", "name": "dev", "fname": "Dev \u{202E}room",
            "topic": format!("a\n{}", "t".repeat(5000)), "usersCount": 3,
        }))
        .unwrap();
        let item = DirectoryItem::from_row(RcType::Channels, entry);
        let row = DirectoryRow::of(&item, true, &server()).unwrap();
        assert_eq!(row.title, "Dev room");
        assert_eq!(row.kind, DirectoryRowKind::Channel { private: false });
        let topic = row.topic.unwrap();
        // The protocol's gate cuts it first (`bound::DIRECTORY_ENTRY`).
        assert!(topic.chars().count() <= MAX_LINE, "{}", topic.len());
        assert!(topic.starts_with("a t") && topic.ends_with('…'), "{topic}");
        assert!(
            row.avatar_url.contains("/avatar/room/r1"),
            "{}",
            row.avatar_url
        );
        assert_eq!(row.username, None);
        let mut long = item.clone();
        long.id = "x".repeat(MAX_ID_LEN + 1);
        assert_eq!(DirectoryRow::of(&long, false, &server()), None);
    }

    #[test]
    fn user_rows_need_a_bounded_username() {
        let u: UserSummary = serde_json::from_value(json!({
            "_id": "u1", "username": "bob", "name": "  Bob\n Builder ", "status": "away",
        }))
        .unwrap();
        let row = UserRow::of(&u, &server()).unwrap();
        assert_eq!(row.name.as_deref(), Some("Bob Builder"));
        assert_eq!(row.status, Some(PresenceStatus::Away));
        assert!(
            row.avatar_url.ends_with("/avatar/bob?size=128"),
            "{}",
            row.avatar_url
        );
        let mut long = u.clone();
        long.username = Some("b".repeat(MAX_ID_LEN + 1));
        assert_eq!(UserRow::of(&long, &server()), None);
        let mut turned = u.clone();
        turned.username = Some("al\u{202E}ice".into());
        assert_eq!(UserRow::of(&turned, &server()), None);
        let mut none = u;
        none.username = None;
        assert_eq!(UserRow::of(&none, &server()), None);
    }

    #[test]
    fn remote_rooms_take_their_kind() {
        let r: RoomSummary = serde_json::from_value(json!({
            "_id": "t1", "t": "p", "name": "team", "teamMain": true,
        }))
        .unwrap();
        let row = FoundRoom::remote(&r, false, &server()).unwrap();
        assert_eq!(row.kind, RoomKind::Team { private: true });
        assert_eq!(row.title, "team");
        assert!(!row.joined && !row.hidden && !row.archived);
    }
}
