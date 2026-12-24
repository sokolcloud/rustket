//! A room's administration: the actions on a member (roles, mute, remove,
//! ignore) and which of them are offered, adding people and the invite link
//! and when they are offered, and the room's settings form with its body,
//! its validation, its save and archive calls and what the user may change.
//! Moved from the desktop's room panels, which keep their labels, icons,
//! confirmations and widgets; shared with the mobile facade. Verified
//! against Rocket.Chat 8.9.1.

use rocketchat::models::{Room, RoomType, lenient};
use rocketchat::rest::Query;
use rocketchat::{RcDate, RestClient, Result};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::own_state::{self, OwnState};
use crate::permissions::{self, ids};
use crate::workspace::Workspace;

// ---- room settings ------------------------------------------------------------

/// System message types hidden by "Hide system messages" (the web client's
/// `MessageTypesValues`).
pub const SYSTEM_MESSAGE_TYPES: &[&str] = &[
    "uj",
    "ujt",
    "ul",
    "ult",
    "ru",
    "removed-user-from-team",
    "au",
    "ui",
    "uir",
    "added-user-to-team",
    "mute_unmute",
    "user-banned",
    "user-unbanned",
    "r",
    "ut",
    "wm",
    "rm",
    "subscription-role-added",
    "subscription-role-removed",
    "room-archived",
    "room-unarchived",
    "room_changed_privacy",
    "room_changed_avatar",
    "room_changed_topic",
    "room_e2e_enabled",
    "room_e2e_disabled",
    "room-removed-read-only",
    "room-set-read-only",
    "room-disallowed-reacting",
    "room-allowed-reacting",
    "user-added-room-to-team",
    "user-converted-to-channel",
    "user-converted-to-team",
    "user-deleted-room-from-team",
    "user-removed-room-from-team",
    "room_changed_announcement",
    "room_changed_description",
];

/// The texts of the room settings form the gate cut or dropped: shown,
/// never edited or sent back (design §3.5 "Editors").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Locked {
    pub name: bool,
    pub topic: bool,
    pub announcement: bool,
    pub description: bool,
}

impl Locked {
    fn or(self, o: Self) -> Self {
        Self {
            name: self.name || o.name,
            topic: self.topic || o.topic,
            announcement: self.announcement || o.announcement,
            description: self.description || o.description,
        }
    }
}

/// The key [`RoomSettings::validate`] returns for a name with white space
/// where the server does not allow it.
pub const ERR_NAME_SPACES: &str = "room_panel.err_name_spaces";

/// The room settings form.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RoomSettings {
    pub name: String,
    pub topic: String,
    pub announcement: String,
    pub description: String,
    pub private: bool,
    pub read_only: bool,
    pub react_when_read_only: bool,
    pub archived: bool,
    pub hide_system_messages: bool,
    pub locked: Locked,
}

impl RoomSettings {
    /// `special_chars`: the `UI_Allow_room_names_with_special_chars` setting.
    /// Like the web's `getRoomName`, discussions (and every room when special
    /// characters are allowed) are edited by their display name (`fname`).
    pub fn from_room(r: &Room, special_chars: bool) -> Self {
        let hide = match &r.sys_mes {
            Some(Value::Array(a)) => !a.is_empty(),
            Some(Value::Bool(b)) => !*b,
            _ => false,
        };
        let by_fname = (r.prid.is_some() || special_chars)
            && r.fname.as_deref().is_some_and(|n| !n.is_empty());
        let locks = permissions::room_edit_locks(r);
        Self {
            name: if by_fname {
                r.fname.clone()
            } else {
                r.name.clone()
            }
            .unwrap_or_default(),
            topic: r.topic.clone().unwrap_or_default(),
            announcement: r.announcement.clone().unwrap_or_default(),
            description: r.description.clone().unwrap_or_default(),
            private: r.t == RoomType::Private,
            read_only: r.ro == Some(true),
            react_when_read_only: r.react_when_read_only == Some(true),
            archived: r.archived == Some(true),
            hide_system_messages: hide,
            locked: Locked {
                name: if by_fname { locks.fname } else { locks.name },
                topic: locks.topic,
                announcement: locks.announcement,
                description: locks.description,
            },
        }
    }

    /// Body of `rooms.saveRoomSettings` with only the fields that changed
    /// (archiving goes through `rooms.changeArchivationState`), never a
    /// locked one. `None` when nothing but the archive state changed.
    pub fn payload(&self, rid: &str, before: &Self) -> Option<Value> {
        let mut body = serde_json::Map::new();
        let mut set = |k: &str, v: Value| {
            body.insert(k.into(), v);
        };
        let locked = self.locked.or(before.locked);
        if !locked.name && self.name.trim() != before.name {
            set("roomName", self.name.trim().into());
        }
        if !locked.topic && self.topic != before.topic {
            set("roomTopic", self.topic.clone().into());
        }
        if !locked.announcement && self.announcement != before.announcement {
            set("roomAnnouncement", self.announcement.clone().into());
        }
        if !locked.description && self.description != before.description {
            set("roomDescription", self.description.clone().into());
        }
        if self.private != before.private {
            set("roomType", if self.private { "p" } else { "c" }.into());
        }
        if self.read_only != before.read_only {
            set("readOnly", self.read_only.into());
        }
        if self.react_when_read_only != before.react_when_read_only {
            set("reactWhenReadOnly", self.react_when_read_only.into());
        }
        if self.hide_system_messages != before.hide_system_messages {
            let list: Vec<&str> = if self.hide_system_messages {
                SYSTEM_MESSAGE_TYPES.to_vec()
            } else {
                Vec::new()
            };
            set("systemMessages", json!(list));
        }
        if body.is_empty() {
            return None;
        }
        body.insert("rid".into(), rid.into());
        Some(Value::Object(body))
    }

    /// Client-side validation; returns an i18n key. `free_form`: discussions
    /// and servers allowing special characters accept any non-empty name.
    pub fn validate(&self, free_form: bool) -> Option<&'static str> {
        if self.locked.name {
            // Not sent: whatever the field holds.
            return None;
        }
        let name = self.name.trim();
        if name.is_empty() {
            return Some("room_panel.err_name_required");
        }
        if !free_form && name.chars().any(char::is_whitespace) {
            return Some(ERR_NAME_SPACES);
        }
        None
    }
}

/// The settings form of `rid` as the workspace holds the room (`None`: no
/// room record).
pub fn room_settings(ws: &Workspace, rid: &str) -> Option<RoomSettings> {
    ws.room(rid)
        .and_then(|e| e.room.as_ref())
        .map(|r| RoomSettings::from_room(r, ws.settings().allow_special_chars_in_room_names()))
}

/// The `free_form` of [`RoomSettings::validate`] for `rid`: the server
/// allows special characters in room names, or the room is a discussion.
pub fn free_form_name(ws: &Workspace, rid: &str) -> bool {
    ws.settings().allow_special_chars_in_room_names()
        || ws.room(rid).is_some_and(|e| e.is_discussion())
}

pub async fn save_room_settings(rest: RestClient, body: Value) -> Result<()> {
    rest.post_ok("rooms.saveRoomSettings", &body).await
}

pub async fn set_archived(rest: RestClient, rid: String, archived: bool) -> Result<()> {
    rest.post_ok(
        "rooms.changeArchivationState",
        &json!({ "rid": rid, "action": if archived { "archive" } else { "unarchive" } }),
    )
    .await
}

/// The save of the settings form: the settings body first (when one), then
/// the archive state (when it changed); the first failure ends it.
pub async fn save_settings(
    rest: RestClient,
    rid: String,
    payload: Option<Value>,
    archive: Option<bool>,
) -> Result<()> {
    if let Some(body) = payload {
        save_room_settings(rest.clone(), body).await?;
    }
    if let Some(a) = archive {
        set_archived(rest, rid, a).await?;
    }
    Ok(())
}

/// What the current user may change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Allowed {
    pub edit: bool,
    pub change_type: bool,
    pub read_only: bool,
    pub react_when_read_only: bool,
    pub archive: bool,
    pub unarchive: bool,
}

impl Allowed {
    /// The web client's `useEditRoomPermissions` with the channel/group
    /// directives (`allowRoomSettingChange`): only channels and private
    /// groups have these settings (omnichannel rooms have their own form);
    /// broadcast rooms keep read-only on.
    pub fn compute(ws: &Workspace, rid: &str) -> Self {
        let Some(entry) = ws.room(rid) else {
            return Self::default();
        };
        let t = entry.room_type();
        if !matches!(t, RoomType::Channel | RoomType::Private) {
            return Self::default();
        }
        let edit = permissions::can_edit_room(ws, rid);
        let room = entry.room.as_ref();
        let broadcast = room.and_then(|r| r.broadcast) == Some(true);
        let is_admin = ws.me().is_some_and(|m| m.has_role("admin"));
        let is_default = room.and_then(|r| r.default) == Some(true);
        // A team's child room changes type with the team permissions in the
        // team's main room.
        let (create_c, create_p) = if crate::teams::is_child_room(ws, rid) {
            let main = crate::teams::team_of(ws, rid).and_then(|(_, m)| m);
            (
                permissions::has_permission(ws, "create-team-channel", main.as_deref()),
                permissions::has_permission(ws, "create-team-group", main.as_deref()),
            )
        } else {
            (
                permissions::can_create_channel(ws),
                permissions::can_create_group(ws),
            )
        };
        let change_type = (!is_default || is_admin)
            && ((t == RoomType::Private && create_c) || (t == RoomType::Channel && create_p));
        Self {
            edit,
            change_type: edit && change_type,
            read_only: edit
                && !broadcast
                && permissions::has_permission(ws, "set-readonly", Some(rid)),
            react_when_read_only: edit
                && !broadcast
                && permissions::has_permission(ws, "set-react-when-readonly", Some(rid)),
            archive: permissions::has_permission(ws, ids::ARCHIVE_ROOM, Some(rid)),
            unarchive: permissions::has_permission(ws, ids::UNARCHIVE_ROOM, Some(rid)),
        }
    }
}

/// Whether the room has the channel settings form at all (web
/// `useChannelSettingsRoomAction`: groups `channel` and `group`).
pub fn settings_offered(ws: &Workspace, rid: &str) -> bool {
    ws.room(rid)
        .is_some_and(|e| matches!(e.room_type(), RoomType::Channel | RoomType::Private))
        && permissions::can_edit_room(ws, rid)
}

// ---- members / user actions --------------------------------------------------------

/// A room role a member can be given.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Role {
    Owner,
    Moderator,
    Leader,
}

impl Role {
    pub fn id(self) -> &'static str {
        match self {
            Self::Owner => "owner",
            Self::Moderator => "moderator",
            Self::Leader => "leader",
        }
    }

    /// `channels.addOwner`, `groups.removeLeader`, …
    pub fn endpoint(self, t: RoomType, add: bool) -> String {
        let name = match self {
            Self::Owner => "Owner",
            Self::Moderator => "Moderator",
            Self::Leader => "Leader",
        };
        let verb = if add { "add" } else { "remove" };
        let p = if t == RoomType::Private {
            "groups"
        } else {
            "channels"
        };
        format!("{p}.{verb}{name}")
    }
}

/// A moderation action on a member, with its endpoint and body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UserAction {
    SetRole(Role, bool),
    /// Mute (`true`) or unmute.
    Mute(bool),
    Remove,
    /// Ignore (`true`) or stop ignoring.
    Ignore(bool),
}

/// Endpoint call for `action` on `user` (id, username) in room `rid`.
#[derive(Debug, Clone, PartialEq)]
pub enum Call {
    Post(String, Value),
    Get(String, Vec<(String, String)>),
}

pub fn user_action_call(
    action: &UserAction,
    t: RoomType,
    rid: &str,
    team: Option<&str>,
    uid: &str,
    username: &str,
) -> Call {
    match action {
        UserAction::SetRole(role, add) => Call::Post(
            role.endpoint(t, *add),
            json!({ "roomId": rid, "userId": uid }),
        ),
        UserAction::Mute(mute) => Call::Post(
            if *mute {
                "rooms.muteUser"
            } else {
                "rooms.unmuteUser"
            }
            .into(),
            json!({ "roomId": rid, "username": username }),
        ),
        UserAction::Remove => match team {
            Some(team) => Call::Post(
                "teams.removeMember".into(),
                json!({ "teamId": team, "userId": uid }),
            ),
            None => Call::Post(
                format!(
                    "{}.kick",
                    if t == RoomType::Private {
                        "groups"
                    } else {
                        "channels"
                    }
                ),
                json!({ "roomId": rid, "userId": uid }),
            ),
        },
        UserAction::Ignore(ignore) => Call::Get(
            "chat.ignoreUser".into(),
            vec![
                ("rid".into(), rid.into()),
                ("userId".into(), uid.into()),
                ("ignore".into(), ignore.to_string()),
            ],
        ),
    }
}

/// [`user_action_call`] for `action` on the member `uid` (`username`) of
/// `rid`, with the room's type and, in a team's main room, its team (a
/// member is removed from the team there). `None` when the workspace does
/// not hold the room.
pub fn member_action_call(
    ws: &Workspace,
    rid: &str,
    action: &UserAction,
    uid: &str,
    username: &str,
) -> Option<Call> {
    let entry = ws.room(rid)?;
    let team = entry
        .is_team()
        .then(|| entry.room.as_ref().and_then(|r| r.team_id.clone()))
        .flatten();
    Some(user_action_call(
        action,
        entry.room_type(),
        rid,
        team.as_deref(),
        uid,
        username,
    ))
}

pub async fn run_call(rest: RestClient, call: Call) -> Result<()> {
    match call {
        Call::Post(path, body) => rest.post_ok(&path, &body).await,
        Call::Get(path, q) => {
            let mut query = Query::new();
            for (k, v) in &q {
                query = query.push(k, v);
            }
            let _: Value = rest.get(&path, &query).await?;
            Ok(())
        }
    }
}

/// The web client's `getUserIsMuted`, with a third answer: `Unknown` when
/// the gate cut a list the user is not in the kept tail of (design D10).
pub fn mute_state(ws: &Workspace, rid: &str, username: &str) -> OwnState {
    let Some(room) = ws.room(rid).and_then(|e| e.room.as_ref()) else {
        return OwnState::No;
    };
    let muted = own_state::muted(room, Some(username));
    if room.ro != Some(true) {
        return muted;
    }
    let unmuted = own_state::unmuted(room, Some(username));
    if permissions::has_permission(ws, ids::POST_READONLY, Some(rid)) {
        // Muted when in `muted` and not in `unmuted`.
        return match (unmuted, muted) {
            (OwnState::Yes, _) | (_, OwnState::No) => OwnState::No,
            (OwnState::No, m) => m,
            (OwnState::Unknown, _) => OwnState::Unknown,
        };
    }
    // Read-only: muted unless in `unmuted`.
    match unmuted {
        OwnState::Yes => OwnState::No,
        OwnState::No => OwnState::Yes,
        OwnState::Unknown => OwnState::Unknown,
    }
}

pub fn is_ignored(ws: &Workspace, rid: &str, uid: &str) -> bool {
    ws.subscription(rid)
        .and_then(|s| s.ignored.as_ref())
        .is_some_and(|l| l.iter().any(|u| u == uid))
}

/// Moderation actions offered for `user` in `rid` (the web client's
/// `useUserInfoActions` rules: channels and groups only). Role actions need
/// the user's room roles (`None`: not loaded).
pub fn available_actions(
    ws: &Workspace,
    rid: &str,
    uid: &str,
    username: &str,
    room_roles: Option<&[String]>,
) -> Vec<UserAction> {
    let Some(entry) = ws.room(rid) else {
        return Vec::new();
    };
    if !matches!(entry.room_type(), RoomType::Channel | RoomType::Private) {
        return Vec::new();
    }
    let me = ws.user_id() == Some(uid);
    let mut out = Vec::new();
    if let Some(room_roles) = room_roles {
        let has_role = |r: &str| room_roles.iter().any(|x| x == r);
        for (role, perm) in [
            (Role::Owner, ids::SET_OWNER),
            (Role::Moderator, ids::SET_MODERATOR),
            (Role::Leader, ids::SET_LEADER),
        ] {
            if permissions::has_permission(ws, perm, Some(rid)) {
                out.push(UserAction::SetRole(role, !has_role(role.id())));
            }
        }
    }
    if !me && permissions::can_mute_users(ws, rid) {
        // Unknown: both (the server refuses what it must).
        let state = mute_state(ws, rid, username);
        if state.may_be_out() {
            out.push(UserAction::Mute(true));
        }
        if state.may_be_in() {
            out.push(UserAction::Mute(false));
        }
    }
    if !me && permissions::can_remove_users(ws, rid) {
        out.push(UserAction::Remove);
    }
    if !me && entry.sub.is_some() {
        out.push(UserAction::Ignore(!is_ignored(ws, rid, uid)));
    }
    out
}

// ---- invites ---------------------------------------------------------------------------

/// Whether "Invite" is offered for `rid` (adding people or the invite
/// link): channels and private groups only, direct messages do not accept
/// invites (`error-room-type-not-allowed`).
pub fn invite_offered(ws: &Workspace, rid: &str) -> bool {
    let room_type = ws.room(rid).map(|e| e.room_type());
    let invitable = matches!(room_type, Some(RoomType::Channel | RoomType::Private));
    invitable
        && (permissions::can_add_users(ws, rid) || permissions::can_create_invite_links(ws, rid))
}

/// Whether adding people to `rid` is offered (the invite panel's and the
/// member list's rule; only channels and private groups pass it).
pub fn add_users_offered(ws: &Workspace, rid: &str) -> bool {
    permissions::can_add_users(ws, rid)
}

/// Whether the invite link of `rid` is offered: the panel's rule within a
/// room that offers "Invite" (channels and private groups).
pub fn invite_link_offered(ws: &Workspace, rid: &str) -> bool {
    matches!(
        ws.room(rid).map(|e| e.room_type()),
        Some(RoomType::Channel | RoomType::Private)
    ) && permissions::can_create_invite_links(ws, rid)
}

/// Adds one user (`channels.invite` / `groups.invite`, one username per call
/// like the web client).
pub async fn invite_users(
    rest: RestClient,
    t: RoomType,
    rid: String,
    usernames: Vec<String>,
) -> Result<()> {
    let path = format!(
        "{}.invite",
        if t == RoomType::Private {
            "groups"
        } else {
            "channels"
        }
    );
    for u in usernames {
        rest.post_ok(&path, &json!({ "roomId": rid, "username": u }))
            .await?;
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default)]
pub struct Invite {
    #[serde(rename = "_id")]
    pub id: String,
    pub url: String,
    pub days: u64,
    #[serde(rename = "maxUses")]
    pub max_uses: u64,
    pub uses: u64,
    #[serde(deserialize_with = "lenient::opt")]
    pub expires: Option<RcDate>,
}

impl Invite {
    /// Uses left before the link stops working (`None`: unlimited).
    pub fn uses_left(&self) -> Option<u64> {
        (self.max_uses > 0).then(|| self.max_uses.saturating_sub(self.uses))
    }
}

/// The web client's defaults for invite links (1 day, unlimited uses).
pub const INVITE_DAYS: u64 = 1;
pub const INVITE_MAX_USES: u64 = 0;
/// Choices of the web's `EditInviteLink` (`0`: never / no limit).
pub const INVITE_DAYS_OPTIONS: [u64; 5] = [1, 7, 15, 30, 0];
pub const INVITE_MAX_USES_OPTIONS: [u64; 6] = [5, 10, 25, 50, 100, 0];

pub async fn find_or_create_invite(
    rest: RestClient,
    rid: String,
    days: u64,
    max_uses: u64,
) -> Result<Invite> {
    rest.post(
        "findOrCreateInvite",
        &json!({ "rid": rid, "days": days, "maxUses": max_uses }),
    )
    .await
}

#[cfg(test)]
mod tests;
