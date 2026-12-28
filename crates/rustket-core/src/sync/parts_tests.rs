//! What a sync asks at the same time, for how long it waits, and what it
//! owes, against an in-process HTTP server.
#![allow(clippy::unwrap_used)]

use std::sync::{Arc, Mutex};

use rocketchat::{Credentials, ServerUrl, TlsConfig};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use super::driver::{apply_resync, fetch_resync_within};
use super::*;
use crate::Workspace;
use crate::test_util::{me, ts};

/// A bound for what must happen; far below it on any machine.
const LIMIT: Duration = Duration::from_secs(30);

#[derive(Clone)]
enum Answer {
    Json(Value),
    Status(u16, &'static str),
    /// 429 of a limiter that resets in this many ms.
    Limited(i64),
    Hang,
}

/// The answer to a request: its path below `/api/v1/` and its query.
type Handler = Box<dyn Fn(&str, &str) -> Option<Answer> + Send + Sync>;

struct Mock {
    rest: RestClient,
    /// `path?query` of every request, in order.
    log: Arc<Mutex<Vec<String>>>,
    handler: Arc<Mutex<Handler>>,
}

const SETTINGS: &str = "method.call/public-settings:get";

fn frame(result: Value) -> Answer {
    let frame = json!({"msg": "result", "id": "1", "result": result});
    Answer::Json(json!({"message": frame.to_string(), "success": true}))
}

fn delta_of(update: Value) -> Answer {
    Answer::Json(json!({"update": update, "remove": [], "success": true}))
}

/// A small server: one room "r1", its messages none, and one of everything.
fn healthy(path: &str) -> Answer {
    match path {
        "me" => Answer::Json(json!({"_id": "u1", "username": "alice", "success": true})),
        "subscriptions.get" => delta_of(json!([
            {"_id": "s1", "rid": "r1", "name": "one", "t": "c", "u": {"_id": "u1"},
             "_updatedAt": "2026-12-01T10:00:00.000Z"}
        ])),
        "rooms.get" => delta_of(json!([
            {"_id": "r1", "name": "one", "t": "c", "_updatedAt": "2026-12-01T10:00:00.000Z"}
        ])),
        "info" => Answer::Json(json!({"version": "8.9", "success": true})),
        SETTINGS => frame(json!([{"_id": "Site_Name", "value": "Mock"}])),
        "permissions.listAll" => delta_of(json!([{"_id": "pin-message", "roles": ["user"]}])),
        "roles.list" => Answer::Json(json!({"roles": [{"_id": "user", "name": "user"}],
                                            "success": true})),
        "emoji-custom.list" => Answer::Json(json!({"emojis": {
            "update": [{"_id": "e1", "name": "party", "extension": "png"}], "remove": []},
            "success": true})),
        "custom-user-status.list" => Answer::Json(json!({
            "statuses": [{"_id": "c1", "name": "Lunch", "statusType": "away"}],
            "count": 1, "offset": 0, "total": 1, "success": true})),
        "users.presence" => Answer::Json(json!({"users": [], "full": false, "success": true})),
        "chat.syncMessages" => {
            Answer::Json(json!({"result": {"updated": [], "deleted": []}, "success": true}))
        }
        _ => Answer::Status(404, "Not Found"),
    }
}

impl Mock {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let log = Arc::new(Mutex::new(Vec::new()));
        let handler: Arc<Mutex<Handler>> = Arc::new(Mutex::new(Box::new(|_, _| None)));
        let (l, h) = (log.clone(), handler.clone());
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let (log, handler) = (l.clone(), h.clone());
                tokio::spawn(async move {
                    let mut req = Vec::new();
                    let mut buf = [0u8; 4096];
                    while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                        match stream.read(&mut buf).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => req.extend_from_slice(&buf[..n]),
                        }
                    }
                    let head = String::from_utf8_lossy(&req).into_owned();
                    let target = head.split(' ').nth(1).unwrap();
                    let target = target
                        .trim_start_matches("/api/")
                        .trim_start_matches("v1/")
                        .to_owned();
                    log.lock().unwrap().push(target.clone());
                    let (path, query) = target.split_once('?').unwrap_or((&target, ""));
                    let answer = (handler.lock().unwrap())(path, query);
                    let mut extra = String::new();
                    let (status, body) = match answer.unwrap_or_else(|| healthy(path)) {
                        Answer::Json(v) => (200, v.to_string()),
                        Answer::Status(status, body) => (status, body.to_owned()),
                        Answer::Limited(ms) => {
                            let reset = RcDate::now().timestamp_millis() + ms;
                            extra = format!("x-ratelimit-reset: {reset}\r\n");
                            let body = json!({"success": false,
                                              "error": "error-too-many-requests"});
                            (429, body.to_string())
                        }
                        Answer::Hang => return std::future::pending().await,
                    };
                    let resp = format!(
                        "HTTP/1.1 {status} X\r\n{extra}content-length: {}\r\n\
                         connection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                    let _ = stream.shutdown().await;
                });
            }
        });
        let rest = RestClient::new(
            ServerUrl::parse(&url).unwrap(),
            &TlsConfig::new().build().unwrap(),
        )
        .unwrap();
        rest.set_credentials(Some(Credentials::new("u1", "token")));
        Self { rest, log, handler }
    }

    fn answer(&self, f: impl Fn(&str, &str) -> Option<Answer> + Send + Sync + 'static) {
        *self.handler.lock().unwrap() = Box::new(f);
    }

    /// The requests so far, forgotten.
    fn take_log(&self) -> Vec<String> {
        std::mem::take(&mut *self.log.lock().unwrap())
    }

    async fn asked(&self, path: &str) {
        let asked = async {
            while !self.log.lock().unwrap().iter().any(|t| t.starts_with(path)) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        assert!(
            tokio::time::timeout(LIMIT, asked).await.is_ok(),
            "{path} was not asked"
        );
    }

    async fn delta(&self, ws: &Workspace) -> DeltaData {
        let since = SyncSince::of(ws, ws.last_sync().unwrap());
        delta_sync(&self.rest, since).await.unwrap()
    }
}

fn updated_since(log: &[String], path: &str) -> Option<RcDate> {
    let target = log
        .iter()
        .find(|t| t.starts_with(path))
        .unwrap_or_else(|| panic!("{path} not in {log:?}"));
    let (_, q) = target.split_once("updatedSince=")?;
    let value = q.split('&').next().unwrap().replace("%3A", ":");
    Some(RcDate::parse_iso(&value).unwrap())
}

fn may_pin(ws: &Workspace) -> bool {
    ws.permission_roles("pin-message") == Some(&["user".to_owned()][..])
}

fn has_emoji(ws: &Workspace) -> bool {
    ws.emoji().custom().any(|e| e.name == "party")
}

/// A workspace after a full load in which everything arrived.
async fn loaded(mock: &Mock) -> Workspace {
    let mut ws = Workspace::new();
    let data = initial_load(&mock.rest).await.unwrap();
    assert_eq!(data.warnings, []);
    ws.apply_initial(data);
    assert_eq!(ws.owed(), Owed::default());
    assert!(may_pin(&ws) && has_emoji(&ws));
    assert_eq!(ws.settings().str("Site_Name"), Some("Mock"));
    mock.take_log();
    ws
}

const OPTIONAL: [&str; 5] = [
    SETTINGS,
    "permissions.listAll",
    "roles.list",
    "emoji-custom.list",
    "custom-user-status.list",
];

fn assert_all_known(ws: &Workspace) {
    assert!(may_pin(ws), "permissions");
    assert!(has_emoji(ws), "emoji");
    assert_eq!(ws.settings().str("Site_Name"), Some("Mock"), "settings");
    assert!(ws.roles().contains_key("user"), "roles");
    assert_eq!(ws.custom_statuses().count(), 1, "statuses");
}

/// A full load or a delta whose optional requests fail replaces nothing
/// that was known.
#[tokio::test]
async fn failed_parts_keep_what_was_known() {
    let mock = Mock::start().await;
    let mut ws = loaded(&mock).await;
    mock.answer(|path, _| {
        (OPTIONAL.contains(&path) || path == "settings.public")
            .then_some(Answer::Status(502, "bad gateway"))
    });
    let data = initial_load(&mock.rest).await.unwrap();
    assert_eq!(data.warnings.len(), 5, "{:?}", data.warnings);
    ws.apply_initial(data);
    assert_all_known(&ws);
    let owed = Parts::SETTINGS
        | Parts::PERMISSIONS
        | Parts::ROLES
        | Parts::CUSTOM_EMOJI
        | Parts::CUSTOM_STATUSES;
    assert_eq!(ws.owed().parts, owed);
    assert_eq!(ws.owed().retry, owed);

    let delta = mock.delta(&ws).await;
    ws.apply_delta(delta);
    assert_all_known(&ws);
    assert_eq!(ws.owed().parts, owed);
}

/// Encryption does not go by settings of an earlier session: when they do
/// not arrive with a full load they are unknown (encrypted rooms fail
/// closed), unless their own small request brings them.
#[tokio::test]
async fn encryption_settings_of_before_do_not_count() {
    use crate::e2e::outgoing::settings_loaded;
    let mock = Mock::start().await;
    let mut ws = Workspace::new();
    mock.answer(|path, _| {
        (path == SETTINGS).then(|| {
            frame(json!([{"_id": "Site_Name", "value": "Mock"},
                         {"_id": "E2E_Enable", "value": false}]))
        })
    });
    ws.apply_initial(initial_load(&mock.rest).await.unwrap());
    assert!(settings_loaded(&ws));
    mock.answer(|path, _| match path {
        SETTINGS | "settings.public" => Some(Answer::Status(502, "")),
        _ => None,
    });
    ws.apply_initial(initial_load(&mock.rest).await.unwrap());
    assert!(!settings_loaded(&ws));
    assert_eq!(ws.settings().str("Site_Name"), Some("Mock"));
    mock.answer(|path, query| match path {
        SETTINGS => Some(Answer::Status(502, "")),
        "settings.public" if query.contains("E2E_Enable") => Some(Answer::Json(
            json!({"settings": [{"_id": "E2E_Enable", "value": true}], "success": true}),
        )),
        _ => None,
    });
    ws.apply_initial(initial_load(&mock.rest).await.unwrap());
    assert_eq!(ws.settings().bool("E2E_Enable"), Some(true));
    assert_eq!(ws.settings().str("Site_Name"), Some("Mock"));
}

/// The presence list of a server where `users` are there.
fn there(users: Value) -> Answer {
    Answer::Json(json!({"users": users, "full": true, "success": true}))
}

/// A full load asks for everything at the same time, the user and
/// everyone's presence too.
#[tokio::test]
async fn a_full_load_is_one_round_trip() {
    let mock = Mock::start().await;
    // Nothing essential is answered before everything was asked.
    mock.answer(|path, _| {
        ["me", "subscriptions.get", "rooms.get"]
            .contains(&path)
            .then_some(Answer::Hang)
    });
    let load = initial_load(&mock.rest);
    let asked = async {
        for path in ["me", "subscriptions.get", "rooms.get", "users.presence"] {
            mock.asked(path).await;
        }
        for path in OPTIONAL {
            mock.asked(path).await;
        }
    };
    tokio::select! {
        _ = load => panic!("the rooms were never answered"),
        () = asked => {}
    }
    let log = mock.take_log();
    assert!(log.contains(&"users.presence".to_owned()), "{log:?}");
}

/// A role given after a sync asked for the user is not taken back by it,
/// also before the session has read the user again; the next sync counts.
#[test]
fn a_snapshot_of_before_a_role_takes_nothing_back() {
    let mut ws = Workspace::new();
    let with = |roles: &[&str]| {
        let mut user = me("u1", "alice");
        user.roles = Some(roles.iter().map(|r| (*r).to_owned()).collect());
        user
    };
    let delta = |user: User| DeltaData {
        me: Some(user),
        started_at: Some(std::time::Instant::now()),
        ..DeltaData::default()
    };
    ws.apply_me(with(&["user"]));
    let before = delta(with(&["user"]));
    ws.apply_user_role_change("u1", "maker", true, None);
    ws.apply_delta(before);
    let maker = |ws: &Workspace| ws.me().is_some_and(|me| me.has_role("maker"));
    assert!(maker(&ws));
    ws.apply_delta(delta(with(&["user"])));
    assert!(!maker(&ws));
}

/// An answer of `/me` that is dropped, as one asked before a role was given,
/// leaves it owed, whoever asked; one that is taken settles it.
#[test]
fn a_dropped_user_stays_owed() {
    let now = std::time::Instant::now;
    let owing = |parts| Owed {
        parts,
        retry: parts,
        ..Owed::default()
    };
    let by_session: fn(&mut Workspace, User, std::time::Instant) = Workspace::apply_me_read;
    let data = |user, at| DeltaData {
        me: Some(user),
        started_at: Some(at),
        ..DeltaData::default()
    };
    let by_retry = |ws: &mut Workspace, user, at| ws.apply_owed(data(user, at));
    let by_delta = |ws: &mut Workspace, user, at| ws.apply_delta(data(user, at));
    let by_load = |ws: &mut Workspace, me, at| {
        ws.apply_initial(InitialData {
            me,
            started_at: Some(at),
            next_since: Some(ts(1)),
            ..InitialData::default()
        });
    };
    for (what, answer) in [
        ("the session", &by_session as &dyn Fn(&mut Workspace, _, _)),
        ("the retry", &by_retry),
        ("a delta", &by_delta),
        ("a load", &by_load),
    ] {
        let mut ws = Workspace::new();
        ws.apply_me(me("u1", "saved"));
        ws.note_me_unconfirmed();
        ws.apply_initial(InitialData {
            owed: owing(Parts::ME),
            next_since: Some(ts(1)),
            ..InitialData::default()
        });
        let asked = now();
        ws.apply_user_role_change("u1", "maker", true, None);
        answer(&mut ws, me("u1", "alice"), asked);
        assert_eq!(ws.username(), Some("saved"), "{what}");
        assert!(ws.me_unconfirmed(), "{what}");
        let from = SyncSince::owed_by(&ws).map(|from| from.owed);
        assert_eq!(from, Some(Parts::ME), "{what}");
        answer(&mut ws, me("u1", "alice"), now());
        assert_eq!(ws.username(), Some("alice"), "{what}");
        assert!(!ws.me_unconfirmed(), "{what}");
        assert_eq!(ws.owed(), Owed::default(), "{what}");
        // Dropped where none is owed: nothing new to ask.
        let asked = now();
        ws.apply_user_role_change("u1", "maker", true, None);
        answer(&mut ws, me("u1", "old"), asked);
        assert_eq!(ws.username(), Some("alice"), "{what}");
        assert_eq!(ws.owed(), Owed::default(), "{what}");
        // Dropped where one is owed, though the user is the session's.
        ws.apply_initial(InitialData {
            owed: owing(Parts::ME),
            next_since: Some(ts(1)),
            ..InitialData::default()
        });
        let asked = now();
        ws.apply_user_role_change("u1", "maker", true, None);
        answer(&mut ws, me("u1", "old"), asked);
        assert!(!ws.me_unconfirmed(), "{what}");
        assert_eq!(ws.owed().parts, Parts::ME, "{what}");
        answer(&mut ws, me("u1", "alice"), now());
        assert_eq!(ws.owed(), Owed::default(), "{what}");
        // Dropped where none is owed and the session has no user yet. What it
        // reads itself it reads again after the change.
        ws.note_me_unconfirmed();
        let asked = now();
        ws.apply_user_role_change("u1", "maker", true, None);
        answer(&mut ws, me("u1", "old"), asked);
        assert!(ws.me_unconfirmed(), "{what}");
        let left = if what == "the session" {
            Parts::default()
        } else {
            Parts::ME
        };
        assert_eq!(ws.owed().parts, left, "{what}");
    }
}

/// Where everyone's presence did not come with a load, only that of the DM
/// partners is asked again; after a delta whose changes did not come,
/// everyone's first.
#[tokio::test]
async fn after_a_full_list_that_did_not_come_the_partners_are_asked() {
    let mock = Mock::start().await;
    let up = Arc::new(Mutex::new(false));
    let works = up.clone();
    mock.answer(move |path, query| match path {
        "subscriptions.get" => Some(delta_of(json!([
            {"_id": "s1", "rid": "dm", "name": "bob", "t": "d", "u": {"_id": "u1"}}
        ]))),
        "rooms.get" => Some(delta_of(
            json!([{"_id": "dm", "t": "d", "uids": ["u1", "u2", "u3"]}]),
        )),
        "users.presence" if *works.lock().unwrap() && query.contains("ids") => Some(Answer::Json(
            json!({"users": [{"_id": "u2", "status": "away"}],
                                     "full": false, "success": true}),
        )),
        "users.presence" => Some(Answer::Status(503, "")),
        _ => None,
    });
    let mut ws = Workspace::new();
    ws.apply_initial(initial_load(&mock.rest).await.unwrap());
    let retry = async |ws: &mut Workspace| {
        assert_eq!(ws.owed().retry, Parts::PRESENCE);
        mock.take_log();
        let from = SyncSince::owed_by(ws).unwrap();
        ws.apply_owed(fetch_owed(&mock.rest, from).await);
        mock.take_log().join(" ").replace("%5B%5D", "[]")
    };
    let partners = "users.presence?ids[]=u2&ids[]=u3";
    // Also when the partners did not come either.
    assert_eq!(retry(&mut ws).await, partners);
    assert_eq!(retry(&mut ws).await, partners);
    *up.lock().unwrap() = true;
    assert_eq!(retry(&mut ws).await, partners);
    assert_eq!(ws.owed(), Owed::default());
    let status = |ws: &Workspace, id: &str| ws.presence().get(id).map(|p| p.status);
    assert_eq!(status(&ws, "u2"), Some(UserStatus::Away));
    assert_eq!(status(&ws, "u3"), Some(UserStatus::Offline));

    let delta = mock.delta(&ws).await;
    ws.apply_delta(delta);
    assert_eq!(retry(&mut ws).await, "users.presence");
    assert_eq!(retry(&mut ws).await, partners);
    assert_eq!(ws.owed(), Owed::default());
}

/// Of many partners, asked a hundred at a time, a failure keeps what was
/// answered before it: only the others are asked again, by the next sync
/// everyone.
#[tokio::test]
async fn a_failure_among_many_partners_keeps_the_answers() {
    let mock = Mock::start().await;
    let uids: Vec<String> = (0..250).map(|n| format!("u{n:03}")).collect();
    let rooms: Vec<Value> = (uids.iter())
        .map(|u| json!({"_id": format!("dm-{u}"), "t": "d", "uids": ["u1", u]}))
        .collect();
    let subs: Vec<Value> = (uids.iter())
        .map(|u| json!({"_id": format!("s-{u}"), "rid": format!("dm-{u}"), "name": u, "t": "d", "u": {"_id": "u1"}}))
        .collect();
    // The chunks answered from now on, before one fails.
    let left = Arc::new(Mutex::new(0));
    let answers = left.clone();
    mock.answer(move |path, query| match path {
        "subscriptions.get" => Some(delta_of(json!(subs))),
        "rooms.get" => Some(delta_of(json!(rooms))),
        "users.presence" => {
            let mut left = answers.lock().unwrap();
            if *left == 0 || !query.contains("ids") {
                return Some(Answer::Status(503, ""));
            }
            *left -= 1;
            let first = query.split(['=', '&']).nth(1).unwrap();
            Some(Answer::Json(json!({
                "users": [{"_id": first, "status": "busy"}],
                "full": false, "success": true})))
        }
        _ => None,
    });
    let mut ws = Workspace::new();
    ws.apply_initial(Box::pin(initial_load(&mock.rest)).await.unwrap());
    let status = |ws: &Workspace, id: &str| ws.presence().get(id).map(|p| p.status);
    // How many partners each request of a retry asked for.
    let retry = async |ws: &mut Workspace, answered: usize| -> Vec<usize> {
        *left.lock().unwrap() = answered;
        mock.take_log();
        let from = SyncSince::owed_by(ws).unwrap();
        ws.apply_owed(Box::pin(fetch_owed(&mock.rest, from)).await);
        let log = mock.take_log();
        log.iter().map(|r| r.matches("ids").count()).collect()
    };
    assert_eq!(retry(&mut ws, 1).await, [100, 100]);
    assert_eq!(status(&ws, "u000"), Some(UserStatus::Busy));
    assert_eq!(status(&ws, "u099"), Some(UserStatus::Offline));
    assert_eq!(status(&ws, "u100"), None);
    assert_eq!(ws.owed().retry, Parts::PRESENCE, "not done");
    assert_eq!(retry(&mut ws, 0).await, [100]);
    assert_eq!(retry(&mut ws, 1).await, [100, 50]);
    assert_eq!(status(&ws, "u100"), Some(UserStatus::Busy));
    assert_eq!(retry(&mut ws, 1).await, [50]);
    assert_eq!(status(&ws, "u200"), Some(UserStatus::Busy));
    assert_eq!(ws.owed(), Owed::default());

    // What was answered counts until the next sync only.
    let delta = Box::pin(mock.delta(&ws)).await;
    ws.apply_delta(delta);
    assert_eq!(retry(&mut ws, 0).await, [0], "everyone");
    assert_eq!(retry(&mut ws, 1).await, [100, 100]);
    let delta = Box::pin(mock.delta(&ws)).await;
    ws.apply_delta(delta);
    assert_eq!(retry(&mut ws, 3).await, [100, 100, 50]);
    assert_eq!(ws.owed(), Owed::default());
}

/// Without a DM partner nothing is asked, least of all everyone.
#[tokio::test]
async fn without_partners_no_presence_is_asked_again() {
    let mock = Mock::start().await;
    mock.answer(|path, _| (path == "users.presence").then_some(Answer::Status(503, "")));
    let mut ws = Workspace::new();
    ws.apply_initial(initial_load(&mock.rest).await.unwrap());
    mock.take_log();
    let from = SyncSince::owed_by(&ws).unwrap();
    ws.apply_owed(fetch_owed(&mock.rest, from).await);
    assert_eq!(mock.take_log(), Vec::<String>::new());
    assert_eq!(ws.owed(), Owed::default());
}

/// Everyone the full list leaves out is offline: DM partners nobody heard of
/// yet, and who was there before.
#[tokio::test]
async fn who_is_not_in_the_full_list_is_offline() {
    let mock = Mock::start().await;
    mock.answer(|path, _| match path {
        "subscriptions.get" => Some(delta_of(json!([
            {"_id": "s1", "rid": "dm", "name": "bob", "t": "d", "u": {"_id": "u1"}}
        ]))),
        "rooms.get" => Some(delta_of(
            json!([{"_id": "dm", "t": "d", "uids": ["u1", "u2"]}]),
        )),
        "users.presence" => Some(there(json!([{"_id": "u1", "status": "online"},
                                              {"_id": "u4", "status": "away"}]))),
        _ => None,
    });
    let mut ws = Workspace::new();
    ws.apply_user_status("u3", Some("carol"), UserStatus::Online, None);
    ws.apply_initial(initial_load(&mock.rest).await.unwrap());
    let status = |id: &str| ws.presence().get(id).map(|p| p.status);
    assert_eq!(status("u2"), Some(UserStatus::Offline));
    assert_eq!(status("u3"), Some(UserStatus::Offline));
    assert_eq!(status("u4"), Some(UserStatus::Away));
}

/// Permissions and emoji are asked in full until they arrived once, and
/// then from their own last success, not from the last sync.
#[tokio::test]
async fn permissions_and_emoji_have_a_since_of_their_own() {
    let mock = Mock::start().await;
    let failing = |path: &str, _: &str| {
        ["permissions.listAll", "emoji-custom.list"]
            .contains(&path)
            .then_some(Answer::Status(500, ""))
    };
    mock.answer(failing);
    let mut ws = Workspace::new();
    ws.apply_initial(initial_load(&mock.rest).await.unwrap());
    let first = ws.last_sync().unwrap();
    assert!(!may_pin(&ws));
    mock.take_log();

    // The next delta asks the whole tables, and replaces with them.
    mock.answer(|_, _| None);
    let d = mock.delta(&ws).await;
    let log = mock.take_log();
    assert_eq!(updated_since(&log, "permissions.listAll"), None);
    assert_eq!(updated_since(&log, "emoji-custom.list"), None);
    assert_eq!(updated_since(&log, "rooms.get"), Some(first));
    ws.apply_delta(d);
    assert_all_known(&ws);

    // Their request fails while the rooms' moves on.
    let later = |path: &str| {
        (path == "rooms.get").then(|| {
            delta_of(json!([{"_id": "r1", "name": "one", "t": "c",
                             "_updatedAt": "2026-12-02T10:00:00.000Z"}]))
        })
    };
    mock.answer(move |path, q| failing(path, q).or_else(|| later(path)));
    let d = mock.delta(&ws).await;
    ws.apply_delta(d);
    let second = ws.last_sync().unwrap();
    assert!(second > first);
    mock.take_log();

    // The next one asks from where they last succeeded, and then moves.
    mock.answer(|_, _| None);
    let d = mock.delta(&ws).await;
    let log = mock.take_log();
    assert_eq!(updated_since(&log, "permissions.listAll"), Some(first));
    assert_eq!(updated_since(&log, "emoji-custom.list"), Some(first));
    assert_eq!(updated_since(&log, "rooms.get"), Some(second));
    ws.apply_delta(d);
    mock.delta(&ws).await;
    let log = mock.take_log();
    assert_eq!(updated_since(&log, "permissions.listAll"), Some(second));
    assert_eq!(updated_since(&log, "emoji-custom.list"), Some(second));
}

/// A whole table asked by a delta drops what the server removed meanwhile.
#[tokio::test]
async fn a_whole_table_replaces() {
    let mock = Mock::start().await;
    let mut ws = loaded(&mock).await;
    mock.answer(|path, _| (path == "permissions.listAll").then_some(Answer::Status(500, "")));
    ws.apply_initial(initial_load(&mock.rest).await.unwrap());
    assert!(may_pin(&ws));
    mock.answer(|path, _| {
        (path == "permissions.listAll")
            .then(|| delta_of(json!([{"_id": "mention-all", "roles": ["user"]}])))
    });
    let d = mock.delta(&ws).await;
    ws.apply_delta(d);
    assert!(!may_pin(&ws));
    assert!(ws.permission_roles("mention-all").is_some());
}

/// The owed parts alone are asked again, not the sync; after the success
/// nothing is owed.
#[tokio::test]
async fn owed_parts_are_asked_alone() {
    let mock = Mock::start().await;
    let mut ws = loaded(&mock).await;
    let since = ws.last_sync().unwrap();
    mock.answer(|path, _| match path {
        "permissions.listAll" => Some(Answer::Limited(40_000)),
        "users.presence" => Some(Answer::Status(500, "")),
        "roles.list" => Some(Answer::Status(403, "no")),
        _ => None,
    });
    let d = mock.delta(&ws).await;
    ws.apply_delta(d);
    let mut driver = OwedDriver::default();
    let retry = driver.schedule(ws.owed()).unwrap();
    assert!(
        retry.delay > Duration::from_secs(5) && retry.delay <= Duration::from_secs(43),
        "{:?}",
        retry.delay
    );
    mock.take_log();

    mock.answer(|_, _| None);
    let from = SyncSince::owed_by(&ws).unwrap();
    let d = fetch_owed(&mock.rest, from).await;
    let mut log = mock.take_log();
    log.sort();
    assert_eq!(log.len(), 2, "{log:?}");
    assert_eq!(updated_since(&log, "permissions.listAll"), Some(since));
    // Everyone's presence: the changes of the failed request are lost.
    assert_eq!(log[1], "users.presence");
    ws.apply_owed(d);
    assert_eq!(ws.last_sync(), Some(since));
    // The refused one waits for the next sync.
    assert_eq!(ws.owed().parts, Parts::ROLES);
    assert_eq!(driver.schedule(ws.owed()), None);
    assert_eq!(SyncSince::owed_by(&ws), None);
}

/// The room syncs go out beside the delta, and an optional request that
/// hangs holds neither them nor the rooms for longer than the bound.
#[tokio::test]
async fn a_hanging_part_does_not_hold_the_rooms() {
    let mock = Mock::start().await;
    let mut ws = loaded(&mock).await;
    mock.answer(|path, _| match path {
        SETTINGS => Some(Answer::Hang),
        "chat.syncMessages" => Some(Answer::Json(json!({"result": {"updated": [
            {"_id": "m1", "rid": "r1", "msg": "missed", "ts": "2026-12-01T10:00:00.000Z",
             "_updatedAt": "2026-12-01T10:00:00.000Z", "u": {"_id": "u2", "username": "bob"}}
        ], "deleted": []}, "success": true}))),
        _ => None,
    });
    ws.open_room("r1");
    let since = SyncSince::of(&ws, ws.last_sync().unwrap());
    let resync = fetch_resync_within(
        &mock.rest,
        since,
        vec![("r1".into(), ts(1_000))],
        std::future::ready(()),
        Duration::from_millis(100),
    );
    let (delta, rooms) = tokio::time::timeout(LIMIT, resync).await.unwrap();
    assert_eq!(rooms.len(), 1);
    assert!(apply_resync(&mut ws, delta, rooms).is_none());
    assert!(ws.timeline("r1").unwrap().contains("m1"));
    assert_all_known(&ws);
    assert_eq!(ws.owed().parts, Parts::SETTINGS);
    assert_eq!(ws.owed().retry, Parts::SETTINGS);
}

/// The room syncs are asked while the delta is still out.
#[tokio::test]
async fn the_room_syncs_do_not_wait_for_the_delta() {
    let mock = Mock::start().await;
    let since = SyncSince::from(ts(1_000));
    mock.answer(|path, _| (path != "chat.syncMessages").then_some(Answer::Hang));
    let resync = driver::fetch_resync(
        &mock.rest,
        since,
        vec![("r1".into(), ts(1_000))],
        std::future::ready(()),
    );
    tokio::select! {
        _ = resync => panic!("the delta was never answered"),
        () = mock.asked("chat.syncMessages") => {}
    }
}

/// They wait for the watches they were given, and nothing else does.
#[tokio::test]
async fn the_room_syncs_wait_for_the_watches() {
    let mock = Mock::start().await;
    let (up, watches) = tokio::sync::oneshot::channel::<()>();
    let resync = driver::fetch_resync(
        &mock.rest,
        ts(1_000),
        vec![("r1".into(), ts(1_000))],
        async {
            let _ = watches.await;
        },
    );
    let test = async {
        for path in ["subscriptions.get", "rooms.get", "me", SETTINGS] {
            mock.asked(path).await;
        }
        assert!(!mock.take_log().iter().any(|t| t.starts_with("chat.")));
        up.send(()).unwrap();
        mock.asked("chat.syncMessages").await;
    };
    let ((delta, rooms), ()) = tokio::join!(resync, test);
    assert!(delta.is_ok() && rooms[0].is_ok());
}

/// The bound counts from when the essential requests are in: as long as one
/// is out, an optional answer may take its time.
#[tokio::test]
async fn the_bound_counts_from_the_essential_requests() {
    let opt = Optional::new();
    let until = &opt.until;
    tokio::time::pause();
    let slow = |secs| async move {
        tokio::time::sleep(Duration::from_secs(secs)).await;
        Ok(secs)
    };
    let essential = async {
        tokio::time::sleep(Duration::from_secs(20)).await;
        essential_over(until, true, OPTIONAL_WAIT);
    };
    let ((), a, b, c) = tokio::join!(
        essential,
        in_time(until, slow(10)),
        in_time(until, slow(24)),
        in_time(until, slow(26)),
    );
    assert_eq!((a.ok(), b.ok()), (Some(10), Some(24)));
    assert!(matches!(c, Err(rocketchat::Error::Timeout(_))));
}

/// Without the essential part nothing optional is waited for.
#[tokio::test]
async fn a_failed_load_does_not_wait_for_the_rest() {
    let mock = Mock::start().await;
    mock.answer(|path, _| match path {
        "rooms.get" => Some(Answer::Status(500, "")),
        "me" | "subscriptions.get" => None,
        _ => Some(Answer::Hang),
    });
    let hour = Duration::from_secs(3_600);
    let load = tokio::time::timeout(LIMIT, initial_load_within(&mock.rest, None, hour));
    assert!(load.await.unwrap().is_err());
    let delta = fetch_resync_within(
        &mock.rest,
        ts(1_000).into(),
        Vec::new(),
        std::future::ready(()),
        hour,
    );
    assert!(tokio::time::timeout(LIMIT, delta).await.unwrap().0.is_err());
}

/// Data without a part that nobody noted as owed (a test's, a cache's):
/// nothing to retry.
#[test]
fn nothing_owed_by_default() {
    let mut ws = Workspace::new();
    ws.apply_initial(InitialData {
        me: me("u1", "alice"),
        next_since: Some(ts(1)),
        ..Default::default()
    });
    assert_eq!(ws.owed(), Owed::default());
    assert_eq!(SyncSince::owed_by(&ws), None);
}

/// A full load is not held by optional parts that hang either; of settings
/// that are late, those encryption goes by are asked apart.
#[tokio::test]
async fn a_hanging_part_does_not_hold_the_load() {
    let mock = Mock::start().await;
    mock.answer(|path, query| match path {
        SETTINGS | "roles.list" => Some(Answer::Hang),
        "settings.public" if query.contains("E2E_Enable") => Some(Answer::Json(
            json!({"settings": [{"_id": "E2E_Enable", "value": true}], "success": true}),
        )),
        _ => None,
    });
    let load = initial_load_within(&mock.rest, None, Duration::from_millis(500));
    let data = tokio::time::timeout(LIMIT, load).await.unwrap().unwrap();
    assert!(data.settings.is_none());
    assert_eq!(data.owed.parts, Parts::SETTINGS | Parts::ROLES);
    let ids: Vec<&str> = data.e2e_settings.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(ids, ["E2E_Enable"]);
}

/// The load's `/me` refused for asking too often costs no load where the user
/// signed in is known: it is owed, and what is known of them stays until an
/// answer is in, the session's own or the one asked again.
#[tokio::test]
async fn a_rate_limited_user_is_owed_where_known() {
    let mock = Mock::start().await;
    let limited = |path: &str, _: &str| (path == "me").then_some(Answer::Limited(40_000));
    for by_session in [true, false] {
        mock.answer(limited);
        let mut ws = Workspace::new();
        ws.apply_me(me("u1", "saved"));
        ws.note_me_unconfirmed();
        let load = initial_load_over(&mock.rest, ws.user_id());
        ws.apply_initial(load.await.unwrap());
        assert!(ws.room("r1").is_some() && ws.last_sync().is_some());
        assert_eq!(ws.username(), Some("saved"));
        assert!(ws.me_unconfirmed());
        assert_eq!(ws.owed().retry, Parts::ME);
        assert!(ws.owed().retry_after > Some(Duration::from_secs(30)));
        // Refused again.
        let from = SyncSince::owed_by(&ws).unwrap();
        ws.apply_owed(fetch_owed(&mock.rest, from.clone()).await);
        assert!(ws.me_unconfirmed());
        mock.answer(|_, _| None);
        if by_session {
            ws.apply_me_read(me("u1", "alice"), std::time::Instant::now());
        } else {
            ws.apply_owed(fetch_owed(&mock.rest, from).await);
        }
        assert_eq!(ws.username(), Some("alice"));
        assert!(!ws.me_unconfirmed());
        assert_eq!(SyncSince::owed_by(&ws), None);
    }
}

/// Without the user signed in, or for any other failure, the load fails.
#[tokio::test]
async fn a_load_needs_the_user() {
    let mock = Mock::start().await;
    mock.answer(|path, _| (path == "me").then_some(Answer::Limited(40_000)));
    for known in [None, Some("somebody-else")] {
        let e = initial_load_over(&mock.rest, known).await.unwrap_err();
        assert!(matches!(e, rocketchat::Error::RateLimited { .. }), "{e:?}");
    }
    mock.answer(|path, _| (path == "me").then_some(Answer::Status(502, "")));
    assert!(initial_load_over(&mock.rest, Some("u1")).await.is_err());
}

/// A delta that says a room is encrypted now, without the settings: "E2E is
/// off" of before does not let its texts out in plain.
#[tokio::test]
async fn a_delta_without_settings_does_not_trust_e2e_off() {
    use crate::e2e::outgoing::{Mode, mode};
    let mock = Mock::start().await;
    let e2e = |on: bool| frame(json!([{"_id": "E2E_Enable", "value": on}]));
    mock.answer(move |path, _| (path == SETTINGS).then(|| e2e(false)));
    let mut ws = Workspace::new();
    ws.apply_initial(initial_load(&mock.rest).await.unwrap());
    assert!(matches!(mode(&ws, "r1"), Mode::Plain));

    let encrypted = || {
        delta_of(
            json!([{"_id": "r1", "name": "one", "t": "p", "encrypted": true,
                         "_updatedAt": "2026-12-02T10:00:00.000Z"}]),
        )
    };
    mock.answer(move |path, _| match path {
        "rooms.get" => Some(encrypted()),
        SETTINGS | "settings.public" => Some(Answer::Status(502, "")),
        _ => None,
    });
    let d = mock.delta(&ws).await;
    ws.apply_delta(d);
    assert_eq!(ws.owed().parts, Parts::SETTINGS);
    assert!(matches!(mode(&ws, "r1"), Mode::Blocked));

    // Said anew, by the app's small request or by an event: it counts, also
    // when the owed settings fail once more.
    ws.apply_setting(
        crate::workspace::Change::Updated,
        Setting {
            id: "E2E_Enable".into(),
            value: json!(false),
            ..Default::default()
        },
    );
    let from = SyncSince::owed_by(&ws).unwrap();
    ws.apply_owed(fetch_owed(&mock.rest, from).await);
    assert!(ws.agree_to_readable("r1", crate::e2e::memory::Why::ServerOff));
    assert!(matches!(mode(&ws, "r1"), Mode::Plain));

    mock.answer(move |path, _| (path == SETTINGS).then(|| e2e(true)));
    let from = SyncSince::owed_by(&ws).unwrap();
    ws.apply_owed(fetch_owed(&mock.rest, from).await);
    assert!(matches!(mode(&ws, "r1"), Mode::Blocked));
}

/// An emoji event received while a list was on its way wins over the list.
#[tokio::test]
async fn emoji_events_win_over_an_older_list() {
    use crate::workspace::Change;
    let emoji = |id: &str, name: &str| CustomEmoji {
        id: id.into(),
        name: name.into(),
        extension: "png".into(),
        ..Default::default()
    };
    let names = |ws: &Workspace| {
        let mut names: Vec<String> = ws.emoji().custom().map(|e| e.name.clone()).collect();
        names.sort();
        names
    };
    let live = |ws: &mut Workspace| {
        ws.apply_custom_emoji(Change::Updated, emoji("e2", "new"));
        ws.apply_custom_emoji(Change::Removed, emoji("e1", "party"));
    };
    let mock = Mock::start().await;
    let mut ws = loaded(&mock).await;
    // The whole table, by an owed retry.
    mock.answer(|path, _| (path == "emoji-custom.list").then_some(Answer::Status(500, "")));
    ws.apply_initial(initial_load(&mock.rest).await.unwrap());
    mock.answer(|_, _| None);
    let from = SyncSince::owed_by(&ws).unwrap();
    let older = fetch_owed(&mock.rest, from).await;
    assert!(older.custom_emoji_full);
    live(&mut ws);
    ws.apply_owed(older);
    assert_eq!(names(&ws), ["new"]);
    // And by a full load.
    let mut ws = loaded(&mock).await;
    let older = initial_load(&mock.rest).await.unwrap();
    live(&mut ws);
    ws.apply_initial(older);
    assert_eq!(names(&ws), ["new"]);
    // A list asked after the events replaces what they said.
    ws.apply_initial(initial_load(&mock.rest).await.unwrap());
    assert_eq!(names(&ws), ["party"]);
}

/// Owed parts asked alone: one that hangs does not hold the others' answers.
#[tokio::test]
async fn a_hanging_owed_part_does_not_hold_the_others() {
    let mock = Mock::start().await;
    let mut ws = Workspace::new();
    let both = ["permissions.listAll", "custom-user-status.list"];
    mock.answer(move |path, _| both.contains(&path).then_some(Answer::Status(502, "")));
    ws.apply_initial(initial_load(&mock.rest).await.unwrap());
    mock.answer(|path, _| (path == "custom-user-status.list").then_some(Answer::Hang));
    let from = SyncSince::owed_by(&ws).unwrap();
    let owed = fetch_owed_within(&mock.rest, from, Duration::from_millis(100));
    let owed = tokio::time::timeout(LIMIT, owed).await.unwrap();
    ws.apply_owed(owed);
    assert!(may_pin(&ws));
    assert_eq!(ws.owed().retry, Parts::CUSTOM_STATUSES);
}
