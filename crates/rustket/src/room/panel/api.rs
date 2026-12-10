//! REST calls and payloads of the right panel, verified against Rocket.Chat
//! 8.9.1. Payload builders are plain functions so they can be unit-tested.

pub use rocketchat::models::FileItem;
pub use rocketchat::models::admin::CustomSound;
use rocketchat::models::{
    Message, Paginated, Room, RoomType, Subscription, UserRef, UserSummary, lenient,
};
use rocketchat::rest::{Query, RoomMembersOptions};
use rocketchat::{RcDate, RestClient, Result};
use serde::Deserialize;
use serde_json::{Value, json};

/// Page size of every list in the panel.
pub const PAGE: u64 = 25;

/// Type-specific endpoint prefix (`channels`, `groups`, `im`).
pub fn prefix(t: RoomType) -> &'static str {
    match t {
        RoomType::Private => "groups",
        RoomType::Direct => "im",
        _ => "channels",
    }
}

// ---- lists ---------------------------------------------------------------

/// `rooms.membersOrderedByRole` (owners, moderators, then the rest) rejects
/// direct rooms, which use `im.members` (the web's `useMembersList`). The
/// online filter is `status=online` only, like the web.
pub async fn members(
    rest: RestClient,
    t: RoomType,
    rid: String,
    filter: String,
    online_only: bool,
    offset: u64,
) -> Result<Paginated<UserSummary>> {
    let filter = filter.trim();
    let opts = RoomMembersOptions {
        offset: Some(offset),
        count: Some(PAGE),
        filter: (!filter.is_empty()).then(|| filter.to_owned()),
        status: if online_only {
            vec!["online".into()]
        } else {
            Vec::new()
        },
    };
    if t == RoomType::Direct {
        rest.im_members(&rid, &opts).await
    } else {
        rest.room_members(&rid, &opts).await
    }
}

/// Filter of `chat.getThreadsList`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThreadFilter {
    #[default]
    All,
    Following,
    Unread,
}

impl ThreadFilter {
    pub const ALL: [ThreadFilter; 3] = [Self::All, Self::Following, Self::Unread];

    pub fn param(self) -> Option<&'static str> {
        match self {
            Self::All => None,
            Self::Following => Some("following"),
            Self::Unread => Some("unread"),
        }
    }
}

pub async fn threads(
    rest: RestClient,
    rid: String,
    filter: ThreadFilter,
    text: String,
    offset: u64,
) -> Result<Paginated<Message>> {
    let text = text.trim().to_owned();
    rest.threads_list(
        &rid,
        filter.param(),
        (!text.is_empty()).then_some(text.as_str()),
        offset,
        PAGE,
    )
    .await
}

/// Which message list (`chat.get*Messages`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageList {
    Pinned,
    Starred,
    Mentions,
}

pub async fn message_list(
    rest: RestClient,
    rid: String,
    which: MessageList,
    offset: u64,
) -> Result<Paginated<Message>> {
    match which {
        MessageList::Pinned => rest.get_pinned(&rid, offset, PAGE).await,
        MessageList::Starred => rest.get_starred(&rid, offset, PAGE).await,
        MessageList::Mentions => rest.get_mentioned(&rid, offset, PAGE).await,
    }
}

/// `chat.search` has no total: a full page means there may be more.
pub async fn search(
    rest: RestClient,
    rid: String,
    text: String,
    offset: u64,
) -> Result<Paginated<Message>> {
    let page = rest
        .search_messages_page(&rid, text.trim(), offset, PAGE)
        .await?;
    Ok(search_page(page, offset))
}

/// A `chat.search` page as the panel pages it: by the elements the server
/// sent, kept or not.
fn search_page(page: Paginated<Message>, offset: u64) -> Paginated<Message> {
    let n = page.raw_len as u64;
    Paginated {
        raw_len: page.raw_len,
        count: n,
        offset,
        total: if n >= PAGE {
            offset + n + 1
        } else {
            offset + n
        },
        refused: page.refused,
        dropped: page.dropped,
        items: page.items,
    }
}

/// `typeGroup` filter values of the files list (`None` = all).
pub const FILE_TYPES: [Option<&str>; 6] = [
    None,
    Some("image"),
    Some("video"),
    Some("audio"),
    Some("text"),
    Some("application"),
];

/// `channels.files` / `groups.files` / `im.files`.
pub async fn files(
    rest: RestClient,
    t: RoomType,
    rid: String,
    type_group: Option<&'static str>,
    name: String,
    offset: u64,
) -> Result<Paginated<FileItem>> {
    let name = name.trim();
    rest.room_files(
        t,
        &rid,
        type_group,
        (!name.is_empty()).then_some(name),
        offset,
        PAGE,
    )
    .await
}

// ---- notification preferences ----------------------------------------------

/// Alert level of a notification channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Alert {
    #[default]
    Default,
    All,
    Mentions,
    Nothing,
}

impl Alert {
    pub const ALL: [Alert; 4] = [Self::Default, Self::All, Self::Mentions, Self::Nothing];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::All => "all",
            Self::Mentions => "mentions",
            Self::Nothing => "nothing",
        }
    }

    /// The web client's rule: the subscription value counts only when its
    /// origin is `subscription`.
    pub fn from_sub(origin: Option<&str>, value: Option<&str>) -> Self {
        if origin != Some("subscription") {
            return Self::Default;
        }
        match value {
            Some("all") => Self::All,
            Some("mentions") => Self::Mentions,
            Some("nothing") => Self::Nothing,
            _ => Self::Default,
        }
    }
}

/// The notification form, as loaded from the subscription.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NotificationPrefs {
    pub turn_on: bool,
    pub mute_group_mentions: bool,
    pub show_counter: bool,
    pub show_mentions: bool,
    pub desktop: Alert,
    pub mobile: Alert,
    pub email: Alert,
    /// `none`, `default` or a custom sound id.
    pub sound: String,
}

impl NotificationPrefs {
    pub fn from_subscription(s: &Subscription) -> Self {
        Self {
            turn_on: s.disable_notifications != Some(true),
            mute_group_mentions: s.mute_group_mentions == Some(true),
            show_counter: s.hide_unread_status != Some(true),
            show_mentions: s.hide_mention_status != Some(true),
            desktop: Alert::from_sub(
                s.desktop_pref_origin.as_deref(),
                s.desktop_notifications.as_deref(),
            ),
            mobile: Alert::from_sub(
                s.mobile_pref_origin.as_deref(),
                s.mobile_push_notifications.as_deref(),
            ),
            email: Alert::from_sub(
                s.email_pref_origin.as_deref(),
                s.email_notifications.as_deref(),
            ),
            sound: s
                .audio_notification_value
                .clone()
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| "default".into()),
        }
    }

    /// Body of `rooms.saveNotification` (flags are `"0"`/`"1"` strings).
    pub fn payload(&self, rid: &str) -> Value {
        let flag = |b: bool| if b { "1" } else { "0" };
        json!({
            "roomId": rid,
            "notifications": {
                "disableNotifications": flag(!self.turn_on),
                "muteGroupMentions": flag(self.mute_group_mentions),
                "hideUnreadStatus": flag(!self.show_counter),
                "hideMentionStatus": flag(!self.show_mentions),
                "desktopNotifications": self.desktop.as_str(),
                "audioNotificationValue": self.sound,
                "mobilePushNotifications": self.mobile.as_str(),
                "emailNotifications": self.email.as_str(),
            }
        })
    }
}

/// The server's custom sounds (administrator data), at most about 1,000.
pub async fn custom_sounds(rest: RestClient) -> Result<Vec<CustomSound>> {
    let mut out = Vec::new();
    let mut offset = 0;
    loop {
        let page = rest
            .custom_sounds_list("", &rocketchat::rest::admin::Page::new(offset, 100))
            .await?;
        let more = page.has_more() && page.raw_len > 0;
        offset += page.raw_len as u64;
        out.extend(page.items);
        if !more || out.len() > 1000 {
            return Ok(out);
        }
    }
}

pub async fn save_notifications(
    rest: RestClient,
    rid: String,
    prefs: NotificationPrefs,
) -> Result<()> {
    rest.post_ok("rooms.saveNotification", &prefs.payload(&rid))
        .await
}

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
        let locks = rustket_core::permissions::room_edit_locks(r);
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
            return Some("room_panel.err_name_spaces");
        }
        None
    }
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

// ---- members / user actions --------------------------------------------------------

/// A room role holder (`channels.roles` / `groups.roles`).
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default)]
pub struct RoomRole {
    pub u: UserRef,
    pub roles: Vec<String>,
}

pub async fn room_roles(rest: RestClient, t: RoomType, rid: String) -> Result<Vec<RoomRole>> {
    if t == RoomType::Direct {
        return Ok(Vec::new());
    }
    let mut v: Value = rest
        .get(
            &format!("{}.roles", prefix(t)),
            &Query::new().push("roomId", &rid),
        )
        .await?;
    Ok(lenient::vec_from_value(
        v.get_mut("roles").map(Value::take).unwrap_or_default(),
    ))
}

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

// ---- invites ---------------------------------------------------------------------------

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
        let _: Value = rest
            .post(&path, &json!({ "roomId": rid, "username": u }))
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
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    /// A search page with a refused and a dropped message still counts
    /// them: the next page starts after them and a full page has more.
    #[test]
    fn search_pages_by_what_the_server_sent() {
        let m = |id: &str| Message {
            id: id.into(),
            ..Default::default()
        };
        let sent = Paginated {
            items: (0..PAGE - 2).map(|i| m(&i.to_string())).collect(),
            count: PAGE,
            offset: 0,
            total: 0,
            raw_len: PAGE as usize,
            refused: 1,
            dropped: 1,
        };
        let p = search_page(sent, 50);
        assert_eq!(p.raw_len, PAGE as usize);
        assert_eq!((p.refused, p.dropped), (1, 1));
        assert!(p.total > 50 + PAGE, "a full page has more");
        assert_eq!(p.items.len(), PAGE as usize - 2);
    }

    /// A client whose server answers `bodies` in turn, one per connection,
    /// and the request lines it was sent. An element past 16 KiB is refused
    /// by the record transport.
    async fn serve(bodies: Vec<String>) -> (RestClient, tokio::task::JoinHandle<Vec<String>>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let mut lines = Vec::new();
            for body in bodies {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut head = Vec::new();
                let mut chunk = [0u8; 4096];
                while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                    let n = sock.read(&mut chunk).await.unwrap();
                    assert!(n > 0);
                    head.extend_from_slice(&chunk[..n]);
                }
                let head = String::from_utf8_lossy(&head).into_owned();
                lines.push(head.lines().next().unwrap().to_owned());
                let answer = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                sock.write_all(answer.as_bytes()).await.unwrap();
            }
            lines
        });
        let tls = rocketchat::TlsConfig::new().build().unwrap();
        let url = rocketchat::ServerUrl::parse(&format!("http://127.0.0.1:{port}")).unwrap();
        let config = rocketchat::rest::RestConfig {
            element_weight_cap: 16 << 10,
            ..Default::default()
        };
        let rest = RestClient::with_config(url, &tls, config).unwrap();
        (rest, server)
    }

    /// The page the panel read before the record transport: the whole body,
    /// then each element of the list under `key` on its own.
    fn whole_body<T: serde::de::DeserializeOwned>(body: &str, key: &str) -> Paginated<T> {
        let v: Value = serde_json::from_str(body).unwrap();
        let num = |k: &str| v.get(k).and_then(Value::as_u64).unwrap_or(0);
        let c = lenient::counted::<T>(v[key].clone());
        Paginated {
            items: c.items,
            count: num("count"),
            offset: num("offset"),
            total: num("total"),
            raw_len: c.raw_len,
            refused: c.refused,
            dropped: c.dropped,
        }
    }

    const ROOM_MEMBERS: &str =
        include_str!("../../../../rocketchat/tests/fixtures/room_members.json");
    const CHANNELS_MEMBERS: &str =
        include_str!("../../../../rocketchat/tests/fixtures/channels_members.json");
    const CHANNELS_FILES: &str =
        include_str!("../../../../rocketchat/tests/fixtures/channels_files.json");

    /// The members, files and custom sounds readers send the requests the
    /// panel has always sent (path, every parameter, in order) and show the
    /// rows and numbers of an ordinary answer as the whole-body read did.
    #[tokio::test]
    async fn panel_lists_send_the_same_requests() {
        let sounds = json!({"sounds": [{"_id": "s1", "name": "ding", "extension": "mp3"}],
                            "count": 1, "offset": 0, "total": 1, "success": true})
        .to_string();
        let bodies = [
            ROOM_MEMBERS,
            CHANNELS_MEMBERS,
            CHANNELS_FILES,
            CHANNELS_FILES,
        ];
        let (rest, server) = serve(
            bodies
                .iter()
                .map(|b| (*b).to_owned())
                .chain([sounds])
                .collect(),
        )
        .await;
        let m = members(
            rest.clone(),
            RoomType::Channel,
            "R".into(),
            " bo ".into(),
            true,
            25,
        )
        .await
        .unwrap();
        assert!(!m.items.is_empty());
        assert_eq!(m, whole_body(ROOM_MEMBERS, "members"));
        let m = members(
            rest.clone(),
            RoomType::Direct,
            "D".into(),
            String::new(),
            false,
            0,
        )
        .await
        .unwrap();
        assert!(!m.items.is_empty());
        assert_eq!(m, whole_body(CHANNELS_MEMBERS, "members"));
        let f = files(
            rest.clone(),
            RoomType::Channel,
            "R".into(),
            Some("image"),
            " cat ".into(),
            25,
        )
        .await
        .unwrap();
        assert_eq!(f.items.len(), 2);
        assert_eq!(f, whole_body(CHANNELS_FILES, "files"));
        let f = files(
            rest.clone(),
            RoomType::Private,
            "G".into(),
            None,
            String::new(),
            0,
        )
        .await
        .unwrap();
        assert_eq!(f, whole_body(CHANNELS_FILES, "files"));
        let s = custom_sounds(rest).await.unwrap();
        assert_eq!(
            s.iter()
                .map(|s| (s.id.as_str(), s.name.as_str()))
                .collect::<Vec<_>>(),
            [("s1", "ding")]
        );
        // The lines the whole-body readers sent; custom sounds now name
        // `count` before `offset` (`admin::Page`), the same parameters.
        assert_eq!(
            server.await.unwrap(),
            [
                "GET /api/v1/rooms.membersOrderedByRole?roomId=R&offset=25&count=25&filter=bo&status%5B%5D=online HTTP/1.1",
                "GET /api/v1/im.members?roomId=D&offset=0&count=25 HTTP/1.1",
                "GET /api/v1/channels.files?roomId=R&offset=25&count=25&sort=%7B%22uploadedAt%22%3A-1%7D&name=cat&typeGroup=image&onlyConfirmed=true HTTP/1.1",
                "GET /api/v1/groups.files?roomId=G&offset=0&count=25&sort=%7B%22uploadedAt%22%3A-1%7D&onlyConfirmed=true HTTP/1.1",
                "GET /api/v1/custom-sounds.list?count=100&offset=0 HTTP/1.1",
            ]
        );
    }

    /// Members and files are read one record at a time: a member or a file
    /// past the element cap is left out of its page alone (a whole-body
    /// read keeps it), and the page keeps the server's numbers.
    #[tokio::test]
    async fn panel_lists_read_one_record_at_a_time() {
        let pad = "p".repeat(20_000);
        let user = |id: &str| json!({"_id": id, "username": id, "name": id, "status": "online"});
        let mut heavy = user("heavy");
        heavy["pad"] = json!(pad);
        let m = json!({"members": [user("u1"), heavy, user("u3")],
                       "count": 3, "offset": 0, "total": 7, "success": true})
        .to_string();
        let file = |id: &str| json!({"_id": id, "name": format!("{id}.txt"), "size": 3});
        let mut heavy = file("heavy");
        heavy["pad"] = json!(pad);
        let f = json!({"files": [file("f1"), heavy, json!(5), file("f4")],
                       "count": 4, "offset": 0, "total": 9, "success": true})
        .to_string();
        let (rest, server) = serve(vec![m.clone(), m, f]).await;
        for t in [RoomType::Channel, RoomType::Direct] {
            let p = members(rest.clone(), t, "R".into(), String::new(), false, 0)
                .await
                .unwrap();
            let ids: Vec<&str> = p.items.iter().map(|u| u.id.as_str()).collect();
            assert_eq!(ids, ["u1", "u3"], "{t:?}");
            assert_eq!((p.raw_len, p.refused, p.total), (3, 1, 7));
        }
        let p = files(rest, RoomType::Channel, "R".into(), None, String::new(), 0)
            .await
            .unwrap();
        let ids: Vec<&str> = p.items.iter().map(|f| f.id.as_str()).collect();
        assert_eq!(ids, ["f1", "f4"]);
        assert_eq!((p.raw_len, p.refused, p.dropped), (4, 1, 1));
        assert!(p.has_more());
        server.await.unwrap();
    }

    #[test]
    fn notification_prefs_roundtrip() {
        let sub: Subscription = serde_json::from_value(json!({
            "_id": "s", "rid": "r", "name": "n", "t": "c", "u": {"_id": "u"},
            "disableNotifications": false, "hideMentionStatus": true,
            "audioNotificationValue": "none", "muteGroupMentions": true,
            "desktopNotifications": "mentions", "desktopPrefOrigin": "subscription",
            "emailNotifications": "nothing", "emailPrefOrigin": "user",
            "mobilePushNotifications": "all"
        }))
        .unwrap();
        let p = NotificationPrefs::from_subscription(&sub);
        assert!(p.turn_on && p.mute_group_mentions && p.show_counter && !p.show_mentions);
        assert_eq!(p.desktop, Alert::Mentions);
        assert_eq!(p.email, Alert::Default, "origin user is not the room's");
        assert_eq!(p.mobile, Alert::Default, "no origin");
        assert_eq!(
            p.payload("r"),
            json!({"roomId": "r", "notifications": {
                "disableNotifications": "0", "muteGroupMentions": "1",
                "hideUnreadStatus": "0", "hideMentionStatus": "1",
                "desktopNotifications": "mentions", "audioNotificationValue": "none",
                "mobilePushNotifications": "default", "emailNotifications": "default"
            }})
        );
    }

    #[test]
    fn room_settings_payload_only_changes() {
        let room: Room = serde_json::from_value(json!({
            "_id": "r", "t": "c", "name": "dev", "topic": "t", "ro": false, "sysMes": true
        }))
        .unwrap();
        let before = RoomSettings::from_room(&room, false);
        assert!(!before.hide_system_messages);
        assert_eq!(before.payload("r", &before), None);
        let mut after = before.clone();
        after.topic = "new".into();
        after.private = true;
        after.hide_system_messages = true;
        let p = after.payload("r", &before).unwrap();
        assert_eq!(p["rid"], "r");
        assert_eq!(p["roomTopic"], "new");
        assert_eq!(p["roomType"], "p");
        assert!(p.get("roomName").is_none());
        assert_eq!(
            p["systemMessages"].as_array().unwrap().len(),
            SYSTEM_MESSAGE_TYPES.len()
        );
        let mut archived = before.clone();
        archived.archived = true;
        assert_eq!(archived.payload("r", &before), None);
    }

    #[test]
    fn room_settings_from_sysmes_list() {
        let room: Room =
            serde_json::from_value(json!({"_id": "r", "t": "p", "sysMes": ["uj"]})).unwrap();
        let s = RoomSettings::from_room(&room, false);
        assert!(s.hide_system_messages && s.private);
    }

    #[test]
    fn room_settings_name_source() {
        let disc: Room = serde_json::from_value(
            json!({"_id": "r", "t": "p", "name": "T8uMNfR6", "fname": "Hotfix 0.1.1", "prid": "x"}),
        )
        .unwrap();
        let s = RoomSettings::from_room(&disc, false);
        assert_eq!(s.name, "Hotfix 0.1.1");
        assert_eq!(s.payload("r", &s), None);
        let room: Room = serde_json::from_value(
            json!({"_id": "r", "t": "c", "name": "dev-team", "fname": "Dev team"}),
        )
        .unwrap();
        assert_eq!(RoomSettings::from_room(&room, false).name, "dev-team");
        assert_eq!(RoomSettings::from_room(&room, true).name, "Dev team");
    }

    /// A text the gate cut is shown but never sent back, edited or not;
    /// the other settings still save.
    #[test]
    fn room_settings_locked_field_never_sent() {
        let long = "x".repeat(70 * 1024);
        let room: Room = serde_json::from_value(json!({
            "_id": "r", "t": "c", "name": "dev", "topic": long, "announcement": "a",
            "description": long, "ro": false
        }))
        .unwrap();
        assert!(room.bounded.topic_cut && room.bounded.description_cut);
        let before = RoomSettings::from_room(&room, false);
        let mut after = before.clone();
        after.topic = "short".into();
        after.description.push('!');
        after.announcement = "b".into();
        after.read_only = true;
        assert_eq!(
            after.payload("r", &before),
            Some(json!({"rid": "r", "roomAnnouncement": "b", "readOnly": true}))
        );
        after.read_only = false;
        after.announcement = "a".into();
        assert_eq!(
            after.payload("r", &before),
            None,
            "only locked fields changed"
        );
    }

    /// A room whose name was dropped (`name_over`), or a discussion whose
    /// `fname` was cut: the name is locked, never validated or sent, and
    /// every other setting saves.
    #[test]
    fn room_settings_locked_name_skips_validate() {
        let room: Room = serde_json::from_value(json!({
            "_id": "r", "t": "c", "name": "n".repeat(17 * 1024), "topic": "t"
        }))
        .unwrap();
        assert!(room.bounded.name_over && room.name.is_none());
        let before = RoomSettings::from_room(&room, false);
        let mut after = before.clone();
        after.topic = "new".into();
        assert_eq!(after.validate(false), None);
        after.name = "renamed".into();
        assert_eq!(
            after.payload("r", &before),
            Some(json!({"rid": "r", "roomTopic": "new"}))
        );
        let disc: Room = serde_json::from_value(json!({
            "_id": "r", "t": "p", "name": "T8uMNfR6", "fname": "f".repeat(400), "prid": "x"
        }))
        .unwrap();
        assert!(disc.bounded.fname_cut);
        let before = RoomSettings::from_room(&disc, false);
        let mut after = before.clone();
        after.name = " ".into();
        assert_eq!(after.validate(true), None);
        assert_eq!(after.payload("r", &before), None);
        // The name of a room not edited by its `fname` is not locked by it.
        let room: Room = serde_json::from_value(
            json!({"_id": "r", "t": "c", "name": "dev", "fname": "f".repeat(400)}),
        )
        .unwrap();
        let before = RoomSettings::from_room(&room, false);
        let mut after = before.clone();
        after.name = "ops".into();
        assert_eq!(
            after.payload("r", &before),
            Some(json!({"rid": "r", "roomName": "ops"}))
        );
    }

    /// An ordinary room sends exactly the body it sent before the gate.
    #[test]
    fn room_settings_ordinary_save_sends_todays_body() {
        let room: Room = serde_json::from_value(json!({
            "_id": "r", "t": "c", "name": "dev", "topic": "t", "announcement": "a",
            "description": "d", "ro": false
        }))
        .unwrap();
        let before = RoomSettings::from_room(&room, false);
        assert_eq!(before.locked, Locked::default());
        let mut after = before.clone();
        after.name = " ops ".into();
        after.topic = "t2".into();
        after.announcement = "a2".into();
        after.description = "d2".into();
        after.read_only = true;
        assert_eq!(after.validate(false), None);
        assert_eq!(
            after.payload("r", &before),
            Some(json!({
                "rid": "r", "roomName": "ops", "roomTopic": "t2", "roomAnnouncement": "a2",
                "roomDescription": "d2", "readOnly": true
            }))
        );
    }

    #[test]
    fn system_message_types_match_web() {
        assert_eq!(SYSTEM_MESSAGE_TYPES.len(), 37);
        assert!(SYSTEM_MESSAGE_TYPES.contains(&"room_e2e_enabled"));
        assert!(SYSTEM_MESSAGE_TYPES.contains(&"room_e2e_disabled"));
    }

    #[test]
    fn room_settings_validation() {
        let mut s = RoomSettings {
            name: " ".into(),
            ..Default::default()
        };
        assert_eq!(s.validate(false), Some("room_panel.err_name_required"));
        s.name = "a b".into();
        assert_eq!(s.validate(false), Some("room_panel.err_name_spaces"));
        assert_eq!(s.validate(true), None);
        s.name = "ab".into();
        assert_eq!(s.validate(false), None);
    }

    #[test]
    fn user_action_endpoints() {
        let c = user_action_call(
            &UserAction::SetRole(Role::Owner, true),
            RoomType::Channel,
            "r",
            None,
            "u",
            "bob",
        );
        assert_eq!(
            c,
            Call::Post(
                "channels.addOwner".into(),
                json!({"roomId": "r", "userId": "u"})
            )
        );
        let c = user_action_call(
            &UserAction::SetRole(Role::Leader, false),
            RoomType::Private,
            "r",
            None,
            "u",
            "bob",
        );
        assert!(matches!(c, Call::Post(p, _) if p == "groups.removeLeader"));
        let c = user_action_call(
            &UserAction::Mute(true),
            RoomType::Private,
            "r",
            None,
            "u",
            "bob",
        );
        assert_eq!(
            c,
            Call::Post(
                "rooms.muteUser".into(),
                json!({"roomId": "r", "username": "bob"})
            )
        );
        let c = user_action_call(&UserAction::Remove, RoomType::Private, "r", None, "u", "b");
        assert!(matches!(c, Call::Post(p, _) if p == "groups.kick"));
        let c = user_action_call(
            &UserAction::Remove,
            RoomType::Channel,
            "r",
            Some("t"),
            "u",
            "b",
        );
        assert_eq!(
            c,
            Call::Post(
                "teams.removeMember".into(),
                json!({"teamId": "t", "userId": "u"})
            )
        );
        let c = user_action_call(
            &UserAction::Ignore(false),
            RoomType::Channel,
            "r",
            None,
            "u",
            "b",
        );
        assert!(
            matches!(c, Call::Get(p, q) if p == "chat.ignoreUser" && q.contains(&("ignore".into(), "false".into())))
        );
    }

    #[test]
    fn alert_from_sub() {
        assert_eq!(
            Alert::from_sub(Some("subscription"), Some("all")),
            Alert::All
        );
        assert_eq!(Alert::from_sub(None, Some("all")), Alert::Default);
    }

    /// A cut announcement is never sent back, edited or not, while another
    /// setting saves.
    #[test]
    fn room_settings_cut_announcement_never_sent() {
        let room: Room = serde_json::from_value(json!({
            "_id": "r", "t": "c", "name": "dev", "announcement": "x".repeat(70 * 1024)
        }))
        .unwrap();
        assert!(room.bounded.announcement_cut);
        let before = RoomSettings::from_room(&room, false);
        let mut after = before.clone();
        after.announcement = "b".into();
        after.read_only = true;
        assert_eq!(
            after.payload("r", &before),
            Some(json!({"rid": "r", "readOnly": true}))
        );
    }
}
