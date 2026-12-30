//! What a person has not sent yet over the end of the process
//! (`Rustket.set_keep_unsent`): messages, drafts and uploads under way. The
//! process that ends is a copy of its directories taken while it runs: a
//! drop would write once more.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::Ordering::SeqCst;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rustket_ffi::{
    Account, AccountNotice, AccountObserver, AccountPhase, AccountSnapshot, CutUpload, Delivery,
    ErrorKind, FfiError, FileOptions, FileToSend, HostDirs, KeepUnsent, KeptMessage, LostUnsent,
    Refusal, Reveal, Room, RoomClosedReason, RoomListSnapshot, Rustket, SendOptions,
    SignedOutReason, Unsent, UnsentMark, UploadState, new_message_id,
};
use serde_json::{Value, json};
use support::account::*;
use support::find::Scripted;
use support::mock_rc::{Gate, MockRc, Reply, UID};
use support::rooms::*;
use support::saved::{complete_cache, saved_dir, wait_look};
use support::{block_on_foreign, dirs};

const SEND: &str = "/api/v1/chat.sendMessage";
const RUN: &str = "/api/v1/commands.run";
const LOOK: &str = "/api/v1/chat.getMessage";
const SYNC: &str = "/api/v1/chat.syncMessages";
/// A window in which nothing must happen.
const WINDOW: Duration = Duration::from_millis(300);

/// A mock whose `chat.getMessage` knows what is stored and whose
/// `chat.syncMessages` names `trash`, and an account signed in on it before.
struct World {
    mock: MockRc,
    rooms: Arc<RoomsMock>,
    trash: Arc<Mutex<Vec<(String, i64)>>>,
    store: Arc<HostStore>,
    dirs: HostDirs,
    sid: String,
    logs: Logs,
}

/// One process.
struct Run {
    rk: Arc<Rustket>,
    account: Arc<Account>,
    rec: Arc<Recorder>,
}

fn run_with(dirs: &HostDirs, store: &Arc<HostStore>, keep: KeepUnsent) -> Run {
    let rk = Rustket::with_host_secrets(dirs.clone(), store.clone()).unwrap();
    rk.set_keep_unsent(keep);
    let r = rk.clone();
    block_on_foreign(async move { r.start().await }).unwrap();
    let account = rk.account(rk.accounts()[0].server_id.clone()).unwrap();
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    Run { rk, account, rec }
}

fn stored(rooms: &RoomsMock, id: &str) -> Option<Value> {
    let history = rooms.history.lock().unwrap();
    let mut all = history.values().flatten();
    all.find(|(_, m)| m["_id"] == id).map(|(_, m)| m.clone())
}

fn world(name: &str) -> World {
    let logs = logs();
    let mock = MockRc::start();
    let rooms = RoomsMock::install(&mock);
    let r = rooms.clone();
    mock.route_fn("GET", LOOK, move |q| {
        match stored(&r, &q.query_param("msgId").unwrap()) {
            Some(m) => Reply::json(200, json!({"message": m, "success": true})),
            None => Reply::json(400, json!({"success": false})),
        }
    });
    let trash: Arc<Mutex<Vec<(String, i64)>>> = Arc::default();
    let t = trash.clone();
    mock.route_fn("GET", SYNC, move |q| {
        let since = q.query_param("lastUpdate").unwrap();
        let gone = t.lock().unwrap().clone();
        let gone: Vec<Value> = gone
            .iter()
            .map(|(id, at)| (id, iso(*at)))
            .filter(|(_, at)| *at > since)
            .map(|(id, at)| json!({"_id": id, "_deletedAt": at}))
            .collect();
        Reply::json(
            200,
            json!({"result": {"updated": [], "deleted": gone}, "success": true}),
        )
    });
    let store = Arc::new(HostStore::default());
    let (rk, account, dirs) = account_with_store(&mock, name, &store);
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    let sid = account.server_id();
    wait_until("the stored token", || {
        store.entries().contains_key(&token_entry(&sid))
    });
    // Its thread ends with a whole database: the next run opens it.
    wait_look(&dirs, &sid, |dir| complete_cache(dir, UID).map(drop));
    drop((rk, account));
    World {
        mock,
        rooms,
        trash,
        store,
        dirs,
        sid,
        logs,
    }
}

/// A failed test says what became of the saved data.
impl Drop for World {
    fn drop(&mut self) {
        if std::thread::panicking() {
            let lines = self.logs.flushed_since_start();
            let of = format!("server={}", self.sid);
            for l in lines.iter().filter(|l| l.contains(&of)) {
                eprintln!("{l}");
            }
        }
    }
}

impl World {
    fn run(&self) -> Run {
        let r = run_with(&self.dirs, &self.store, KeepUnsent::ALL);
        r.rec.wait("online", |s| {
            s.states.last().filter(|s| online(s)).map(|_| ())
        });
        r
    }

    /// The next process finds what the disk holds now; the one that ran
    /// writes nothing more there.
    fn killed(&mut self) {
        let to = dirs("unsent-killed");
        copy(&self.dirs.config_dir, &to.config_dir);
        copy(&self.dirs.data_dir, &to.data_dir);
        self.dirs = to;
    }

    fn sends(&self, id: &str) -> usize {
        let all = self.mock.requests_to("POST", SEND);
        all.iter()
            .filter(|r| r.json()["message"]["_id"] == id)
            .count()
    }

    /// Message `id` stands on the disk (a slow one is not waited for by the
    /// send).
    fn wait_kept(&self, id: &str) {
        wait_until("the message on the disk", || self.on_disk(id));
    }

    /// Message `id` stands on the disk as one that failed for good.
    fn wait_failed(&self, id: &str) {
        wait_look(&self.dirs, &self.sid, |dir| {
            let row = complete_cache(dir, UID)?.query_row(
                "SELECT error FROM outbox WHERE id = ?1",
                [id],
                |r| r.get::<_, Option<String>>(0),
            );
            match row.map_err(|e| e.to_string())? {
                None => Ok(()),
                Some(waits) => Err(waits),
            }
        });
    }

    /// Whether any file of the saved data holds `text`.
    fn on_disk(&self, text: &str) -> bool {
        let files = std::fs::read_dir(saved_dir(&self.dirs, &self.sid)).unwrap();
        files.flatten().any(|f| {
            let bytes = std::fs::read(f.path()).unwrap_or_default();
            bytes.windows(text.len()).any(|w| w == text.as_bytes())
        })
    }
}

fn copy(from: &str, to: &str) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let to = Path::new(to).join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy(e.path().to_str().unwrap(), to.to_str().unwrap());
        } else {
            // The process that still runs locks parts of its database at
            // times, and Windows copies no such file (ERROR_LOCK_VIOLATION).
            let copied = || match std::fs::copy(e.path(), &to) {
                Ok(_) => true,
                Err(err) if cfg!(windows) && err.raw_os_error() == Some(33) => false,
                Err(err) => panic!("{}: {err}", e.path().display()),
            };
            wait_until("a copy of the saved data", copied);
        }
    }
}

fn look_at(r: &Run, rid: &str) -> (Arc<Room>, Arc<RoomRec>) {
    let obs = RoomRec::new();
    let room = open(&r.account, rid, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    (room, obs)
}

fn draft(room: &Arc<Room>) -> String {
    let r = room.clone();
    call("draft", async move { r.draft().await }).unwrap()
}

fn cut_uploads(r: &Run) -> Vec<CutUpload> {
    let a = r.account.clone();
    call(
        "take_cut_uploads",
        async move { a.take_cut_uploads().await },
    )
    .unwrap()
}

/// `(kind, maybe_sent)` of a failed row.
fn failure(room: &Arc<Room>, id: &str) -> Option<(ErrorKind, bool)> {
    let t = room.snapshot();
    let r = row(&t, id)?;
    match &r.delivery {
        Delivery::Failed { error } => Some((error.kind.clone(), r.maybe_sent)),
        _ => None,
    }
}

/// The row `id`, back from an earlier process (the saved data may be read
/// after the first page).
fn back(room: &Arc<Room>, id: &str, maybe: bool) {
    wait_until("the row is back", || row(&room.snapshot(), id).is_some());
    assert_eq!(failure(room, id), Some((NOT_SENT, maybe)));
}

fn refused() -> Reply {
    Reply::json(400, json!({"success": false, "error": "error-not-allowed"}))
}

/// A failure that is not in passing and leaves open whether the message
/// arrived: the page of a proxy.
fn unclear() -> Reply {
    Reply::raw(403, "text/html", "<p>")
}

/// The server's commands (`/shrug` alone) and what `commands.run` answers.
fn commands(w: &World) -> Arc<Scripted> {
    let list = json!({
        "commands": [{"command": "shrug", "clientOnly": true}],
        "offset": 0, "count": 1, "total": 1, "success": true,
    });
    w.mock
        .route("GET", "/api/v1/commands.list", Reply::json(200, list));
    let ok = Reply::json(200, json!({"result": null, "success": true}));
    Scripted::install(&w.mock, "POST", RUN, ok)
}

fn command_refused() -> Reply {
    Reply::json(400, json!({"success": false, "error": "error-not-allowed"}))
}

type Answer = std::sync::mpsc::Receiver<Result<(), FfiError>>;

/// Runs `text` on a thread of its own and waits for its request.
fn command_under_way(w: &World, room: &Arc<Room>, text: &str) -> Answer {
    let before = w.mock.requests_to("POST", RUN).len();
    let (tx, rx) = std::sync::mpsc::channel();
    let (r, text) = (room.clone(), text.to_owned());
    std::thread::spawn(move || {
        let _ = tx.send(command(&r, &text));
    });
    wait_until("the command's request", || {
        w.mock.requests_to("POST", RUN).len() > before
    });
    rx
}

fn command(room: &Arc<Room>, text: &str) -> Result<(), FfiError> {
    let (r, text) = (room.clone(), text.to_owned());
    call("run_command", async move { r.run_command(text).await })
}

fn wait_marked(r: &Run, rid: &str) {
    r.rec.wait_list("the mark in the list", |l| {
        let mut rows = l.sections.iter().flat_map(|s| &s.rooms);
        rows.any(|r| r.rid == rid && r.has_draft)
    });
}

const NOT_SENT: ErrorKind = ErrorKind::Refused {
    refusal: Refusal::NotSent,
};

/// The process ends while the server has the message and its answer is still
/// on the way: the message is back, is looked for by itself and is there once.
/// Red without the write before the answer of `send`, and without the
/// question (two sends).
#[test]
fn a_message_on_its_way_comes_back_and_is_there_once() {
    let mut w = world("unsent-way");
    let r = w.run();
    let (room, _obs) = look_at(&r, QUIET);
    let gate = Gate::new();
    *w.rooms.send_gate.lock().unwrap() = Some(gate.clone());
    let id = send(&room, "written on the way").unwrap();
    w.wait_kept(&id);
    w.killed();
    wait_until("the server has it", || stored(&w.rooms, &id).is_some());
    drop((room, r));
    gate.open();

    // The server's page does not show it yet: only the question finds it.
    let copy = stored(&w.rooms, &id).unwrap();
    let mut history = w.rooms.history.lock().unwrap();
    let quiet = history.get_mut(QUIET).unwrap();
    quiet.retain(|(_, m)| m["_id"] != id.as_str());
    drop(history);
    let answer = Gate::new();
    let found = Reply::json(200, json!({"message": copy, "success": true}));
    w.mock.route("GET", LOOK, found.held(&answer));
    let r = w.run();
    let (room, obs) = look_at(&r, QUIET);
    w.mock.wait_request(|q| q.is("GET", LOOK));
    let t = obs.wait_timeline("on its way", |t| {
        row(t, &id).is_some_and(|r| r.delivery == Delivery::Sending)
    });
    assert!(!row(&t, &id).unwrap().maybe_sent);
    answer.open();
    let t = obs.wait_timeline("sent", |t| is_sent(t, &id));
    assert_eq!(t.rows.iter().filter(|r| r.id == id).count(), 1);
    assert_eq!(w.sends(&id), 1, "sent twice");
    // Who asks only now hears that it was there and is over.
    assert_eq!(kept(&r.account), Ok(vec![settled(&id)]));
    let now = rocketchat::RcDate::now().timestamp_millis();
    let mut history = w.rooms.history.lock().unwrap();
    history.get_mut(QUIET).unwrap().push((now, copy));
    drop(history);
    drop((room, r));

    // Nothing is left of it.
    let r = w.run();
    let (room, _obs) = look_at(&r, QUIET);
    assert!(is_sent(&room.snapshot(), &id));
    assert_eq!(kept(&r.account), Ok(Vec::new()));
}

/// What waited when the process ended goes out by itself in the next one, in
/// order and once; what the server had refused stays with the person, and so
/// does a row an earlier version of the app left. Before the server can be
/// reached the rows and the list's mark say so. Red without the mark on the
/// disk (`WAITS`), and with one for every row.
#[test]
fn what_waited_goes_out_in_the_next_process() {
    let mut w = world("unsent-waited");
    let r = w.run();
    let (quiet, _o1) = look_at(&r, QUIET);
    let (other, _o2) = look_at(&r, OTHER);
    w.mock.route("POST", SEND, refused());
    let failed = send(&other, "refused for good").unwrap();
    wait_until("refused", || failure(&other, &failed).is_some());
    w.mock.shut();
    r.rec.wait("offline", |s| {
        s.states.last().filter(|s| !online(s)).map(|_| ())
    });
    let first = send(&quiet, "first").unwrap();
    let second = send(&quiet, "second").unwrap();
    for id in [&failed, &first, &second] {
        w.wait_kept(id);
    }
    let dir = saved_dir(&w.dirs, &w.sid);
    wait_until("both wait on the disk", || {
        rustket_core::cache::CacheDb::open(&dir, UID).is_ok_and(|(db, _)| {
            db.load_outbox()
                .is_ok_and(|o| o.iter().filter(|e| e.queued).count() == 2)
        })
    });
    w.killed();
    drop((quiet, other, r));
    // As an earlier version wrote one that may have arrived.
    let old = {
        let dir = saved_dir(&w.dirs, &w.sid);
        let (mut db, _) = rustket_core::cache::CacheDb::open(&dir, UID).unwrap();
        let mut rows = db.load_outbox().unwrap();
        let mut old = rows[0].clone();
        old.message.id = "of-an-earlier-version".to_owned();
        old.message.rid = OTHER.to_owned();
        (old.queued, old.maybe_sent, old.error) = (true, true, None);
        let id = old.message.id.clone();
        rows.push(old);
        db.write(rustket_core::cache::Batch {
            outbox: Some(rows),
            ..Default::default()
        })
        .unwrap();
        id
    };

    let r = run_with(&w.dirs, &w.store, KeepUnsent::ALL);
    let marks = |l: &rustket_ffi::RoomListSnapshot| {
        let rows = l.sections.iter().flat_map(|s| &s.rooms);
        let of = |rid: &str| rows.clone().find(|r| r.rid == rid).and_then(|r| r.unsent);
        (of(QUIET), of(OTHER))
    };
    let both = (Some(UnsentMark::Waiting), Some(UnsentMark::Failed));
    r.rec.wait_list("the marks", |l| marks(l) == both);
    let quiet = open(&r.account, QUIET, &RoomRec::new()).unwrap();
    for id in [&first, &second] {
        let t = quiet.snapshot();
        assert!(waits(&t, id), "{:?}", row(&t, id).unwrap().delivery);
    }
    let rooms = w.rooms.clone();
    w.mock.route_fn("POST", SEND, move |q| rooms.send_reply(q));
    w.mock.reopen();
    r.account.reconnect();
    wait_until("both sent", || {
        [&first, &second]
            .iter()
            .all(|id| is_sent(&quiet.snapshot(), id))
    });
    r.rec.wait_list("one mark left", |l| {
        marks(l) == (None, Some(UnsentMark::Failed))
    });
    let other = open(&r.account, OTHER, &RoomRec::new()).unwrap();
    back(&other, &failed, false);
    back(&other, &old, true);
    std::thread::sleep(WINDOW);
    assert_eq!((w.sends(&failed), w.sends(&old)), (1, 0), "sent by itself");
    let sent: Vec<String> = (w.mock.requests_to("POST", SEND).iter())
        .map(|q| q.json()["message"]["_id"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(sent, [failed, first, second]);
}

/// The request leaves and `send` returns once the message is on the disk: not
/// while another writer keeps the database busy. Red without either wait.
#[test]
fn nothing_leaves_before_it_is_on_the_disk() {
    let w = world("unsent-order");
    let r = w.run();
    let (room, _obs) = look_at(&r, QUIET);
    room.set_draft("open-marker".to_owned());
    wait_until("the saved data is open", || w.on_disk("open-marker"));
    let path = saved_dir(&w.dirs, &w.sid).join(rustket_core::cache::FILE_NAME);
    let other = rusqlite::Connection::open(path).unwrap();
    other.busy_timeout(Duration::from_secs(10)).unwrap();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    let asked = std::time::Instant::now();
    let sender = {
        let room = room.clone();
        std::thread::spawn(move || send(&room, "in order").unwrap())
    };
    std::thread::sleep(WINDOW);
    let (left, returned) = (w.mock.requests_to("POST", SEND).len(), sender.is_finished());
    // A send does not wait for the disk for ever.
    if asked.elapsed() < Duration::from_secs(1) {
        assert_eq!((left, returned), (0, false));
    }
    other.execute_batch("COMMIT").unwrap();
    let id = join_within(sender);
    w.wait_kept(&id);
    wait_until("the request", || w.sends(&id) == 1);
}

/// A refused message comes back at its place, certain not to have arrived,
/// and goes out once under its id.
#[test]
fn a_failed_message_comes_back_at_its_place() {
    let mut w = world("unsent-failed");
    let r = w.run();
    let (room, obs) = look_at(&r, QUIET);
    let refuse = Arc::new(Mutex::new(true));
    let (on, rooms) = (refuse.clone(), w.rooms.clone());
    w.mock.route_fn("POST", SEND, move |q| {
        if std::mem::take(&mut *on.lock().unwrap()) {
            Reply::json(400, json!({"success": false, "error": "error-not-allowed"}))
        } else {
            rooms.send_reply(q)
        }
    });
    let id = send(&room, "refused first").unwrap();
    obs.wait_timeline("failed", |t| {
        row(t, &id).is_some_and(|r| matches!(r.delivery, Delivery::Failed { .. }))
    });
    let later = send(&room, "sent after it").unwrap();
    obs.wait_timeline("sent", |t| is_sent(t, &later));
    // That it did not arrive is written after the answer.
    let dir = saved_dir(&w.dirs, &w.sid);
    wait_until("the failure on the disk", || {
        rustket_core::cache::CacheDb::open(&dir, UID).is_ok_and(|(db, _)| {
            db.load_outbox()
                .is_ok_and(|o| o.len() == 1 && !o[0].maybe_sent)
        })
    });
    w.killed();
    drop((room, r));

    let r = w.run();
    let (room, obs) = look_at(&r, QUIET);
    back(&room, &id, false);
    let ids: Vec<String> = room.snapshot().rows.iter().map(|r| r.id.clone()).collect();
    let place = |id: &str| ids.iter().position(|i| i == id).unwrap();
    assert_eq!(place(&id) + 1, place(&later), "{ids:?}");
    assert_eq!(retry(&room, &id), Ok(()));
    obs.wait_timeline("sent", |t| is_sent(t, &id));
    assert_eq!(w.sends(&id), 2);
    assert_eq!(w.mock.requests_to("GET", LOOK).len(), 0, "nothing to ask");
}

/// A retry too leaves only once the disk says that it may have arrived. Red
/// with the retry sent without its gate.
#[test]
fn a_retry_leaves_after_the_disk_knows_of_it() {
    let w = world("unsent-retry-order");
    let r = w.run();
    let (room, _obs) = look_at(&r, QUIET);
    w.mock.route(
        "POST",
        SEND,
        Reply::json(400, json!({"success": false, "error": "error-not-allowed"})),
    );
    let id = send(&room, "refused first").unwrap();
    wait_until("failed", || {
        failure(&room, &id).is_some_and(|(_, maybe)| !maybe)
    });
    let dir = saved_dir(&w.dirs, &w.sid);
    let maybe = || {
        let (db, _) = rustket_core::cache::CacheDb::open(&dir, UID).ok()?;
        let rows = db.load_outbox().ok()?;
        rows.iter()
            .find(|e| e.message.id == id)
            .map(|e| e.maybe_sent)
    };
    wait_until("the failure on the disk", || maybe() == Some(false));
    let path = dir.join(rustket_core::cache::FILE_NAME);
    let other = rusqlite::Connection::open(path).unwrap();
    other.busy_timeout(Duration::from_secs(10)).unwrap();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    let asked = std::time::Instant::now();
    let again = {
        let (room, id) = (room.clone(), id.clone());
        std::thread::spawn(move || retry(&room, &id))
    };
    std::thread::sleep(WINDOW);
    let left = w.sends(&id);
    // A retry does not wait for the disk for ever.
    if asked.elapsed() < Duration::from_secs(1) {
        assert_eq!(left, 1);
    }
    other.execute_batch("COMMIT").unwrap();
    assert_eq!(join_within(again), Ok(()));
    wait_until("the request", || w.sends(&id) == 2);
}

/// A failed message older than the loaded page does not say how far the page
/// reaches: a message between the two is found.
#[test]
fn a_kept_row_above_the_page_hides_no_message() {
    let mut w = world("unsent-above");
    let r = w.run();
    let (room, _obs) = look_at(&r, QUIET);
    w.mock.route("POST", SEND, unclear());
    let id = send(&room, "left alone").unwrap();
    w.wait_failed(&id);
    w.killed();
    drop((room, r));
    // More than a page is written there meanwhile.
    let later = rocketchat::RcDate::now().timestamp_millis() + 1_000;
    let mut history = w.rooms.history.lock().unwrap();
    let quiet = history.get_mut(QUIET).unwrap();
    quiet.extend((0..120).map(|i| {
        let ts = later + i * 1_000;
        let m = message(QUIET, &format!("later-{i}"), ts, (BOB, "bob"), "h");
        (ts, m)
    }));
    drop(history);
    let r = w.run();
    let (room, _obs) = look_at(&r, QUIET);
    back(&room, &id, true);
    let t = room.snapshot();
    assert_eq!(t.rows[0].id, id);
    assert!(row(&t, "later-5").is_none());
    let a = room.clone();
    let shown = call("reveal", async move {
        a.reveal("later-5".to_owned(), Some(later + 5_000)).await
    });
    assert_eq!(shown, Ok(Reveal::Shown));
    // The retry finds that it had arrived: at its old time it still stands
    // above what is not loaded.
    let at = later - 1_000;
    let mut m = message(QUIET, &id, at, (UID, "alice"), "left alone");
    m["ts"] = json!(iso(at));
    let mut history = w.rooms.history.lock().unwrap();
    history.get_mut(QUIET).unwrap().insert(0, (at, m));
    drop(history);
    drop((room, r));
    let r = w.run();
    let (room, obs) = look_at(&r, QUIET);
    back(&room, &id, true);
    assert_eq!(retry(&room, &id), Ok(()));
    let t = obs.wait_timeline("found", |t| is_sent(t, &id));
    assert_eq!(t.rows[0].id, id);
    assert!(row(&t, "later-5").is_none());
    let a = room.clone();
    let shown = call("reveal", async move {
        a.reveal("later-5".to_owned(), Some(later + 5_000)).await
    });
    assert_eq!(shown, Ok(Reveal::Shown));
}

/// The message arrived, and before the retry it was edited or deleted on
/// another device: the edited one is shown as it is there, the deleted one
/// goes and does not come back.
#[test]
fn a_retry_meets_what_happened_meanwhile() {
    let mut w = world("unsent-meanwhile");
    let r = w.run();
    let (room, _obs) = look_at(&r, QUIET);
    w.mock.route("POST", SEND, unclear());
    let edited = send(&room, "before the edit").unwrap();
    let deleted = send(&room, "deleted meanwhile").unwrap();
    let missing = send(&room, "never arrived").unwrap();
    for id in [&edited, &deleted, &missing] {
        w.wait_failed(id);
    }
    w.killed();
    drop((room, r));

    let r = w.run();
    let (room, obs) = look_at(&r, QUIET);
    for id in [&edited, &deleted, &missing] {
        back(&room, id, true);
    }
    let mut m = live_message(QUIET, &edited, T0 + 900_000, "after the edit");
    m["u"] = json!({"_id": UID, "username": "alice"});
    for key in ["ts", "_updatedAt"] {
        m[key] = json!(iso(T0 + 900_000));
    }
    let mut history = w.rooms.history.lock().unwrap();
    history.get_mut(QUIET).unwrap().push((T0 + 900_000, m));
    drop(history);
    // By a server whose clock is an hour behind this one.
    let at = rocketchat::RcDate::now().timestamp_millis() - 3_600_000;
    w.trash.lock().unwrap().push((deleted.clone(), at));
    let before = w.mock.requests_to("POST", SEND).len();
    assert_eq!(retry(&room, &edited), Ok(()));
    let t = obs.wait_timeline("the edited one", |t| is_sent(t, &edited));
    assert!(format!("{:?}", row(&t, &edited).unwrap().body).contains("after the edit"));
    assert_eq!(retry(&room, &deleted), Ok(()));
    obs.wait_timeline("the deleted one goes", |t| row(t, &deleted).is_none());
    assert_eq!(w.mock.requests_to("POST", SEND).len(), before);
    let rooms = w.rooms.clone();
    w.mock.route_fn("POST", SEND, move |q| rooms.send_reply(q));
    assert_eq!(retry(&room, &missing), Ok(()));
    obs.wait_timeline("the missing one", |t| is_sent(t, &missing));
    assert_eq!(w.mock.requests_to("POST", SEND).len(), before + 1);
}

/// The message arrived, its answer did not, the process ended, and it was
/// deleted on another device: it does not come back by itself, also where this
/// device's clock is an hour ahead of the server's.
#[test]
fn what_was_deleted_meanwhile_does_not_come_back_by_itself() {
    let mut w = world("unsent-deleted");
    let r = w.run();
    let (room, _obs) = look_at(&r, QUIET);
    w.mock.route_fn("POST", SEND, |_| Reply::hang());
    let id = send(&room, "deleted meanwhile").unwrap();
    wait_until("the send", || w.sends(&id) == 1);
    w.wait_kept(&id);
    w.killed();
    drop((room, r));

    let at = rocketchat::RcDate::now().timestamp_millis() - 3_600_000;
    w.trash.lock().unwrap().push((id.clone(), at));
    let rooms = w.rooms.clone();
    w.mock.route_fn("POST", SEND, move |q| rooms.send_reply(q));
    let r = w.run();
    let (room, obs) = look_at(&r, QUIET);
    obs.wait_timeline("it goes", |t| row(t, &id).is_none());
    assert_eq!(w.sends(&id), 1);
    // The next one of the room goes out.
    let next = send(&room, "still here").unwrap();
    obs.wait_timeline("the next one", |t| is_sent(t, &next));
}

/// While the server cannot say whether it has the message, it waits for the
/// next try and nothing is sent.
#[test]
fn a_retry_without_an_answer_sends_nothing() {
    let mut w = world("unsent-no-answer");
    let r = w.run();
    let (room, _obs) = look_at(&r, QUIET);
    w.mock.route("POST", SEND, unclear());
    let id = send(&room, "unsure").unwrap();
    w.wait_failed(&id);
    w.killed();
    drop((room, r));
    let r = w.run();
    let (room, obs) = look_at(&r, QUIET);
    back(&room, &id, true);
    w.mock.route("GET", LOOK, Reply::cut());
    let before = w.mock.requests_to("POST", SEND).len();
    assert_eq!(retry(&room, &id), Ok(()));
    obs.wait_timeline("it waits", |t| {
        waits(t, &id) && row(t, &id).is_some_and(|r| r.maybe_sent)
    });
    assert_eq!(w.mock.requests_to("POST", SEND).len(), before);
}

/// The drafts of a room and a thread are back, in the list also when the room
/// was not opened. The text of a sent message is no draft any more. In an
/// encrypted room nothing of the text is on the disk.
#[test]
fn drafts_come_back_and_those_of_an_encrypted_room_do_not() {
    let mut w = world("unsent-drafts");
    let _threads = ThreadRoutes::install(&w.mock, &w.rooms);
    let r = w.run();
    let (quiet, _o1) = look_at(&r, QUIET);
    let (other, obs) = look_at(&r, OTHER);
    let secret = open(&r.account, ENC, &RoomRec::new()).unwrap();
    let parent = mid(THREADS, 0);
    let thread = open_thread(&r.account, THREADS, &parent, &RoomRec::new()).unwrap();
    quiet.set_draft("half a thought".to_owned());
    thread.set_draft("half a reply".to_owned());
    secret.set_draft("sealed-draft-marker".to_owned());
    other.set_draft("soon sent ".to_owned());
    let id = send(&other, "soon sent").unwrap();
    obs.wait_timeline("sent", |t| is_sent(t, &id));
    // Queued before this answer, so written with it.
    assert_eq!(draft(&other), "");
    wait_until("the drafts on the disk", || {
        w.on_disk("half a thought") && w.on_disk("half a reply")
    });
    assert!(!w.on_disk("sealed-draft-marker"));
    w.killed();
    assert!(!w.on_disk("sealed-draft-marker"));
    drop((quiet, other, secret, thread, r));

    let r = w.run();
    let list = r.rec.wait_list("the mark in the list", |l| {
        let mut rows = l.sections.iter().flat_map(|s| &s.rooms);
        rows.any(|r| r.rid == QUIET && r.has_draft)
    });
    let marked: Vec<&str> = list
        .sections
        .iter()
        .flat_map(|s| &s.rooms)
        .filter(|r| r.has_draft)
        .map(|r| r.rid.as_str())
        .collect();
    assert!(
        !marked.contains(&OTHER) && !marked.contains(&ENC),
        "{marked:?}"
    );
    let (quiet, _o1) = look_at(&r, QUIET);
    assert_eq!(draft(&quiet), "half a thought");
    let thread = open_thread(&r.account, THREADS, &parent, &RoomRec::new()).unwrap();
    assert_eq!(draft(&thread), "half a reply");
    let secret = open(&r.account, ENC, &RoomRec::new()).unwrap();
    assert_eq!(draft(&secret), "");
}

/// A command that fails after its room or thread was left is the draft there
/// again, also over the end of the process. Red without `give_back` in
/// `commands::done`.
#[test]
fn a_command_that_fails_is_a_draft_again() {
    let mut w = world("unsent-command");
    let _threads = ThreadRoutes::install(&w.mock, &w.rooms);
    let run = commands(&w);
    let r = w.run();
    let (quiet, _o) = look_at(&r, QUIET);
    let parent = mid(THREADS, 0);
    let thread = open_thread(&r.account, THREADS, &parent, &RoomRec::new()).unwrap();
    let gate = Gate::new();
    for _ in 0..2 {
        run.push(command_refused().held(&gate));
    }
    let answers = [
        command_under_way(&w, &quiet, "/shrug in-the-room"),
        command_under_way(&w, &thread, "/shrug in-the-thread"),
    ];
    quiet.detach();
    thread.detach();
    gate.open();
    for a in answers {
        assert!(a.recv_timeout(support::mock_rc::WAIT).unwrap().is_err());
    }
    wait_marked(&r, QUIET);
    let drafts = |r: &Run| {
        let quiet = open(&r.account, QUIET, &RoomRec::new()).unwrap();
        let threads = open(&r.account, THREADS, &RoomRec::new()).unwrap();
        let thread = open_thread(&r.account, THREADS, &parent, &RoomRec::new()).unwrap();
        [draft(&quiet), draft(&thread), draft(&threads)]
    };
    let want = ["/shrug in-the-room", "/shrug in-the-thread", ""];
    assert_eq!(drafts(&r), want);
    wait_until("the drafts on the disk", || {
        w.on_disk("in-the-room") && w.on_disk("in-the-thread")
    });
    w.killed();
    drop((quiet, thread, r));
    let r = w.run();
    wait_marked(&r, QUIET);
    assert_eq!(drafts(&r), want);
}

/// A command that ran leaves no draft; a failed one stands in front of what
/// was typed since; one refused before a request too, and one whose text the
/// host left as the draft is not doubled.
#[test]
fn only_a_failed_command_is_a_draft() {
    let w = world("unsent-command-ends");
    let run = commands(&w);
    let r = w.run();
    let (room, _o) = look_at(&r, QUIET);
    assert_eq!(command(&room, "/shrug done"), Ok(()));
    assert_eq!(draft(&room), "");
    let gate = Gate::new();
    run.push(command_refused().held(&gate));
    let answer = command_under_way(&w, &room, "/shrug first");
    room.set_draft("typed since".to_owned());
    gate.open();
    let answer = answer.recv_timeout(support::mock_rc::WAIT).unwrap();
    assert!(answer.is_err());
    assert_eq!(draft(&room), "/shrug first\ntyped since");
    room.set_draft("typed since".to_owned());
    assert!(command(&room, "/nosuch here").is_err());
    assert_eq!(draft(&room), "/nosuch here\ntyped since");
    room.set_draft(" /nosuch here ".to_owned());
    assert!(command(&room, "/nosuch here").is_err());
    assert_eq!(draft(&room), " /nosuch here ");
}

/// A suspension ends the calls that wait: their texts are drafts, in order.
#[test]
fn commands_that_waited_for_their_turn_are_drafts() {
    let w = world("unsent-command-suspended");
    let run = commands(&w);
    let r = w.run();
    let (room, _o) = look_at(&r, QUIET);
    let gate = Gate::new();
    run.push(Reply::json(200, json!({"success": true})).held(&gate));
    let running = command_under_way(&w, &room, "/shrug running");
    let mut waiting = Vec::new();
    for text in ["/shrug second", "/shrug third"] {
        let (tx, rx) = std::sync::mpsc::channel();
        let room = room.clone();
        std::thread::spawn(move || {
            let _ = tx.send(command(&room, text));
        });
        // Queued before the next one.
        assert!(rx.recv_timeout(WINDOW).is_err());
        waiting.push(rx);
    }
    let rk = r.rk.clone();
    call("suspend", async move { rk.suspend().await }).unwrap();
    for a in waiting {
        let a = a.recv_timeout(support::mock_rc::WAIT).unwrap();
        assert_eq!(a, Err(FfiError::NotConnected));
    }
    assert_eq!(draft(&room), "/shrug second\n/shrug third");
    gate.open();
    let running = running.recv_timeout(support::mock_rc::WAIT).unwrap();
    assert_eq!(running, Ok(()));
    assert_eq!(draft(&room), "/shrug second\n/shrug third");
}

/// A sign-out while a command runs leaves no draft of it: not at once, not
/// when its answer comes into the next session of the same user.
#[test]
fn a_command_that_ends_after_a_sign_out_is_no_draft() {
    let w = world("unsent-command-signout");
    let run = commands(&w);
    let r = w.run();
    let (room, _o) = look_at(&r, QUIET);
    let gate = Gate::new();
    run.push(command_refused().held(&gate));
    let answer = command_under_way(&w, &room, "/shrug signed-out-marker");
    let a = r.account.clone();
    call("logout", async move { a.logout(false).await }).unwrap();
    let answer = answer.recv_timeout(support::mock_rc::WAIT).unwrap();
    assert_eq!(answer, Err(FfiError::NotSignedIn));
    wait_until("the sign-in options", || {
        let login = r.account.state().login;
        login.is_some_and(|l| l.options.is_some())
    });
    sign_in(&r.account, &r.rec);
    let (room, _o) = look_at(&r, QUIET);
    gate.open();
    std::thread::sleep(WINDOW);
    assert_eq!(draft(&room), "");
    // Written after it: the disk had its turn.
    let (other, _o) = look_at(&r, OTHER);
    other.set_draft("plain-draft".to_owned());
    wait_until("the other draft", || w.on_disk("plain-draft"));
    assert!(!w.on_disk("signed-out-marker"));
}

/// A command refused in an encrypted room is a draft of this process only:
/// nothing of it is on the disk.
#[test]
fn a_command_of_an_encrypted_room_stays_off_the_disk() {
    let mut w = world("unsent-command-sealed");
    commands(&w);
    let r = w.run();
    let secret = open(&r.account, ENC, &RoomRec::new()).unwrap();
    assert!(command(&secret, "/shrug sealed-command-marker").is_err());
    assert_eq!(draft(&secret), "/shrug sealed-command-marker");
    let (other, _o) = look_at(&r, OTHER);
    other.set_draft("plain-draft".to_owned());
    wait_until("the other draft", || w.on_disk("plain-draft"));
    assert!(!w.on_disk("sealed-command-marker"));
    w.killed();
    drop((secret, other, r));
    let r = w.run();
    let (other, _o) = look_at(&r, OTHER);
    assert_eq!(draft(&other), "plain-draft");
    let secret = open(&r.account, ENC, &RoomRec::new()).unwrap();
    assert_eq!(draft(&secret), "");
}

/// A host that did not ask for it finds its drafts as it left them.
#[test]
fn a_host_that_does_not_ask_gets_no_command_back() {
    let w = world("unsent-command-off");
    let run = commands(&w);
    let r = run_with(&w.dirs, &w.store, KeepUnsent::default());
    r.rec.wait("online", |s| {
        s.states.last().filter(|s| online(s)).map(|_| ())
    });
    let (room, _o) = look_at(&r, QUIET);
    run.push(command_refused());
    assert!(command(&room, "/shrug refused").is_err());
    assert!(command(&room, "/nosuch here").is_err());
    assert_eq!(draft(&room), "");
}

/// A room that turns encrypted loses what stood on the disk of it, in the
/// bytes of the files too.
#[test]
fn a_room_that_turns_encrypted_loses_its_rows() {
    let w = world("unsent-turns");
    let r = w.run();
    let turns = |rid: &str, marker: &str| {
        wait_until("on the disk", || w.on_disk(marker));
        w.mock.stream(
            "stream-notify-user",
            &format!("{UID}/rooms-changed"),
            json!(["updated", room_event(rid, json!({"encrypted": true}))]),
        );
        wait_until("gone from the disk", || !w.on_disk(marker));
    };
    // One at a time: each has its own reason to overwrite the freed pages.
    let (quiet, _o1) = look_at(&r, QUIET);
    w.mock.route("POST", SEND, Reply::cut());
    send(&quiet, "message-marker-one").unwrap();
    turns(QUIET, "message-marker-one");
    let (other, _o2) = look_at(&r, OTHER);
    other.set_draft("draft-marker-two".to_owned());
    turns(OTHER, "draft-marker-two");
}

/// Without the host's word nothing is written, and what an earlier process
/// kept is deleted and not shown.
#[test]
fn a_host_that_does_not_ask_keeps_nothing() {
    let mut w = world("unsent-off");
    let r = w.run();
    let (room, _obs) = look_at(&r, QUIET);
    w.mock.route("POST", SEND, unclear());
    let id = send(&room, "kept-marker").unwrap();
    w.wait_kept(&id);
    w.killed();
    assert!(w.on_disk("kept-marker"));
    drop((room, r));

    let r = run_with(&w.dirs, &w.store, KeepUnsent::default());
    r.rec.wait("online", |s| {
        s.states.last().filter(|s| online(s)).map(|_| ())
    });
    let (room, obs) = look_at(&r, QUIET);
    assert!(row(&room.snapshot(), &id).is_none());
    wait_until("deleted", || !w.on_disk("kept-marker"));
    let id = send(&room, "unkept-marker").unwrap();
    room.set_draft("undrafted-marker".to_owned());
    obs.wait_timeline("failed", |t| {
        row(t, &id).is_some_and(|r| matches!(r.delivery, Delivery::Failed { .. }))
    });
    assert_eq!(draft(&room), "undrafted-marker");
    let rk = r.rk.clone();
    call("suspend", async move { rk.suspend().await }).unwrap();
    assert!(!w.on_disk("unkept-marker") && !w.on_disk("undrafted-marker"));
}

/// The server ends the session: the sign-in screen says how much went, the
/// files are gone, and the next user finds nothing of it.
#[test]
fn a_session_the_server_ends_says_what_it_drops() {
    let w = world("unsent-forced");
    let r = w.run();
    let (room, _obs) = look_at(&r, QUIET);
    w.mock.route("POST", SEND, Reply::cut());
    let id = send(&room, "forced-marker").unwrap();
    room.set_draft("forced-draft".to_owned());
    wait_until("on the disk", || w.on_disk("forced-draft"));
    let dir = saved_dir(&w.dirs, &w.sid);
    w.mock.stream(
        "stream-notify-user",
        &format!("{UID}/force_logout"),
        json!([{}]),
    );
    let s = r
        .rec
        .wait_state("signed out", signed_out(SignedOutReason::ForceLogout));
    assert_eq!(
        s.login.unwrap().lost,
        Some(LostUnsent {
            messages: 1,
            drafts: 1
        })
    );
    wait_until("the files gone", || {
        !dir.join(rustket_core::cache::FILE_NAME).exists()
    });
    w.mock.set_user("u-next");
    r.rec.wait_state("the sign-in options", |s| {
        s.login.as_ref().is_some_and(|l| l.options.is_some())
    });
    sign_in(&r.account, &r.rec);
    let (room, _obs) = look_at(&r, QUIET);
    assert!(row(&room.snapshot(), &id).is_none());
    assert_eq!(draft(&room), "");
    // Signing out oneself says nothing of it.
    room.set_draft("own".to_owned());
    let a = r.account.clone();
    call("logout", async move { a.logout(false).await }).unwrap();
    let s = r.account.state();
    assert_eq!(s.phase, AccountPhase::SignedOut { reason: None });
    assert_eq!(s.login.unwrap().lost, None);
}

fn unsent(r: &Run) -> Unsent {
    let a = r.account.clone();
    call("unsent", async move { a.unsent().await }).unwrap()
}

/// What a sign-out would delete, asked before it: a message that waits and
/// one behind it, the drafts of a room, of a thread and of an encrypted room, a
/// failed upload. Asking changes nothing. The session's end tells the same
/// numbers of messages and drafts, and then there is nothing more.
#[test]
fn what_a_sign_out_would_delete_is_counted() {
    let w = world("unsent-count");
    let _threads = ThreadRoutes::install(&w.mock, &w.rooms);
    let r = w.run();
    assert_eq!(unsent(&r), Unsent::default());
    let (quiet, quiet_obs) = look_at(&r, QUIET);
    let secret = open(&r.account, ENC, &RoomRec::new()).unwrap();
    let thread = open_thread(&r.account, THREADS, &mid(THREADS, 0), &RoomRec::new()).unwrap();
    // Counted at once: the call comes after what was typed before it.
    quiet.set_draft("half a thought".to_owned());
    assert_eq!(unsent(&r).drafts, 1);
    thread.set_draft("half a reply".to_owned());
    secret.set_draft("half a secret".to_owned());
    assert_eq!(unsent(&r).drafts, 3);

    let (other, obs) = look_at(&r, OTHER);
    w.mock.route("POST", SEND, Reply::cut());
    let waiting = send(&other, "waits").unwrap();
    obs.wait_timeline("it waits", |t| waits(t, &waiting));
    w.mock.route("POST", SEND, Reply::hang());
    send(&other, "on its way").unwrap();
    assert_eq!(unsent(&r).messages, 2);

    w.mock.route(
        "POST",
        &format!("/api/v1/rooms.media/{QUIET}"),
        Reply::json(400, json!({"success": false, "error": "error-not-allowed"})),
    );
    let path = Path::new(&dirs("unsent-count-files").cache_dir).join("report.pdf");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "x").unwrap();
    let file = FileToSend {
        path: path.to_string_lossy().into_owned(),
        name: "report.pdf".to_owned(),
        mime: None,
        width: None,
        height: None,
    };
    let up = quiet.clone();
    call("send_file", async move {
        up.send_file(file, FileOptions::default()).await
    })
    .unwrap();
    quiet_obs.wait_uploads("failed", |u| {
        u.iter()
            .any(|u| matches!(u.state, UploadState::Failed { .. }))
    });
    let all = Unsent {
        messages: 2,
        drafts: 3,
        files: 1,
    };
    assert_eq!(unsent(&r), all);
    assert_eq!(unsent(&r), all);

    w.mock.stream(
        "stream-notify-user",
        &format!("{UID}/force_logout"),
        json!([{}]),
    );
    let s = r
        .rec
        .wait_state("signed out", signed_out(SignedOutReason::ForceLogout));
    assert_eq!(
        s.login.unwrap().lost,
        Some(LostUnsent {
            messages: all.messages,
            drafts: all.drafts
        })
    );
    assert_eq!(unsent(&r), Unsent::default());
}

/// Asked right after a start, before anything was opened: what an earlier
/// process left counts.
#[test]
fn what_an_earlier_process_left_is_counted() {
    let mut w = world("unsent-count-kept");
    let r = w.run();
    let (room, _obs) = look_at(&r, QUIET);
    room.set_draft("kept-draft".to_owned());
    wait_until("the draft on the disk", || w.on_disk("kept-draft"));
    w.killed();
    drop((room, r));
    let r = run_with(&w.dirs, &w.store, KeepUnsent::ALL);
    // Until the token is read there may be some.
    r.rec.wait("signed in", |s| {
        s.states
            .last()
            .filter(|s| s.phase == AccountPhase::SignedIn)
            .map(|_| ())
    });
    assert_eq!(unsent(&r).drafts, 1);
}

/// Uploads the end of the process cut off are told once, with the room's name
/// and, unless the room is encrypted, the file's; never its path.
#[test]
fn a_cut_upload_is_told_once() {
    let mut w = world("unsent-upload");
    let r = w.run();
    let (room, obs) = look_at(&r, QUIET);
    w.mock.route(
        "POST",
        &format!("/api/v1/rooms.media/{QUIET}"),
        Reply::hang(),
    );
    let dir = dirs("unsent-files").cache_dir;
    let path = Path::new(&dir).join("folder-marker");
    std::fs::create_dir_all(&path).unwrap();
    let path = path.join("report.pdf");
    std::fs::write(&path, "x").unwrap();
    let file = FileToSend {
        path: path.to_string_lossy().into_owned(),
        name: "report.pdf".to_owned(),
        mime: None,
        width: None,
        height: None,
    };
    let up = room.clone();
    call("send_file", async move {
        up.send_file(file, FileOptions::default()).await
    })
    .unwrap();
    obs.wait_uploads("running", |u| !u.is_empty());
    wait_until("on the disk", || w.on_disk("report.pdf"));
    assert!(!w.on_disk("folder-marker"));
    w.killed();
    drop((room, r));

    // A process that ends before it told it leaves it to the next.
    let r = w.run();
    r.rec.wait("the notice", |s| {
        s.notices.contains(&AccountNotice::UploadsCut).then_some(())
    });
    // Written again after the read took it off the disk.
    wait_look(&w.dirs, &w.sid, |dir| {
        let kept: Result<String, _> = complete_cache(dir, UID)?.query_row(
            "SELECT value FROM meta WHERE key = 'interrupted_uploads'",
            [],
            |r| r.get(0),
        );
        kept.map(drop).map_err(|e| e.to_string())
    });
    w.killed();
    drop(r);
    let r = w.run();
    r.rec.wait("the notice again", |s| {
        s.notices.contains(&AccountNotice::UploadsCut).then_some(())
    });
    let told = cut_uploads(&r);
    assert_eq!(told.len(), 1);
    assert_eq!((told[0].rid.as_str(), &told[0].tmid), (QUIET, &None));
    assert_eq!(told[0].file.as_deref(), Some("report.pdf"));
    assert!(told[0].room_name.as_ref().is_some_and(|n| !n.is_empty()));
    assert!(cut_uploads(&r).is_empty(), "told twice");
    drop(r);
    let r = w.run();
    assert!(cut_uploads(&r).is_empty(), "told again by the next process");
    let seen = r.rec.seen.lock().unwrap();
    assert!(!seen.notices.contains(&AccountNotice::UploadsCut));
}

/// Saved rooms may not know yet that a room was encrypted since: a retry
/// before the load is refused, and the row stays.
#[test]
fn nothing_is_sent_again_on_saved_data() {
    let mut w = world("unsent-saved");
    let r = w.run();
    let (room, _obs) = look_at(&r, QUIET);
    w.mock.route("POST", SEND, Reply::cut());
    let id = send(&room, "for later").unwrap();
    w.wait_kept(&id);
    w.killed();
    drop((room, r));
    w.mock.refuse(true);
    let r = run_with(&w.dirs, &w.store, KeepUnsent::ALL);
    r.rec.wait_state("saved data", |s| s.saved_data.is_some());
    let obs = RoomRec::new();
    let room = open(&r.account, QUIET, &obs).unwrap();
    obs.wait_timeline("the row", |t| row(t, &id).is_some());
    assert!(matches!(retry(&room, &id), Err(FfiError::Network { .. })));
    let t = room.snapshot();
    assert!(waits(&t, &id) && row(&t, &id).unwrap().maybe_sent);
}

/// A room that loads again while the account is connected keeps the row that
/// came back, once and at its place, and its retry goes out before the page
/// is there. Red with the retry refused while the room's rows are not trusted
/// (`saved_rows`), and with a reload that drops the pending rows too.
#[test]
fn a_reload_keeps_the_row_and_its_retry() {
    let mut w = world("unsent-reload");
    let r = w.run();
    let (room, _obs) = look_at(&r, QUIET);
    let rooms = w.rooms.clone();
    w.mock.route("POST", SEND, refused());
    let id = send(&room, "through a reload").unwrap();
    w.wait_failed(&id);
    wait_until("failed", || failure(&room, &id).is_some());
    w.killed();
    drop((room, r));
    w.mock.route_fn("POST", SEND, move |q| rooms.send_reply(q));

    let r = w.run();
    let (room, obs) = look_at(&r, QUIET);
    wait_until("the row is back", || row(&room.snapshot(), &id).is_some());
    let ids = |t: &rustket_ffi::TimelineSnapshot| -> Vec<String> {
        t.rows.iter().map(|r| r.id.clone()).collect()
    };
    let before = ids(&room.snapshot());
    let page = Gate::new();
    *w.rooms.history_gate.lock().unwrap() = Some(page.clone());
    w.mock.stream(
        "stream-notify-room",
        &format!("{QUIET}/messagesImported"),
        json!([]),
    );
    let t = obs.wait_timeline("the rows from before the reload", |t| t.saved_rows);
    assert_eq!(ids(&t), before);
    assert!(r.account.state().saved_data.is_none());
    assert_eq!(retry(&room, &id), Ok(()));
    wait_until("sent before the page", || is_sent(&room.snapshot(), &id));
    page.open();
    wait_until("the page", || {
        let t = room.snapshot();
        t.first_page_loaded && !t.saved_rows
    });
    let t = room.snapshot();
    assert_eq!(t.rows.iter().filter(|r| r.id == id).count(), 1);
    assert!(is_sent(&t, &id));
    // The refused one and the retry.
    assert_eq!(w.sends(&id), 2);
}

/// A room that was encrypted once: also after the person's yes to readable
/// text neither the message nor the draft is on the disk, and the next start
/// shows none of them. Red with `persistable` and `room_plaintext_on_disk`
/// taking the yes for a word about the disk.
#[test]
fn a_yes_to_readable_text_is_none_to_the_disk() {
    use rustket_ffi::{SendAvailability, UnencryptedReason};
    let mut w = world("unsent-agreed");
    let r = w.run();
    let (room, obs) = look_at(&r, QUIET);
    let says = |encrypted: bool| {
        let mut e = room_event(QUIET, json!({"encrypted": encrypted}));
        let at = e["_updatedAt"]["$date"].as_i64().unwrap() + i64::from(!encrypted);
        e["_updatedAt"] = json!({"$date": at});
        w.mock.stream(
            "stream-notify-user",
            &format!("{UID}/rooms-changed"),
            json!(["updated", e]),
        );
    };
    says(true);
    obs.wait_timeline("encrypted", |t| t.header.encryption.encrypted);
    says(false);
    let why = UnencryptedReason::RoomOff;
    obs.wait_timeline(
        "asked",
        |t| matches!(t.header.send, SendAvailability::AskUnencrypted { why: w, .. } if w == why),
    );
    let a = room.clone();
    call("write_unencrypted", async move {
        a.write_unencrypted(why).await
    })
    .unwrap();
    w.mock.route("POST", SEND, unclear());
    let id = send(&room, "agreed-message").unwrap();
    wait_until("failed", || failure(&room, &id).is_some());
    room.set_draft("agreed-draft".to_owned());
    assert_eq!(draft(&room), "agreed-draft");
    // Another room's draft, written after them, shows that the disk had its turn.
    let (other, _o) = look_at(&r, OTHER);
    other.set_draft("plain-draft".to_owned());
    wait_until("the other draft", || w.on_disk("plain-draft"));
    assert!(!w.on_disk("agreed-message") && !w.on_disk("agreed-draft"));
    w.killed();
    drop((room, other, r));

    let r = w.run();
    let (other, _o) = look_at(&r, OTHER);
    assert_eq!(draft(&other), "plain-draft");
    let (room, _obs) = look_at(&r, QUIET);
    assert_eq!(draft(&room), "");
    assert!(row(&room.snapshot(), &id).is_none());
}

fn kept(a: &Arc<Account>) -> Result<Vec<KeptMessage>, FfiError> {
    let a = a.clone();
    call("kept_messages", async move { a.kept_messages().await })
}

/// The same where it is not known yet whether a send has failed.
fn kept_so_far(a: &Arc<Account>) -> Result<Vec<KeptMessage>, FfiError> {
    kept(a).map(not_judged)
}

fn not_judged(mut list: Vec<KeptMessage>) -> Vec<KeptMessage> {
    for m in &mut list {
        m.failed = false;
    }
    list
}

fn in_quiet(id: &str, on_disk: bool) -> KeptMessage {
    KeptMessage {
        rid: QUIET.to_owned(),
        id: id.to_owned(),
        on_disk,
        room_gone: false,
        room_name: None,
        settled: false,
        tmid: None,
        failed: false,
    }
}

fn settled(id: &str) -> KeptMessage {
    KeptMessage {
        settled: true,
        ..in_quiet(id, false)
    }
}

fn gone(id: &str, name: Option<&str>) -> KeptMessage {
    KeptMessage {
        room_gone: true,
        room_name: name.map(str::to_owned),
        ..in_quiet(id, false)
    }
}

fn subscription_event(w: &World, change: &str, rid: &str) {
    w.mock.stream(
        "stream-notify-user",
        &format!("{UID}/subscriptions-changed"),
        json!([change, sub_event(rid)]),
    );
}

fn count(r: &Run) -> u64 {
    r.account.state().kept_revision
}

fn lists_quiet(a: &Arc<Account>) -> bool {
    let list = a.room_list();
    let mut rooms = list.sections.iter().flat_map(|s| &s.rooms);
    rooms.any(|r| r.rid == QUIET)
}

fn send_as(room: &Arc<Room>, text: &str, id: &str) -> Result<String, FfiError> {
    let (r, text) = (room.clone(), text.to_owned());
    let options = SendOptions {
        id: Some(id.to_owned()),
        ..SendOptions::default()
    };
    call("send", async move { r.send(text, options).await })
}

fn says_encrypted(w: &World, rid: &str) {
    w.mock.stream(
        "stream-notify-user",
        &format!("{UID}/rooms-changed"),
        json!(["updated", room_event(rid, json!({"encrypted": true}))]),
    );
}

/// `kept_messages` names what the server has not confirmed: kept alone,
/// without a draft, over a suspension and the end of the process; not on the
/// disk once its room is encrypted, nor for a host that keeps no messages.
#[test]
fn kept_messages_are_named_with_what_the_disk_holds() {
    let mut w = world("unsent-kept");
    let messages = KeepUnsent {
        messages: true,
        ..KeepUnsent::default()
    };
    let online = |r: &Run| {
        r.rec
            .wait_state("online", |s| online(s) && s.saved_data.is_none());
    };
    let r = run_with(&w.dirs, &w.store, messages);
    online(&r);
    let (room, _obs) = look_at(&r, QUIET);
    assert_eq!(kept(&r.account), Ok(Vec::new()));
    w.mock.route("POST", SEND, unclear());
    let id = send(&room, "kept-marker").unwrap();
    room.set_draft("draft-marker".to_owned());
    assert_eq!(kept_so_far(&r.account), Ok(vec![in_quiet(&id, true)]));
    let rk = r.rk.clone();
    call("suspend", async move { rk.suspend().await }).unwrap();
    assert_eq!(r.account.state().phase, AccountPhase::Suspended);
    assert_eq!(kept_so_far(&r.account), Ok(vec![in_quiet(&id, true)]));
    w.killed();
    assert!(!w.on_disk("draft-marker"));
    drop((room, r));

    let r = run_with(&w.dirs, &w.store, messages);
    // `Storage` while the token is still being read.
    wait_until("the saved data", || kept(&r.account).is_ok());
    assert_eq!(kept_so_far(&r.account), Ok(vec![in_quiet(&id, true)]));
    online(&r);
    let (room, _obs) = look_at(&r, QUIET);
    says_encrypted(&w, QUIET);
    wait_until("off the disk", || {
        kept_so_far(&r.account) == Ok(vec![in_quiet(&id, false)])
    });
    let a = room.clone();
    a.discard(id.clone());
    // Known to have been there, for this process.
    wait_until("discarded", || kept(&r.account) == Ok(vec![settled(&id)]));
    drop((room, a, r));

    let r = run_with(&w.dirs, &w.store, KeepUnsent::default());
    online(&r);
    let (room, _obs) = look_at(&r, OTHER);
    let id = send(&room, "for this process").unwrap();
    let told = kept(&r.account).unwrap();
    assert_eq!((told.len(), &told[0].id), (1, &id));
    assert!(!told[0].on_disk);
}

/// The same id twice is one message, whether it is on its way, sent, waiting
/// or failed; an id of another form, of another room's message or of somebody
/// else's is refused and makes nothing. Red without `is_held`.
#[test]
fn the_same_id_twice_is_one_message() {
    let w = world("unsent-same-id");
    let r = w.run();
    let (room, _obs) = look_at(&r, QUIET);
    let (other, _o) = look_at(&r, OTHER);
    let refused = Err(FfiError::Refused {
        refusal: Refusal::MessageIdRefused,
    });
    let theirs = new_message_id();
    let m = message(QUIET, &theirs, now_ms(), (BOB, "bob"), "theirs");
    w.mock.stream("stream-room-messages", QUIET, json!([m]));
    wait_until("bob's", || row(&room.snapshot(), &theirs).is_some());
    for id in ["", "not-an-id", &"x".repeat(1 << 20), &theirs] {
        assert_eq!(send_as(&room, "a text", id), refused);
    }

    let id = new_message_id();
    let gate = Gate::new();
    *w.rooms.send_gate.lock().unwrap() = Some(gate.clone());
    assert_eq!(send_as(&room, "once", &id), Ok(id.clone()));
    assert_eq!(send_as(&room, "once", &id), Ok(id.clone()));
    assert_eq!(send_as(&other, "once", &id), refused);
    gate.open();
    wait_until("sent", || is_sent(&room.snapshot(), &id));
    assert_eq!(send_as(&room, "once", &id), Ok(id.clone()));
    assert_eq!(send_as(&other, "once", &id), refused);

    w.mock.route("POST", SEND, unclear());
    let failed = new_message_id();
    assert_eq!(send_as(&room, "fails", &failed), Ok(failed.clone()));
    wait_until("failed", || failure(&room, &failed).is_some());
    assert_eq!(send_as(&room, "fails", &failed), Ok(failed.clone()));

    w.mock.shut();
    r.rec.wait("offline", |s| {
        s.states.last().filter(|s| !online(s)).map(|_| ())
    });
    let waiting = new_message_id();
    for _ in 0..2 {
        assert_eq!(send_as(&other, "waits", &waiting), Ok(waiting.clone()));
    }
    let kept: Vec<String> = kept(&r.account)
        .unwrap()
        .into_iter()
        .map(|m| m.id)
        .collect();
    assert_eq!(kept, [failed.clone(), waiting]);
    assert_eq!((w.sends(&id), w.sends(&failed)), (1, 1));
}

/// Sent by an earlier process and not on the page yet: the server refuses the
/// second one with its id, and has the message. Red without the look at a
/// refusal of an id the host gave (failed, "not sent").
#[test]
fn an_id_the_server_has_already_is_that_message() {
    let w = world("unsent-had-id");
    let r = w.run();
    let (room, _obs) = look_at(&r, QUIET);
    let id = new_message_id();
    let m = message(QUIET, &id, now_ms(), (UID, "alice"), "of before");
    let found = json!({"message": m, "success": true});
    w.mock.route("GET", LOOK, Reply::json(200, found));
    w.mock.route("POST", SEND, refused());
    assert_eq!(send_as(&room, "of before", &id), Ok(id.clone()));
    wait_until("sent", || is_sent(&room.snapshot(), &id));
    assert_eq!(w.sends(&id), 1);
}

/// The same when the process that was given the id ends before it could send:
/// that the host gave it is not on the disk. Red without `given` in
/// `came_back` (failed, "not sent").
#[test]
fn an_id_the_server_has_already_is_found_by_the_next_process() {
    let mut w = world("unsent-had-id-later");
    let id = new_message_id();
    let m = message(QUIET, &id, now_ms(), (UID, "alice"), "of before");
    let found = json!({"message": m, "success": true});
    w.mock.route("GET", LOOK, Reply::json(200, found));
    w.mock.route("POST", SEND, refused());
    let r = w.run();
    let (room, _obs) = look_at(&r, QUIET);
    w.mock.shut();
    r.rec.wait("offline", |s| {
        s.states.last().filter(|s| !online(s)).map(|_| ())
    });
    assert_eq!(send_as(&room, "of before", &id), Ok(id.clone()));
    // Nothing of it left: not one that may have arrived.
    wait_look(&w.dirs, &w.sid, |dir| {
        let sql = "SELECT queued = 1 FROM outbox WHERE id = ?1";
        let row = complete_cache(dir, UID)?.query_row(sql, [&id], |r| r.get::<_, bool>(0));
        match row.map_err(|e| e.to_string())? {
            true => Ok(()),
            false => Err("on its way".to_owned()),
        }
    });
    w.killed();
    drop((room, r));
    w.mock.reopen();
    let r = w.run();
    let (room, _obs) = look_at(&r, QUIET);
    wait_until("sent", || is_sent(&room.snapshot(), &id));
    assert_eq!(w.sends(&id), 1);
}

/// The server refuses an id of the host's, and whether it has the message is
/// not found out: it may have been sent. Red without `SendError::Unclear`.
#[test]
fn a_refused_id_that_cannot_be_looked_up_may_have_been_sent() {
    let w = world("unsent-had-id-unclear");
    let r = w.run();
    let (room, _obs) = look_at(&r, QUIET);
    let id = new_message_id();
    let page = Reply::raw(502, "text/html", "<p>");
    w.mock.route("GET", LOOK, page);
    w.mock.route("POST", SEND, refused());
    assert_eq!(send_as(&room, "of before", &id), Ok(id.clone()));
    wait_until("failed", || failure(&room, &id).is_some());
    assert_eq!(failure(&room, &id).map(|(_, maybe)| maybe), Some(true));
}

fn now_ms() -> i64 {
    rocketchat::RcDate::now().timestamp_millis()
}

/// What an [`Asker`] was told: the kept messages, and the state after it.
type Told = (Result<Vec<KeptMessage>, FfiError>, AccountSnapshot);

/// Asks `kept_messages` in every call it gets, before it returns.
struct Asker {
    account: Arc<Account>,
    told: Mutex<Vec<Told>>,
}

impl Asker {
    fn ask(&self) {
        let told = kept(&self.account);
        let after = self.account.state();
        self.told.lock().unwrap().push((told, after));
    }

    fn saw(&self, f: impl Fn(&Told) -> bool) -> bool {
        self.told.lock().unwrap().iter().any(f)
    }
}

impl AccountObserver for Asker {
    fn on_state(&self, _: AccountSnapshot) -> Result<(), FfiError> {
        self.ask();
        Ok(())
    }

    fn on_room_list(&self, _: RoomListSnapshot) -> Result<(), FfiError> {
        self.ask();
        Ok(())
    }

    fn on_notice(&self, _: AccountNotice) -> Result<(), FfiError> {
        self.ask();
        Ok(())
    }
}

/// A host that asks at every change never finds the messages gone while the
/// state still shows their session: the server's end says `lost`, another
/// user's sign-in another `me`. Red without what the end counts (`count_lost`).
#[test]
fn an_empty_list_comes_with_the_end_of_its_session() {
    let w = world("unsent-told-end");
    let r = w.run();
    let (room, _obs) = look_at(&r, QUIET);
    w.mock.route("POST", SEND, unclear());
    let id = send(&room, "goes with the session").unwrap();
    let asker = Arc::new(Asker {
        account: r.account.clone(),
        told: Mutex::default(),
    });
    r.account.set_observer(Some(asker.clone()));
    wait_until("asked before the end", || {
        asker.saw(|(told, _)| told.as_ref().is_ok_and(|l| l.len() == 1))
    });
    w.mock.stream(
        "stream-notify-user",
        &format!("{UID}/force_logout"),
        json!([{}]),
    );
    wait_until("asked after the end", || {
        asker.saw(|(told, s)| {
            *told == Ok(Vec::new()) && matches!(s.phase, AccountPhase::SignedOut { .. })
        })
    });
    w.mock.set_user("u-next");
    wait_until("the sign-in options", || {
        let login = r.account.state().login;
        login.is_some_and(|l| l.options.is_some())
    });
    let a = r.account.clone();
    call("login", async move {
        a.login_password("next".to_owned(), "pw".to_owned()).await
    })
    .unwrap();
    wait_until("asked in the next session", || {
        asker.saw(|(told, s)| told.is_ok() && s.me.as_ref().is_some_and(|m| m.user_id == "u-next"))
    });
    let lost = LostUnsent {
        messages: 1,
        drafts: 0,
    };
    for (told, after) in asker.told.lock().unwrap().iter() {
        let there = told.clone().map(not_judged) == Ok(vec![in_quiet(&id, true)]);
        let ended = match &after.phase {
            AccountPhase::SignedOut { .. } => {
                after.login.as_ref().and_then(|l| l.lost.as_ref()) == Some(&lost)
            }
            _ => after.me.as_ref().is_none_or(|m| m.user_id == "u-next"),
        };
        assert!(there || ended, "{told:?} in {:?}", after.phase);
    }
}

/// Asks at every state, as [`Asker`]: whether the room of a message told as
/// gone was still listed after the answer.
struct Lister(Arc<Account>, Mutex<Vec<bool>>);

impl AccountObserver for Lister {
    fn on_state(&self, _: AccountSnapshot) -> Result<(), FfiError> {
        if kept(&self.0).is_ok_and(|l| l.iter().any(|m| m.room_gone)) {
            let listed = lists_quiet(&self.0);
            self.1.lock().unwrap().push(listed);
        }
        Ok(())
    }

    fn on_room_list(&self, _: RoomListSnapshot) -> Result<(), FfiError> {
        Ok(())
    }

    fn on_notice(&self, _: AccountNotice) -> Result<(), FfiError> {
        Ok(())
    }
}

/// The room goes with a failed message, one on its way and one waiting behind
/// it: all three stay named, off the disk and not counted by `unsent`, until
/// the server has them; the room's return changes nothing, the end of the
/// session ends it. Red without `Workspace::gone_unsent`.
#[test]
fn a_message_whose_room_went_is_named_until_the_server_has_it() {
    for arrives in [true, false] {
        let w = world("unsent-gone");
        let r = w.run();
        let (room, _obs) = look_at(&r, QUIET);
        w.rooms.send_fail.store(1, SeqCst);
        let failed = send(&room, "failed-marker").unwrap();
        wait_until("failed", || failure(&room, &failed).is_some());
        let gate = Gate::new();
        *w.rooms.send_gate.lock().unwrap() = Some(gate.clone());
        w.rooms.send_fail.store(usize::from(!arrives), SeqCst);
        let on_way = send(&room, "on-way-marker").unwrap();
        wait_until("on its way", || w.sends(&on_way) == 1);
        let waiting = send(&room, "waiting-marker").unwrap();
        let ids = [&failed, &on_way, &waiting];
        assert_eq!(
            kept(&r.account),
            Ok(ids
                .map(|id| KeptMessage {
                    failed: *id == failed,
                    ..in_quiet(id, true)
                })
                .to_vec())
        );
        let before = count(&r);
        let lister = Arc::new(Lister(r.account.clone(), Mutex::default()));
        r.account.set_observer(Some(lister.clone()));
        subscription_event(&w, "removed", QUIET);
        let all = Ok(ids.map(|id| gone(id, Some("quiet"))).to_vec());
        wait_until("gone", || kept(&r.account) == all);
        assert_eq!(count(&r), before + 1);
        assert_eq!(unsent(&r), Unsent::default());
        wait_until("asked at the state", || {
            !lister.1.lock().unwrap().is_empty()
        });
        r.account.set_observer(Some(r.rec.clone()));
        gate.open();
        if !arrives {
            std::thread::sleep(WINDOW);
            assert_eq!(kept(&r.account), all);
            // The server had it all the same: its copy comes.
            let copy = message(QUIET, &on_way, now_ms(), (UID, "alice"), "copy");
            w.mock.stream(
                "stream-room-messages",
                "__my_messages__",
                json!([copy, {"roomParticipant": false}]),
            );
        }
        let left = Ok([&failed, &waiting]
            .map(|id| gone(id, Some("quiet")))
            .to_vec());
        wait_until("arrived", || kept(&r.account) == left);
        assert!(!lister.1.lock().unwrap().contains(&true));
        let now = before + 2;
        assert_eq!(count(&r), now);
        wait_look(&w.dirs, &w.sid, |dir| {
            let sql = "SELECT count(*) FROM outbox";
            let rows = complete_cache(dir, UID)?.query_row(sql, [], |r| r.get::<_, i64>(0));
            match rows.map_err(|e| e.to_string())? {
                0 => Ok(()),
                n => Err(format!("{n} messages")),
            }
        });

        subscription_event(&w, "inserted", QUIET);
        wait_until("the room is back", || lists_quiet(&r.account));
        assert_eq!(kept(&r.account), left);
        assert_eq!(count(&r), now);
        w.mock.stream(
            "stream-notify-user",
            &format!("{UID}/force_logout"),
            json!([{}]),
        );
        let s = r
            .rec
            .wait_state("signed out", signed_out(SignedOutReason::ForceLogout));
        assert_eq!(s.kept_revision, now + 1);
        assert_eq!(s.login.unwrap().lost, None);
        assert_eq!(kept(&r.account), Ok(Vec::new()));
    }
}

/// A thread's message is named with its thread, one shown in the room too as
/// well, whatever became of it: on its way, waiting, failed, read by the next
/// process, over, and with its room gone; one of the room itself with none.
/// Seen red with the `tmid` of each kind left out of `tell_kept`. The parent's
/// row tells of a failed one without a row in the room, also in the next process.
#[test]
fn a_kept_message_of_a_thread_names_the_thread() {
    let mut w = world("unsent-kept-thread");
    let tmid = mid(QUIET, 0);
    ThreadRoutes::install(&w.mock, &w.rooms);
    let named = |r: &Run| -> BTreeMap<String, Option<String>> {
        let list = kept(&r.account).unwrap();
        list.into_iter().map(|m| (m.id, m.tmid)).collect()
    };
    let r = w.run();
    let (room, _obs) = look_at(&r, QUIET);
    let obs = RoomRec::new();
    let thread = open_thread(&r.account, QUIET, &tmid, &obs).unwrap();
    w.rooms.send_fail.store(1, SeqCst);
    let failed = reply(&thread, "failed-marker", false).unwrap();
    wait_until("failed", || failure(&thread, &failed).is_some());
    w.wait_failed(&failed);
    let gate = Gate::new();
    *w.rooms.send_gate.lock().unwrap() = Some(gate.clone());
    let on_way = reply(&thread, "on-way-marker", true).unwrap();
    wait_until("on its way", || w.sends(&on_way) == 1);
    let waiting = reply(&thread, "waiting-marker", false).unwrap();
    let plain = send(&room, "plain-marker").unwrap();
    let of = |id: &String| (id.clone(), Some(tmid.clone()));
    let all = BTreeMap::from([of(&failed), of(&on_way), of(&waiting), (plain, None)]);
    wait_until("all four", || named(&r) == all);
    let list = kept(&r.account).unwrap();
    let left: Vec<_> = list.iter().filter(|m| m.failed).map(|m| &m.id).collect();
    assert_eq!(left, [&failed]);
    subscription_event(&w, "removed", QUIET);
    wait_until("gone", || {
        let list = kept(&r.account).unwrap();
        list.len() == 4 && list.iter().all(|m| m.room_gone)
    });
    assert_eq!(named(&r), all);
    gate.open();
    drop((room, thread, r));

    // The next process reads one from the disk; discarded, it is over.
    subscription_event(&w, "inserted", QUIET);
    w.killed();
    let r = w.run();
    let (room, _obs) = look_at(&r, QUIET);
    let obs = RoomRec::new();
    let thread = open_thread(&r.account, QUIET, &tmid, &obs).unwrap();
    w.rooms.send_fail.store(1, SeqCst);
    let id = reply(&thread, "saved-marker", true).unwrap();
    wait_until("failed", || failure(&thread, &id).is_some());
    w.wait_failed(&id);
    w.rooms.send_fail.store(1, SeqCst);
    let quiet = reply(&thread, "thread-only-marker", false).unwrap();
    wait_until("failed", || failure(&thread, &quiet).is_some());
    w.wait_failed(&quiet);
    w.killed();
    drop((room, thread, r));
    let r = w.run();
    let (room, _obs) = look_at(&r, QUIET);
    let there = |settled: bool| {
        kept(&r.account).is_ok_and(|l| {
            l.iter()
                .any(|m| m.id == id && m.settled == settled && m.tmid.as_ref() == Some(&tmid))
        })
    };
    wait_until("read", || there(false));
    // The room says where it is, before its thread is opened.
    wait_until("on the parent's row", || {
        row(&room.snapshot(), &tmid).unwrap().thread_unsent == Some(UnsentMark::Failed)
    });
    let thread = open_thread(&r.account, QUIET, &tmid, &RoomRec::new()).unwrap();
    wait_until("in its thread", || failure(&thread, &id).is_some());
    thread.discard(id.clone());
    wait_until("over", || there(true));
    drop((room, thread));
}

fn recover(room: &Arc<Room>, tmid: &str, draft: Option<&str>) -> Result<Option<String>, FfiError> {
    recover_field(room, tmid, draft, false)
}

fn recover_field(
    room: &Arc<Room>,
    tmid: &str,
    draft: Option<&str>,
    restored: bool,
) -> Result<Option<String>, FfiError> {
    let (r, tmid, draft) = (room.clone(), tmid.to_owned(), draft.map(str::to_owned));
    call("recover_thread", async move {
        r.recover_thread(tmid, draft, restored).await
    })
}

/// A reply in `thread` that the server refused.
fn failed_reply(w: &World, thread: &Arc<Room>, text: &str, quoting: &[&str]) -> String {
    w.rooms.send_fail.store(1, SeqCst);
    let id = send_quoting(thread, text, quoting).unwrap();
    wait_until("failed", || failure(thread, &id).is_some());
    id
}

fn marked(r: &Run, rid: &str) -> Option<UnsentMark> {
    let list = r.account.room_list();
    let mut rooms = list.sections.iter().flat_map(|s| &s.rooms);
    rooms.find(|r| r.rid == rid).and_then(|r| r.unsent)
}

/// What the person wrote in a thread that is gone stands in front of the
/// room's draft, once, also in the next process; what still goes out by itself
/// stays, and another thread's reply too.
#[test]
fn the_text_of_a_gone_thread_goes_into_the_rooms_draft() {
    let mut w = world("unsent-recover");
    let threads = ThreadRoutes::install(&w.mock, &w.rooms);
    let (tmid, other) = (mid(QUIET, 0), mid(QUIET, 1));
    let r = w.run();
    let (room, _obs) = look_at(&r, QUIET);
    let obs = RoomRec::new();
    let thread = open_thread(&r.account, QUIET, &tmid, &obs).unwrap();
    let beside = open_thread(&r.account, QUIET, &other, &RoomRec::new()).unwrap();
    failed_reply(&w, &thread, "first-marker", &[]);
    failed_reply(&w, &thread, "second-marker\nin two lines", &[&tmid]);
    let foreign = failed_reply(&w, &beside, "another thread", &[]);
    let gate = Gate::new();
    *w.rooms.send_gate.lock().unwrap() = Some(gate.clone());
    let on_way = reply(&thread, "on its way", false).unwrap();
    wait_until("on its way", || w.sends(&on_way) == 1);
    let waiting = reply(&thread, "waiting", false).unwrap();
    thread.set_draft("half a reply\n".to_owned());
    room.set_draft("of the room".to_owned());
    assert_eq!(draft(&thread), "half a reply\n");

    // The parent is deleted, and the server no longer knows it.
    let gone = Reply::json(400, json!({"success": false}));
    let mut answers = threads.message_reply.lock().unwrap();
    answers.insert(tmid.clone(), gone);
    drop(answers);
    w.mock.stream(
        "stream-notify-room",
        &format!("{QUIET}/deleteMessage"),
        json!([{"_id": tmid}]),
    );
    let _ = older(&thread);
    obs.wait("on_closed", |s| s.closed.first().copied());
    assert_eq!(obs.closed(), [RoomClosedReason::ThreadGone]);

    let want = "first-marker\nsecond-marker\nin two lines\nhalf a reply";
    assert_eq!(recover(&room, &tmid, None), Ok(Some(want.to_owned())));
    let whole = format!("{want}\nof the room");
    assert_eq!(draft(&room), whole);
    let left: Vec<String> = kept(&r.account)
        .unwrap()
        .into_iter()
        .map(|m| m.id)
        .collect();
    assert_eq!(left, [foreign.clone(), on_way.clone(), waiting.clone()]);
    // Once: nothing is left to take.
    assert_eq!(recover(&room, &tmid, None), Ok(None));
    assert_eq!(draft(&room), whole);

    // The mark goes with the last failed one. A thread's handle will do.
    assert_eq!(marked(&r, QUIET), Some(UnsentMark::Failed));
    assert_eq!(
        recover(&beside, &other, Some("typed there")),
        Ok(Some("another thread\ntyped there".to_owned()))
    );
    assert_ne!(marked(&r, QUIET), Some(UnsentMark::Failed));
    let whole = format!("another thread\ntyped there\n{whole}");
    assert_eq!(draft(&room), whole);
    wait_until("on the disk", || w.on_disk("typed there"));
    w.killed();
    gate.open();
    drop((room, thread, beside, r));

    let r = w.run();
    let (room, _obs) = look_at(&r, QUIET);
    assert_eq!(draft(&room), whole);
    let list = kept(&r.account).unwrap();
    assert!(list.iter().all(|m| m.id == on_way || m.id == waiting));
    assert_eq!(recover(&room, &tmid, None), Ok(None));
}

/// The host's field of the thread wins over the core's draft of it, an empty
/// one too; ids that are too long and an ended handle change nothing.
#[test]
fn the_hosts_field_of_a_gone_thread_wins_over_the_cores_draft() {
    let w = world("unsent-recover-field");
    ThreadRoutes::install(&w.mock, &w.rooms);
    let tmid = mid(QUIET, 0);
    let r = w.run();
    let (room, _obs) = look_at(&r, QUIET);
    let thread = open_thread(&r.account, QUIET, &tmid, &RoomRec::new()).unwrap();
    thread.set_draft("older".to_owned());
    let newer = Some("newer".to_owned());
    assert_eq!(recover(&room, &tmid, Some("newer")), Ok(newer));
    assert_eq!((draft(&room), draft(&thread)), ("newer".into(), "".into()));
    thread.set_draft("older".to_owned());
    assert_eq!(recover(&room, &tmid, Some(" \n")), Ok(None));
    assert_eq!((draft(&room), draft(&thread)), ("newer".into(), "".into()));

    thread.set_draft("stays".to_owned());
    let refused = Err(FfiError::Refused {
        refusal: Refusal::MessageGone,
    });
    assert_eq!(recover(&room, &"x".repeat(256), Some("lost")), refused);
    room.detach();
    let ended = recover(&room, &tmid, Some("lost"));
    assert_eq!(ended, Err(FfiError::UnknownRoom));
    let (room, _obs) = look_at(&r, QUIET);
    assert_eq!(
        (draft(&room), draft(&thread)),
        ("newer".into(), "stays".into())
    );
}

/// A field that only a saved state filled is no newer than the core's draft
/// that holds it whole, and one whose text was moved before moves once.
#[test]
fn a_restored_field_of_a_gone_thread_is_compared_with_the_cores_drafts() {
    let w = world("unsent-recover-restored");
    ThreadRoutes::install(&w.mock, &w.rooms);
    let tmid = mid(QUIET, 0);
    let r = w.run();
    let (room, _obs) = look_at(&r, QUIET);
    let thread = open_thread(&r.account, QUIET, &tmid, &RoomRec::new()).unwrap();
    let restored = |text: &str| recover_field(&room, &tmid, Some(text), true);
    room.set_draft("of the room".to_owned());
    // Grown since by a reply typed in a notification.
    thread.set_draft("half\nyes".to_owned());
    assert_eq!(restored("half"), Ok(Some("half\nyes".to_owned())));
    let whole = "half\nyes\nof the room";
    assert_eq!((draft(&room), draft(&thread)), (whole.into(), "".into()));
    // Moved before the process ended, and once more with a newer draft here.
    assert_eq!(restored("half"), Ok(None));
    assert_eq!(draft(&room), whole);
    thread.set_draft("later".to_owned());
    assert_eq!(restored("half"), Ok(Some("later".to_owned())));
    let whole = format!("later\n{whole}");
    assert_eq!(draft(&room), whole);
    // The core has it nowhere, only as a part of a line: the only copy.
    assert_eq!(restored("hal"), Ok(Some("hal".to_owned())));
    thread.set_draft("other".to_owned());
    assert_eq!(
        restored("the saved one"),
        Ok(Some("the saved one".to_owned()))
    );
    assert_eq!(draft(&room), format!("the saved one\nhal\n{whole}"));
    assert_eq!(draft(&thread), "");
}

/// A host that keeps no drafts gets the text alone: the core's draft of the
/// room stays as it is, and the replies are gone.
#[test]
fn a_host_without_drafts_gets_the_text_of_a_gone_thread() {
    let w = world("unsent-recover-no-drafts");
    ThreadRoutes::install(&w.mock, &w.rooms);
    let tmid = mid(QUIET, 0);
    let keep = KeepUnsent {
        drafts: false,
        ..KeepUnsent::ALL
    };
    let r = run_with(&w.dirs, &w.store, keep);
    r.rec.wait("online", |s| {
        s.states.last().filter(|s| online(s)).map(|_| ())
    });
    let (room, _obs) = look_at(&r, QUIET);
    let thread = open_thread(&r.account, QUIET, &tmid, &RoomRec::new()).unwrap();
    failed_reply(&w, &thread, "failed", &[]);
    room.set_draft("of the room".to_owned());
    let want = Some("failed\ntyped".to_owned());
    assert_eq!(recover(&room, &tmid, Some("typed")), Ok(want));
    assert_eq!(draft(&room), "of the room");
    assert_eq!(kept(&r.account), Ok(Vec::new()));
}

/// In a room that encrypts, the text comes back in this process and stays off
/// the disk; no log line has it.
#[test]
fn the_text_of_a_gone_thread_of_an_encrypted_room_stays_off_the_disk() {
    let w = world("unsent-recover-sealed");
    ThreadRoutes::install(&w.mock, &w.rooms);
    let tmid = mid(QUIET, 0);
    let r = w.run();
    let (room, _obs) = look_at(&r, QUIET);
    let thread = open_thread(&r.account, QUIET, &tmid, &RoomRec::new()).unwrap();
    failed_reply(&w, &thread, "sealed-reply-marker", &[]);
    wait_until("on the disk", || w.on_disk("sealed-reply-marker"));
    says_encrypted(&w, QUIET);
    wait_until("off the disk", || !w.on_disk("sealed-reply-marker"));
    let want = "sealed-reply-marker\nsealed-field-marker";
    assert_eq!(
        recover(&room, &tmid, Some("sealed-field-marker")),
        Ok(Some(want.to_owned()))
    );
    assert_eq!(draft(&room), want);
    // Written after it: the disk had its turn.
    let (other, _o) = look_at(&r, OTHER);
    other.set_draft("plain-draft".to_owned());
    wait_until("the other draft", || w.on_disk("plain-draft"));
    assert!(!w.on_disk("sealed-reply-marker") && !w.on_disk("sealed-field-marker"));
    let lines = w.logs.flushed_since_start();
    assert!(!lines.iter().any(|l| l.contains("sealed-")));
}

/// The room went while no process ran: its message, read from the disk before
/// or after the first load, is one whose room went. Red without
/// `unsent::rooms_known` (read after the load).
#[test]
fn a_saved_message_whose_room_went_meanwhile_is_told() {
    let mut w = world("unsent-gone-saved");
    let r = w.run();
    let (room, _obs) = look_at(&r, QUIET);
    w.rooms.send_fail.store(1, SeqCst);
    let id = send(&room, "saved-marker").unwrap();
    wait_until("failed", || failure(&room, &id).is_some());
    w.wait_failed(&id);
    wait_look(&w.dirs, &w.sid, |dir| {
        let sql = "SELECT count(*) FROM docs WHERE kind = 'sub' AND instr(json, ?1)";
        let subs = complete_cache(dir, UID)?.query_row(sql, [QUIET], |r| r.get::<_, i64>(0));
        match subs.map_err(|e| e.to_string())? {
            1 => Ok(()),
            n => Err(format!("{n} subscriptions")),
        }
    });
    w.killed();
    drop((room, r));
    let without = |mut all: Vec<Value>, key: &str| {
        all.retain(|d| d[key] != QUIET);
        Reply::json(200, json!({"update": all, "remove": [], "success": true}))
    };
    let load = Gate::new();
    let subs = without(subscriptions(), "rid").held(&load);
    w.mock.route("GET", "/api/v1/subscriptions.get", subs);
    w.mock
        .route("GET", "/api/v1/rooms.get", without(rooms(), "_id"));

    let first = w.dirs.clone();
    w.killed();
    let r = run_with(&w.dirs, &w.store, KeepUnsent::ALL);
    (r.rec).wait_state("the saved data", |s| s.saved_data.is_some());
    load.open();
    let named = Ok(vec![gone(&id, Some("quiet"))]);
    wait_until("told by name", || kept(&r.account) == named);
    drop(r);

    let rk = Rustket::with_host_secrets(first, w.store.clone()).unwrap();
    rk.set_keep_unsent(KeepUnsent::ALL);
    rk.hold_saved_data_for_tests(&w.sid);
    let s = rk.clone();
    block_on_foreign(async move { s.start().await }).unwrap();
    let account = rk.account(w.sid.clone()).unwrap();
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    rec.wait_list("the first load", |l| l.loaded);
    rk.release_saved_data_for_tests(&w.sid);
    let unnamed = Ok(vec![gone(&id, None)]);
    wait_until("told without a name", || kept(&account) == unnamed);
    assert_eq!(w.sends(&id), 1);
}

/// The count over a send, its confirmation, a failure, a discard, a room that
/// goes, a sign-out and the next sign-in: up at each that changes what is
/// told, by the time a call returns, and never down.
#[test]
fn the_count_goes_up_with_what_is_named() {
    let w = world("unsent-count");
    let r = w.run();
    let (room, _obs) = look_at(&r, QUIET);
    assert_eq!(count(&r), 0);
    let gate = Gate::new();
    *w.rooms.send_gate.lock().unwrap() = Some(gate.clone());
    let id = send(&room, "one").unwrap();
    assert_eq!(count(&r), 1);
    gate.open();
    wait_until("sent", || is_sent(&room.snapshot(), &id));
    wait_until("confirmed", || count(&r) == 2);
    w.rooms.send_fail.store(1, SeqCst);
    let id = send(&room, "two").unwrap();
    assert!(count(&r) >= 3);
    wait_until("failed", || failure(&room, &id).is_some());
    wait_until("told of the failure", || count(&r) == 4);
    room.discard(id);
    wait_until("discarded", || count(&r) == 5);
    w.rooms.send_fail.store(1, SeqCst);
    let id = send(&room, "three").unwrap();
    assert!(count(&r) >= 6);
    wait_until("failed", || failure(&room, &id).is_some());
    wait_until("told of the failure", || count(&r) == 7);
    subscription_event(&w, "removed", QUIET);
    wait_until("the room went", || count(&r) == 8);
    let a = r.account.clone();
    call("logout", async move { a.logout(false).await }).unwrap();
    assert_eq!(count(&r), 9);
    r.rec.wait_state("the sign-in options", |s| {
        s.login.as_ref().is_some_and(|l| l.options.is_some())
    });
    sign_in(&r.account, &r.rec);
    assert_eq!(count(&r), 9);
    let counts: Vec<u64> = r.rec.wait("the states", |s| {
        Some(s.states.iter().map(|s| s.kept_revision).collect())
    });
    assert!(counts.is_sorted(), "{counts:?}");
}
