//! A room's details (`Room.details`), its members (`Room.members`) and files
//! (`Room.files`), and a user's card (`Account.user_card`); the message lists
//! of `Room.message_list` are search pages (`super::search`).
//!
//! Every string a member of a server can make long is bounded here, where
//! the record is built: names with [`label`], the room's topic,
//! announcement and description and a user's bio with [`paragraphs`] (2,000
//! and 1,000 characters), a status text as one line of 300; ids and user
//! names against [`MAX_ID_LEN`] (a row whose id is longer is left out, never
//! cut); addresses by [`avatar_url`] and against [`MAX_URL_LEN`]. A page
//! holds at most 25 rows, whatever the server sent.

use std::fmt;

use rocketchat::ServerUrl;
use rocketchat::models::{FileItem, User, UserRef as RcUserRef, UserSummary};
use rustket_core::Workspace;
use rustket_core::e2e::files::FileItemState;
use rustket_core::room_admin as admin;
use rustket_core::room_details::{
    self as core, FILE_TYPES, RoomAction, card_server_role, member_row_role,
};
use rustket_core::room_list::{self as core_list, Avatar};

use super::account::PresenceStatus;
use super::attachment::{clean_mime, own_asset, own_asset_marked};
use super::discussions::{self, ParentRoom};
use super::people::{BlockAction, Blocking, MemberActions, block_offered, member_actions};
use super::rich::MAX_URL_LEN;
use super::room_list::{AVATAR_PX, RoomKind, avatar_url, cut_id};
use super::settings::{ArchiveAction, archive_action};
use super::text::{MAX_ID_LEN, MAX_LABEL, label, line, paragraphs, shown_label};
use super::timeline::{Author, dm_partner};

/// Rows a page of members or files holds at most (the desktop's panels page
/// by 25: `rustket_core::room_details::PAGE`).
pub(crate) const DETAILS_PAGE: u32 = 25;

/// The most characters of a room's topic, announcement and description.
pub(crate) const MAX_ROOM_TEXT: usize = 2000;

/// The most characters of a user's bio.
pub(crate) const MAX_BIO: usize = 1000;

/// The most roles a member row or a card lists (of each kind).
pub(crate) const MAX_ROLES: usize = 32;

/// What `Room.details` answers: what the room is, from what the account
/// holds (no request). No `Debug` of the room's texts: they are its
/// members'.
#[derive(Clone, PartialEq, Eq, Hash, uniffi::Record)]
pub struct RoomDetails {
    pub rid: String,
    /// The name to show, as the room list shows it (real or user name as
    /// configured): on one line, at most 300 characters.
    pub name: String,
    /// The room's own name as the server has it (for a direct message the
    /// other user's user name), as `RoomRow.room_name`; empty when it is
    /// longer than 255 bytes. Not for display.
    pub room_name: String,
    /// The kind, with its marks: `Team`, `Discussion`.
    pub kind: RoomKind,
    /// Same-origin; load it with `Account.fetch_asset`. Empty when the room
    /// id is longer than 255 bytes.
    pub avatar_url: String,
    /// The topic, the announcement and the description as plain text that
    /// keeps its line breaks (markup not rendered), at most 2,000
    /// characters each (a longer one ends with `…`); `None` when empty.
    pub topic: Option<String>,
    pub announcement: Option<String>,
    pub description: Option<String>,
    /// How many members the server counts, when it said.
    pub member_count: Option<u64>,
    /// Only some members may write (`ro`).
    pub read_only: bool,
    pub archived: bool,
    /// End-to-end encrypted.
    pub encrypted: bool,
    /// Only some members may write, and replies go to them privately.
    pub broadcast: bool,
    /// The user is a member (has a subscription); false for a preview.
    pub joined: bool,
    /// The user marked the room as a favourite.
    pub favorite: bool,
    /// For a one-to-one direct message: the other user's user name (at most
    /// 255 bytes), for `Account.user_card`. `None` otherwise.
    pub dm_username: Option<String>,
    /// The user's notification settings of the room, `None` where they are
    /// not offered (a preview, a room the user is not in);
    /// `Room.save_notifications` changes them.
    pub notifications: Option<super::room_notify::RoomNotifications>,
    /// Which room actions are offered now.
    pub actions: RoomActions,
    /// The room has a list of discussions (`Room.discussions`): the server
    /// allows discussions, and the room is neither one itself nor an
    /// omnichannel room.
    #[uniffi(default = false)]
    pub discussions: bool,
    /// The user may start a discussion in it (`Room.create_discussion`).
    #[uniffi(default = false)]
    pub start_discussion: bool,
    /// A team's main room: its rooms are listed by `Room.team_channels`.
    #[uniffi(default = false)]
    pub team_channels: bool,
    /// The room this discussion belongs to; `None` for any other room.
    #[uniffi(default)]
    pub parent: Option<ParentRoom>,
}

impl fmt::Debug for RoomDetails {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let chars = |s: &Option<String>| s.as_ref().map(|s| s.chars().count());
        f.debug_struct("RoomDetails")
            .field("rid", &self.rid)
            .field("kind", &self.kind)
            .field("topic_chars", &chars(&self.topic))
            .field("announcement_chars", &chars(&self.announcement))
            .field("description_chars", &chars(&self.description))
            .field("member_count", &self.member_count)
            .field("read_only", &self.read_only)
            .field("archived", &self.archived)
            .field("encrypted", &self.encrypted)
            .field("broadcast", &self.broadcast)
            .field("joined", &self.joined)
            .field("favorite", &self.favorite)
            .field("notifications", &self.notifications)
            .field("actions", &self.actions)
            .field("discussions", &self.discussions)
            .field("start_discussion", &self.start_discussion)
            .field("team_channels", &self.team_channels)
            .finish_non_exhaustive()
    }
}

/// The room actions the desktop's room menu offers (the web client's
/// rules): whether each is offered now. All false for a preview.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Record)]
pub struct RoomActions {
    /// Set or clear the favourite mark (a member, favourites on).
    pub favorite: bool,
    /// Hide the room from the room list (a member).
    pub hide: bool,
    /// Leave the room (a member of a channel or private group with the
    /// permission to leave it).
    pub leave: bool,
    /// Add people to the room (`Room.invite`): a channel or private group,
    /// with `add-user-to-joined-room` in a room the user is in, or
    /// `add-user-to-any-c-room` / `add-user-to-any-p-room`.
    pub invite: bool,
    /// Get the room's invite link (`Room.invite_link`): a channel or
    /// private group, with `create-invite-links`.
    pub invite_link: bool,
    /// Edit the room's settings (`Room.settings`, `Room.save_settings`): a
    /// channel or private group, with `edit-room`, whose record the account
    /// holds (a room known only by the user's subscription is not offered:
    /// its fields would all be locked); `RoomSettings.locks` says which
    /// fields.
    pub edit: bool,
    /// Archive or unarchive the room (`Room.set_archived`): a channel or
    /// private group, with `archive-room` / `unarchive-room`.
    pub archive: ArchiveAction,
    /// Delete the room (`Room.delete`): `delete-c`, `delete-p` or
    /// `delete-d` (in a team's room also `delete-team-channel` /
    /// `delete-team-group` there); never a team's main room or a federated
    /// room.
    pub delete: bool,
}

/// The details of room `rid` as the workspace holds them.
pub(crate) fn details(ws: &Workspace, url: &ServerUrl, rid: &str, real_names: bool) -> RoomDetails {
    let room_avatar = || {
        avatar_url(
            url,
            &Avatar::Room {
                rid: rid.to_owned(),
                etag: None,
            },
            rid,
        )
    };
    let Some(entry) = ws.room(rid) else {
        // Not synced yet (a room opened from a link).
        return RoomDetails {
            rid: rid.to_owned(),
            name: label(rid, MAX_LABEL),
            room_name: String::new(),
            kind: RoomKind::Channel,
            avatar_url: room_avatar(),
            topic: None,
            announcement: None,
            description: None,
            member_count: None,
            read_only: false,
            archived: false,
            encrypted: false,
            broadcast: false,
            joined: false,
            favorite: false,
            dm_username: None,
            notifications: None,
            actions: RoomActions {
                favorite: false,
                hide: false,
                leave: false,
                invite: false,
                invite_link: false,
                edit: false,
                archive: ArchiveAction::NotOffered,
                delete: false,
            },
            discussions: false,
            start_discussion: false,
            team_channels: false,
            parent: None,
        };
    };
    let kind = core_list::room_kind(entry);
    let partner = (kind == core_list::RoomKind::Direct)
        .then(|| dm_partner(ws, entry))
        .flatten();
    let avatar = match partner {
        Some(u) if u.len() <= MAX_ID_LEN => Avatar::User {
            username: u.to_owned(),
        },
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
    let room = entry.room.as_ref();
    let text = |t: Option<&String>| {
        t.map(|t| paragraphs(t, MAX_ROOM_TEXT))
            .filter(|t| !t.is_empty())
    };
    let allowed = |a| core::room_action_allowed(ws, rid, a);
    RoomDetails {
        rid: rid.to_owned(),
        name: label(&core_list::display_name(ws, entry, real_names), MAX_LABEL),
        room_name: shown_label(cut_id(entry.name())).into_owned(),
        kind: kind.into(),
        avatar_url: avatar_url(url, &avatar, rid),
        topic: text(room.and_then(|r| r.topic.as_ref())),
        announcement: text(room.and_then(|r| r.announcement.as_ref())),
        description: text(room.and_then(|r| r.description.as_ref())),
        member_count: room.and_then(|r| r.users_count),
        read_only: entry.is_read_only(),
        archived: entry.is_archived(),
        encrypted: entry.is_encrypted(),
        broadcast: room.and_then(|r| r.broadcast) == Some(true),
        joined: entry.sub.is_some(),
        favorite: core::is_favorite(ws, rid),
        dm_username: partner
            .filter(|u| u.len() <= MAX_ID_LEN)
            .map(|u| shown_label(u).into_owned()),
        notifications: super::room_notify::notifications(ws, rid),
        actions: RoomActions {
            favorite: allowed(RoomAction::Favorite(true)),
            hide: allowed(RoomAction::Hide),
            leave: allowed(RoomAction::Leave),
            invite: admin::add_users_offered(ws, rid),
            invite_link: admin::invite_link_offered(ws, rid),
            // The facade's own condition beside the rule: without the
            // room's record every field of `Room.settings` is locked.
            edit: room.is_some() && admin::Allowed::compute(ws, rid).edit,
            archive: archive_action(ws, rid),
            delete: allowed(RoomAction::Delete),
        },
        discussions: discussions::listed(ws, rid),
        start_discussion: discussions::may_start(ws, rid),
        team_channels: discussions::team_of(ws, rid).is_some(),
        parent: discussions::parent_of(ws, rid, real_names),
    }
}

// --- members -------------------------------------------------------------------

/// What `Room.members` asks for.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct MembersQuery {
    /// Members whose user name or name contains it (the server's filter,
    /// case-insensitive); empty for all. At most 256 characters.
    pub text: String,
    /// Only members who are online now.
    pub online_only: bool,
    /// 0 for the first page, then the answer's `next_offset`.
    pub offset: u32,
}

/// One page of `Room.members`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct MembersPage {
    /// At most 25, in the server's order (owners, moderators, then the
    /// others, each by name). Fewer than the server sent when some were
    /// left out (without a user name, an id or user name longer than 255
    /// bytes).
    pub rows: Vec<MemberRow>,
    /// How many members match, as the server counts them.
    pub total: u64,
    /// The `offset` of the next page: set when the server filled this page,
    /// `None` at the end. Count from it, never from the number of rows.
    pub next_offset: Option<u32>,
}

/// A member of a room, as the desktop's member list shows one.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct MemberRow {
    /// At most 255 bytes.
    pub user_id: String,
    /// The exact user name (for a mention, a direct message); at most 255
    /// bytes. `Account.user_card` takes the row's `user_id`.
    pub username: String,
    /// The name to show as the timeline names people: the real name when
    /// the account uses real names and the server sent one, else the user
    /// name; on one line, at most 300 characters.
    pub name: String,
    /// `/avatar/<username>` of this server (`Account.fetch_asset`).
    pub avatar_url: String,
    /// The presence the account knows, else the one the server sent with
    /// the row, else offline.
    pub status: PresenceStatus,
    /// The member's roles in this room the desktop shows on the row
    /// (`owner`, `moderator`, `leader`), in the server's order; ids for the
    /// host's own labels.
    pub roles: Vec<String>,
}

/// The rows of a members page: at most [`DETAILS_PAGE`], each built once.
pub(crate) fn member_rows(
    ws: &Workspace,
    url: &ServerUrl,
    members: &[UserSummary],
    real_names: bool,
) -> Vec<MemberRow> {
    members
        .iter()
        .filter_map(|u| {
            let username = u.username.as_deref().filter(|n| !n.is_empty())?;
            (u.id.len() <= MAX_ID_LEN && username.len() <= MAX_ID_LEN).then_some((u, username))
        })
        .take(DETAILS_PAGE as usize)
        .map(|(u, username)| MemberRow {
            user_id: u.id.clone(),
            username: username.to_owned(),
            name: shown_name(username, u.name.as_deref(), real_names),
            avatar_url: url.avatar_user(username, Some(AVATAR_PX)),
            status: core::user_status(ws, &u.id, u.status).into(),
            roles: u
                .roles
                .iter()
                .flatten()
                .filter(|r| member_row_role(r))
                .take(MAX_ROLES)
                .cloned()
                .collect(),
        })
        .collect()
}

/// A person's name as the timeline shows it: the real name when `real_names`
/// and it is not blank, else the user name.
fn shown_name(username: &str, name: Option<&str>, real_names: bool) -> String {
    real_names
        .then(|| name.map(|n| label(n, MAX_LABEL)).filter(|n| !n.is_empty()))
        .flatten()
        .unwrap_or_else(|| label(username, MAX_LABEL))
}

// --- message lists ---------------------------------------------------------------

/// Which list of a room's messages `Room.message_list` gives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum MessageListKind {
    /// The room's pinned messages.
    Pinned,
    /// The messages of the room the user starred.
    Starred,
    /// The messages of the room that mention the user.
    Mentions,
}

impl From<MessageListKind> for core::MessageList {
    fn from(k: MessageListKind) -> Self {
        match k {
            MessageListKind::Pinned => Self::Pinned,
            MessageListKind::Starred => Self::Starred,
            MessageListKind::Mentions => Self::Mentions,
        }
    }
}

// --- files -----------------------------------------------------------------------

/// Which files `Room.files` lists: the desktop's type groups.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FileKind {
    All,
    Images,
    Videos,
    Audio,
    Texts,
    /// The server's `application` group (documents, archives, …).
    Other,
}

impl FileKind {
    /// The server's `typeGroup` of this kind (`FILE_TYPES`).
    pub(crate) fn type_group(self) -> Option<&'static str> {
        FILE_TYPES[match self {
            Self::All => 0,
            Self::Images => 1,
            Self::Videos => 2,
            Self::Audio => 3,
            Self::Texts => 4,
            Self::Other => 5,
        }]
    }
}

/// What `Room.files` asks for.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct FilesQuery {
    pub kind: FileKind,
    /// Files whose name contains it (the server's filter); empty for all.
    /// At most 256 characters.
    pub text: String,
    /// 0 for the first page, then the answer's `next_offset`.
    pub offset: u32,
}

/// One page of `Room.files`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FilesPage {
    /// At most 25, newest first. Fewer than the server sent when some were
    /// left out (an id longer than 255 bytes).
    pub rows: Vec<FileRow>,
    /// As `MembersPage.next_offset`.
    pub next_offset: Option<u32>,
}

/// A file of the room, as the desktop's files list shows one.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FileRow {
    /// At most 255 bytes.
    pub file_id: String,
    /// The file's name, on one line, at most 300 characters; safe to show,
    /// not to name a saved file (`Account.download` cleans the name it is
    /// given).
    pub name: String,
    /// The type the server stored (e.g. `image/png`), when it is a plain
    /// type.
    pub mime: Option<String>,
    /// Bytes, as the server says.
    pub size: u64,
    /// The file on this server, for `Account.download` (and, for a picture
    /// to show, `Account.fetch_asset`): absolute, made from a path of at
    /// most 8 KiB (so up to 8 KiB longer than the server's address). Empty
    /// when the server gave no address of its own, a path longer than 8
    /// KiB, or the file is encrypted and its metadata could not be
    /// decrypted here. An encrypted file's address is opaque: it opens only
    /// through this account, decrypted.
    pub url: String,
    /// When it was uploaded (Unix milliseconds), when the server said.
    pub uploaded_ms: Option<i64>,
    /// Who uploaded it, as the timeline names people; `None` when the
    /// server did not say.
    pub uploader: Option<Author>,
    /// What the timeline would draw for it.
    pub shape: FileShape,
    /// An end-to-end encrypted upload. With a `url`, its name, type and
    /// shape are the decrypted metadata's; without one it cannot be read
    /// here (no key, or metadata too large): `name` is empty and `mime`
    /// `None`, show a placeholder.
    pub encrypted: bool,
}

/// What kind of file a row is, by the rule the timeline's attachments follow
/// (the server's picture, sound and video fields go by the file's type).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FileShape {
    /// A picture (`AttachmentContent::Image`).
    Image,
    /// A sound (`FileMedia::Audio`).
    Audio,
    /// A video (`FileMedia::Video`).
    Video,
    /// Any other file (`FileMedia::Other`).
    Other,
}

/// The rows of a files page: at most [`DETAILS_PAGE`], each built once.
pub(crate) fn file_rows(
    ws: &Workspace,
    url: &ServerUrl,
    files: &[FileItem],
    states: &[FileItemState],
    real_names: bool,
) -> Vec<FileRow> {
    files
        .iter()
        .zip(states)
        .filter(|(f, _)| !f.id.is_empty() && f.id.len() <= MAX_ID_LEN)
        .take(DETAILS_PAGE as usize)
        .map(|(f, s)| file_row(ws, url, f, *s, real_names))
        .collect()
}

/// The row of `f`, whose encrypted metadata (if any) was processed into
/// `state` (`FileRegistry::process_file_items`).
fn file_row(
    ws: &Workspace,
    url: &ServerUrl,
    f: &FileItem,
    state: FileItemState,
    real_names: bool,
) -> FileRow {
    let encrypted = state != FileItemState::Plain;
    let mime = f.mime.as_deref().and_then(clean_mime);
    let shape = shape_of(mime.as_deref(), f.type_group.as_deref());
    FileRow {
        file_id: f.id.clone(),
        name: label(&f.name, MAX_LABEL),
        mime,
        size: f.size,
        url: match state {
            FileItemState::Undecryptable => String::new(),
            // Marked by `process_file_items` with the key it recorded.
            FileItemState::Decrypted => f
                .download_path()
                .filter(|p| p.len() <= MAX_URL_LEN)
                .and_then(|p| own_asset_marked(url, p))
                .unwrap_or_default(),
            FileItemState::Plain => f
                .download_path()
                .filter(|p| p.len() <= MAX_URL_LEN)
                .and_then(|p| own_asset(url, p))
                .unwrap_or_default(),
        },
        uploaded_ms: f.uploaded_at.map(|d| d.timestamp_millis()),
        uploader: f.user.as_ref().map(|u| person(ws, url, u, real_names)),
        shape,
        encrypted,
    }
}

/// The shape of a file of type `mime` (else of the server's type group).
fn shape_of(mime: Option<&str>, group: Option<&str>) -> FileShape {
    let major = mime
        .and_then(|m| m.split('/').next())
        .or(group)
        .unwrap_or_default();
    match major {
        "image" => FileShape::Image,
        "audio" => FileShape::Audio,
        "video" => FileShape::Video,
        _ => FileShape::Other,
    }
}

/// A user the server named in a record, as the timeline names a sender
/// (`timeline::author_of` without an integration's alias and avatar).
fn person(ws: &Workspace, url: &ServerUrl, u: &RcUserRef, real_names: bool) -> Author {
    let username = u.username.as_deref().filter(|n| !n.is_empty());
    let name = real_names
        .then(|| {
            u.name
                .as_deref()
                .map(|n| label(n, MAX_LABEL))
                .filter(|n| !n.is_empty())
        })
        .flatten()
        .or_else(|| username.map(|n| label(n, MAX_LABEL)))
        .unwrap_or_default();
    let id = if u.id.len() <= MAX_ID_LEN {
        u.id.as_str()
    } else {
        ""
    };
    let avatar = match username.filter(|n| n.len() <= MAX_ID_LEN) {
        Some(n) => Some(url.avatar_user(n, Some(AVATAR_PX))),
        None => (!id.is_empty()).then(|| url.avatar_user_id(id, Some(AVATAR_PX))),
    };
    Author {
        user_id: id.to_owned(),
        username: username.map(|n| label(n, MAX_LABEL)),
        name,
        avatar_url: avatar,
        is_me: !id.is_empty() && ws.user_id() == Some(id),
    }
}

// --- a user's card -----------------------------------------------------------------

/// The user `Account.user_card` asks about. No `Debug`: it names a person.
#[derive(Clone, PartialEq, Eq, uniffi::Enum)]
pub enum UserRef {
    /// By exact user name: a mention, a direct room's partner
    /// (`RoomDetails.dm_username`). At most 255 bytes.
    Username { username: String },
    /// By user id: a member's row (`MemberRow.user_id`), a message's author
    /// (`Author.user_id`). At most 255 bytes.
    Id { user_id: String },
}

/// What `Account.user_card` answers: who a person is, as the desktop's user
/// panel shows them. No `Debug` of the bio and the status text.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct UserCard {
    /// At most 255 bytes.
    pub user_id: String,
    /// The exact user name; at most 255 bytes.
    pub username: String,
    /// The name to show (the real name, else the user name), on one line,
    /// at most 300 characters.
    pub name: String,
    /// `/avatar/<username>` of this server (`Account.fetch_asset`).
    pub avatar_url: String,
    /// The presence the account knows, else the user record's, else offline.
    pub status: PresenceStatus,
    /// The custom status text (the presence's, else the record's), on one
    /// line, at most 300 characters; `None` when blank.
    pub status_text: Option<String>,
    /// The user's server roles the desktop shows (all but `user`), in the
    /// server's order: role ids (`admin`, `bot`, a custom role's name) for
    /// the host's own labels. At most 32, each at most 255 bytes.
    pub roles: Vec<String>,
    /// The user's roles in the room named by `rid` (`owner`, `moderator`,
    /// `leader`, …). `None` when no room was named or its roles could not
    /// be had (the card shows without them); empty in a direct message.
    pub room_roles: Option<Vec<String>>,
    /// The user's bio as plain text that keeps its line breaks, at most
    /// 1,000 characters; `None` when empty.
    pub bio: Option<String>,
    /// The user's offset from UTC in minutes, when they shared it: the
    /// host shows their local time.
    pub utc_offset_min: Option<i32>,
    /// What the user may do to this person in the room named by `rid`
    /// (`Room.member_action` on a handle of that room): `None` when no room
    /// was named, the room is not a channel or a private group, or nothing
    /// is offered. The role actions need `room_roles`: none without them.
    pub member: Option<MemberActions>,
    /// It is the signed-in user.
    pub is_me: bool,
    /// The account's own one-to-one room with this user, when it has one
    /// (hidden ones too); open it with `Account.open_target(Room …)`.
    pub direct_rid: Option<String>,
    /// A direct message may be opened with this user: not the user's own
    /// card, and the room exists or the user may create direct messages.
    /// Open it with `Account.open_target(User { username })`.
    pub can_message: bool,
    /// Block or unblock this person (`Room.member_action` with
    /// `MemberAction::Block`/`Unblock` on a handle of the room named by
    /// `rid`): offered when that room is the user's 1:1 direct room with
    /// them, by the desktop's rule.
    pub block: BlockAction,
    /// "Report user" is offered (`Account.report_user` with `user_id`):
    /// anyone but the user, by the desktop's rule.
    pub can_report: bool,
    /// Block or unblock this person from any card (`Account.block_person`),
    /// where `block` is the direct room's own offer.
    pub blocking: Blocking,
}

impl fmt::Debug for UserCard {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UserCard")
            .field("user_id", &self.user_id)
            .field("username", &self.username)
            .field("status", &self.status)
            .field(
                "status_text_chars",
                &self.status_text.as_ref().map(|s| s.chars().count()),
            )
            .field("roles", &self.roles)
            .field("room_roles", &self.room_roles)
            .field("bio_chars", &self.bio.as_ref().map(|s| s.chars().count()))
            .field("utc_offset_min", &self.utc_offset_min)
            .field("member", &self.member)
            .field("block", &self.block)
            .field("can_report", &self.can_report)
            .field("blocking", &self.blocking)
            .field("is_me", &self.is_me)
            .field("direct_rid", &self.direct_rid)
            .field("can_message", &self.can_message)
            .finish_non_exhaustive()
    }
}

/// Role ids as a card or row keeps them: ids longer than 255 bytes or empty
/// left out, at most [`MAX_ROLES`].
pub(crate) fn bounded_roles<'a>(roles: impl Iterator<Item = &'a String>) -> Vec<String> {
    roles
        .filter(|r| !r.is_empty() && r.len() <= MAX_ID_LEN)
        .take(MAX_ROLES)
        .map(|r| shown_label(r).into_owned())
        .collect()
}

/// The card of `user` (a `users.info` answer for `asked`), with the user's
/// roles in the room `rid` asked about (`None` when none was, or they could
/// not be had) and what may be done to them there. `None` when the record has an id longer than 255 bytes, names
/// another user, or (asked by id) has no user name of at most 255 bytes.
pub(crate) fn card(
    ws: &Workspace,
    url: &ServerUrl,
    asked: &UserRef,
    user: &User,
    rid: Option<&str>,
    room_roles: Option<Vec<String>>,
) -> Option<UserCard> {
    if user.id.is_empty() || user.id.len() > MAX_ID_LEN {
        return None;
    }
    let username = match asked {
        UserRef::Username { username: asked } => {
            let username = user.username.as_deref().unwrap_or(asked);
            username.eq_ignore_ascii_case(asked).then_some(username)?
        }
        UserRef::Id { user_id } => {
            if user.id != *user_id {
                return None;
            }
            user.username
                .as_deref()
                .filter(|n| !n.is_empty() && n.len() <= MAX_ID_LEN)?
        }
    };
    let is_me = ws.user_id() == Some(user.id.as_str());
    let direct_rid = (!is_me)
        .then(|| rustket_core::open::local_dm(ws, username))
        .flatten()
        .filter(|rid| rid.len() <= MAX_ID_LEN);
    let name = user
        .name
        .as_deref()
        .map(|n| label(n, MAX_LABEL))
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| label(username, MAX_LABEL));
    let status_text = core::user_status_text(ws, &user.id, user.status_text.as_deref())
        .map(|s| line(&s, MAX_LABEL))
        .filter(|s| !s.is_empty());
    let member =
        rid.and_then(|rid| member_actions(ws, rid, &user.id, username, room_roles.as_deref()));
    let block = BlockAction::of(rid.and_then(|rid| block_offered(ws, rid, &user.id, username)));
    Some(UserCard {
        user_id: user.id.clone(),
        username: username.to_owned(),
        name,
        avatar_url: url.avatar_user(username, Some(AVATAR_PX)),
        status: core::user_status(ws, &user.id, user.status).into(),
        status_text,
        roles: bounded_roles(user.roles.iter().flatten().filter(|r| card_server_role(r))),
        room_roles,
        member,
        block,
        can_report: rustket_core::moderation::can_report(ws, &user.id),
        blocking: Blocking::of(ws, rid, &user.id, username),
        bio: user
            .bio
            .as_deref()
            .map(|b| paragraphs(b, MAX_BIO))
            .filter(|b| !b.is_empty()),
        utc_offset_min: user
            .utc_offset
            .and_then(core::utc_offset_secs)
            .map(|s| s / 60),
        can_message: !is_me
            && (direct_rid.is_some() || rustket_core::permissions::can_create_dm(ws)),
        is_me,
        direct_rid,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shapes_follow_the_type() {
        assert_eq!(shape_of(Some("image/png"), None), FileShape::Image);
        assert_eq!(shape_of(Some("audio/ogg"), Some("image")), FileShape::Audio);
        assert_eq!(shape_of(Some("video/mp4"), None), FileShape::Video);
        assert_eq!(shape_of(None, Some("video")), FileShape::Video);
        assert_eq!(shape_of(Some("application/pdf"), None), FileShape::Other);
        assert_eq!(shape_of(None, None), FileShape::Other);
    }

    #[test]
    fn kinds_are_the_desktops_groups() {
        assert_eq!(FileKind::All.type_group(), None);
        assert_eq!(FileKind::Images.type_group(), Some("image"));
        assert_eq!(FileKind::Videos.type_group(), Some("video"));
        assert_eq!(FileKind::Audio.type_group(), Some("audio"));
        assert_eq!(FileKind::Texts.type_group(), Some("text"));
        assert_eq!(FileKind::Other.type_group(), Some("application"));
    }

    #[test]
    fn names_follow_the_preference() {
        assert_eq!(shown_name("bob", Some("Bob B"), true), "Bob B");
        assert_eq!(shown_name("bob", Some("Bob B"), false), "bob");
        assert_eq!(shown_name("bob", Some(" \u{202E} "), true), "bob");
        assert_eq!(shown_name("bob", None, true), "bob");
    }
}
