#![allow(clippy::unwrap_used)]
//! "Reply in direct message", played on a server ([`MockRc`]) that counts
//! what it is asked.

use iced::Task;
use rocketchat::RcDate;
use rocketchat::models::{Message as RcMessage, Permission, Room, RoomType, Subscription, User};
use rustket_core::{Change, ServerId, Workspace};
use serde_json::json;

use super::answers::tests::mock_rc::{Gate, MockRc, Reply, TOKEN, UID, WAIT};
use super::answers::tests::{app_of, live_session};
use super::{App, Screen};
use crate::login_mock::run;
use crate::message::Message;
use crate::room;
use crate::room::panel::Kind;
use crate::room::timeline::{Act, ItemMsg, Message as TimelineMsg};
use crate::workspace::ServerState;

const CREATE: &str = "/api/v1/im.create";

/// An app signed in to `mock` with a live session and room `r1` open.
pub(super) struct Live {
    pub app: App,
    pub sid: ServerId,
    pub mock: MockRc,
    _runner: Box<dyn Send>,
    _dir: tempfile::TempDir,
}

pub(super) fn sub(rid: &str, name: &str, t: RoomType) -> Subscription {
    Subscription {
        id: format!("s-{rid}"),
        rid: rid.into(),
        name: name.into(),
        t,
        open: true,
        ..Default::default()
    }
}

pub(super) fn room_of(rid: &str, name: &str, t: RoomType) -> Room {
    Room {
        id: rid.into(),
        name: Some(name.into()),
        t,
        ..Default::default()
    }
}

/// Puts room `r` with a subscription into `ws`.
pub(super) fn join(ws: &mut Workspace, r: Room) {
    let name = r.name.clone().unwrap_or_default();
    ws.apply_subscription(Change::Inserted, sub(&r.id, &name, r.t));
    ws.apply_room(Change::Inserted, r);
}

impl Live {
    pub async fn start(kind: RoomType) -> Self {
        Self::knowing(kind, vec![room_of("r1", "general", kind)]).await
    }

    /// [`Self::start`] with only `rooms` known beside the subscription to `r1`.
    pub async fn knowing(kind: RoomType, rooms: Vec<Room>) -> Self {
        let mock = MockRc::start();
        // Everybody here has the id "NAME-id".
        mock.route_fn("GET", "/api/v1/users.info", |r| {
            let id = r.query_param("userId").unwrap_or_default();
            let name = r.query_param("username");
            let name = name.unwrap_or_else(|| id.trim_end_matches("-id").to_owned());
            let user = json!({"_id": format!("{name}-id"), "username": name});
            Reply::json(200, json!({"user": user, "success": true}))
        });
        let (session, runner) = live_session(&mock).await;
        let dir = tempfile::tempdir().unwrap();
        let (mut app, sid) = app_of(dir.path(), &mock.url(), UID, TOKEN);
        let s = app.servers.get_mut(&sid).unwrap();
        s.session = Some(session);
        s.workspace.apply_initial(rustket_core::sync::InitialData {
            me: User {
                id: UID.into(),
                username: Some("alice".into()),
                roles: Some(vec!["user".into()]),
                ..Default::default()
            },
            subscriptions: vec![sub("r1", "general", kind)],
            rooms,
            permissions: Some(vec![Permission {
                id: "create-d".into(),
                roles: vec!["user".into()],
                updated_at: None,
            }]),
            ..Default::default()
        });
        app.screen = Screen::Server;
        let _ = app.open_room(&sid, "r1");
        Self {
            app,
            sid,
            mock,
            _runner: Box::new(runner),
            _dir: dir,
        }
    }

    pub fn server(&mut self) -> &mut ServerState {
        self.app.servers.get_mut(&self.sid).unwrap()
    }

    pub fn tell(&mut self, m: room::Message) -> Task<Message> {
        let epoch = self.server().generation;
        self.app
            .update(Message::Room(self.sid.clone(), epoch, "r1".into(), m))
    }

    /// Message `id` of room `r1` by `who`.
    fn said(&mut self, id: &str, who: &str) {
        let m = RcMessage {
            id: id.into(),
            rid: "r1".into(),
            msg: format!("text of {id}"),
            ts: RcDate::from_millis(1_000_000),
            u: serde_json::from_value(json!({"_id": format!("{who}-id"), "username": who}))
                .unwrap(),
            ..Default::default()
        };
        self.server().workspace.apply_message(m);
    }

    fn reply(&mut self, mid: &str) -> Task<Message> {
        self.tell(room::Message::Timeline(TimelineMsg::Item(ItemMsg::Act(
            mid.into(),
            Act::ReplyInDm,
        ))))
    }

    /// The server makes the direct message `rid` with bob, as `room` changes
    /// it.
    fn makes_dm(&self, rid: &str, change: serde_json::Value, held: Option<&Gate>) {
        let made = json!({"room": {"_id": rid, "rid": rid, "t": "d", "usernames": ["alice", "bob"]},
            "success": true});
        let mut reply = Reply::json(200, made);
        if let Some(gate) = held {
            reply = reply.held(gate);
        }
        self.mock.route("POST", CREATE, reply);
        self.knows_dm(rid, change);
    }

    /// The server's answers about the direct message `rid` with bob.
    fn knows_dm(&self, rid: &str, change: serde_json::Value) {
        let mut room = json!({"_id": rid, "t": "d", "usernames": ["alice", "bob"],
            "uids": [UID, "bob-id"]});
        for (k, v) in change.as_object().unwrap() {
            room[k] = v.clone();
        }
        let sub = json!({"_id": "s", "rid": rid, "t": "d", "name": "bob", "open": true,
            "u": {"_id": UID, "username": "alice"}});
        let (rid, answer) = (
            rid.to_owned(),
            Reply::json(200, json!({"room": room, "success": true})),
        );
        self.mock.route_fn("GET", "/api/v1/rooms.info", move |r| {
            assert_eq!(r.query_param("roomId").as_deref(), Some(rid.as_str()));
            answer.clone()
        });
        self.mock.route(
            "GET",
            "/api/v1/subscriptions.getOne",
            Reply::json(200, json!({"subscription": sub, "success": true})),
        );
    }

    fn has_dm(&mut self, encrypted: bool) {
        let mut r = room_of("d1", "bob", RoomType::Direct);
        r.uids = Some(vec!["bob-id".into(), UID.into()]);
        r.encrypted = Some(encrypted);
        join(&mut self.server().workspace, r);
    }

    fn open_now(&self) -> Option<&str> {
        self.app.servers[&self.sid].active_room.as_deref()
    }

    /// The quotes and the text of the open composer of `rid`.
    fn composer(&self, rid: &str) -> (Vec<&str>, String) {
        let c = &self.app.servers[&self.sid].rooms[rid].composer;
        (c.quoted(), c.text())
    }

    fn created(&self) -> usize {
        self.mock.requests_to("POST", CREATE).len()
    }

    /// The sentence under the last toast's title.
    fn told(&self) -> &str {
        self.app.toasts.last().map_or("", |t| &t.body)
    }

    fn titles(&self) -> Vec<String> {
        self.app.toasts.iter().map(|t| t.title.clone()).collect()
    }

    /// The answers of `task`, given to the app; what they start is dropped.
    pub async fn settle(&mut self, task: Task<Message>) {
        for m in outputs(task).await {
            let _ = self.app.update(m);
        }
    }
}

/// What `task` brings by its end.
pub(super) async fn outputs(task: Task<Message>) -> Vec<Message> {
    tokio::time::timeout(WAIT, run(task))
        .await
        .unwrap()
        .unwrap()
}

/// A direct message the user is in opens at once, with the quote beside the
/// draft that stands there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_known_direct_message_opens_with_the_quote_and_its_draft() {
    let mut l = Live::start(RoomType::Channel).await;
    l.said("m1", "bob");
    l.has_dm(false);
    l.server().workspace.set_draft("d1", None, "half a thought");
    let _ = l.reply("m1");
    assert_eq!(l.open_now(), Some("d1"));
    assert_eq!(l.composer("d1"), (vec!["m1"], "half a thought".to_owned()));
    assert!(l.titles().is_empty());
    assert_eq!(l.created(), 0);
}

/// Without one the server makes it: one request whatever is tapped meanwhile,
/// and the message tapped last is quoted.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_direct_message_opens_once_it_is_made() {
    let mut l = Live::start(RoomType::Private).await;
    l.said("m1", "bob");
    l.said("m2", "bob");
    let gate = Gate::new();
    l.makes_dm("d1", json!({}), Some(&gate));
    let first = run(l.reply("m1"));
    let asked = l.mock.wait_request(|r| r.is("POST", CREATE));
    assert_eq!(asked.json(), json!({"username": "bob"}));
    assert!(outputs(l.reply("m2")).await.is_empty());
    assert_eq!(l.open_now(), Some("r1"), "nothing before the answer");
    gate.open();
    for m in tokio::time::timeout(WAIT, first).await.unwrap().unwrap() {
        let _ = l.app.update(m);
    }
    assert_eq!(l.open_now(), Some("d1"));
    assert_eq!(l.composer("d1"), (vec!["m2"], String::new()));
    assert_eq!(l.created(), 1);
}

/// A reply to another author takes the place of the one that waits: the first
/// answer opens nothing any more.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reply_to_somebody_else_lets_the_first_go() {
    let mut l = Live::start(RoomType::Channel).await;
    l.said("m1", "bob");
    l.said("m2", "carol");
    l.makes_dm("d1", json!({}), None);
    let bob = outputs(l.reply("m1")).await;
    let no = Gate::new();
    l.mock
        .route("POST", CREATE, Reply::json(500, json!({})).held(&no));
    let carol = run(l.reply("m2"));
    l.mock
        .wait_request(|r| r.is("POST", CREATE) && r.json() == json!({"username": "carol"}));
    for m in bob {
        let _ = l.app.update(m);
    }
    assert_eq!(l.open_now(), Some("r1"));
    carol.abort();
}

/// One that was hidden is brought back, not made anew.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hidden_direct_message_is_brought_back() {
    let mut l = Live::start(RoomType::Channel).await;
    l.said("m1", "bob");
    l.has_dm(false);
    let mut hidden = sub("d1", "bob", RoomType::Direct);
    hidden.open = false;
    let ws = &mut l.server().workspace;
    ws.apply_subscription(Change::Updated, hidden);
    l.knows_dm("d1", json!({}));
    let task = l.reply("m1");
    l.settle(task).await;
    assert_eq!(l.open_now(), Some("d1"));
    assert_eq!(l.composer("d1").0, ["m1"]);
    assert_eq!(l.created(), 0);
}

/// A refusal of the server is told, and the entry works again after it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_direct_message_is_told() {
    let mut l = Live::start(RoomType::Channel).await;
    l.said("m1", "bob");
    let no = json!({"success": false, "error": "Not allowed [error-not-allowed]",
        "errorType": "error-not-allowed"});
    l.mock.route("POST", CREATE, Reply::json(400, no));
    for n in 1..=2 {
        let task = l.reply("m1");
        l.settle(task).await;
        assert_eq!(l.created(), n);
        assert_eq!(l.open_now(), Some("r1"));
        assert_eq!(l.titles().last().unwrap(), "Reply in direct message");
    }
}

/// Where nothing can be quoted (an encrypted direct message, known or just
/// made) the room stays and says so.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_encrypted_direct_message_takes_no_quote() {
    let refused = "This message can't be quoted in the direct message with its author";
    for known in [true, false] {
        let mut l = Live::start(RoomType::Channel).await;
        l.said("m1", "bob");
        if known {
            l.has_dm(true);
        } else {
            l.makes_dm("d1", json!({"encrypted": true}), None);
        }
        let task = l.reply("m1");
        if !known {
            l.settle(task).await;
        }
        assert_eq!(l.open_now(), Some("r1"), "{known}");
        assert_eq!(l.titles(), [refused], "{known}");
        assert_eq!(l.created(), usize::from(!known));
    }
}

/// An answer that comes when the person has gone elsewhere opens nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_late_direct_message_opens_nothing() {
    type Leave = fn(&mut Live);
    let ways: [(&str, Leave); 5] = [
        ("another room", |l| {
            let _ = l.app.open_room(&l.sid.clone(), "r2");
        }),
        ("the room anew", |l| {
            let _ = l.app.open_room(&l.sid.clone(), "r2");
            let _ = l.app.open_room(&l.sid.clone(), "r1");
        }),
        ("another server", |l| {
            l.app.active = Some(ServerId("other".into()));
        }),
        ("another page", |l| {
            let _ = l.app.navigate(crate::component::Nav::Settings);
        }),
        ("the search", |l| {
            let _ = l.app.open_search(&l.sid.clone(), false);
        }),
    ];
    for (what, leave) in ways {
        let mut l = Live::start(RoomType::Channel).await;
        join(
            &mut l.server().workspace,
            room_of("r2", "random", RoomType::Channel),
        );
        l.said("m1", "bob");
        l.makes_dm("d1", json!({}), None);
        let brought = outputs(l.reply("m1")).await;
        assert!(!brought.is_empty(), "{what}");
        leave(&mut l);
        let open = l.open_now().map(str::to_owned);
        for m in brought {
            let _ = l.app.update(m);
        }
        assert_eq!(l.open_now(), open.as_deref(), "{what}");
        assert_ne!(open.as_deref(), Some("d1"), "{what}");
        assert!(l.titles().is_empty(), "{what}: {:?}", l.titles());
    }
}

/// From an open thread as from the room.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reply_of_a_thread_is_quoted_too() {
    let mut l = Live::start(RoomType::Channel).await;
    l.said("m1", "bob");
    l.has_dm(false);
    let _ = l.tell(room::Message::Panel(room::panel::Message::Open(
        Kind::Thread("m1".into()),
    )));
    let ws = &mut l.server().workspace;
    ws.open_thread("r1", "m1");
    let mut answer = ws
        .timeline("r1")
        .unwrap()
        .get("m1")
        .unwrap()
        .message
        .clone();
    answer.id = "a1".into();
    answer.tmid = Some("m1".into());
    ws.apply_message(answer);
    let g = l.server().rooms["r1"].panel.generation();
    let act = ItemMsg::Act("a1".into(), Act::ReplyInDm);
    let _ = l.tell(room::Message::Panel(room::panel::Message::Body(
        g,
        room::panel::BodyMsg::Thread(room::panel::thread::Msg::Item(act)),
    )));
    assert_eq!(l.open_now(), Some("d1"));
    assert_eq!(l.composer("d1").0, ["a1"]);
}

const NO_ACCOUNT: &str = "This person no longer has an account on this server.";
const NOT_THEIRS: &str =
    "The server did not return the direct message with this person, so nothing was opened.";

/// The ways to ask for the direct message with bob: a reply to his message,
/// and the button on his card.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Way {
    Reply,
    Card,
}

impl Live {
    async fn asks_for_bob(&mut self, way: Way) {
        use room::panel::user_info::Msg;
        use room::panel::{BodyMsg, Message as PanelMsg};
        self.said("m1", "bob");
        let task = match way {
            Way::Reply => self.reply("m1"),
            Way::Card => {
                let open = PanelMsg::Open(Kind::UserInfo("bob".into()));
                let _ = self.tell(room::Message::Panel(open));
                let g = self.server().rooms["r1"].panel.generation();
                let user = json!({"_id": "bob-id", "username": "bob"});
                let user = serde_json::from_value(user).unwrap();
                let card = |m| room::Message::Panel(PanelMsg::Body(g, BodyMsg::User(m)));
                let _ = self.tell(card(Msg::Loaded(Ok(Box::new(user)))));
                self.tell(card(Msg::DirectMessage))
            }
        };
        self.settle(task).await;
    }
}

/// A person who has no account any more gets no direct message: `im.create`
/// would answer the user's own one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nobody_has_the_authors_id_any_more() {
    for way in [Way::Reply, Way::Card] {
        let mut l = Live::start(RoomType::Channel).await;
        l.makes_dm("own", json!({"usernames": ["alice"], "uids": [UID]}), None);
        let gone = json!({"success": false, "error": "User not found."});
        l.mock
            .route("GET", "/api/v1/users.info", Reply::json(400, gone));
        l.asks_for_bob(way).await;
        assert_eq!(l.open_now(), Some("r1"), "{way:?}");
        assert_eq!(l.told(), NO_ACCOUNT, "{way:?}");
        assert_eq!(l.created(), 0, "{way:?}");
    }
}

/// The name in an old copy of the message is not asked for: the id has another
/// one now.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_renamed_author_is_asked_for_by_the_new_name() {
    for way in [Way::Reply, Way::Card] {
        let mut l = Live::start(RoomType::Channel).await;
        l.makes_dm("d1", json!({}), None);
        let user = json!({"user": {"_id": "bob-id", "username": "robert"}, "success": true});
        l.mock
            .route("GET", "/api/v1/users.info", Reply::json(200, user));
        l.asks_for_bob(way).await;
        let asked = l.mock.requests_to("POST", CREATE);
        assert_eq!(asked[0].json(), json!({"username": "robert"}), "{way:?}");
        assert_eq!(l.open_now(), Some("d1"), "{way:?}");
    }
}

/// A room of other people than the two is not opened, whoever they are, and
/// nothing is quoted; nor is one the user had with the author when it is
/// brought back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_direct_message_of_others_is_not_opened() {
    for way in [Way::Reply, Way::Card] {
        for (uids, hidden) in [
            (json!([UID]), false),
            (json!([UID, "somebody-else"]), false),
            (json!([UID, "bob-id", "carol-id"]), false),
            (json!([UID, "somebody-else"]), true),
        ] {
            let what = format!("{way:?} {uids} {hidden}");
            let mut l = Live::start(RoomType::Channel).await;
            l.makes_dm("d1", json!({"uids": uids}), None);
            if hidden {
                l.has_dm(false);
                let mut s = sub("d1", "bob", RoomType::Direct);
                s.open = false;
                l.server().workspace.apply_subscription(Change::Updated, s);
            }
            l.asks_for_bob(way).await;
            assert_eq!(l.open_now(), Some("r1"), "{what}");
            assert_eq!(l.told(), NOT_THEIRS, "{what}");
            assert!(!l.server().rooms.contains_key("d1"), "{what}");
            assert_eq!(l.created(), usize::from(!hidden), "{what}");
        }
    }
}

/// A subscription that cannot be read is an error of the load, and the toast's
/// button asks again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_load_can_be_tried_again() {
    let mut l = Live::start(RoomType::Channel).await;
    l.makes_dm("d1", json!({}), None);
    let broken = Reply::json(500, json!({"success": false}));
    l.mock.route("GET", "/api/v1/subscriptions.getOne", broken);
    l.asks_for_bob(Way::Reply).await;
    assert_eq!(l.open_now(), Some("r1"));
    assert_eq!(l.titles(), ["Reply in direct message"]);
    let (label, again) = l.app.toasts[0].action.clone().unwrap();
    assert_eq!(label, "Retry");
    l.knows_dm("d1", json!({}));
    let task = l.app.update(again);
    l.settle(task).await;
    assert_eq!(l.open_now(), Some("d1"));
    assert_eq!(l.composer("d1").0, ["m1"]);
    assert!(l.titles().is_empty(), "{:?}", l.titles());
}
