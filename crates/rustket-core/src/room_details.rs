//! A room's details: the room actions (favourite, mark read, hide, leave,
//! delete) and whether each is offered, the REST helpers of the room's
//! member, message and file lists and of its roles, and the rules of a
//! user's card (which roles show, status and status text, local time).
//! Moved from the desktop's room panels, which keep their labels, icons and
//! widgets; shared with the mobile facade.

use chrono::{FixedOffset, Utc};
use rocketchat::models::{FileItem, Message, Paginated, Room, RoomType, UserStatus, UserSummary};
use rocketchat::rest::{Page, RoomMembersOptions, TeamRef};
use rocketchat::{RestClient, Result};

use crate::permissions;
use crate::workspace::Workspace;

// ---- room actions ----------------------------------------------------------

/// Room-level actions offered by the header menu and the info panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoomAction {
    Favorite(bool),
    MarkRead,
    Hide,
    Leave,
    Delete,
}

impl RoomAction {
    pub async fn run(self, rest: RestClient, rid: String) -> rocketchat::Result<()> {
        match self {
            Self::Favorite(f) => rest.rooms_favorite(&rid, f).await,
            Self::MarkRead => rest.subscriptions_read(&rid).await,
            Self::Hide => rest.rooms_hide(&rid).await,
            Self::Leave => rest.rooms_leave(&rid).await,
            Self::Delete => rest.rooms_delete(&rid).await,
        }
    }
}

/// Whether `action` is offered for `rid` (the web client's rules).
pub fn room_action_allowed(ws: &Workspace, rid: &str, action: RoomAction) -> bool {
    let Some(entry) = ws.room(rid) else {
        return false;
    };
    let joined = entry.sub.is_some();
    match action {
        RoomAction::Favorite(_) => joined && ws.settings().bool_or("Favorite_Rooms", true),
        RoomAction::Hide => joined,
        RoomAction::MarkRead => entry.sub.as_ref().is_some_and(|s| s.unread > 0 || s.alert),
        RoomAction::Leave => {
            let perm = match entry.room_type() {
                RoomType::Channel => "leave-c",
                RoomType::Private => "leave-p",
                _ => return false,
            };
            joined && permissions::has_permission(ws, perm, Some(rid))
        }
        RoomAction::Delete => permissions::can_delete_room(ws, rid),
    }
}

pub fn is_favorite(ws: &Workspace, rid: &str) -> bool {
    ws.subscription(rid).is_some_and(|s| s.f)
}

// ---- lists ---------------------------------------------------------------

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
    count: u64,
) -> Result<Paginated<Message>> {
    match which {
        MessageList::Pinned => rest.get_pinned(&rid, offset, count).await,
        MessageList::Starred => rest.get_starred(&rid, offset, count).await,
        MessageList::Mentions => rest.get_mentioned(&rid, offset, count).await,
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
    count: u64,
) -> Result<Paginated<FileItem>> {
    let name = name.trim();
    rest.room_files(
        t,
        &rid,
        type_group,
        (!name.is_empty()).then_some(name),
        offset,
        count,
    )
    .await
}

/// The discussions of `rid` whose name contains `text`, newest first: the
/// messages that announce them (`chat.getDiscussions`).
pub async fn discussions(
    rest: RestClient,
    rid: String,
    text: String,
    offset: u64,
) -> Result<Paginated<Message>> {
    rest.chat_get_discussions(&rid, Some(text.trim()), Page::new(offset, PAGE))
        .await
}

/// The rooms of team `team` the user may see, its main room left out, whose
/// name contains `text` (`teams.listRooms`).
pub async fn team_channels(
    rest: RestClient,
    team: String,
    text: String,
    offset: u64,
) -> Result<Paginated<Room>> {
    rest.teams_list_rooms(
        TeamRef::Id(&team),
        Some(text.trim()),
        false,
        Page::new(offset, PAGE),
    )
    .await
}

// ---- roles and a user's card -------------------------------------------------

pub use rocketchat::models::RoomRole;

/// The holders of room roles of `rid` (`channels.roles` / `groups.roles`,
/// read one record at a time: a holder whose record breaks a bound is left
/// out of the name lookup); none in a direct message.
pub async fn room_roles(rest: RestClient, t: RoomType, rid: String) -> Result<Vec<RoomRole>> {
    if t == RoomType::Direct {
        return Ok(Vec::new());
    }
    rest.room_roles(t, &rid).await
}

/// The room roles of `username` in a `room_roles` answer (none when the
/// user holds none).
pub fn roles_of(list: Vec<RoomRole>, username: &str) -> Vec<String> {
    list.into_iter()
        .find(|r| r.u.username.as_deref() == Some(username))
        .map(|r| r.roles)
        .unwrap_or_default()
}

/// Whether a member row shows this room role of the member.
pub fn member_row_role(role: &str) -> bool {
    matches!(role, "owner" | "moderator" | "leader")
}

/// Whether a user's card shows this server role of the user (the room
/// roles all show).
pub fn card_server_role(role: &str) -> bool {
    role != "user"
}

/// A user's status: the presence the workspace knows, else the user
/// record's, else offline.
pub fn user_status(ws: &Workspace, uid: &str, record: Option<UserStatus>) -> UserStatus {
    ws.presence()
        .get(uid)
        .map(|p| p.status)
        .or(record)
        .unwrap_or(UserStatus::Offline)
}

/// A user's status text: the presence's, else the user record's; `None`
/// when blank.
pub fn user_status_text(ws: &Workspace, uid: &str, record: Option<&str>) -> Option<String> {
    ws.presence()
        .get(uid)
        .and_then(|p| p.status_text.clone())
        .or(record.map(str::to_owned))
        .filter(|s| !s.trim().is_empty())
}

/// A user's UTC offset (hours, `utcOffset`) in seconds, `None` when no
/// time zone has it.
pub fn utc_offset_secs(offset_hours: f64) -> Option<i32> {
    let secs = (offset_hours * 3600.0).round() as i32;
    FixedOffset::east_opt(secs).map(|_| secs)
}

/// `HH:MM` at the user's UTC offset (hours).
pub fn local_time(offset_hours: f64, clock_24h: bool) -> Option<String> {
    let secs = utc_offset_secs(offset_hours)?;
    let tz = FixedOffset::east_opt(secs)?;
    let now = Utc::now().with_timezone(&tz);
    let time = if clock_24h {
        now.format("%H:%M").to_string()
    } else {
        now.format("%-I:%M %p").to_string()
    };
    let sign = if secs < 0 { '-' } else { '+' };
    let (h, m) = (secs.abs() / 3600, (secs.abs() % 3600) / 60);
    Some(if m == 0 {
        format!("{time} (UTC{sign}{h})")
    } else {
        format!("{time} (UTC{sign}{h}:{m:02})")
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use serde_json::json;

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
        let p = files(
            rest,
            RoomType::Channel,
            "R".into(),
            None,
            String::new(),
            0,
            PAGE,
        )
        .await
        .unwrap();
        let ids: Vec<&str> = p.items.iter().map(|f| f.id.as_str()).collect();
        assert_eq!(ids, ["f1", "f4"]);
        assert_eq!((p.raw_len, p.refused, p.dropped), (4, 1, 1));
        assert!(p.has_more());
        server.await.unwrap();
    }

    /// The room roles are read one holder at a time: a holder past the
    /// element cap or not an object is left out alone, an over-long user
    /// name is absent (no user is found by it), the others are kept; a
    /// private group asks `groups.roles`, a direct message nothing.
    #[tokio::test]
    async fn room_roles_read_one_holder_at_a_time() {
        let holder =
            |id: &str, name: &str| json!({"u": {"_id": id, "username": name}, "roles": ["owner"]});
        let mut heavy = holder("heavy", "heavy");
        heavy["pad"] = json!("p".repeat(20_000));
        let body = json!({"roles": [holder("u1", "ann"), heavy, json!(5),
                                    holder("u4", &"n".repeat(300)), holder("u5", "bob")],
                          "success": true})
        .to_string();
        let (rest, server) = serve(vec![body.clone(), body]).await;
        let list = room_roles(rest.clone(), RoomType::Channel, "R".into())
            .await
            .unwrap();
        let ids: Vec<&str> = list.iter().map(|r| r.u.id.as_str()).collect();
        assert_eq!(ids, ["u1", "u4", "u5"]);
        assert_eq!(list[1].u.username, None);
        assert_eq!(roles_of(list, "bob"), ["owner"]);
        room_roles(rest.clone(), RoomType::Private, "R".into())
            .await
            .unwrap();
        assert!(
            room_roles(rest, RoomType::Direct, "R".into())
                .await
                .unwrap()
                .is_empty()
        );
        let lines = server.await.unwrap();
        assert!(
            lines[0].starts_with("GET /api/v1/channels.roles?roomId=R "),
            "{lines:?}"
        );
        assert!(
            lines[1].starts_with("GET /api/v1/groups.roles?roomId=R "),
            "{lines:?}"
        );
    }

    /// The rules the desktop's member row and user card applied inline.
    #[test]
    fn card_rules() {
        let mut ws = Workspace::new();
        assert_eq!(user_status(&ws, "u", None), UserStatus::Offline);
        assert_eq!(
            user_status(&ws, "u", Some(UserStatus::Busy)),
            UserStatus::Busy
        );
        assert_eq!(
            user_status_text(&ws, "u", Some("lunch")).as_deref(),
            Some("lunch")
        );
        assert_eq!(user_status_text(&ws, "u", Some("  ")), None);
        ws.apply_user_status("u", Some("bob"), UserStatus::Away, Some("away"));
        assert_eq!(
            user_status(&ws, "u", Some(UserStatus::Busy)),
            UserStatus::Away
        );
        assert_eq!(
            user_status_text(&ws, "u", Some("lunch")).as_deref(),
            Some("away")
        );
        let holder = |u: &str, roles: &[&str]| RoomRole {
            u: serde_json::from_value(json!({"_id": u, "username": u})).unwrap(),
            roles: roles.iter().map(|r| (*r).to_owned()).collect(),
        };
        let list = vec![holder("ann", &["owner"]), holder("bob", &["moderator"])];
        assert_eq!(roles_of(list.clone(), "bob"), ["moderator"]);
        assert!(roles_of(list, "eve").is_empty());
        assert!(member_row_role("leader") && !member_row_role("admin"));
        assert!(card_server_role("admin") && !card_server_role("user"));
        assert_eq!(utc_offset_secs(5.5), Some(19_800));
        assert_eq!(utc_offset_secs(-3.0), Some(-10_800));
        assert_eq!(utc_offset_secs(30.0), None);
    }

    #[test]
    fn local_time_formats_offset() {
        let s = local_time(5.5, true).unwrap();
        assert!(s.ends_with("(UTC+5:30)"), "{s}");
        let s = local_time(-3.0, true).unwrap();
        assert!(s.ends_with("(UTC-3)"), "{s}");
    }
}
