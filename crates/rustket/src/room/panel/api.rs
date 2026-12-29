//! REST calls and payloads of the right panel, verified against Rocket.Chat
//! 8.9.1. Payload builders are plain functions so they can be unit-tested.

pub use rocketchat::models::FileItem;
pub use rocketchat::models::admin::CustomSound;
use rocketchat::models::{Message, Paginated};
use rocketchat::{RestClient, Result};
pub use rustket_core::room_details::{
    FILE_TYPES, MessageList, PAGE, RoomRole, files, members, message_list, prefix, room_roles,
};

// ---- lists ---------------------------------------------------------------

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
    count: u64,
) -> Result<Paginated<Message>> {
    let text = text.trim().to_owned();
    rest.threads_list(
        &rid,
        filter.param(),
        (!text.is_empty()).then_some(text.as_str()),
        offset,
        count,
    )
    .await
}

/// `chat.search` has no total: a full page means there may be more, and so do
/// [`PAGE`] rows of a longer one (the server's own limit may be that low).
pub async fn search(
    rest: RestClient,
    rid: String,
    text: String,
    offset: u64,
    count: u64,
) -> Result<Paginated<Message>> {
    let page = rest
        .search_messages_page(&rid, text.trim(), offset, count)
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

// ---- notification preferences ----------------------------------------------

pub use rustket_core::room_notify::{Alert, NotificationPrefs};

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
    rustket_core::room_notify::save(rest, prefs.payload(&rid)).await
}

// ---- room settings, members, invites -------------------------------------------

pub use rustket_core::room_admin::{
    Call, INVITE_DAYS, INVITE_DAYS_OPTIONS, INVITE_MAX_USES, INVITE_MAX_USES_OPTIONS, Invite,
    Locked, Role, RoomSettings, SYSTEM_MESSAGE_TYPES, UserAction, find_or_create_invite,
    invite_users, run_call, save_room_settings, set_archived, user_action_call,
};

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use rocketchat::models::{RoomType, lenient};
    use serde_json::{Value, json};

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

    /// A server that gives at most `limit` rows a page, however many are asked
    /// for: the search is read to its end.
    #[test]
    fn a_search_ends_at_its_end_whatever_the_servers_limit() {
        use crate::room::panel::paged::Paged;
        for limit in [25, 26, 40, 100] {
            for rows in [24, 25, 26, 49, 50, 60, 75] {
                let mut p = Paged::<Message>::default();
                let mut next = Some(p.reset());
                let mut requests = 0;
                while let Some(req) = next {
                    let (offset, count) = p.span(req);
                    let ids = offset..rows.min(offset + count.min(limit));
                    let message = |i: u64| Message {
                        id: i.to_string().as_str().into(),
                        ..Default::default()
                    };
                    let items: Vec<Message> = ids.map(message).collect();
                    let sent = Paginated {
                        raw_len: items.len(),
                        count: items.len() as u64,
                        offset,
                        total: 0,
                        refused: 0,
                        dropped: 0,
                        items,
                    };
                    let page = search_page(sent, offset);
                    next = p.finish_new(req, Ok(page), |m| m.id.as_str());
                    next = next.or_else(|| p.begin_more());
                    requests += 1;
                    assert!(requests < 9, "it ends");
                }
                assert_eq!(p.items.len() as u64, rows, "{limit}");
            }
        }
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
            PAGE,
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
            PAGE,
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
}
