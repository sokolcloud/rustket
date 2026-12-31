//! Helpers of the open-room tests: rooms of the mock's account, a history
//! store behind `rooms.history`, sending and read marks that can fail or be
//! held, and a room observer that records what it gets.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use rocketchat::RcDate;
use rustket_ffi::room::{Room, RoomObserver};
use rustket_ffi::{
    Account, Delivery, FfiError, MessageRow, RoomClosedReason, Rustket, TimelineSnapshot,
    UploadRow, UploadState,
};
use rustket_ffi::{ThreadFilter, ThreadList, ThreadListObserver, ThreadListSnapshot};
use serde_json::{Value, json};

use super::account::{Recorder, account_on, sign_in};
use super::mock_rc::{Gate, MockRc, Reply, UID, WAIT};

/// 2026-01-01T00:00:00Z: the history's first message (in the past, so that
/// messages sent now come last).
pub const T0: i64 = 1_767_225_600_000;
pub const BOB: &str = "u-bob";

/// 120 messages from bob, one a second from [`T0`]; the last two are unread.
pub const MAIN: &str = "r-main";
/// Three messages, read.
pub const QUIET: &str = "r-quiet";
/// One message, unread.
pub const OTHER: &str = "r-other";
/// An end-to-end encrypted group.
pub const ENC: &str = "r-enc";
/// A read-only channel.
pub const RO: &str = "r-ro";
/// 50 top-level messages, under them 50 thread replies, under them 10
/// top-level messages.
pub const THREADS: &str = "r-threads";
/// System messages of several types.
pub const SYS: &str = "r-sys";
/// 50 messages, under them 50 `uj` system messages, under them 10 messages.
pub const JOINS: &str = "r-joins";

pub fn iso(ms: i64) -> String {
    RcDate::from_millis(ms).unwrap().to_iso()
}

/// The id of message `i` of `rid`'s generated history.
pub fn mid(rid: &str, i: usize) -> String {
    format!("{rid}-m{i:03}")
}

/// A message as REST returns it.
pub fn message(rid: &str, id: &str, ts: i64, user: (&str, &str), text: &str) -> Value {
    json!({
        "_id": id, "rid": rid, "msg": text, "ts": iso(ts), "_updatedAt": iso(ts),
        "u": {"_id": user.0, "username": user.1, "name": user.1},
    })
}

/// A message as DDP sends it (`{"$date": ms}`).
pub fn live_message(rid: &str, id: &str, ts: i64, text: &str) -> Value {
    json!({
        "_id": id, "rid": rid, "msg": text, "ts": {"$date": ts}, "_updatedAt": {"$date": ts},
        "u": {"_id": BOB, "username": "bob", "name": "Bob"},
    })
}

fn bob() -> (&'static str, &'static str) {
    (BOB, "bob")
}

pub fn sub(rid: &str, t: &str, unread: u64, ls: Option<i64>) -> Value {
    let mut s = json!({
        "_id": format!("s-{rid}"), "rid": rid, "name": rid.trim_start_matches("r-"),
        "fname": rid.trim_start_matches("r-"), "t": t, "open": true,
        "unread": unread, "alert": unread > 0, "userMentions": 0, "groupMentions": 0,
        "ts": iso(T0 - 1_000_000), "_updatedAt": iso(T0 - 1_000_000),
        "u": {"_id": UID, "username": "alice", "name": "Alice"},
    });
    if let Some(ls) = ls {
        s["ls"] = json!(iso(ls));
    }
    s
}

pub fn room(rid: &str, t: &str, extra: Value) -> Value {
    let mut r = json!({
        "_id": rid, "name": rid.trim_start_matches("r-"), "fname": rid.trim_start_matches("r-"),
        "t": t, "msgs": 1, "usersCount": 2, "ro": false, "default": false, "sysMes": true,
        "ts": iso(T0 - 1_000_000), "_updatedAt": iso(T0 - 1_000_000),
        "u": {"_id": "u-admin", "username": "admin", "name": "Admin"},
    });
    for (k, v) in extra.as_object().unwrap() {
        r[k] = v.clone();
    }
    r
}

/// The subscription document of `rid` with DDP dates, for stream events.
pub fn sub_event(rid: &str) -> Value {
    let mut s = subscriptions()
        .into_iter()
        .find(|s| s["rid"] == rid)
        .unwrap();
    for key in ["ts", "_updatedAt", "ls"] {
        if let Some(d) = s[key].as_str() {
            let ms = RcDate::parse_iso(d).unwrap().timestamp_millis();
            s[key] = json!({ "$date": ms });
        }
    }
    s
}

/// The subscription document of `rid` as REST returns it.
pub fn subscription(rid: &str) -> Value {
    subscriptions()
        .into_iter()
        .find(|s| s["rid"] == rid)
        .unwrap()
}

/// Every subscription as REST returns them, `rid`'s replaced by `sub`.
pub fn subscriptions_with(sub: Value) -> Vec<Value> {
    subscriptions()
        .into_iter()
        .map(|s| {
            if s["rid"] == sub["rid"] {
                sub.clone()
            } else {
                s
            }
        })
        .collect()
}

pub fn subscriptions() -> Vec<Value> {
    vec![
        sub(MAIN, "c", 2, Some(T0 + 118_000)),
        sub(QUIET, "c", 0, Some(T0 + 10_000)),
        sub(OTHER, "c", 1, Some(T0 - 1)),
        sub(ENC, "p", 0, None),
        sub(RO, "c", 0, None),
        sub(THREADS, "c", 0, None),
        sub(SYS, "c", 0, None),
        sub(JOINS, "c", 0, None),
    ]
}

pub fn rooms() -> Vec<Value> {
    vec![
        room(MAIN, "c", json!({})),
        room(QUIET, "c", json!({})),
        room(OTHER, "c", json!({})),
        room(ENC, "p", json!({"encrypted": true})),
        room(RO, "c", json!({"ro": true})),
        room(THREADS, "c", json!({})),
        room(SYS, "c", json!({"sysMes": ["au"]})),
        room(JOINS, "c", json!({})),
    ]
}

/// The room document of `rid` with `extra` merged and DDP dates, for stream
/// events.
pub fn room_event(rid: &str, extra: Value) -> Value {
    let mut r = rooms().into_iter().find(|r| r["_id"] == rid).unwrap();
    for (k, v) in extra.as_object().unwrap() {
        r[k] = v.clone();
    }
    for key in ["ts", "_updatedAt"] {
        if let Some(d) = r[key].as_str() {
            let ms = RcDate::parse_iso(d).unwrap().timestamp_millis();
            r[key] = json!({ "$date": ms + 1 });
        }
    }
    r
}

/// The generated histories: `(ts, message)` per room.
fn histories() -> HashMap<String, Vec<(i64, Value)>> {
    let mut h: HashMap<String, Vec<(i64, Value)>> = HashMap::new();
    let mut add = |rid: &str, ts: i64, m: Value| h.entry(rid.to_owned()).or_default().push((ts, m));
    for i in 0..120 {
        let ts = T0 + i as i64 * 1000;
        add(
            MAIN,
            ts,
            message(MAIN, &mid(MAIN, i), ts, bob(), &format!("main {i}")),
        );
    }
    for i in 0..3 {
        let ts = T0 + i as i64 * 1000;
        add(
            QUIET,
            ts,
            message(QUIET, &mid(QUIET, i), ts, bob(), "quiet"),
        );
    }
    add(
        OTHER,
        T0,
        message(OTHER, &mid(OTHER, 0), T0, bob(), "other"),
    );
    add(RO, T0, message(RO, &mid(RO, 0), T0, bob(), "announcement"));
    for i in 0..110 {
        let ts = T0 + i as i64 * 1000;
        let mut m = message(THREADS, &mid(THREADS, i), ts, bob(), "t");
        // 0..10 and 60..110 top-level, 10..60 replies to message 0.
        if (10..60).contains(&i) {
            m["tmid"] = json!(mid(THREADS, 0));
        }
        add(THREADS, ts, m);
    }
    for (i, t) in [None, Some("uj"), Some("au"), Some("ul"), Some("command")]
        .into_iter()
        .enumerate()
    {
        let ts = T0 + i as i64 * 1000;
        let mut m = message(SYS, &mid(SYS, i), ts, bob(), "bob");
        if let Some(t) = t {
            m["t"] = json!(t);
        }
        if t == Some("au") {
            m["msg"] = json!("carol");
        }
        add(SYS, ts, m);
    }
    for i in 0..110 {
        let ts = T0 + i as i64 * 1000;
        let mut m = message(JOINS, &mid(JOINS, i), ts, bob(), "j");
        // 0..10 and 60..110 plain, 10..60 joins.
        if (10..60).contains(&i) {
            m["t"] = json!("uj");
        }
        add(JOINS, ts, m);
    }
    h
}

/// What the mock's room routes do.
#[derive(Default)]
pub struct RoomsMock {
    pub history: Mutex<HashMap<String, Vec<(i64, Value)>>>,
    /// Fails the next n history requests (500).
    pub history_fail: AtomicUsize,
    /// Holds the next history reply until the gate opens.
    pub history_gate: Mutex<Option<Gate>>,
    /// Refuses the next n `chat.sendMessage` requests (400).
    pub send_fail: AtomicUsize,
    pub send_gate: Mutex<Option<Gate>>,
    /// Fails the next n `subscriptions.read` requests (500).
    pub read_fail: AtomicUsize,
    pub read_gate: Mutex<Option<Gate>>,
    /// Fails the next n `chat.syncMessages` requests (500), once
    /// [`RoomsMock::answer_syncs`] installed them.
    pub sync_fail: AtomicUsize,
    /// Holds the next `chat.syncMessages` reply until the gate opens.
    pub sync_gate: Mutex<Option<Gate>>,
}

fn server_error(text: &str) -> Reply {
    Reply::json(500, json!({"success": false, "error": text}))
}

impl RoomsMock {
    /// Installs the rooms, their histories and the room routes on `mock`.
    pub fn install(mock: &MockRc) -> Arc<Self> {
        let state = Arc::new(Self {
            history: Mutex::new(histories()),
            ..Self::default()
        });
        mock.route(
            "GET",
            "/api/v1/subscriptions.get",
            Reply::json(
                200,
                json!({"update": subscriptions(), "remove": [], "success": true}),
            ),
        );
        mock.route(
            "GET",
            "/api/v1/rooms.get",
            Reply::json(
                200,
                json!({"update": rooms(), "remove": [], "success": true}),
            ),
        );
        mock.route_fn("GET", "/api/v1/rooms.info", |r| {
            let rid = r.query_param("roomId").unwrap_or_default();
            match rooms().into_iter().find(|r| r["_id"] == rid) {
                Some(room) => Reply::json(200, json!({"room": room, "success": true})),
                None => Reply::json(400, json!({"success": false, "error": "not-allowed"})),
            }
        });
        let s = state.clone();
        mock.route_fn("GET", "/api/v1/rooms.history", move |r| s.history_reply(r));
        let s = state.clone();
        mock.route_fn("POST", "/api/v1/chat.sendMessage", move |r| s.send_reply(r));
        let s = state.clone();
        mock.route_fn("POST", "/api/v1/subscriptions.read", move |_| {
            let reply = if take_one(&s.read_fail) {
                server_error("reading is broken")
            } else {
                Reply::json(200, json!({"success": true}))
            };
            match s.read_gate.lock().unwrap().take() {
                Some(g) => reply.held(&g),
                None => reply,
            }
        });
        state
    }

    /// `chat.syncMessages` answered from the history store, as the server
    /// answers it: the room's messages updated after `lastUpdate` (a test
    /// that deletes a message removes it from the history too).
    pub fn answer_syncs(self: &Arc<Self>, mock: &MockRc) {
        let s = self.clone();
        mock.route_fn("GET", "/api/v1/chat.syncMessages", move |r| s.sync_reply(r));
    }

    fn sync_reply(&self, r: &super::mock_rc::Request) -> Reply {
        let gate = self.sync_gate.lock().unwrap().take();
        let reply = if take_one(&self.sync_fail) {
            server_error("syncing is broken")
        } else {
            let rid = r.query_param("roomId").unwrap_or_default();
            let since = r
                .query_param("lastUpdate")
                .and_then(|d| RcDate::parse_iso(&d))
                .map_or(i64::MIN, |d| d.timestamp_millis());
            let updated: Vec<Value> = self
                .history
                .lock()
                .unwrap()
                .get(&rid)
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .filter(|(ts, _)| *ts > since)
                .map(|(_, m)| m)
                .collect();
            Reply::json(
                200,
                json!({"result": {"updated": updated, "deleted": []}, "success": true}),
            )
        };
        match gate {
            Some(g) => reply.held(&g),
            None => reply,
        }
    }

    fn history_reply(&self, r: &super::mock_rc::Request) -> Reply {
        let gate = self.history_gate.lock().unwrap().take();
        let reply = if take_one(&self.history_fail) {
            server_error("history unavailable")
        } else {
            let rid = r.query_param("roomId").unwrap_or_default();
            let count: usize = r
                .query_param("count")
                .and_then(|c| c.parse().ok())
                .unwrap_or(50);
            let before: i64 = r
                .query_param("previous")
                .and_then(|c| c.parse().ok())
                .unwrap_or(i64::MAX);
            let mut page: Vec<(i64, Value)> = self
                .history
                .lock()
                .unwrap()
                .get(&rid)
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .filter(|(ts, _)| *ts < before)
                .collect();
            page.sort_by_key(|(ts, _)| std::cmp::Reverse(*ts));
            let messages: Vec<Value> = page.into_iter().take(count).map(|(_, m)| m).collect();
            Reply::json(200, json!({"messages": messages, "success": true}))
        };
        match gate {
            Some(g) => reply.held(&g),
            None => reply,
        }
    }

    /// Stores the message of a `chat.sendMessage` and answers its copy, as
    /// `send_fail` and `send_gate` say.
    pub fn send_reply(&self, r: &super::mock_rc::Request) -> Reply {
        let gate = self.send_gate.lock().unwrap().take();
        let reply = if take_one(&self.send_fail) {
            Reply::json(400, json!({"success": false, "error": "error-not-allowed"}))
        } else {
            let m = &r.json()["message"];
            let now = RcDate::now().timestamp_millis();
            let rid = m["rid"].as_str().unwrap_or_default().to_owned();
            // An encrypted message (`t: 'e2e'`) has no `msg`: the server
            // keeps it empty beside the envelope.
            let msg = m["msg"].as_str().unwrap_or_default();
            let mut echo = json!({
                "_id": m["_id"], "rid": rid, "msg": msg, "ts": iso(now),
                "_updatedAt": iso(now), "u": {"_id": UID, "username": "alice", "name": "Alice"},
            });
            for key in ["tmid", "tshow", "t", "content", "e2eMentions"] {
                if !m[key].is_null() {
                    echo[key] = m[key].clone();
                }
            }
            self.history
                .lock()
                .unwrap()
                .entry(rid)
                .or_default()
                .push((now, echo.clone()));
            Reply::json(200, json!({"message": echo, "success": true}))
        };
        match gate {
            Some(g) => reply.held(&g),
            None => reply,
        }
    }
}

/// Message `id` in the history of `rid` was sent at `ts`.
pub fn set_time(rooms: &RoomsMock, rid: &str, id: &str, ts: i64) {
    let mut history = rooms.history.lock().unwrap();
    let stored = history.get_mut(rid).unwrap();
    let (at, m) = stored.iter_mut().find(|(_, m)| m["_id"] == id).unwrap();
    *at = ts;
    m["ts"] = json!(iso(ts));
}

fn take_one(n: &AtomicUsize) -> bool {
    let mut v = n.load(Ordering::SeqCst);
    while v > 0 {
        match n.compare_exchange(v, v - 1, Ordering::SeqCst, Ordering::SeqCst) {
            Ok(_) => return true,
            Err(now) => v = now,
        }
    }
    false
}

/// A signed-in account on a mock with the test rooms.
pub struct Setup {
    pub mock: MockRc,
    pub rooms: Arc<RoomsMock>,
    pub rk: Arc<Rustket>,
    pub account: Arc<Account>,
    pub rec: Arc<Recorder>,
}

/// Starts the mock with the test rooms (`prepare` runs before the login) and
/// signs in. The rooms follow the rule that marks a visible room read
/// (`mark_read_on_open`, rule A), which these tests were written for; the
/// config's default is the other one (`tests/reading.rs`).
pub fn setup_with(name: &str, prepare: impl FnOnce(&MockRc)) -> Setup {
    let mock = MockRc::start();
    let rooms = RoomsMock::install(&mock);
    prepare(&mock);
    let (rk, account, _dirs) = account_on(&mock, name);
    rk.set_mark_read_on_open(true);
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    // Rule B's row (e) asks at once (its grace period over the moment it
    // starts); the tests of the period set it again (`tests/reading.rs`).
    account.set_unexplained_grace_for_tests(Duration::ZERO);
    Setup {
        mock,
        rooms,
        rk,
        account,
        rec,
    }
}

pub fn setup(name: &str) -> Setup {
    setup_with(name, |_| {})
}

/// What a room observer received, in order.
#[derive(Default)]
pub struct RoomSeen {
    pub timelines: Vec<TimelineSnapshot>,
    pub closed: Vec<RoomClosedReason>,
    /// Every upload list received (`on_uploads`).
    pub uploads: Vec<Vec<UploadRow>>,
}

/// Records every callback. `gate` makes the first `on_timeline` wait for the
/// test; `fail` makes every callback fail after recording.
#[derive(Default)]
pub struct RoomRec {
    pub seen: Mutex<RoomSeen>,
    pub changed: Condvar,
    pub gate: Mutex<Option<(Sender<()>, Receiver<()>)>>,
    pub fail: bool,
}

impl RoomRec {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn failing() -> Arc<Self> {
        Arc::new(Self {
            fail: true,
            ..Self::default()
        })
    }

    fn result(&self) -> Result<(), FfiError> {
        if self.fail {
            Err(FfiError::Internal {
                reason: "the room observer failed".into(),
            })
        } else {
            Ok(())
        }
    }

    fn record(&self, f: impl FnOnce(&mut RoomSeen)) {
        f(&mut self.seen.lock().unwrap());
        self.changed.notify_all();
    }

    /// Waits (at most [`WAIT`]) until `f` finds something in what was seen.
    pub fn wait<R>(&self, what: &str, f: impl Fn(&RoomSeen) -> Option<R>) -> R {
        self.wait_or(what, f, |_| String::new())
    }

    /// [`Self::wait`]; its failure also says what `last` tells of what was seen.
    fn wait_or<R>(
        &self,
        what: &str,
        f: impl Fn(&RoomSeen) -> Option<R>,
        last: impl Fn(&RoomSeen) -> String,
    ) -> R {
        let deadline = Instant::now() + WAIT;
        let mut seen = self.seen.lock().unwrap();
        loop {
            if let Some(r) = f(&seen) {
                return r;
            }
            let left = deadline
                .checked_duration_since(Instant::now())
                .unwrap_or_else(|| panic!("timed out waiting for {what}{}", last(&seen)));
            seen = self.changed.wait_timeout(seen, left).unwrap().0;
        }
    }

    /// The newest timeline received, once it satisfies `pred`. A wait that
    /// fails says how many came and what the last one said of sending.
    pub fn wait_timeline(
        &self,
        what: &str,
        pred: impl Fn(&TimelineSnapshot) -> bool,
    ) -> TimelineSnapshot {
        self.wait_or(
            what,
            |s| s.timelines.last().filter(|t| pred(t)).cloned(),
            |s| {
                let send = s.timelines.last().map(|t| &t.header.send);
                format!("; {} timelines, the last: {send:?}", s.timelines.len())
            },
        )
    }

    /// The newest upload list received, once it satisfies `pred`. A wait that
    /// fails says what the last lists were, by ids and states only.
    pub fn wait_uploads(&self, what: &str, pred: impl Fn(&[UploadRow]) -> bool) -> Vec<UploadRow> {
        self.wait_or(
            what,
            |s| s.uploads.last().filter(|u| pred(u)).cloned(),
            |s| {
                let from = s.uploads.len().saturating_sub(LISTS_TOLD);
                let lists = s.uploads[from..].iter().map(|u| upload_states(u));
                format!("; the last lists: {}", lists.collect::<Vec<_>>().join(" "))
            },
        )
    }

    pub fn closed(&self) -> Vec<RoomClosedReason> {
        self.seen.lock().unwrap().closed.clone()
    }

    pub fn timelines(&self) -> usize {
        self.seen.lock().unwrap().timelines.len()
    }
}

/// How many upload lists a failed [`RoomRec::wait_uploads`] tells.
const LISTS_TOLD: usize = 6;

/// `rows` by ids and states: no name of a file, no text of an error.
fn upload_states(rows: &[UploadRow]) -> String {
    let row = |u: &UploadRow| {
        let state = match &u.state {
            UploadState::Waiting => "waiting".to_owned(),
            UploadState::Uploading => "uploading".to_owned(),
            UploadState::Failed { error } => format!("failed {:?}", error.kind),
        };
        let asks = if u.asks { ", asks" } else { "" };
        format!("{} {state}{asks}", u.id)
    };
    format!("[{}]", rows.iter().map(row).collect::<Vec<_>>().join("; "))
}

impl RoomObserver for RoomRec {
    fn on_timeline(&self, timeline: TimelineSnapshot) -> Result<(), FfiError> {
        let gate = self.gate.lock().unwrap().take();
        if let Some((entered, release)) = gate {
            entered.send(()).unwrap();
            release.recv().unwrap();
        }
        self.record(|s| s.timelines.push(timeline));
        self.result()
    }

    fn on_closed(&self, reason: RoomClosedReason) -> Result<(), FfiError> {
        self.record(|s| s.closed.push(reason));
        self.result()
    }

    fn on_uploads(&self, uploads: Vec<UploadRow>) -> Result<(), FfiError> {
        self.record(|s| s.uploads.push(uploads));
        self.result()
    }
}

/// Runs `fut` as a foreign executor would (see `block_on_foreign`);
/// `answer` waits for its result, or panics when it gives up.
fn call_with<F>(
    what: &str,
    fut: F,
    answer: impl FnOnce(&Receiver<F::Output>) -> Result<F::Output, RecvTimeoutError>,
) -> F::Output
where
    F: std::future::Future + Send + 'static,
    F::Output: Send + 'static,
{
    let (tx, rx) = std::sync::mpsc::channel();
    let thread = std::thread::spawn(move || {
        let out = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(fut);
        let _ = tx.send(out);
    });
    match answer(&rx) {
        Ok(out) => {
            thread.join().unwrap();
            out
        }
        Err(RecvTimeoutError::Timeout) => {
            panic!("timed out waiting for {what}")
        }
        // The future panicked: its thread dropped the sender.
        Err(RecvTimeoutError::Disconnected) => match thread.join() {
            Err(panic) => std::panic::resume_unwind(panic),
            Ok(()) => panic!("{what} ended without a result"),
        },
    }
}

/// How long [`call`] waits for a sign-out or a server's removal: the facade
/// itself may take about [`WAIT`] (it revokes the token and deletes the saved
/// data side by side, each within that), so the limit is clearly above it.
const SIGN_OUT_WAIT: Duration = Duration::from_secs(30);

/// Polls `fut` as a foreign executor would, and fails naming `what` when it
/// does not finish within [`WAIT`] (a `logout` or a `remove_server`:
/// [`SIGN_OUT_WAIT`]).
pub fn call<F>(what: &str, fut: F) -> F::Output
where
    F: std::future::Future + Send + 'static,
    F::Output: Send + 'static,
{
    let limit = match what {
        "logout" | "remove_server" => SIGN_OUT_WAIT,
        _ => WAIT,
    };
    call_with(what, fut, |rx| rx.recv_timeout(limit))
}

/// The limit of a wait for a chain of requests: [`WAIT`] without a further
/// one, not for the whole chain, whose time depends on the machine. More
/// than `most` requests (`made` counts them) fail at once, so a chain
/// without an end fails too, however fast or slow it is.
pub struct Steps<F> {
    most: usize,
    made: F,
    seen: usize,
    deadline: Instant,
}

impl<F: Fn() -> usize> Steps<F> {
    pub fn new(most: usize, made: F) -> Self {
        Self {
            most,
            seen: made(),
            made,
            deadline: Instant::now() + WAIT,
        }
    }

    fn check(&mut self, what: &str) {
        let made = (self.made)();
        assert!(
            made <= self.most,
            "{what}: {made} requests, at most {} expected",
            self.most
        );
        if made != self.seen {
            self.seen = made;
            self.deadline = Instant::now() + WAIT;
        }
        assert!(
            Instant::now() < self.deadline,
            "timed out waiting for {what}: no request after {made}"
        );
    }

    /// [`wait_until`](super::account::wait_until), as long as requests come.
    pub fn wait_until(mut self, what: &str, cond: impl Fn() -> bool) {
        while !cond() {
            self.check(what);
            std::thread::sleep(STEP);
        }
    }

    /// The answer on `rx`, waited for as long as requests come.
    pub fn answer<T>(mut self, what: &str, rx: &Receiver<T>) -> Result<T, RecvTimeoutError> {
        loop {
            match rx.recv_timeout(STEP) {
                Err(RecvTimeoutError::Timeout) => self.check(what),
                other => return other,
            }
        }
    }

    /// [`call`], as long as requests come.
    pub fn call<Fut>(self, what: &str, fut: Fut) -> Fut::Output
    where
        Fut: std::future::Future + Send + 'static,
        Fut::Output: Send + 'static,
    {
        call_with(what, fut, |rx| self.answer(what, rx))
    }

    /// [`older`], as long as requests come.
    pub fn older(self, room: &Arc<Room>) -> Result<bool, FfiError> {
        let r = room.clone();
        self.call("load_older", async move { r.load_older().await })
    }

    /// [`RoomRec::wait_timeline`], as long as requests come.
    pub fn wait_timeline(
        self,
        obs: &RoomRec,
        what: &str,
        pred: impl Fn(&TimelineSnapshot) -> bool,
    ) -> TimelineSnapshot {
        let newest = || {
            let seen = obs.seen.lock().unwrap();
            seen.timelines.last().filter(|t| pred(t)).cloned()
        };
        let found = std::cell::RefCell::new(None);
        self.wait_until(what, || {
            *found.borrow_mut() = newest();
            found.borrow().is_some()
        });
        found.into_inner().unwrap()
    }
}

/// How often [`Steps`] looks.
const STEP: Duration = Duration::from_millis(20);

pub fn open(account: &Arc<Account>, rid: &str, obs: &Arc<RoomRec>) -> Result<Arc<Room>, FfiError> {
    let (a, rid, obs) = (account.clone(), rid.to_owned(), obs.clone());
    call("open_room", async move { a.open_room(rid, obs).await })
}

pub fn older(room: &Arc<Room>) -> Result<bool, FfiError> {
    let r = room.clone();
    call("load_older", async move { r.load_older().await })
}

pub fn send(room: &Arc<Room>, text: &str) -> Result<String, FfiError> {
    send_quoting(room, text, &[])
}

/// `Room.send` with the quoted message ids `quoting`.
pub fn send_quoting(room: &Arc<Room>, text: &str, quoting: &[&str]) -> Result<String, FfiError> {
    let (r, text) = (room.clone(), text.to_owned());
    let options = rustket_ffi::SendOptions {
        quoting: quoting.iter().map(|q| (*q).to_owned()).collect(),
        ..Default::default()
    };
    call("send", async move { r.send(text, options).await })
}

pub fn retry(room: &Arc<Room>, id: &str) -> Result<(), FfiError> {
    let (r, id) = (room.clone(), id.to_owned());
    call("retry_send", async move { r.retry_send(id, false).await })
}

/// `Room.send` of a text the person saw go out encrypted.
pub fn send_only_encrypted(room: &Arc<Room>, text: &str) -> Result<String, FfiError> {
    let (r, text) = (room.clone(), text.to_owned());
    let options = rustket_ffi::SendOptions {
        only_encrypted: true,
        ..Default::default()
    };
    call("send", async move { r.send(text, options).await })
}

/// `Room.retry_send` of a row the person saw go out encrypted.
pub fn retry_only_encrypted(room: &Arc<Room>, id: &str) -> Result<(), FfiError> {
    let (r, id) = (room.clone(), id.to_owned());
    call("retry_send", async move { r.retry_send(id, true).await })
}

pub fn mark_read(room: &Arc<Room>, threads: bool) -> Result<(), FfiError> {
    let r = room.clone();
    call("mark_read", async move { r.mark_read(threads).await })
}

/// The timeline once every command sent through `room` before was taken and
/// what it changed published (`draft` is answered after that).
pub fn current(room: &Arc<Room>) -> TimelineSnapshot {
    let r = room.clone();
    let _ = call("draft", async move { r.draft().await });
    room.snapshot()
}

/// Reports row `id` as a host does that has laid out the newest timeline.
pub fn shown(room: &Arc<Room>, id: impl Into<String>) {
    room.message_shown(id.into(), current(room).viewing);
}

pub fn row<'a>(t: &'a TimelineSnapshot, id: &str) -> Option<&'a MessageRow> {
    t.rows.iter().find(|r| r.id == id)
}

/// The first page is in: 50 rows, nothing loading.
pub fn first_page(t: &TimelineSnapshot) -> bool {
    !t.loading_before && !t.rows.is_empty()
}

/// Message `id` waits to be sent by itself.
pub fn waits(t: &TimelineSnapshot, id: &str) -> bool {
    row(t, id).is_some_and(|r| matches!(r.delivery, Delivery::Waiting { .. }))
}

pub fn is_sent(t: &TimelineSnapshot, id: &str) -> bool {
    row(t, id).is_some_and(|r| r.delivery == Delivery::Sent)
}

/// Stream `__my_messages__` event of `m`.
pub fn push_message(mock: &MockRc, m: Value) {
    mock.stream(
        "stream-room-messages",
        "__my_messages__",
        json!([m, {"roomParticipant": true}]),
    );
}

/// The ids of the `sub` frames of the room streams of `rid`.
pub fn room_subs(mock: &MockRc, rid: &str) -> Vec<String> {
    let prefix = format!("{rid}/");
    mock.ddp_frames()
        .into_iter()
        .filter(|(_, f)| {
            f["msg"] == "sub"
                && f["params"][0]
                    .as_str()
                    .is_some_and(|p| p.starts_with(&prefix))
        })
        .filter_map(|(_, f)| f["id"].as_str().map(str::to_owned))
        .collect()
}

pub fn unsubscribed(mock: &MockRc, id: &str) -> bool {
    mock.ddp_frames()
        .iter()
        .any(|(_, f)| f["msg"] == "unsub" && f["id"] == id)
}

// --- threads ----------------------------------------------------------------

/// The thread routes (`tests/threads.rs`): `chat.getThreadMessages` and
/// `chat.getMessage` answered from the history store, `chat.readThread`
/// recorded; each can fail or be held.
#[derive(Default)]
pub struct ThreadRoutes {
    rooms: Arc<RoomsMock>,
    /// Fails the next n thread pages (500).
    pub page_fail: AtomicUsize,
    /// Answers the next thread page with this instead.
    pub page_reply: Mutex<Option<Reply>>,
    pub page_gate: Mutex<Option<Gate>>,
    /// Answers `chat.getMessage` of an id with this instead of the store
    /// (taken once).
    pub message_reply: Mutex<HashMap<String, Reply>>,
    /// Holds the next `chat.getMessage` of an id until the gate opens.
    pub message_gate: Mutex<HashMap<String, Gate>>,
    /// Fails the next n `chat.readThread` (500).
    pub read_fail: AtomicUsize,
    pub read_gate: Mutex<Option<Gate>>,
    /// Answers the next `chat.followMessage` / `chat.unfollowMessage` with
    /// this instead of a success (taken once).
    pub follow_reply: Mutex<Option<Reply>>,
    /// Holds the next follow or unfollow until the gate opens.
    pub follow_gate: Mutex<Option<Gate>>,
    /// Fails the next n `chat.getThreadsList` (500).
    pub list_fail: AtomicUsize,
    /// Holds the next thread list page until the gate opens.
    pub list_gate: Mutex<Option<Gate>>,
    /// Put before the store's threads in a first page (offset 0).
    pub list_extra: Mutex<Vec<Value>>,
    /// The threads `type=unread` lists.
    pub list_unread: Mutex<Vec<String>>,
    /// Answers the next thread list page with this instead (taken once).
    pub list_reply: Mutex<Option<Reply>>,
}

impl ThreadRoutes {
    pub fn install(mock: &MockRc, rooms: &Arc<RoomsMock>) -> Arc<Self> {
        let state = Arc::new(Self {
            rooms: rooms.clone(),
            ..Self::default()
        });
        let s = state.clone();
        mock.route_fn("GET", "/api/v1/chat.getThreadMessages", move |r| {
            let gate = s.page_gate.lock().unwrap().take();
            let reply = s.page(r);
            match gate {
                Some(g) => reply.held(&g),
                None => reply,
            }
        });
        let s = state.clone();
        mock.route_fn("GET", "/api/v1/chat.getMessage", move |r| {
            let id = r.query_param("msgId").unwrap_or_default();
            let gate = s.message_gate.lock().unwrap().remove(&id);
            let reply = match s.message_reply.lock().unwrap().remove(&id) {
                Some(reply) => reply,
                None => match s.find(&id) {
                    Some(m) => Reply::json(200, json!({"message": m, "success": true})),
                    // Rocket.Chat's own answer for an unknown id.
                    None => Reply::json(400, json!({"success": false})),
                },
            };
            match gate {
                Some(g) => reply.held(&g),
                None => reply,
            }
        });
        for path in ["/api/v1/chat.followMessage", "/api/v1/chat.unfollowMessage"] {
            let s = state.clone();
            mock.route_fn("POST", path, move |_| {
                let reply = s
                    .follow_reply
                    .lock()
                    .unwrap()
                    .take()
                    .unwrap_or_else(|| Reply::json(200, json!({"success": true})));
                match s.follow_gate.lock().unwrap().take() {
                    Some(g) => reply.held(&g),
                    None => reply,
                }
            });
        }
        let s = state.clone();
        mock.route_fn("GET", "/api/v1/chat.getThreadsList", move |r| {
            let gate = s.list_gate.lock().unwrap().take();
            let reply = s.threads(r);
            match gate {
                Some(g) => reply.held(&g),
                None => reply,
            }
        });
        let s = state.clone();
        mock.route_fn("POST", "/api/v1/chat.readThread", move |_| {
            let reply = if take_one(&s.read_fail) {
                server_error("thread reading is broken")
            } else {
                Reply::json(200, json!({"success": true}))
            };
            match s.read_gate.lock().unwrap().take() {
                Some(g) => reply.held(&g),
                None => reply,
            }
        });
        state
    }

    /// Message `id` of the store, any room.
    pub fn find(&self, id: &str) -> Option<Value> {
        self.rooms
            .history
            .lock()
            .unwrap()
            .values()
            .flatten()
            .find(|(_, m)| m["_id"] == id)
            .map(|(_, m)| m.clone())
    }

    /// `chat.getThreadsList` from the store: the parents of `rid` (no
    /// `tmid`, `tcount` above 0) by `tlm`, newest first; `type=following`
    /// those whose `replies` hold the user, `type=unread` those of
    /// `list_unread`; `text` a case-insensitive part of `msg`.
    fn threads(&self, r: &super::mock_rc::Request) -> Reply {
        if take_one(&self.list_fail) {
            return server_error("thread lists are broken");
        }
        if let Some(reply) = self.list_reply.lock().unwrap().take() {
            return reply;
        }
        let rid = r.query_param("rid").unwrap_or_default();
        let kind = r.query_param("type");
        let text = r.query_param("text").map(|t| t.to_lowercase());
        let offset: usize = r
            .query_param("offset")
            .and_then(|c| c.parse().ok())
            .unwrap_or(0);
        let count: usize = r
            .query_param("count")
            .and_then(|c| c.parse().ok())
            .unwrap_or(25);
        let unread = self.list_unread.lock().unwrap().clone();
        let at = |m: &Value| {
            m["tlm"]
                .as_str()
                .or(m["ts"].as_str())
                .and_then(RcDate::parse_iso)
                .map_or(0, |d| d.timestamp_millis())
        };
        let mut all: Vec<Value> = self
            .rooms
            .history
            .lock()
            .unwrap()
            .get(&rid)
            .into_iter()
            .flatten()
            .map(|(_, m)| m.clone())
            .filter(|m| m["tmid"].is_null() && m["tcount"].as_u64().unwrap_or(0) > 0)
            .filter(|m| match kind.as_deref() {
                Some("following") => m["replies"]
                    .as_array()
                    .is_some_and(|r| r.iter().any(|u| u == UID)),
                Some("unread") => unread.iter().any(|t| m["_id"] == t.as_str()),
                _ => true,
            })
            .filter(|m| {
                text.as_ref().is_none_or(|t| {
                    m["msg"]
                        .as_str()
                        .is_some_and(|msg| msg.to_lowercase().contains(t))
                })
            })
            .collect();
        all.sort_by_key(|m| std::cmp::Reverse(at(m)));
        let mut listed: Vec<Value> = self.list_extra.lock().unwrap().clone();
        listed.extend(all);
        let total = listed.len();
        let threads: Vec<Value> = listed.into_iter().skip(offset).take(count).collect();
        Reply::json(
            200,
            json!({"threads": threads, "count": threads.len(), "offset": offset,
                   "total": total, "success": true}),
        )
    }

    fn page(&self, r: &super::mock_rc::Request) -> Reply {
        if take_one(&self.page_fail) {
            return server_error("threads unavailable");
        }
        if let Some(reply) = self.page_reply.lock().unwrap().take() {
            return reply;
        }
        let tmid = r.query_param("tmid").unwrap_or_default();
        let offset: usize = r
            .query_param("offset")
            .and_then(|c| c.parse().ok())
            .unwrap_or(0);
        let count: usize = r
            .query_param("count")
            .and_then(|c| c.parse().ok())
            .unwrap_or(50);
        let mut all: Vec<(i64, Value)> = self
            .rooms
            .history
            .lock()
            .unwrap()
            .values()
            .flatten()
            .filter(|(_, m)| m["tmid"] == tmid.as_str())
            .cloned()
            .collect();
        all.sort_by_key(|(ts, _)| std::cmp::Reverse(*ts));
        let total = all.len();
        let messages: Vec<Value> = all
            .into_iter()
            .skip(offset)
            .take(count)
            .map(|(_, m)| m)
            .collect();
        Reply::json(
            200,
            json!({"messages": messages, "count": messages.len(), "offset": offset,
                   "total": total, "success": true}),
        )
    }
}

/// A setup with the thread routes.
pub fn thread_setup(name: &str) -> (Setup, Arc<ThreadRoutes>) {
    let s = setup(name);
    let t = ThreadRoutes::install(&s.mock, &s.rooms);
    (s, t)
}

pub fn open_thread(
    account: &Arc<Account>,
    rid: &str,
    id: &str,
    obs: &Arc<RoomRec>,
) -> Result<Arc<Room>, FfiError> {
    let (a, rid, id, obs) = (account.clone(), rid.to_owned(), id.to_owned(), obs.clone());
    call(
        "open_thread",
        async move { a.open_thread(rid, id, obs).await },
    )
}

/// `Room.send` of a reply, also to the room with `also_to_room`.
pub fn reply(room: &Arc<Room>, text: &str, also_to_room: bool) -> Result<String, FfiError> {
    let (r, text) = (room.clone(), text.to_owned());
    let options = rustket_ffi::SendOptions {
        also_to_room,
        ..Default::default()
    };
    call("send", async move { r.send(text, options).await })
}

/// What a [`ListRec`] received.
#[derive(Default)]
pub struct ListSeen {
    pub lists: Vec<ThreadListSnapshot>,
    pub closed: Vec<RoomClosedReason>,
}

/// Records every callback of a thread list.
#[derive(Default)]
pub struct ListRec {
    pub seen: Mutex<ListSeen>,
    pub changed: Condvar,
}

impl ListRec {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    fn record(&self, f: impl FnOnce(&mut ListSeen)) {
        f(&mut self.seen.lock().unwrap());
        self.changed.notify_all();
    }

    /// Waits (at most [`WAIT`]) until `f` finds something in what was seen.
    pub fn wait<R>(&self, what: &str, f: impl Fn(&ListSeen) -> Option<R>) -> R {
        let deadline = Instant::now() + WAIT;
        let mut seen = self.seen.lock().unwrap();
        loop {
            if let Some(r) = f(&seen) {
                return r;
            }
            let left = deadline
                .checked_duration_since(Instant::now())
                .unwrap_or_else(|| panic!("timed out waiting for {what}"));
            seen = self.changed.wait_timeout(seen, left).unwrap().0;
        }
    }

    /// The newest list received, once it satisfies `pred`.
    pub fn wait_list(
        &self,
        what: &str,
        pred: impl Fn(&ThreadListSnapshot) -> bool,
    ) -> ThreadListSnapshot {
        self.wait(what, |s| s.lists.last().filter(|l| pred(l)).cloned())
    }

    pub fn closed(&self) -> Vec<RoomClosedReason> {
        self.seen.lock().unwrap().closed.clone()
    }

    pub fn lists(&self) -> usize {
        self.seen.lock().unwrap().lists.len()
    }
}

impl ThreadListObserver for ListRec {
    fn on_threads(&self, list: ThreadListSnapshot) -> Result<(), FfiError> {
        self.record(|s| s.lists.push(list));
        Ok(())
    }

    fn on_closed(&self, reason: RoomClosedReason) -> Result<(), FfiError> {
        self.record(|s| s.closed.push(reason));
        Ok(())
    }
}

/// `Room.thread_list`.
pub fn thread_list(
    room: &Arc<Room>,
    filter: ThreadFilter,
    text: &str,
    obs: &Arc<ListRec>,
) -> Result<Arc<ThreadList>, FfiError> {
    let (r, text, obs) = (room.clone(), text.to_owned(), obs.clone());
    call("thread_list", async move {
        r.thread_list(filter, text, obs).await
    })
}

/// `ThreadList.load_more`.
pub fn more(list: &Arc<ThreadList>) -> Result<bool, FfiError> {
    let l = list.clone();
    call("load_more", async move { l.load_more().await })
}

/// `Room.follow_thread`.
pub fn follow(room: &Arc<Room>, id: &str, on: bool) -> Result<(), FfiError> {
    let (r, id) = (room.clone(), id.to_owned());
    call(
        "follow_thread",
        async move { r.follow_thread(id, on).await },
    )
}

/// `ThreadList.follow_thread`.
pub fn follow_listed(list: &Arc<ThreadList>, tmid: &str, on: bool) -> Result<(), FfiError> {
    let (l, tmid) = (list.clone(), tmid.to_owned());
    call(
        "follow_thread",
        async move { l.follow_thread(tmid, on).await },
    )
}

/// The ids of a list's rows, in order.
pub fn list_ids(l: &ThreadListSnapshot) -> Vec<&str> {
    l.rows.iter().map(|r| r.id.as_str()).collect()
}
