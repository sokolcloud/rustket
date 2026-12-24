//! Video calls (`MessageRow.call`, `RoomHeader.video_call`,
//! `Account.video_call_options`, `start_video_call`, `join_video_call`)
//! against the mock server with the rooms of `support/rooms.rs` and a direct
//! room with bob. The rules of asking are unit tests of
//! `account::calls::cards`; here is what they come to.
//!
//! A test that says "nothing is asked" ends with something that is.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rustket_core::cache::TimelineKey;
use rustket_ffi::{
    Connection, FfiError, MessageBody, Refusal, Room, TimelineSnapshot, VideoCallAgain,
    VideoCallCard, VideoCallLink, VideoCallOffer, VideoCallOptions, VideoCallState,
};
use serde_json::{Value, json};
use support::account::*;
use support::find::{Scripted, serve_rooms};
use support::mock_rc::{Gate, MockRc, Reply, UID};
use support::proxied;
use support::rooms::*;
use support::saved::wait_saved_rows;

/// Bounds a window in which something must not happen.
const QUIET_WINDOW: Duration = Duration::from_millis(300);

/// Alice's direct room with bob.
const DM: &str = "r-dm-bob";

const INFO: &str = "/api/v1/video-conference.info";
const CAPABILITIES: &str = "/api/v1/video-conference.capabilities";
const START: &str = "/api/v1/video-conference.start";
const JOIN: &str = "/api/v1/video-conference.join";

/// Call documents the server has, by id; any other id is refused as the
/// server refuses it.
#[derive(Default)]
struct Infos {
    docs: Mutex<HashMap<String, Value>>,
    /// Answers to give first, by id.
    queued: Mutex<HashMap<String, Vec<Reply>>>,
    /// Holds every answer until it opens.
    gate: Mutex<Option<Gate>>,
}

impl Infos {
    fn put(&self, id: &str, doc: Value) {
        self.docs.lock().unwrap().insert(id.to_owned(), doc);
    }

    fn queue(&self, id: &str, reply: Reply) {
        let mut q = self.queued.lock().unwrap();
        q.entry(id.to_owned()).or_default().insert(0, reply);
    }

    fn answer(&self, id: &str) -> Reply {
        let queued = self.queued.lock().unwrap().get_mut(id).and_then(Vec::pop);
        let reply = queued.unwrap_or_else(|| match self.docs.lock().unwrap().get(id) {
            Some(doc) => Reply::json(200, doc.clone()),
            None => failed("invalid-params"),
        });
        match &*self.gate.lock().unwrap() {
            Some(g) => reply.held(g),
            None => reply,
        }
    }
}

struct World {
    s: Setup,
    infos: Arc<Infos>,
    caps: Arc<Scripted>,
    starts: Arc<Scripted>,
    joins: Arc<Scripted>,
}

fn failed(code: &str) -> Reply {
    Reply::json(400, json!({"success": false, "error": code}))
}

/// The server's failure without a reason.
fn bare() -> Reply {
    Reply::json(400, json!({"success": false}))
}

fn provider(mic: bool, cam: bool, embedded: bool) -> Reply {
    Reply::json(
        200,
        json!({"success": true, "providerName": "jitsi",
               "capabilities": {"mic": mic, "cam": cam, "embedded": embedded, "title": true}}),
    )
}

fn started_as(id: &str) -> Reply {
    Reply::json(
        200,
        json!({"success": true, "data": {"type": "videoconference", "callId": id,
                                          "rid": MAIN, "providerName": "jitsi"}}),
    )
}

fn joins_at(url: &str) -> Reply {
    Reply::json(
        200,
        json!({"success": true, "url": url, "providerName": "jitsi"}),
    )
}

fn dm_sub() -> Value {
    let mut s = sub(DM, "d", 0, None);
    s["name"] = json!("bob");
    s["fname"] = json!("Bob");
    s
}

fn permissions(mock: &MockRc) {
    let list: Vec<Value> = [
        ("call-management", vec!["user"]),
        ("post-readonly", vec!["admin"]),
        ("view-c-room", vec!["user"]),
        ("preview-c-room", vec!["user"]),
        ("view-d-room", vec!["user"]),
    ]
    .into_iter()
    .map(|(id, roles)| json!({"_id": id, "roles": roles, "_updatedAt": iso(T0)}))
    .collect();
    mock.route(
        "GET",
        "/api/v1/permissions.listAll",
        Reply::json(200, json!({"update": list, "remove": [], "success": true})),
    );
}

/// The routes of a server with a call app, the rooms and [`DM`].
fn install(mock: &MockRc) -> (Arc<Infos>, [Arc<Scripted>; 3]) {
    let dm = room(
        DM,
        "d",
        json!({"usernames": ["alice", "bob"], "uids": [UID, BOB], "usersCount": 2}),
    );
    serve_rooms(
        mock,
        [subscriptions(), vec![dm_sub()]].concat(),
        [rooms(), vec![dm]].concat(),
    );
    permissions(mock);
    let infos = Arc::new(Infos::default());
    let i = infos.clone();
    mock.route_fn("GET", INFO, move |r| {
        i.answer(&r.query_param("callId").unwrap_or_default())
    });
    let caps = Scripted::install(mock, "GET", CAPABILITIES, provider(true, true, false));
    let starts = Scripted::install(mock, "POST", START, started_as("new-call"));
    let joins = Scripted::install(mock, "POST", JOIN, joins_at("https://meet.example/x"));
    (infos, [caps, starts, joins])
}

fn world(name: &str) -> World {
    let mut routes = None;
    let s = setup_with(name, |mock| routes = Some(install(mock)));
    s.rooms.answer_syncs(&s.mock);
    let (infos, [caps, starts, joins]) = routes.unwrap();
    World {
        s,
        infos,
        caps,
        starts,
        joins,
    }
}

/// The id of the message that announces call `id`: of its plain characters.
fn msg_of(id: &str) -> String {
    let plain = |c: &char| c.is_ascii_alphanumeric() || *c == '-';
    format!("m-{}", id.chars().filter(plain).collect::<String>())
}

static NEXT: AtomicI64 = AtomicI64::new(1);

/// A time after every message of the generated histories.
fn next_ts() -> i64 {
    T0 + 1_000_000 + NEXT.fetch_add(1, Ordering::SeqCst) * 1000
}

fn call_message(rid: &str, id: &str) -> (i64, Value) {
    let ts = next_ts();
    let mut m = message(rid, &msg_of(id), ts, (BOB, "bob"), "");
    m["t"] = json!("videoconf");
    m["blocks"] = json!([{"type": "video_conf", "blockId": id, "callId": id, "appId": "core"}]);
    (ts, m)
}

fn doc(id: &str, rid: &str, extra: Value) -> Value {
    let mut d = json!({
        "_id": id, "type": "videoconference", "rid": rid, "status": 1, "users": [],
        "createdBy": {"_id": BOB, "username": "bob", "name": "Bob"},
        "createdAt": iso(T0), "_updatedAt": iso(T0), "providerName": "jitsi",
        "url": "https://meet.example/bare", "success": true,
    });
    for (k, v) in extra.as_object().unwrap() {
        d[k] = v.clone();
    }
    d
}

fn ended() -> Value {
    json!({"status": 3, "endedAt": iso(T0)})
}

impl World {
    /// The history of `rid` gets a message about each call of `ids`.
    fn announce(&self, rid: &str, ids: &[&str]) {
        let mut h = self.s.rooms.history.lock().unwrap();
        let of_room = h.entry(rid.to_owned()).or_default();
        of_room.extend(ids.iter().map(|id| call_message(rid, id)));
    }

    /// The server has call `id` in room `rid`, announced there.
    fn call(&self, rid: &str, id: &str, extra: Value) {
        self.infos.put(id, doc(id, rid, extra));
        self.announce(rid, &[id]);
    }

    /// Opens `rid` on screen once its row of call `id` is there.
    fn opened(&self, rid: &str, id: &str) -> (Arc<Room>, Arc<RoomRec>) {
        let obs = RoomRec::new();
        let room = open(&self.s.account, rid, &obs).unwrap();
        let id = msg_of(id);
        obs.wait_timeline("the call's message", |t| {
            row(t, &id).is_some() && t.first_page_loaded
        });
        room.set_visible(true);
        (room, obs)
    }

    fn asked(&self, id: &str) -> usize {
        let to = self.s.mock.requests_to("GET", INFO);
        to.iter()
            .filter(|r| r.query_param("callId").as_deref() == Some(id))
            .count()
    }

    fn infos_sent(&self) -> usize {
        self.s.mock.requests_to("GET", INFO).len()
    }

    fn posts(&self, path: &str) -> Vec<Value> {
        let to = self.s.mock.requests_to("POST", path);
        to.iter().map(support::mock_rc::Request::json).collect()
    }

    fn asked_provider(&self) -> usize {
        self.s.mock.requests_to("GET", CAPABILITIES).len()
    }

    /// `{rid}/videoconf`: call `id` changed.
    fn changed(&self, rid: &str, id: &str) {
        self.s.mock.stream(
            "stream-notify-room",
            &format!("{rid}/videoconf"),
            json!([id]),
        );
    }

    fn apps_changed(&self) {
        self.s
            .mock
            .stream("stream-apps", "apps", json!([["app/updated", ["x"]]]));
    }

    /// Everything the server streamed before this call was handled: a
    /// message streamed now is in `obs`' room `rid`.
    fn settled(&self, rid: &str, obs: &RoomRec) {
        let ts = next_ts();
        let id = format!("settled-{ts}");
        push_message(&self.s.mock, live_message(rid, &id, ts, "x"));
        obs.wait_timeline("the marker message", |t| row(t, &id).is_some());
    }

    fn suspend(&self) {
        let rk = self.s.rk.clone();
        call("suspend", async move { rk.suspend().await }).unwrap();
    }

    fn resume(&self) {
        let from = self.s.rec.seen.lock().unwrap().states.len();
        self.s.rk.resume();
        self.s.rec.wait("online again", |st| {
            st.states[from..].iter().find(|x| online(x)).cloned()
        });
    }

    fn logout(&self) {
        let a = self.s.account.clone();
        call("logout", async move { a.logout(false).await }).unwrap();
    }

    /// The session drops and cannot come back; REST works.
    fn session_down(&self) {
        let from = self.s.rec.seen.lock().unwrap().states.len();
        self.s.mock.refuse_websocket(true);
        self.s.mock.kill();
        self.s.rec.wait("the session down", |st| {
            let mut now = st.states[from..].iter();
            now.find(|x| x.connection != Connection::Online).cloned()
        });
    }

    fn session_back(&self) {
        let from = self.s.rec.seen.lock().unwrap().states.len();
        self.s.mock.refuse_websocket(false);
        self.s.account.reconnect();
        self.s.rec.wait("the session back", |st| {
            st.states[from..].iter().find(|x| online(x)).cloned()
        });
    }

    fn options(&self, rid: &str) -> Result<VideoCallOptions, FfiError> {
        let (a, rid) = (self.s.account.clone(), rid.to_owned());
        call("video_call_options", async move {
            a.video_call_options(rid).await
        })
    }

    fn options_begun(
        &self,
        rid: &str,
    ) -> std::thread::JoinHandle<Result<VideoCallOptions, FfiError>> {
        let (a, rid) = (self.s.account.clone(), rid.to_owned());
        begun(async move { a.video_call_options(rid).await })
    }

    fn start(&self, rid: &str) -> Result<String, FfiError> {
        let (a, rid) = (self.s.account.clone(), rid.to_owned());
        call(
            "start_video_call",
            async move { a.start_video_call(rid).await },
        )
    }

    fn start_begun(&self, rid: &str) -> std::thread::JoinHandle<Result<String, FfiError>> {
        let (a, rid) = (self.s.account.clone(), rid.to_owned());
        begun(async move { a.start_video_call(rid).await })
    }

    fn join(&self, id: &str) -> Result<VideoCallLink, FfiError> {
        let (a, id) = (self.s.account.clone(), id.to_owned());
        call("join_video_call", async move {
            a.join_video_call(id, true, false).await
        })
    }

    fn join_begun(&self, id: &str) -> std::thread::JoinHandle<Result<VideoCallLink, FfiError>> {
        let (a, id) = (self.s.account.clone(), id.to_owned());
        begun(async move { a.join_video_call(id, true, false).await })
    }
}

fn card(t: &TimelineSnapshot, id: &str) -> VideoCallCard {
    let r = row(t, &msg_of(id)).expect("the call's row");
    r.call.clone().expect("a card")
}

fn state(t: &TimelineSnapshot, id: &str) -> VideoCallState {
    card(t, id).state
}

fn report(room: &Arc<Room>, id: &str) {
    shown(room, msg_of(id));
}

fn wait_card(obs: &RoomRec, id: &str, want: VideoCallState) -> VideoCallCard {
    let t = obs.wait_timeline(&format!("{id}: {want:?}"), |t| {
        row(t, &msg_of(id)).is_some() && state(t, id) == want
    });
    card(&t, id)
}

fn over(not_answered: bool) -> VideoCallState {
    VideoCallState::Ended { not_answered }
}

fn refused<T>(refusal: Refusal) -> Result<T, FfiError> {
    Err(FfiError::Refused { refusal })
}

fn invalid<T>(r: &Result<T, FfiError>) -> bool {
    matches!(r, Err(FfiError::InvalidArgument { .. }))
}

// --- the cards ----------------------------------------------------------------

/// A row reported on screen asks for its call once and shows what the
/// server says; one that is not reported asks nothing. The system line
/// stays, and the row's revision follows the card.
#[test]
fn a_reported_row_shows_its_call() {
    if proxied() {
        return;
    }
    let w = world("calls-states");
    let users = json!([
        {"_id": "u1", "username": "ann", "name": "Ann", "joined": true},
        {"_id": "u2", "username": "carl", "joined": true},
        {"_id": "u3", "username": "dora", "name": "Dora", "joined": false},
        {"_id": "u4", "username": "eve", "name": "Eve", "joined": true},
        {"_id": "u5", "username": "fay", "name": "Fay", "joined": true},
    ]);
    let expired = json!({"status": 2, "endedAt": iso(T0)});
    w.call(QUIET, "on", json!({"users": users}));
    w.call(QUIET, "over", ended());
    let mut with_people = expired.clone();
    with_people["users"] = users.clone();
    w.call(QUIET, "expired-people", with_people);
    w.call(QUIET, "expired", expired);
    // Known to the server under no id, and never reported.
    w.announce(QUIET, &["gone", "unseen"]);
    let (room, obs) = w.opened(QUIET, "unseen");
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(w.infos_sent(), 0, "asked before a row was reported");
    let before = room.snapshot();
    let shown = row(&before, "m-on").unwrap();
    assert_eq!(card(&before, "on").state, VideoCallState::Loading);
    assert!(!card(&before, "on").can_join);
    assert!(
        matches!(&shown.body, MessageBody::System { text } if text.key == "room_render.sys.videoconf"),
        "{:?}",
        shown.body
    );
    for id in ["on", "over", "expired-people", "expired", "gone"] {
        report(&room, id);
        report(&room, id);
    }
    let on = wait_card(&obs, "on", VideoCallState::Ongoing);
    assert!(on.can_join);
    assert_eq!((on.call_id.as_str(), on.again), ("on", None));
    let names: Vec<&str> = on.faces.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(
        (names.as_slice(), on.joined),
        (&["Ann", "carl", "Eve"][..], 4)
    );
    let url = on.faces[0].avatar_url.as_deref().unwrap();
    assert_eq!(url, format!("{}/avatar/ann?size=128", w.s.mock.url()));
    let done = wait_card(&obs, "over", over(false));
    assert!(!done.can_join && done.again.is_none() && done.faces.is_empty());
    // An ordinary call that expired was not "not answered".
    let people = wait_card(&obs, "expired-people", over(false));
    assert_eq!((people.faces.len(), people.joined), (3, 4));
    let nobody = wait_card(&obs, "expired", over(false));
    assert_eq!((nobody.faces.len(), nobody.joined), (0, 0));
    wait_card(&obs, "gone", VideoCallState::Unavailable);
    let after = room.snapshot();
    assert_ne!(row(&after, "m-on").unwrap().revision, shown.revision);
    assert_eq!(row(&after, "m-on").unwrap().body, shown.body);
    std::thread::sleep(QUIET_WINDOW);
    for id in ["on", "over", "expired-people", "expired", "gone"] {
        assert_eq!(w.asked(id), 1, "{id}");
    }
    assert_eq!(w.asked("unseen"), 0);
    assert_eq!(state(&room.snapshot(), "unseen"), VideoCallState::Loading);
    report(&room, "unseen");
    wait_card(&obs, "unseen", VideoCallState::Unavailable);
}

/// A report of a hidden handle asks nothing.
#[test]
fn a_hidden_handle_asks_nothing() {
    if proxied() {
        return;
    }
    let w = world("calls-hidden");
    w.call(QUIET, "c1", json!({}));
    let (room, obs) = w.opened(QUIET, "c1");
    room.set_visible(false);
    report(&room, "c1");
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(w.infos_sent(), 0);
    room.set_visible(true);
    report(&room, "c1");
    wait_card(&obs, "c1", VideoCallState::Ongoing);
    assert_eq!(w.infos_sent(), 1);
}

/// A saved row (the first page not in yet) has a card and asks nothing.
#[test]
fn a_saved_row_asks_nothing() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let rooms = RoomsMock::install(&mock);
    let (infos, _routes) = install(&mock);
    infos.put("c1", doc("c1", QUIET, json!({})));
    let mut h = rooms.history.lock().unwrap();
    h.get_mut(QUIET).unwrap().push(call_message(QUIET, "c1"));
    drop(h);
    let store = Arc::new(HostStore::default());
    let (rk, account, dirs) = account_with_store(&mock, "calls-saved", &store);
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    let sid = account.server_id();
    wait_until("the stored token", || {
        store.entries().contains_key(&token_entry(&sid))
    });
    let obs = RoomRec::new();
    let room = open(&account, QUIET, &obs).unwrap();
    obs.wait_timeline("the first page", |t| row(t, "m-c1").is_some());
    // A suspension waits only a moment for a cache that is still being opened
    // or written.
    wait_saved_rows(&dirs, &sid, &TimelineKey::room(QUIET), "m-c1");
    let r = rk.clone();
    call("suspend", async move { r.suspend().await }).unwrap();
    drop((room, obs, rk, account));

    let gate = Gate::new();
    *rooms.history_gate.lock().unwrap() = Some(gate.clone());
    // Saved rows are read only while there is no session.
    mock.refuse_websocket(true);
    let rk = start_with_store(&dirs, &store);
    let account = rk.account(sid).unwrap();
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    rec.wait_list("the rooms", |l| !l.sections.is_empty());
    let obs = RoomRec::new();
    let room = open(&account, QUIET, &obs).unwrap();
    room.set_visible(true);
    let saved = obs.wait_timeline("the saved rows", |t| t.saved_rows);
    assert_eq!(state(&saved, "c1"), VideoCallState::Loading);
    report(&room, "c1");
    gate.open();
    obs.wait_timeline("the first page", |t| t.first_page_loaded && !t.saved_rows);
    // A report that counted would be asked for now.
    mock.refuse_websocket(false);
    account.reconnect();
    rec.wait_state("online", online);
    std::thread::sleep(QUIET_WINDOW);
    assert!(mock.requests_to("GET", INFO).is_empty());
    report(&room, "c1");
    wait_card(&obs, "c1", VideoCallState::Ongoing);
}

/// A thread's parent can be a call's message: reported on the thread's
/// handle it asks, and its row there shows the card.
#[test]
fn a_threads_parent_can_be_a_call() {
    if proxied() {
        return;
    }
    let w = world("calls-thread");
    let _t = ThreadRoutes::install(&w.s.mock, &w.s.rooms);
    let (ts, mut parent) = call_message(QUIET, "c1");
    parent["tcount"] = json!(1);
    parent["replies"] = json!([BOB]);
    parent["tlm"] = json!(iso(ts + 1));
    let mut answer = message(QUIET, "reply", ts + 1, (BOB, "bob"), "coming");
    answer["tmid"] = json!("m-c1");
    let mut h = w.s.rooms.history.lock().unwrap();
    let of_room = h.get_mut(QUIET).unwrap();
    of_room.push((ts, parent));
    of_room.push((ts + 1, answer));
    drop(h);
    w.infos.put("c1", doc("c1", QUIET, json!({})));
    let obs = RoomRec::new();
    let thread = open_thread(&w.s.account, QUIET, "m-c1", &obs).unwrap();
    let parent_of = |t: &TimelineSnapshot| t.thread.as_ref().and_then(|i| i.parent.clone());
    let t = obs.wait_timeline("the thread", |t| {
        parent_of(t).is_some() && row(t, "reply").is_some()
    });
    assert_eq!(t.header.video_call, None, "no call from a thread");
    thread.set_visible(true);
    shown(&thread, "reply");
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(w.infos_sent(), 0);
    report(&thread, "c1");
    obs.wait_timeline("the parent's card", |t| {
        parent_of(t).is_some_and(|p| {
            p.call
                .is_some_and(|c| c.state == VideoCallState::Ongoing && c.can_join)
        })
    });
}

/// Twenty calls on screen: twelve requests in the first window, the rest
/// by themselves when it is over.
#[test]
fn many_calls_share_the_budget() {
    if proxied() {
        return;
    }
    let w = world("calls-budget");
    let ids: Vec<String> = (0..20).map(|i| format!("c{i}")).collect();
    for id in &ids {
        w.call(QUIET, id, json!({}));
    }
    let (room, _obs) = w.opened(QUIET, "c19");
    for id in &ids {
        report(&room, id);
    }
    wait_until("all twenty", || w.infos_sent() == 20);
    let sent = w.s.mock.requests_to("GET", INFO);
    let after = sent[12].at.duration_since(sent[0].at);
    // 3 s apart as sent; the mock's own delays shift what it sees.
    assert!(after >= Duration::from_millis(1500), "{after:?}");
    wait_until("every card", || {
        let t = room.snapshot();
        ids.iter()
            .all(|id| state(&t, id) == VideoCallState::Ongoing)
    });
    assert_eq!(w.infos_sent(), 20);
}

/// A passing failure leaves the card loading and is repeated by itself.
#[test]
fn a_passing_failure_is_repeated() {
    if proxied() {
        return;
    }
    let w = world("calls-retry");
    w.infos
        .queue("c1", Reply::json(502, json!({"success": false})));
    w.call(QUIET, "c1", json!({}));
    let (room, obs) = w.opened(QUIET, "c1");
    report(&room, "c1");
    wait_until("the first request", || w.asked("c1") == 1);
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(state(&room.snapshot(), "c1"), VideoCallState::Loading);
    wait_card(&obs, "c1", VideoCallState::Ongoing);
    let sent = w.s.mock.requests_to("GET", INFO);
    assert_eq!(sent.len(), 2);
    assert!(sent[1].at.duration_since(sent[0].at) >= Duration::from_secs(4));
}

/// The room's event asks again about a call that goes on, never about one
/// that ended.
#[test]
fn an_event_asks_again() {
    if proxied() {
        return;
    }
    let w = world("calls-event");
    w.call(QUIET, "c1", json!({}));
    w.call(QUIET, "c2", json!({}));
    let (room, obs) = w.opened(QUIET, "c2");
    report(&room, "c1");
    wait_card(&obs, "c1", VideoCallState::Ongoing);
    w.infos.put("c1", doc("c1", QUIET, ended()));
    for _ in 0..20 {
        w.changed(QUIET, "c1");
    }
    assert!(!wait_card(&obs, "c1", over(false)).can_join);
    let asked = w.asked("c1");
    assert!((2..=3).contains(&asked), "{asked}");
    w.changed(QUIET, "c1");
    w.settled(QUIET, &obs);
    report(&room, "c1");
    report(&room, "c2");
    wait_card(&obs, "c2", VideoCallState::Ongoing);
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(w.asked("c1"), asked, "an ended call was asked again");
}

/// A failure inside the server comes as a 400 with a text: it says nothing
/// about the call, whose card stays and which the next event asks about.
#[test]
fn a_passing_refusal_leaves_the_card() {
    if proxied() {
        return;
    }
    let w = world("calls-passing-400");
    w.call(QUIET, "c1", json!({}));
    let (room, obs) = w.opened(QUIET, "c1");
    report(&room, "c1");
    wait_card(&obs, "c1", VideoCallState::Ongoing);
    w.infos.queue("c1", failed("the database is busy"));
    w.changed(QUIET, "c1");
    wait_until("the failed question", || w.asked("c1") == 2);
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(state(&room.snapshot(), "c1"), VideoCallState::Ongoing);
    w.infos.put("c1", doc("c1", QUIET, ended()));
    w.changed(QUIET, "c1");
    wait_card(&obs, "c1", over(false));
}

/// A call that ended while its room was closed: no event told, so the row's
/// next report asks, however fresh the answer is.
#[test]
fn a_room_opened_again_asks_again() {
    if proxied() {
        return;
    }
    let w = world("calls-reopened");
    w.call(QUIET, "c1", json!({}));
    let (room, obs) = w.opened(QUIET, "c1");
    report(&room, "c1");
    wait_card(&obs, "c1", VideoCallState::Ongoing);
    room.detach();
    w.infos.put("c1", doc("c1", QUIET, ended()));
    let (room, obs) = w.opened(QUIET, "c1");
    assert_eq!(state(&room.snapshot(), "c1"), VideoCallState::Ongoing);
    report(&room, "c1");
    wait_card(&obs, "c1", over(false));
    assert_eq!(w.asked("c1"), 2);
}

/// A question answered after its room was closed (here a join's check, whose
/// end is seen): the call can end with no event, so the answer does not count
/// as fresh at the next look.
#[test]
fn an_answer_for_a_closed_room_is_asked_again() {
    if proxied() {
        return;
    }
    let w = world("calls-answered-closed");
    w.call(QUIET, "c1", json!({}));
    let (room, obs) = w.opened(QUIET, "c1");
    report(&room, "c1");
    wait_card(&obs, "c1", VideoCallState::Ongoing);
    room.detach();
    w.joins.push(bare());
    assert_eq!(w.join("c1"), refused(Refusal::Other));
    assert_eq!(w.asked("c1"), 2);
    w.infos.put("c1", doc("c1", QUIET, ended()));
    let (room, obs) = w.opened(QUIET, "c1");
    report(&room, "c1");
    wait_card(&obs, "c1", over(false));
    assert_eq!(w.asked("c1"), 3);
}

/// Without a session nothing is asked and the row stays `Loading`; once it
/// is back the row is asked for, and so is a running call whose end was
/// missed.
#[test]
fn a_reconnect_asks_for_the_running_calls() {
    if proxied() {
        return;
    }
    let w = world("calls-reconnect");
    for id in ["run", "done", "late"] {
        w.call(QUIET, id, json!({}));
    }
    w.infos.put("done", doc("done", QUIET, ended()));
    let (room, obs) = w.opened(QUIET, "late");
    report(&room, "run");
    report(&room, "done");
    wait_card(&obs, "run", VideoCallState::Ongoing);
    wait_card(&obs, "done", over(false));
    w.session_down();
    w.infos.put("run", doc("run", QUIET, ended()));
    report(&room, "late");
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(w.asked("late"), 0, "asked without a session");
    assert_eq!(state(&room.snapshot(), "late"), VideoCallState::Loading);
    w.session_back();
    wait_card(&obs, "late", VideoCallState::Ongoing);
    wait_card(&obs, "run", over(false));
    assert_eq!(w.asked("done"), 1);
}

/// A call that ended while the app was suspended shows so after the resume;
/// while suspended nothing is asked, and what waited then goes out.
#[test]
fn a_resume_asks_for_the_running_calls() {
    if proxied() {
        return;
    }
    let w = world("calls-resume");
    for id in ["run", "held", "late"] {
        w.call(QUIET, id, json!({}));
    }
    let (room, obs) = w.opened(QUIET, "late");
    report(&room, "run");
    wait_card(&obs, "run", VideoCallState::Ongoing);
    // A request that the suspension overtakes.
    let gate = Gate::new();
    *w.infos.gate.lock().unwrap() = Some(gate.clone());
    report(&room, "held");
    wait_until("the held request", || w.asked("held") == 1);
    w.suspend();
    *w.infos.gate.lock().unwrap() = None;
    w.infos.put("run", doc("run", QUIET, ended()));
    report(&room, "late");
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(w.infos_sent(), 2, "asked while suspended");
    w.resume();
    wait_card(&obs, "run", over(false));
    wait_card(&obs, "late", VideoCallState::Ongoing);
    wait_card(&obs, "held", VideoCallState::Ongoing);
    gate.open();
}

/// Anyone can post a message that names a call: one of another room is not
/// shown, nor what an answer says about another call, and a message that
/// names none in the right place has no card.
#[test]
fn a_forged_message_shows_no_call() {
    if proxied() {
        return;
    }
    let w = world("calls-forged");
    w.infos.put("elsewhere", doc("elsewhere", OTHER, json!({})));
    w.infos.put("mixed-up", doc("other", QUIET, ended()));
    let announced = ["elsewhere", "mixed-up", "long", "behind", "plain", "last"];
    w.announce(QUIET, &announced);
    w.infos.put("last", doc("last", QUIET, json!({})));
    let block = |id: &str| json!({"type": "video_conf", "callId": id});
    let mut h = w.s.rooms.history.lock().unwrap();
    for (_, m) in h.get_mut(QUIET).unwrap() {
        if m["_id"] == "m-long" {
            m["blocks"] = json!([block(&"x".repeat(65))]);
        } else if m["_id"] == "m-behind" {
            let mut blocks = vec![json!({"type": "section"}); 16];
            blocks.push(block("behind"));
            m["blocks"] = json!(blocks);
        } else if m["_id"] == "m-plain" {
            m.as_object_mut().unwrap().remove("t");
            m["msg"] = json!("hello");
        }
    }
    drop(h);
    let (room, obs) = w.opened(QUIET, "last");
    let t = room.snapshot();
    for id in ["long", "behind", "plain"] {
        assert_eq!(row(&t, &msg_of(id)).unwrap().call, None, "{id}");
        report(&room, id);
    }
    report(&room, "elsewhere");
    let foreign = wait_card(&obs, "elsewhere", VideoCallState::Unavailable);
    assert!(!foreign.can_join && foreign.faces.is_empty());
    report(&room, "mixed-up");
    wait_card(&obs, "mixed-up", VideoCallState::Unavailable);
    report(&room, "last");
    wait_card(&obs, "last", VideoCallState::Ongoing);
    assert_eq!(w.infos_sent(), 3);
}

/// A direct room: somebody else's ringing call can be joined, the user's
/// own cannot; an ended one offers to call again or back, but not while the
/// room is blocked.
#[test]
fn direct_calls_join_and_call_again() {
    if proxied() {
        return;
    }
    let w = world("calls-direct");
    let me = json!({"_id": UID, "username": "alice", "name": "Alice"});
    let direct = |extra: Value, mine: bool| {
        let mut d = json!({"type": "direct", "status": 0});
        if mine {
            d["createdBy"] = me.clone();
        }
        for (k, v) in extra.as_object().unwrap() {
            d[k] = v.clone();
        }
        d
    };
    let expired = json!({"status": 2, "endedAt": iso(T0)});
    let declined = json!({"status": 4, "endedAt": iso(T0)});
    let people = json!([{"_id": BOB, "username": "bob", "joined": true}]);
    let talked = json!({"status": 3, "endedAt": iso(T0), "users": people});
    w.call(DM, "theirs", direct(json!({}), false));
    w.call(DM, "mine", direct(json!({}), true));
    w.call(DM, "missed", direct(expired, false));
    w.call(DM, "declined", direct(declined, true));
    w.call(DM, "talked", direct(talked, true));
    let (room, obs) = w.opened(DM, "talked");
    for id in ["theirs", "mine", "missed", "declined", "talked"] {
        report(&room, id);
    }
    assert!(wait_card(&obs, "theirs", VideoCallState::Calling).can_join);
    let mine = wait_card(&obs, "mine", VideoCallState::Calling);
    assert!(!mine.can_join && mine.again.is_none());
    assert_eq!(
        wait_card(&obs, "missed", over(true)).again,
        Some(VideoCallAgain::Back)
    );
    assert_eq!(
        wait_card(&obs, "declined", over(true)).again,
        Some(VideoCallAgain::Again)
    );
    let talked = wait_card(&obs, "talked", over(false));
    assert_eq!(talked.again, Some(VideoCallAgain::Again));
    assert_eq!((talked.faces.len(), talked.joined), (0, 0));
    blocks(&w, "blocked");
    let t = obs.wait_timeline("the room blocked", |t| {
        t.header.video_call == Some(VideoCallOffer::Unavailable)
    });
    for id in ["missed", "declined", "talked"] {
        assert_eq!(card(&t, id).again, None, "{id}");
    }
}

/// The subscription of [`DM`] comes with only `flag` of the two block marks.
fn blocks(w: &World, flag: &str) {
    let mut doc = dm_sub();
    doc["ts"] = json!({"$date": T0 - 1_000_000});
    doc["_updatedAt"] = json!({"$date": next_ts()});
    doc["blocker"] = json!(flag == "blocker");
    doc["blocked"] = json!(flag == "blocked");
    w.s.mock.stream(
        "stream-notify-user",
        &format!("{UID}/subscriptions-changed"),
        json!(["updated", doc]),
    );
}

/// A call of a thousand people with long names leaves three bounded names
/// in the row.
#[test]
fn a_crowd_leaves_three_names() {
    if proxied() {
        return;
    }
    let w = world("calls-crowd");
    let users: Vec<Value> = (0..1000)
        .map(|i| {
            let name = "n".repeat(if i < 10 { 1024 } else { 1 });
            json!({"_id": format!("u{i}"), "username": format!("u{i}"),
                   "name": name, "joined": true})
        })
        .collect();
    w.call(QUIET, "c1", json!({"users": users}));
    let (room, obs) = w.opened(QUIET, "c1");
    report(&room, "c1");
    let c = wait_card(&obs, "c1", VideoCallState::Ongoing);
    assert_eq!((c.faces.len(), c.joined), (3, 1000));
    for f in &c.faces {
        let shown = f.name.chars().count();
        assert!((100..=300).contains(&shown), "{shown}");
        assert!(f.avatar_url.is_some());
    }
}

// --- the header ---------------------------------------------------------------

fn offer(room: &Arc<Room>) -> Option<VideoCallOffer> {
    room.snapshot().header.video_call
}

fn setting(mock: &MockRc, id: &str, value: Value) {
    mock.stream(
        "stream-notify-all",
        "public-settings-changed",
        json!(["updated", {"_id": id, "value": value}]),
    );
}

/// The header follows the settings, the permissions, the room's state and
/// both sides of a block, each by its own event; a start where it is not
/// `Available` sends nothing.
#[test]
fn the_header_offers_a_call() {
    if proxied() {
        return;
    }
    let w = world("calls-offer");
    let mock = &w.s.mock;
    let (main, dm, ro) = (RoomRec::new(), RoomRec::new(), RoomRec::new());
    let room = open(&w.s.account, MAIN, &main).unwrap();
    let direct = open(&w.s.account, DM, &dm).unwrap();
    let read_only = open(&w.s.account, RO, &ro).unwrap();
    let available = Some(VideoCallOffer::Available);
    let unavailable = Some(VideoCallOffer::Unavailable);
    assert_eq!((offer(&room), offer(&direct)), (available, available));
    assert_eq!(offer(&read_only), unavailable);
    assert_eq!(w.start(RO), refused(Refusal::NotAllowed));
    assert_eq!(w.options(RO), refused(Refusal::NotAllowed));
    assert_eq!(w.options("no-such-room"), refused(Refusal::NotAllowed));

    let wait = |obs: &RoomRec, what: &str, want: Option<VideoCallOffer>| {
        obs.wait_timeline(what, |t| t.header.video_call == want);
    };
    setting(mock, "VideoConf_Enable_Channels", json!(false));
    wait(&main, "channel calls off", None);
    assert_eq!(offer(&direct), available);
    assert_eq!(w.start(MAIN), refused(Refusal::NotAllowed));
    setting(mock, "VideoConf_Enable_Channels", json!(true));
    wait(&main, "channel calls on", available);

    support::find::permission_changed(mock, "call-management", &["admin"]);
    wait(&main, "no permission", None);
    support::find::permission_changed(mock, "call-management", &["user"]);
    wait(&main, "the permission", available);

    let room_now = |extra: Value| {
        let mut extra = extra;
        extra["_updatedAt"] = json!({"$date": next_ts()});
        mock.stream(
            "stream-notify-user",
            &format!("{UID}/rooms-changed"),
            json!(["updated", room_event(MAIN, extra)]),
        );
    };
    for (state, want) in [
        (json!({"federated": true}), unavailable),
        (json!({"ro": true}), unavailable),
        (json!({"archived": true}), unavailable),
        (json!({"muted": ["alice"]}), None),
        (json!({}), available),
    ] {
        room_now(state.clone());
        wait(&main, &format!("{state}"), want);
        room_now(json!({}));
        wait(&main, "an ordinary room", available);
    }
    for flag in ["blocker", "blocked"] {
        blocks(&w, flag);
        wait(&dm, flag, unavailable);
        assert_eq!(w.start(DM), refused(Refusal::NotAllowed));
        blocks(&w, "");
        wait(&dm, "no block", available);
    }
    assert!(w.posts(START).is_empty());
    assert_eq!(w.asked_provider(), 0);
    assert_eq!(w.start(DM), Ok("new-call".into()));
}

/// A room the user has not joined offers a call too, as the server lets
/// everybody who may read it start one.
#[test]
fn a_preview_offers_a_call() {
    if proxied() {
        return;
    }
    use support::find::{PUBLIC, install_writes, open_target};
    let w = world("calls-preview");
    let _writes = install_writes(&w.s.mock);
    w.s.rec.wait_list("the first load", |l| l.loaded);
    let target = rustket_ffi::RoomTarget::Room { rid: PUBLIC.into() };
    let room = open_target(&w.s.account, target, &RoomRec::new()).unwrap();
    let header = room.snapshot().header;
    assert_eq!(header.send, rustket_ffi::SendAvailability::NotJoined);
    assert_eq!(header.video_call, Some(VideoCallOffer::Available));
    assert_eq!(w.start(PUBLIC), Ok("new-call".into()));
}

// --- the provider ---------------------------------------------------------------

/// The provider's switches, asked once and kept; two callers share one
/// request; a change of the server's apps forgets them, also an answer on
/// its way then (which its callers still get).
#[test]
fn options_are_asked_once() {
    if proxied() {
        return;
    }
    let w = world("calls-options");
    let obs = RoomRec::new();
    let _room = open(&w.s.account, MAIN, &obs).unwrap();
    let gate = Gate::new();
    w.caps.push(provider(true, false, true).held(&gate));
    let (one, two) = (w.options_begun(MAIN), w.options_begun(DM));
    wait_until("the request", || w.asked_provider() == 1);
    gate.open();
    let want = Ok(VideoCallOptions {
        mic: true,
        cam: false,
        embedded: true,
    });
    assert_eq!(
        (join_within(one), join_within(two)),
        (want.clone(), want.clone())
    );
    assert_eq!(w.options(MAIN), want);
    assert_eq!(w.asked_provider(), 1, "not kept");

    w.apps_changed();
    w.settled(MAIN, &obs);
    let gate = Gate::new();
    w.caps.push(provider(false, false, false).held(&gate));
    let old = w.options_begun(MAIN);
    wait_until("asked again", || w.asked_provider() == 2);
    w.apps_changed();
    w.settled(MAIN, &obs);
    gate.open();
    let off = VideoCallOptions {
        mic: false,
        cam: false,
        embedded: false,
    };
    assert_eq!(join_within(old), Ok(off));
    // The default answer, not the one from before the change.
    assert_eq!(w.options(MAIN).map(|o| (o.mic, o.cam)), Ok((true, true)));
    assert_eq!(w.asked_provider(), 3);
}

/// Each reason a server has no usable provider: asked again at every call,
/// since nothing tells when it is cured; a start sends nothing.
#[test]
fn options_without_a_provider() {
    if proxied() {
        return;
    }
    let w = world("calls-no-provider");
    let mut asked = 0;
    for (code, refusal) in [
        ("no-videoconf-provider-app", Refusal::CallsNoProvider),
        ("no-active-video-conf-provider", Refusal::CallsNotEnabled),
        (
            "video-conf-provider-not-configured",
            Refusal::CallsNotEnabled,
        ),
        ("video-conf-provider-unavailable", Refusal::CallsNotEnabled),
    ] {
        for _ in 0..3 {
            w.caps.push(failed(code));
        }
        assert_eq!(w.options(MAIN), refused(refusal), "{code}");
        assert_eq!(w.options(MAIN), refused(refusal), "{code}");
        assert_eq!(w.start(MAIN), refused(refusal), "{code}");
        asked += 3;
        assert_eq!(w.asked_provider(), asked, "{code}");
    }
    // Neither are passing answers kept.
    w.caps.push(failed("apps-engine-not-loaded"));
    assert_eq!(w.options(MAIN), refused(Refusal::CallsNotEnabled));
    w.caps.push(Reply::raw(404, "text/plain", "Not Found"));
    assert!(matches!(w.options(MAIN), Err(FfiError::Unsupported { .. })));
    w.caps.push(Reply::cut());
    assert!(matches!(w.options(MAIN), Err(FfiError::Network { .. })));
    // Cured with no event between.
    w.caps.push(failed("no-active-video-conf-provider"));
    assert_eq!(w.options(MAIN), refused(Refusal::CallsNotEnabled));
    assert!(w.options(MAIN).is_ok());
    assert_eq!(w.asked_provider(), asked + 5);
    assert!(w.posts(START).is_empty());
}

/// The server's apps may have changed while the app was suspended: a start
/// after the resume asks for the provider again.
#[test]
fn a_resume_forgets_the_provider() {
    if proxied() {
        return;
    }
    let w = world("calls-options-resume");
    let obs = RoomRec::new();
    let _room = open(&w.s.account, MAIN, &obs).unwrap();
    assert!(w.options(MAIN).is_ok());
    w.suspend();
    w.caps.push(failed("no-videoconf-provider-app"));
    w.resume();
    w.settled(MAIN, &obs);
    assert_eq!(w.start(MAIN), refused(Refusal::CallsNoProvider));
    assert_eq!(w.asked_provider(), 2);
    assert!(w.posts(START).is_empty());
}

/// Nor does an answer kept from before the connection was lost.
#[test]
fn a_reconnect_forgets_the_provider() {
    if proxied() {
        return;
    }
    let w = world("calls-options-reconnect");
    w.call(QUIET, "c1", json!({}));
    let (room, obs) = w.opened(QUIET, "c1");
    report(&room, "c1");
    wait_card(&obs, "c1", VideoCallState::Ongoing);
    assert!(w.options(MAIN).is_ok());
    w.session_down();
    w.caps.push(failed("no-videoconf-provider-app"));
    w.session_back();
    // The reconnect was handled: the running call is asked for again.
    wait_until("the call asked for again", || w.asked("c1") == 2);
    assert_eq!(w.start(MAIN), refused(Refusal::CallsNoProvider));
    assert_eq!(w.asked_provider(), 2);
    assert!(w.posts(START).is_empty());
}

// --- starting -----------------------------------------------------------------

/// A start asks for the provider first, then sends one request that rings
/// nobody and names no title.
#[test]
fn a_start_asks_for_the_provider_first() {
    if proxied() {
        return;
    }
    let w = world("calls-start");
    w.caps.push(failed("no-videoconf-provider-app"));
    assert_eq!(w.start(MAIN), refused(Refusal::CallsNoProvider));
    // The proof that the server shows no message about it in the room.
    std::thread::sleep(QUIET_WINDOW);
    assert!(w.posts(START).is_empty());
    let w = world("calls-start-2");
    assert_eq!(w.start(MAIN), Ok("new-call".into()));
    assert_eq!(w.start(DM), Ok("new-call".into()));
    assert_eq!(w.asked_provider(), 1);
    assert_eq!(
        w.posts(START),
        [
            json!({"roomId": MAIN, "allowRinging": false}),
            json!({"roomId": DM, "allowRinging": false}),
        ]
    );
}

/// What a start can fail with: the server's refusals by their code (a
/// provider's forgets what was kept), a lost answer without a repetition.
#[test]
fn failed_starts() {
    if proxied() {
        return;
    }
    let w = world("calls-start-failed");
    assert!(w.options(MAIN).is_ok());
    let forbidden = json!({"success": false, "error": "error-not-allowed"});
    w.starts.push(Reply::json(403, forbidden));
    assert_eq!(w.start(MAIN), refused(Refusal::NotAllowed));
    assert_eq!(w.asked_provider(), 1);
    w.starts.push(failed("video-conf-provider-unavailable"));
    assert_eq!(w.start(MAIN), refused(Refusal::CallsNotEnabled));
    w.starts.push(Reply::cut());
    assert!(matches!(w.start(MAIN), Err(FfiError::Network { .. })));
    assert_eq!(w.asked_provider(), 2, "the provider asked again");
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(w.posts(START).len(), 3, "nothing is sent twice");
    w.starts.push(started_as(&"x".repeat(65)));
    assert!(matches!(w.start(MAIN), Err(FfiError::Internal { .. })));
    w.starts.push(Reply::json(502, json!({"success": false})));
    assert!(matches!(w.start(MAIN), Err(FfiError::Server { .. })));
}

/// One start of a room at a time, from the call on; another room's goes
/// out. A caller that leaves does not stop its start.
#[test]
fn one_start_at_a_time() {
    if proxied() {
        return;
    }
    let w = world("calls-start-twice");
    let gate = Gate::new();
    w.caps.push(provider(true, true, false).held(&gate));
    let first = w.start_begun(MAIN);
    // Before anything was sent, and after.
    assert!(invalid(&w.start(MAIN)));
    let sent = Gate::new();
    w.starts.push(started_as("one").held(&sent));
    gate.open();
    wait_until("the start", || w.posts(START).len() == 1);
    assert!(invalid(&w.start(MAIN)));
    assert_eq!(w.start(DM), Ok("new-call".into()));
    sent.open();
    assert_eq!(join_within(first), Ok("one".into()));
    assert_eq!(w.posts(START).len(), 2);

    let held = Gate::new();
    w.starts.push(started_as("left").held(&held));
    let a = w.s.account.clone();
    poll_once_and_drop_or_finish(async move { a.start_video_call(MAIN.into()).await });
    wait_until("the left start", || w.posts(START).len() == 3);
    assert!(invalid(&w.start(MAIN)), "it still runs");
    held.open();
    wait_until("the room free again", || w.start(MAIN).is_ok());
    assert_eq!(w.posts(START).len(), 4);
}

/// Whatever ends the wait for the provider ends the start with nothing
/// sent, also once the answer comes.
#[test]
fn a_waiting_start_sends_nothing_later() {
    if proxied() {
        return;
    }
    let w = world("calls-start-waiting");
    let gate = Gate::new();
    w.caps.push(provider(true, true, false).held(&gate));
    let (start, options) = (w.start_begun(MAIN), w.options_begun(MAIN));
    wait_until("the request", || w.asked_provider() == 1);
    w.suspend();
    assert_eq!(join_within(start), Err(FfiError::NotConnected));
    assert_eq!(join_within(options), Err(FfiError::NotConnected));
    assert_eq!(w.start(MAIN), Err(FfiError::NotConnected));
    assert_eq!(w.options(MAIN), Err(FfiError::NotConnected));
    gate.open();
    std::thread::sleep(QUIET_WINDOW);
    w.resume();
    assert!(w.posts(START).is_empty(), "sent after the suspension");

    let w = world("calls-start-signed-out");
    let gate = Gate::new();
    w.caps.push(provider(true, true, false).held(&gate));
    let (start, options) = (w.start_begun(MAIN), w.options_begun(MAIN));
    wait_until("the request", || w.asked_provider() == 1);
    w.logout();
    assert_eq!(join_within(start), Err(FfiError::NotSignedIn));
    assert_eq!(join_within(options), Err(FfiError::NotSignedIn));
    assert_eq!(w.start(MAIN), Err(FfiError::NotSignedIn));
    gate.open();
    std::thread::sleep(QUIET_WINDOW);
    sign_in(&w.s.account, &w.s.rec);
    assert!(w.posts(START).is_empty(), "sent after the sign-out");
    assert_eq!(w.start(MAIN), Ok("new-call".into()));

    // The room took the call away meanwhile.
    let w = world("calls-start-refused");
    let obs = RoomRec::new();
    let _room = open(&w.s.account, MAIN, &obs).unwrap();
    let gate = Gate::new();
    w.caps.push(provider(true, true, false).held(&gate));
    let start = w.start_begun(MAIN);
    wait_until("the request", || w.asked_provider() == 1);
    setting(&w.s.mock, "VideoConf_Enable_Channels", json!(false));
    obs.wait_timeline("no calls", |t| t.header.video_call.is_none());
    gate.open();
    assert_eq!(join_within(start), refused(Refusal::NotAllowed));
    assert!(w.posts(START).is_empty());
}

// --- joining ------------------------------------------------------------------

/// The addresses a join answers, by the core's rule; each join asks anew.
#[test]
fn a_join_answers_an_address() {
    if proxied() {
        return;
    }
    let w = world("calls-join");
    let of = |url: &str| {
        w.joins.push(joins_at(url));
        w.join("c1").map(|l| (l.url, l.embedded))
    };
    assert_eq!(
        of("https://meet.example/x?jwt=1"),
        Ok(("https://meet.example/x?jwt=1".into(), false))
    );
    // The account's own server is http.
    assert_eq!(
        of("http://meet.example/x"),
        Ok(("http://meet.example/x".into(), false))
    );
    assert_eq!(
        of("https://meet.example/x#userInfo.displayName=\"A B\""),
        Ok((
            "https://meet.example/x#userInfo.displayName=%22A%20B%22".into(),
            false
        ))
    );
    assert_eq!(
        of(""),
        Ok((format!("{}/conference/c1", w.s.mock.url()), true))
    );
    for bad in [
        "javascript:alert(1)".to_owned(),
        "jitsi://meet.example/x".to_owned(),
        format!("https://meet.example/{}", "x".repeat(8 * 1024)),
    ] {
        assert_eq!(of(&bad), refused(Refusal::CallLinkRefused));
    }
    assert_eq!(w.posts(JOIN).len(), 7);
    assert_eq!(
        w.posts(JOIN)[0],
        json!({"callId": "c1", "state": {"mic": true, "cam": false}})
    );
    assert!(invalid(&w.join("")));
    assert!(invalid(&w.join(&"x".repeat(65))));
    assert_eq!(w.posts(JOIN).len(), 7);
}

/// The server's `invalid-params`: the call is over, and its row says so
/// when the join answers; so does a 404 of the API, not a proxy's page. A
/// call known as ended is not asked for at all.
#[test]
fn a_join_of_a_call_that_is_gone() {
    if proxied() {
        return;
    }
    let w = world("calls-join-gone");
    w.call(QUIET, "c1", json!({}));
    w.call(QUIET, "done", ended());
    let (room, obs) = w.opened(QUIET, "done");
    report(&room, "c1");
    report(&room, "done");
    wait_card(&obs, "c1", VideoCallState::Ongoing);
    wait_card(&obs, "done", over(false));
    assert_eq!(w.join("done"), refused(Refusal::CallOver));
    assert!(w.posts(JOIN).is_empty());
    w.joins.push(failed("invalid-params"));
    assert_eq!(w.join("c1"), refused(Refusal::CallOver));
    assert_eq!(state(&room.snapshot(), "c1"), VideoCallState::Unavailable);
    assert_eq!(w.asked("c1"), 1);
    let gone = json!({"success": false, "error": "not-found"});
    w.joins.push(Reply::json(404, gone));
    assert_eq!(w.join("c2"), refused(Refusal::CallOver));
    w.joins.push(Reply::raw(404, "text/html", "<html></html>"));
    assert_eq!(w.join("c2"), refused(Refusal::Other));
}

/// A failure without a reason: the call itself says whether it ended; the
/// row shows what was found before the join answers.
#[test]
fn a_join_refused_without_a_reason() {
    if proxied() {
        return;
    }
    let w = world("calls-join-bare");
    w.call(QUIET, "c1", json!({}));
    w.call(QUIET, "c2", json!({}));
    let (room, obs) = w.opened(QUIET, "c2");
    report(&room, "c1");
    wait_card(&obs, "c1", VideoCallState::Ongoing);
    w.infos.put("c1", doc("c1", QUIET, ended()));
    w.joins.push(bare());
    assert_eq!(w.join("c1"), refused(Refusal::CallOver));
    assert_eq!(state(&room.snapshot(), "c1"), over(false));
    assert_eq!(w.asked("c1"), 2);
    // It goes on: the server failed for another reason. Not reported: the
    // join's check asked.
    w.joins.push(bare());
    assert_eq!(w.join("c2"), refused(Refusal::Other));
    assert_eq!(state(&room.snapshot(), "c2"), VideoCallState::Ongoing);
    // The server does not have it.
    w.joins.push(bare());
    assert_eq!(w.join("nowhere"), refused(Refusal::CallOver));
    // No answer: no repetition is waited for.
    w.infos
        .queue("c2", Reply::json(502, json!({"success": false})));
    w.joins.push(bare());
    assert_eq!(w.join("c2"), refused(Refusal::Other));
    assert_eq!(state(&room.snapshot(), "c2"), VideoCallState::Ongoing);
    // Nor does a failure inside the server say that the call ended.
    w.infos.queue("c2", failed("the database is busy"));
    w.joins.push(bare());
    assert_eq!(w.join("c2"), refused(Refusal::Other));
    assert_eq!(state(&room.snapshot(), "c2"), VideoCallState::Ongoing);
    // Without a session too.
    w.session_down();
    w.joins.push(bare());
    assert_eq!(w.join("nowhere-2"), refused(Refusal::CallOver));
    assert_eq!(w.asked("nowhere-2"), 1);
}

/// The other failures of a join are told by their code, with no check.
#[test]
fn failed_joins() {
    if proxied() {
        return;
    }
    let w = world("calls-join-failed");
    for (code, refusal) in [
        ("no-videoconf-provider-app", Refusal::CallsNoProvider),
        ("no-active-video-conf-provider", Refusal::CallsNotEnabled),
        (
            "video-conf-provider-not-configured",
            Refusal::CallsNotEnabled,
        ),
        ("video-conf-provider-unavailable", Refusal::CallsNotEnabled),
        ("apps-engine-not-loaded", Refusal::CallsNotEnabled),
        ("failed-to-get-url", Refusal::Other),
    ] {
        w.joins.push(failed(code));
        assert_eq!(w.join("c1"), refused(refusal), "{code}");
    }
    w.joins
        .push(Reply::raw(400, "text/html", "<html>Bad Request</html>"));
    assert_eq!(w.join("c1"), refused(Refusal::Other));
    w.joins.push(Reply::cut());
    assert!(matches!(w.join("c1"), Err(FfiError::Network { .. })));
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(w.infos_sent(), 0, "a check without a need");
    w.joins.push(bare());
    assert_eq!(w.join("c1"), refused(Refusal::CallOver));
    assert_eq!(w.infos_sent(), 1);
}

/// One join of a call at a time; a suspension ends the wait for the check
/// but not a join that went out; a sign-out ends both.
#[test]
fn joins_in_flight() {
    if proxied() {
        return;
    }
    let w = world("calls-join-flight");
    let gate = Gate::new();
    w.joins
        .push(joins_at("https://meet.example/held").held(&gate));
    let first = w.join_begun("c1");
    wait_until("the join", || w.posts(JOIN).len() == 1);
    assert!(invalid(&w.join("c1")));
    assert!(w.join("c2").is_ok());
    w.suspend();
    assert_eq!(w.join("c3"), Err(FfiError::NotConnected));
    gate.open();
    let link = join_within(first).unwrap();
    assert_eq!(link.url, "https://meet.example/held");
    w.resume();

    // The check waits for its answer.
    let info = Gate::new();
    *w.infos.gate.lock().unwrap() = Some(info.clone());
    w.joins.push(bare());
    let checked = w.join_begun("c4");
    wait_until("the check", || w.asked("c4") == 1);
    assert!(invalid(&w.join("c4")));
    w.suspend();
    assert_eq!(join_within(checked), refused(Refusal::Other));
    w.resume();
    w.joins.push(bare());
    let checked = w.join_begun("c5");
    wait_until("the check", || w.asked("c5") == 1);
    let held = Gate::new();
    w.joins
        .push(joins_at("https://meet.example/late").held(&held));
    let late = w.join_begun("c6");
    wait_until("the join", || w.posts(JOIN).len() == 5);
    w.logout();
    assert_eq!(join_within(checked), Err(FfiError::NotSignedIn));
    assert_eq!(join_within(late), Err(FfiError::NotSignedIn));
    assert_eq!(w.join("c6"), Err(FfiError::NotSignedIn));
    held.open();
    info.open();
}

/// The address of a join is only in its answer: in no snapshot, state,
/// error, `Debug` or log line, and neither is the provider's bare address.
/// A call's id, which anybody can write, reaches the log only escaped.
#[test]
fn no_call_address_in_a_log_line() {
    if proxied() {
        return;
    }
    const MARK: &str = "zq7ADDRESSzq7";
    const EVIL: &str = "c\n\u{1b}[31mforged";
    let logs = logs();
    let w = world("calls-secret");
    let bare_address = json!({"url": format!("https://meet.example/{MARK}")});
    w.call(QUIET, "c1", bare_address.clone());
    w.call(QUIET, EVIL, bare_address);
    let (room, obs) = w.opened(QUIET, EVIL);
    report(&room, "c1");
    report(&room, EVIL);
    wait_card(&obs, "c1", VideoCallState::Ongoing);
    wait_card(&obs, EVIL, VideoCallState::Ongoing);
    w.joins
        .push(joins_at(&format!("https://meet.example/x?jwt={MARK}")));
    let link = w.join("c1").unwrap();
    assert!(link.url.contains(MARK));
    let mut texts = vec![format!("{link:?}")];
    w.joins.push(joins_at(&format!("javascript:{MARK}")));
    w.joins.push(Reply::json(
        400,
        json!({"success": false, "error": MARK, "errorType": MARK}),
    ));
    w.joins.push(Reply::raw(400, "text/html", MARK));
    for _ in 0..3 {
        let e = w.join("c1").unwrap_err();
        texts.push(format!("{e} {e:?}"));
    }
    w.joins.push(bare());
    assert_eq!(w.join(EVIL), refused(Refusal::Other));
    texts.push(format!("{:?}", room.snapshot()));
    texts.push(format!("{:?}", w.s.account.state()));
    texts.push(format!("{:?}", obs.seen.lock().unwrap().timelines));
    for t in &texts {
        assert!(!t.contains(MARK), "an address in a text");
    }
    logs.with_flushed(|lines| {
        assert!(lines.iter().any(|l| l.contains("asking for a call")));
        for l in lines {
            assert!(!l.contains(MARK), "an address in a log line");
            assert!(
                !l.contains('\u{1b}') && !l.contains("c\n"),
                "a raw control character: {}",
                l.escape_debug()
            );
        }
    });
}
