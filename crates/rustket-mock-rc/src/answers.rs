//! `POST /__mock/answer`: how a server answers the requests of the sign-in,
//! of the room list, of an open room, of threads, of a send, of the changes of
//! a message, of people, of reports, of the pictures, of files, of keys, of a
//! search, of new rooms, of what the user does to a room, of the user's status,
//! record and account,
//! of messages searched for and of the lists of a room from now on.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use serde_json::json;

use crate::login;
use crate::mock_rc::{Gate, MockRc, Reply, Request, Take};
use crate::world::{World, searched_room};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum On {
    /// The three requests of the login options, asked for signed out.
    Options,
    Login,
    Code,
    Mail,
    Me,
    /// `rooms.get` and `subscriptions.get`, the first load's and later ones.
    Rooms,
    Avatars,
    History,
    Read,
    Sync,
    Info,
    Message,
    /// `chat.getThreadMessages`.
    Thread,
    /// `chat.getThreadsList`.
    Threads,
    /// `chat.sendMessage`.
    Send,
    /// All of the following.
    Change,
    React,
    Edit,
    Delete,
    /// Both ways, as the next one.
    Pin,
    Star,
    /// `subscriptions.unread`.
    Unread,
    /// Both ways too.
    Follow,
    /// The reads of a person's card and of the members of a room.
    People,
    /// Of these the roles alone.
    Roles,
    /// All of the following.
    Member,
    /// Given or taken, any of the three.
    Role,
    /// Both ways, as `Ignore` and `Block`.
    Mute,
    Remove,
    Ignore,
    /// Both ways, also by the methods of before 8.6.
    Block,
    /// `im.create`.
    Create,
    /// `rooms.hide`.
    Hide,
    /// Of a message or of a person.
    Report,
    /// The bytes of an uploaded file or of its thumbnail.
    File,
    /// `rooms.media`.
    Media,
    /// `rooms.mediaConfirm`.
    Confirm,
    /// `e2e.fetchMyKeys`.
    FetchKeys,
    /// `e2e.setUserPublicAndPrivateKeys`.
    SaveKeys,
    /// `users.resetE2EKey`.
    ResetKeys,
    /// Every other request of `e2e.*`.
    RoomKeys,
    /// `users.autocomplete` and `rooms.autocomplete.channelAndPrivate`.
    Suggest,
    /// `spotlight`.
    Find,
    Directory,
    /// `rooms.nameExists`.
    Name,
    /// `rooms.join`.
    Join,
    /// `channels.create` and `groups.create`.
    NewRoom,
    /// `rooms.favorite`.
    Favorite,
    /// `rooms.leave`.
    Leave,
    /// `rooms.saveNotification`.
    Notify,
    /// `channels.invite` and `groups.invite`.
    Invite,
    /// `findOrCreateInvite`.
    InviteLink,
    /// `rooms.saveRoomSettings`.
    RoomSettings,
    /// `rooms.changeArchivationState`, both ways.
    Archive,
    /// `rooms.delete`.
    DeleteRoom,
    /// `e2e.resetRoomKey`, which [`On::RoomKeys`] covers too.
    ResetRoomKey,
    /// `users.updateOwnBasicInfo`.
    Profile,
    /// `users.setAvatar` and `users.resetAvatar`.
    Avatar,
    /// `pw.getPolicy`.
    Policy,
    /// `users.deleteOwnAccount`.
    DeleteAccount,
    /// `users.setStatus`.
    Status,
    /// `custom-user-status.list`.
    Statuses,
    /// `chat.search` and the provider's search.
    Search,
    /// `rocketchatSearch.getProvider`.
    Provider,
    /// `chat.getPinnedMessages`.
    Pinned,
    /// `chat.getStarredMessages`.
    Starred,
    /// `chat.getMentionedMessages`.
    Mentioned,
    /// `channels.files`, `groups.files` and `im.files`.
    RoomFiles,
    /// `chat.getDiscussions`.
    Discussions,
    /// `teams.listRooms`.
    TeamRooms,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum How {
    #[default]
    Ok,
    Hold,
    Cut,
    NotFound,
    /// The server failed.
    Error,
    /// Too many requests, once; then `Ok`.
    Limit,
    /// The server did what was asked, and the answer breaks off.
    Lost,
    /// The server says no.
    Refused,
}

/// How long the server asks for after too many requests.
const LIMIT_MS: i64 = 2_000;

/// How one kind of request is answered, and the gate its held ones wait for.
#[derive(Default)]
struct Kind {
    how: How,
    gate: Gate,
    /// So many requests are answered as ever before one meets the limit.
    after: u32,
}

/// The requests of a kind, or those of the kind about one room.
type Which = (On, Option<String>);

#[derive(Clone, Default)]
pub struct Answers(Arc<Mutex<HashMap<Which, Kind>>>);

impl Answers {
    /// `world` lists every send, change, act on a person, report, request for
    /// or of a file, join, new room, search and [`World::writes`], also one that
    /// its route never sees.
    pub fn install(mock: &MockRc, world: Option<World>) -> Self {
        let answers = Self::default();
        let all = answers.clone();
        mock.intercept(move |r| {
            let Some(on) = On::of(r) else {
                return Take::Route;
            };
            match &world {
                Some(world) if on == On::Send => world.send_came(r),
                Some(world) if on.is_change() => world.change_came(r),
                Some(world) if on.is_act() => world.member_came(r),
                Some(world) if on == On::Report => world.report_came(r),
                Some(world) if on == On::File => world.file_came(r),
                Some(world) if on == On::Media => world.media_came(r),
                Some(world) if on == On::Confirm => world.confirm_came(r),
                Some(world) if on == On::Join => world.join_came(r),
                Some(world) if on == On::NewRoom => world.new_room_came(r),
                Some(world) if on.is_own() => world.write_came(r),
                Some(world) if on == On::Search => world.search_came(r),
                _ => {}
            }
            all.take(on, on.room(r))
        });
        answers
    }

    /// Without `not-found` for a page, a send and a change: the client takes a
    /// 404 that is not the API's for a server without the endpoint and asks an
    /// older method for the page instead; no server that the app knows is
    /// without the others. For the two steps of an upload the client has no
    /// other way, so a 404 is a failure like another.
    ///
    /// What is done to a room, the user's record and their account can be
    /// `not-found`: no older method does any of it, so the app takes the 404 as
    /// a failure.
    ///
    /// `rid`: only the requests about this room. `after`: so many pass before
    /// the limit.
    pub fn set(
        &self,
        on: On,
        rid: Option<String>,
        (how, after): (How, u32),
    ) -> Result<(), &'static str> {
        if after > 0 && how != How::Limit {
            return Err("after is for how=limit alone");
        }
        if rid.is_some() && !on.is_of_room() {
            return Err(
                "rid is for search, pinned, starred, mentioned, room-files and discussions only",
            );
        }
        let step = matches!(on, On::Media | On::Confirm);
        let keys = matches!(on, On::SaveKeys | On::ResetKeys | On::RoomKeys);
        let single = matches!(on, On::Send | On::Report | On::Join | On::NewRoom) || on.is_own();
        let writes = step || keys || single || on.is_change() || on.is_act();
        let of_people = matches!(on, On::People | On::Roles);
        let without = (writes && !step && !on.is_managing()) || on == On::History;
        if without && how == How::NotFound {
            return Err("how must not be not-found for history or one of the older writes");
        }
        if !writes && !of_people && matches!(how, How::Lost | How::Refused) {
            return Err("how must be lost or refused for a write, people or roles only");
        }
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let kind = all.entry((on, rid)).or_default();
        (kind.how, kind.after) = (how, after);
        match how {
            How::Ok => std::mem::take(&mut kind.gate).open(),
            // What is held was done already: its answer breaks off.
            How::Cut | How::Lost if writes => std::mem::take(&mut kind.gate).cut(),
            // The first half of the bytes is there.
            How::Cut if on == On::File => std::mem::take(&mut kind.gate).cut(),
            _ => {}
        }
        Ok(())
    }

    fn take(&self, on: On, rid: Option<String>) -> Take {
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        // What is said of one room goes before what is said of the kind, and
        // what is said of one change before what is said of all; the same for
        // people.
        let says = |which: &Which| all.get(which).is_some_and(|kind| kind.how != How::Ok);
        let whichs = [(on, rid), (on, None)];
        let which = whichs.into_iter().find(|which| says(which));
        let which = which.unwrap_or((on.all(), None));
        let Some(kind) = all.get_mut(&which) else {
            return Take::Route;
        };
        Take::Instead(match kind.how {
            How::Ok => return Take::Route,
            How::Hold if on == On::File => return Take::HoldRest(kind.gate.clone()),
            How::Hold => return Take::Hold(kind.gate.clone()),
            How::Lost => return Take::Lose,
            How::Cut => Reply::cut(),
            How::Refused => failure(400, "error-not-allowed"),
            How::NotFound => Reply::not_found(),
            How::Error => failure(500, "Internal server error"),
            How::Limit if kind.after > 0 => {
                kind.after -= 1;
                return Take::Route;
            }
            How::Limit => {
                kind.how = How::Ok;
                std::mem::take(&mut kind.gate).open();
                Reply::rate_limited(LIMIT_MS)
            }
        })
    }
}

/// The API's failure without a code.
pub fn failure(status: u16, error: &str) -> Reply {
    Reply::json(status, json!({"success": false, "error": error}))
}

impl On {
    /// The name that covers this one too, else itself.
    fn all(self) -> Self {
        match self {
            Self::Roles => Self::People,
            Self::ResetRoomKey => Self::RoomKeys,
            Self::Role | Self::Mute | Self::Remove | Self::Ignore | Self::Block => Self::Member,
            on if on.is_change() => Self::Change,
            on => on,
        }
    }

    /// What `members` lists.
    fn is_act(self) -> bool {
        self.all() == Self::Member || matches!(self, Self::Create | Self::Hide)
    }

    /// What `writes` lists.
    fn is_own(self) -> bool {
        let older = [Self::Favorite, Self::Leave, Self::Notify, Self::Status];
        older.contains(&self) || self.is_managing()
    }

    /// What is done to a room, the user's record and their account.
    fn is_managing(self) -> bool {
        matches!(
            self,
            Self::Invite
                | Self::InviteLink
                | Self::RoomSettings
                | Self::Archive
                | Self::DeleteRoom
                | Self::ResetRoomKey
                | Self::Profile
                | Self::Avatar
                | Self::DeleteAccount
        )
    }

    /// What can be said of one room alone.
    fn is_of_room(self) -> bool {
        matches!(
            self,
            Self::Search
                | Self::Pinned
                | Self::Starred
                | Self::Mentioned
                | Self::RoomFiles
                | Self::Discussions
        )
    }

    /// The room that a request of such a kind is about.
    fn room(self, r: &Request) -> Option<String> {
        if !self.is_of_room() {
            return None;
        }
        r.query_param("roomId").or_else(|| searched_room(r))
    }

    fn is_change(self) -> bool {
        matches!(
            self,
            Self::Change
                | Self::React
                | Self::Edit
                | Self::Delete
                | Self::Pin
                | Self::Star
                | Self::Unread
                | Self::Follow
        )
    }

    pub fn named(name: &str) -> Option<Self> {
        Some(match name {
            "options" => Self::Options,
            "login" => Self::Login,
            "code" => Self::Code,
            "mail" => Self::Mail,
            "me" => Self::Me,
            "rooms" => Self::Rooms,
            "avatars" => Self::Avatars,
            "history" => Self::History,
            "read" => Self::Read,
            "sync" => Self::Sync,
            "info" => Self::Info,
            "message" => Self::Message,
            "thread" => Self::Thread,
            "threads" => Self::Threads,
            "send" => Self::Send,
            "change" => Self::Change,
            "react" => Self::React,
            "edit" => Self::Edit,
            "delete" => Self::Delete,
            "pin" => Self::Pin,
            "star" => Self::Star,
            "unread" => Self::Unread,
            "follow" => Self::Follow,
            "people" => Self::People,
            "roles" => Self::Roles,
            "member" => Self::Member,
            "role" => Self::Role,
            "mute" => Self::Mute,
            "remove" => Self::Remove,
            "ignore" => Self::Ignore,
            "block" => Self::Block,
            "create" => Self::Create,
            "hide" => Self::Hide,
            "report" => Self::Report,
            "file" => Self::File,
            "media" => Self::Media,
            "confirm" => Self::Confirm,
            "fetch-keys" => Self::FetchKeys,
            "save-keys" => Self::SaveKeys,
            "reset-keys" => Self::ResetKeys,
            "room-keys" => Self::RoomKeys,
            "suggest" => Self::Suggest,
            "find" => Self::Find,
            "directory" => Self::Directory,
            "name" => Self::Name,
            "join" => Self::Join,
            "new-room" => Self::NewRoom,
            "favorite" => Self::Favorite,
            "leave" => Self::Leave,
            "notify" => Self::Notify,
            "invite" => Self::Invite,
            "invite-link" => Self::InviteLink,
            "room-settings" => Self::RoomSettings,
            "archive" => Self::Archive,
            "delete-room" => Self::DeleteRoom,
            "reset-room-key" => Self::ResetRoomKey,
            "profile" => Self::Profile,
            "avatar" => Self::Avatar,
            "policy" => Self::Policy,
            "delete-account" => Self::DeleteAccount,
            "status" => Self::Status,
            "statuses" => Self::Statuses,
            "search" => Self::Search,
            "provider" => Self::Provider,
            "pinned" => Self::Pinned,
            "starred" => Self::Starred,
            "mentioned" => Self::Mentioned,
            "room-files" => Self::RoomFiles,
            "discussions" => Self::Discussions,
            "team-rooms" => Self::TeamRooms,
            _ => return None,
        })
    }

    fn of(r: &Request) -> Option<Self> {
        Some(match (r.method.as_str(), r.path.as_str()) {
            // A session reads the settings too, with its token.
            ("GET", "/api/info" | "/api/v1/settings.public" | "/api/v1/settings.oauth")
                if r.header("x-auth-token").is_none() =>
            {
                Self::Options
            }
            ("POST", "/api/v1/login") if login::has_code(r) => Self::Code,
            ("POST", "/api/v1/login") => Self::Login,
            ("POST", "/api/v1/users.2fa.sendEmailCode") => Self::Mail,
            ("GET", "/api/v1/me") => Self::Me,
            ("GET", "/api/v1/rooms.get" | "/api/v1/subscriptions.get") => Self::Rooms,
            ("GET", "/api/v1/rooms.history") => Self::History,
            ("POST", "/api/v1/subscriptions.read" | "/api/v1/chat.readThread") => Self::Read,
            ("GET", "/api/v1/chat.syncMessages") => Self::Sync,
            ("GET", "/api/v1/rooms.info") => Self::Info,
            ("GET", "/api/v1/chat.getMessage") => Self::Message,
            ("GET", "/api/v1/chat.getThreadMessages") => Self::Thread,
            ("GET", "/api/v1/chat.getThreadsList") => Self::Threads,
            ("POST", "/api/v1/chat.sendMessage") => Self::Send,
            ("POST", "/api/v1/chat.react") => Self::React,
            ("POST", "/api/v1/chat.update") => Self::Edit,
            ("POST", "/api/v1/chat.delete") => Self::Delete,
            ("POST", "/api/v1/chat.pinMessage" | "/api/v1/chat.unPinMessage") => Self::Pin,
            ("POST", "/api/v1/chat.starMessage" | "/api/v1/chat.unStarMessage") => Self::Star,
            ("POST", "/api/v1/subscriptions.unread") => Self::Unread,
            ("POST", "/api/v1/chat.followMessage" | "/api/v1/chat.unfollowMessage") => Self::Follow,
            ("GET", path) if path.starts_with("/avatar/") => Self::Avatars,
            ("GET", path) if path.starts_with("/file-upload/") => Self::File,
            ("POST", path) if path.starts_with("/api/v1/rooms.media/") => Self::Media,
            ("POST", path) if path.starts_with("/api/v1/rooms.mediaConfirm/") => Self::Confirm,
            ("GET", "/api/v1/e2e.fetchMyKeys") => Self::FetchKeys,
            ("POST", "/api/v1/e2e.setUserPublicAndPrivateKeys") => Self::SaveKeys,
            ("POST", "/api/v1/users.resetE2EKey") => Self::ResetKeys,
            ("POST", "/api/v1/e2e.resetRoomKey") => Self::ResetRoomKey,
            (_, path) if path.starts_with("/api/v1/e2e.") => Self::RoomKeys,
            (method, path) => {
                let name = path.strip_prefix("/api/v1/")?;
                return Self::of_list(method, name)
                    .or_else(|| Self::of_managing(method, name))
                    .or_else(|| Self::of_people(method, name));
            }
        })
    }
}

impl On {
    fn of_list(method: &str, name: &str) -> Option<Self> {
        Some(match (method, name) {
            ("GET", "chat.search") | ("POST", "method.call/rocketchatSearch.search") => {
                Self::Search
            }
            ("POST", "method.call/rocketchatSearch.getProvider") => Self::Provider,
            ("GET", "chat.getPinnedMessages") => Self::Pinned,
            ("GET", "chat.getStarredMessages") => Self::Starred,
            ("GET", "chat.getMentionedMessages") => Self::Mentioned,
            ("GET", "channels.files" | "groups.files" | "im.files") => Self::RoomFiles,
            ("GET", "chat.getDiscussions") => Self::Discussions,
            ("GET", "teams.listRooms") => Self::TeamRooms,
            _ => return None,
        })
    }

    fn of_managing(method: &str, name: &str) -> Option<Self> {
        Some(match (method, name) {
            ("POST", "channels.invite" | "groups.invite") => Self::Invite,
            ("POST", "findOrCreateInvite") => Self::InviteLink,
            ("POST", "rooms.saveRoomSettings") => Self::RoomSettings,
            ("POST", "rooms.changeArchivationState") => Self::Archive,
            ("POST", "rooms.delete") => Self::DeleteRoom,
            ("POST", "users.updateOwnBasicInfo") => Self::Profile,
            ("POST", "users.setAvatar" | "users.resetAvatar") => Self::Avatar,
            ("GET", "pw.getPolicy") => Self::Policy,
            ("POST", "users.deleteOwnAccount") => Self::DeleteAccount,
            _ => return None,
        })
    }

    fn of_people(method: &str, name: &str) -> Option<Self> {
        Some(match (method, name) {
            ("GET", "users.info" | "rooms.membersOrderedByRole" | "im.members") => Self::People,
            ("GET", "channels.roles" | "groups.roles") => Self::Roles,
            ("GET", "chat.ignoreUser") => Self::Ignore,
            ("POST", "rooms.muteUser" | "rooms.unmuteUser") => Self::Mute,
            ("POST", "channels.kick" | "groups.kick" | "teams.removeMember") => Self::Remove,
            ("POST", "im.blockUser" | "method.call/blockUser" | "method.call/unblockUser") => {
                Self::Block
            }
            ("POST", "im.create") => Self::Create,
            ("POST", "rooms.hide") => Self::Hide,
            ("POST", "chat.reportMessage" | "moderation.reportUser") => Self::Report,
            ("GET", "users.autocomplete" | "rooms.autocomplete.channelAndPrivate") => Self::Suggest,
            ("GET", "spotlight") => Self::Find,
            ("GET", "directory") => Self::Directory,
            ("GET", "rooms.nameExists") => Self::Name,
            ("POST", "rooms.join") => Self::Join,
            ("POST", "channels.create" | "groups.create") => Self::NewRoom,
            ("POST", "rooms.favorite") => Self::Favorite,
            ("POST", "rooms.leave") => Self::Leave,
            ("POST", "rooms.saveNotification") => Self::Notify,
            ("POST", "users.setStatus") => Self::Status,
            ("GET", "custom-user-status.list") => Self::Statuses,
            ("POST", name) => {
                let name = name
                    .strip_prefix("channels.")
                    .or(name.strip_prefix("groups."))?;
                let role = name.strip_prefix("add").or(name.strip_prefix("remove"))?;
                matches!(role, "Owner" | "Moderator" | "Leader").then_some(Self::Role)?
            }
            _ => return None,
        })
    }
}

impl How {
    pub fn named(name: &str) -> Option<Self> {
        Some(match name {
            "ok" => Self::Ok,
            "hold" => Self::Hold,
            "cut" => Self::Cut,
            "not-found" => Self::NotFound,
            "error" => Self::Error,
            "limit" => Self::Limit,
            "lost" => Self::Lost,
            "refused" => Self::Refused,
            _ => return None,
        })
    }
}
