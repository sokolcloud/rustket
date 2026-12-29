//! What a person does in a notification (`Account.quick_reply`,
//! `Account.quick_read`, `Account.reply_offered`): mostly while the app is
//! suspended, as Android calls them.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rustket_ffi::{
    Account, Delivery, ErrorKind, HostDirs, QuickNote, QuickRead, QuickReply, Refusal, Room,
    RoomKind, Rustket,
};
use serde_json::{Value, json};
use support::account::*;
use support::block_on_foreign;
use support::mock_rc::{Gate, MockRc, Reply, UID, WAIT};
use support::rooms::*;
use support::saved::{complete_cache, wait_look};

const SEND: &str = "/api/v1/chat.sendMessage";
const LOOK: &str = "/api/v1/chat.getMessage";
const INFO: &str = "/api/v1/rooms.info";
const SUB: &str = "/api/v1/subscriptions.getOne";
const READ: &str = "/api/v1/subscriptions.read";
const READ_THREAD: &str = "/api/v1/chat.readThread";
/// The bound Android gives a call.
const BOUND: u32 = 8_000;
/// A window in which nothing must happen.
const WINDOW: Duration = Duration::from_millis(400);

struct World {
    s: Setup,
    dirs: HostDirs,
    threads: Arc<ThreadRoutes>,
    /// The server's subscriptions, where they are not the first ones.
    subs: Arc<Mutex<HashMap<String, Value>>>,
}

/// Signed in, up to date and then suspended.
fn world(name: &str) -> World {
    let w = awake(name);
    w.suspend();
    w
}

fn awake(name: &str) -> World {
    awake_with(name, &Arc::default(), true)
}

fn awake_with(name: &str, store: &Arc<HostStore>, keep: bool) -> World {
    let mock = MockRc::start();
    let rooms = RoomsMock::install(&mock);
    let (rk, account, dirs) = account_with_store(&mock, name, store);
    if keep {
        rk.set_keep_unsent(rustket_ffi::KeepUnsent::ALL);
    }
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    let s = Setup {
        mock,
        rooms,
        rk,
        account,
        rec,
    };
    let sid = s.account.server_id();
    // The next process, and a suspended one, need a whole database.
    wait_look(&dirs, &sid, |dir| complete_cache(dir, UID).map(drop));
    let threads = ThreadRoutes::install(&s.mock, &s.rooms);
    let subs: Arc<Mutex<HashMap<String, Value>>> = Arc::default();
    let of = subs.clone();
    s.mock.route_fn("GET", SUB, move |r| {
        let rid = r.query_param("roomId").unwrap();
        let known = || subscriptions().into_iter().find(|s| s["rid"] == *rid);
        let sub = of.lock().unwrap().get(&rid).cloned().or_else(known);
        Reply::json(200, json!({"subscription": sub, "success": true}))
    });
    s.rec.wait_list("the rooms", |l| {
        l.sections
            .iter()
            .any(|s| s.rooms.iter().any(|r| r.rid == QUIET))
    });
    World {
        s,
        dirs,
        threads,
        subs,
    }
}

impl World {
    /// The directories as another process finds them (suspended: what waited
    /// for the disk is there).
    fn next_process(&self, name: &str) -> HostDirs {
        let next = support::dirs(name);
        for (from, to) in [
            (&self.dirs.config_dir, &next.config_dir),
            (&self.dirs.data_dir, &next.data_dir),
        ] {
            copy(Path::new(from), Path::new(to));
        }
        next
    }

    fn suspend(&self) {
        let rk = self.s.rk.clone();
        block_on_foreign(async move { rk.suspend().await }).unwrap();
    }

    fn reply(&self, note: QuickNote, text: &str) -> QuickReply {
        reply_within(&self.s.account, note, text, BOUND)
    }

    fn read(&self, note: QuickNote) -> QuickRead {
        let a = self.s.account.clone();
        call("quick_read", async move { a.quick_read(note, BOUND).await }).unwrap()
    }

    fn offered(&self, rid: &str) -> bool {
        let (a, rid) = (self.s.account.clone(), rid.to_owned());
        call(
            "reply_offered",
            async move { a.reply_offered(rid, 1_000).await },
        )
        .unwrap()
    }

    fn sent(&self) -> Vec<Value> {
        let all = self.s.mock.requests_to("POST", SEND);
        all.iter().map(|r| r.json()["message"].clone()).collect()
    }

    fn reads(&self) -> usize {
        self.s.mock.requests_to("POST", READ).len()
    }

    /// The server's room `rid` with `extra` from now on.
    fn room_is(&self, rid: &'static str, extra: Value) {
        self.s.mock.route_fn("GET", INFO, move |_| {
            let mut r = rooms().into_iter().find(|r| r["_id"] == rid).unwrap();
            for (k, v) in extra.as_object().unwrap() {
                r[k] = v.clone();
            }
            Reply::json(200, json!({"room": r, "success": true}))
        });
    }

    fn sub_is(&self, rid: &str, unread: u64, ls: i64) {
        let s = sub(rid, "c", unread, Some(ls));
        self.subs.lock().unwrap().insert(rid.to_owned(), s);
    }

    fn arrives(&self, rid: &str, m: Value, ts: i64) {
        let mut h = self.s.rooms.history.lock().unwrap();
        h.entry(rid.to_owned()).or_default().push((ts, m));
    }

    fn come_back(&self) {
        let from = self.s.rec.seen.lock().unwrap().states.len();
        self.s.rk.resume();
        self.s.rec.wait("online again", |s| {
            s.states[from..].iter().find(|x| online(x)).map(|_| ())
        });
    }

    fn open(&self, rid: &str) -> Arc<Room> {
        let obs = RoomRec::new();
        let room = open(&self.s.account, rid, &obs).unwrap();
        obs.wait_timeline("the first page", first_page);
        room
    }

    fn draft(&self, rid: &str) -> String {
        let room = open(&self.s.account, rid, &RoomRec::new()).unwrap();
        call("draft", async move { room.draft().await }).unwrap()
    }
}

fn reply_within(a: &Arc<Account>, note: QuickNote, text: &str, ms: u32) -> QuickReply {
    let (a, text) = (a.clone(), text.to_owned());
    call(
        "quick_reply",
        async move { a.quick_reply(note, text, ms).await },
    )
    .unwrap()
}

/// The notification of bob's message `i` in `rid`.
fn note(rid: &str, i: usize) -> QuickNote {
    QuickNote {
        user_id: UID.into(),
        room_id: rid.into(),
        thread_id: None,
        message_id: mid(rid, i),
        sender_username: Some("bob".into()),
        room_kind: Some(RoomKind::Channel),
        room_name: Some(rid.trim_start_matches("r-").into()),
    }
}

fn on_disk(dirs: &str, text: &str) -> bool {
    fn any(dir: &Path, text: &[u8]) -> bool {
        std::fs::read_dir(dir).unwrap().flatten().any(|e| {
            if e.file_type().unwrap().is_dir() {
                return any(&e.path(), text);
            }
            let bytes = std::fs::read(e.path()).unwrap_or_default();
            bytes.windows(text.len()).any(|w| w == text)
        })
    }
    any(Path::new(dirs), text.as_bytes())
}

/// A reply goes out while the app is suspended, once, under the id the room
/// shows later, and without a session. Red with a session started for it, and
/// with the reply held until the resume.
#[test]
fn a_reply_goes_out_while_suspended() {
    let w = world("quick-sent");
    let sessions = w.s.mock.ddp_connections();
    let QuickReply::Sent { id } = w.reply(note(QUIET, 2), "on my way") else {
        panic!("not sent");
    };
    let sent = w.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(
        (&sent[0]["_id"], &sent[0]["rid"], &sent[0]["msg"]),
        (&json!(id), &json!(QUIET), &json!("on my way"))
    );
    std::thread::sleep(WINDOW);
    assert_eq!(w.s.mock.ddp_connections(), sessions, "no session");
    w.come_back();
    let room = w.open(QUIET);
    wait_until("the reply in its room", || is_sent(&room.snapshot(), &id));
    assert_eq!(w.sent().len(), 1, "once");
}

/// Into a thread with its `tmid`, and not into the room beside it.
#[test]
fn a_reply_goes_into_its_thread() {
    let w = world("quick-thread");
    let n = QuickNote {
        thread_id: Some(mid(THREADS, 0)),
        ..note(THREADS, 59)
    };
    assert!(matches!(w.reply(n, "here"), QuickReply::Sent { .. }));
    let sent = w.sent();
    assert_eq!(sent[0]["tmid"], mid(THREADS, 0));
    assert_ne!(sent[0]["tshow"], json!(true));
}

/// The server's word decides: a room that is encrypted since gets nothing, and
/// the text stands in its message field, off the disk. Red with the word left
/// out of the decision.
#[test]
fn nothing_goes_into_a_room_that_is_encrypted_since() {
    let w = world("quick-encrypted");
    w.room_is(QUIET, json!({"encrypted": true}));
    let secret = "kumquat words nobody else reads";
    assert_eq!(w.reply(note(QUIET, 2), secret), QuickReply::InField);
    assert_eq!(w.draft(QUIET), secret);
    std::thread::sleep(WINDOW);
    assert!(w.sent().is_empty());
    assert!(!on_disk(&w.dirs.data_dir, secret));
    // A room known as encrypted asks nobody.
    let asked = w.s.mock.requests_to("GET", INFO).len();
    let enc = QuickNote {
        room_kind: Some(RoomKind::Private),
        ..note(ENC, 0)
    };
    assert_eq!(w.reply(enc, secret), QuickReply::InField);
    assert_eq!(w.s.mock.requests_to("GET", INFO).len(), asked);
    assert!(w.sent().is_empty());
}

/// The server's word that a room is encrypted counts also where the room has
/// another name or kind than the notification said (a public channel is made
/// private before it is encrypted): the text stays off the disk.
#[test]
fn a_reply_to_a_room_made_private_and_encrypted_since_stays_off_the_disk() {
    for (name, said) in [
        ("quick-made-private", json!({"t": "p", "encrypted": true})),
        (
            "quick-renamed",
            json!({"name": "renamed", "encrypted": true}),
        ),
    ] {
        let w = world(name);
        w.room_is(QUIET, said);
        let secret = "quince words nobody else reads";
        assert_eq!(w.reply(note(QUIET, 2), secret), QuickReply::InField);
        assert_eq!(w.draft(QUIET), secret);
        std::thread::sleep(WINDOW);
        assert!(w.sent().is_empty());
        assert!(!on_disk(&w.dirs.data_dir, secret), "{name}");
    }
    // A plain room's text is kept as any draft is.
    let w = world("quick-made-private-plain");
    w.room_is(QUIET, json!({"t": "p"}));
    let text = "a plain room's words";
    assert_eq!(w.reply(note(QUIET, 2), text), QuickReply::InField);
    wait_until("the draft on the disk", || on_disk(&w.dirs.data_dir, text));
}

/// A reply goes only where the server has the message the notification showed,
/// from its sender, in its room and thread. Red with each comparison left out.
#[test]
fn a_reply_needs_the_message_where_the_notification_said() {
    let w = world("quick-target");
    let ok = || note(QUIET, 2);
    let wrong = [
        QuickNote {
            message_id: mid(MAIN, 3),
            ..ok()
        },
        QuickNote {
            message_id: "never-was".into(),
            ..ok()
        },
        QuickNote {
            sender_username: Some("carol".into()),
            ..ok()
        },
        QuickNote {
            room_name: Some("main".into()),
            ..ok()
        },
        QuickNote {
            room_kind: Some(RoomKind::Direct),
            ..ok()
        },
        // A reply in a thread shown as one of the room, and the reverse.
        note(THREADS, 59),
        QuickNote {
            thread_id: Some(mid(THREADS, 0)),
            ..note(THREADS, 70)
        },
    ];
    for (i, n) in wrong.into_iter().enumerate() {
        assert_eq!(w.reply(n, "hello"), QuickReply::InField, "case {i}");
    }
    assert!(w.sent().is_empty());
    // One behind the other, and behind what the person wrote.
    assert_eq!(w.draft(QUIET), ["hello"; 5].join("\n"));
}

/// What needs no server is told at once, and what is a text for the message
/// field goes there.
#[test]
fn refusals_send_nothing() {
    let w = world("quick-refused");
    let kind = |r: QuickReply| match r {
        QuickReply::NotSent { error } => error.kind,
        other => panic!("{other:?}"),
    };
    let not_writable = ErrorKind::Refused {
        refusal: Refusal::RoomNotWritable,
    };
    assert_eq!(kind(w.reply(note(RO, 0), "x")), not_writable);
    let other = QuickNote {
        user_id: "u-other".into(),
        ..note(QUIET, 2)
    };
    assert_eq!(kind(w.reply(other, "x")), ErrorKind::NotSignedIn);
    assert!(matches!(
        w.reply(note(QUIET, 2), "  \n"),
        QuickReply::NotSent { .. }
    ));
    assert_eq!(w.reply(note(QUIET, 2), "/leave"), QuickReply::InField);
    assert!(w.sent().is_empty());
    assert_eq!(w.draft(QUIET), "/leave");
    // The server's own no: the row says it.
    w.s.rooms
        .send_fail
        .store(1, std::sync::atomic::Ordering::Relaxed);
    let QuickReply::Refused { id, .. } = w.reply(note(QUIET, 2), "refused") else {
        panic!("not refused");
    };
    let room = w.open(QUIET);
    let failed = |id: &str| {
        let t = room.snapshot();
        row(&t, id).is_some_and(|r| matches!(r.delivery, Delivery::Failed { .. }))
    };
    wait_until("the failed row", || failed(&id));
}

/// The server says that nobody is signed in with this token: the message
/// fields go with the sign-in, so no answer names them. Red without the look
/// at the errors.
#[test]
fn a_reply_after_the_sign_in_ended_is_not_in_the_field() {
    let gone = || Reply::fixture(401, "error_not_logged_in.json");
    for (n, both) in [true, false].into_iter().enumerate() {
        let w = world(&format!("quick-token-{n}"));
        w.s.mock.route("GET", INFO, gone());
        if both {
            w.s.mock.route("GET", "/api/v1/chat.getMessage", gone());
        }
        let QuickReply::NotSent { error } = w.reply(note(QUIET, 2), "x") else {
            panic!("both: {both}");
        };
        assert!(matches!(error.kind, ErrorKind::Unauthorized { .. }));
        assert!(w.sent().is_empty());
    }
}

/// A 401 that is not the server's own word.
fn gateway() -> Reply {
    Reply::raw(401, "text/html", "<html>sign in</html>")
}

/// A gateway's 401 page says nothing of the sign-in: the text waits as
/// without a connection and goes out once the server can be asked. So does
/// one whose room alone could be asked.
#[test]
fn a_gateways_page_does_not_lose_a_reply() {
    for (n, both) in [true, false].into_iter().enumerate() {
        let w = awake(&format!("quick-gateway-{n}"));
        w.suspend();
        let get = "/api/v1/chat.getMessage";
        if both {
            w.s.mock.route("GET", INFO, gateway());
        }
        w.s.mock.route("GET", get, gateway());
        let r = w.reply(note(QUIET, 2), "typed outside the office");
        let QuickReply::Kept { id } = r else {
            panic!("both: {both}: {r:?}");
        };
        assert!(w.sent().is_empty());
        assert!(on_disk(&w.dirs.data_dir, "typed outside the office"));
        let known = message(QUIET, &mid(QUIET, 2), T0 + 2_000, (BOB, "bob"), "x");
        let found = json!({"message": known, "success": true});
        w.s.mock.route("GET", get, Reply::json(200, found));
        w.room_is(QUIET, json!({}));
        w.come_back();
        let room = w.open(QUIET);
        wait_until("it goes out", || is_sent(&room.snapshot(), &id));
        assert_eq!(w.sent().len(), 1);
    }
}

/// Where the text could not wait either, a page is no end of the sign-in.
#[test]
fn a_gateways_page_ends_no_sign_in() {
    let w = world("quick-gateway-unknown");
    w.s.mock.route("GET", INFO, gateway());
    w.s.mock.route("GET", SUB, gateway());
    w.s.mock.route("GET", "/api/v1/chat.getMessage", gateway());
    let QuickReply::NotSent { error } = w.reply(note("r-unheard-of", 2), "x") else {
        panic!("sent");
    };
    assert_eq!(error.kind, ErrorKind::NotConnected);
    // An encrypted room takes nothing, whatever a page says.
    let secret = "medlar words nobody else reads";
    let enc = QuickNote {
        room_kind: Some(RoomKind::Private),
        ..note(ENC, 0)
    };
    assert_eq!(w.reply(enc, secret), QuickReply::InField);
    assert!(w.sent().is_empty());
    assert!(!on_disk(&w.dirs.data_dir, secret));
}

/// The send's own 401: a gateway's page leaves the row that stands in the
/// room, and only the server's word says to write it again.
#[test]
fn a_refused_send_names_its_row_unless_the_sign_in_ended() {
    let w = world("quick-gateway-send");
    w.s.mock.route("POST", SEND, gateway());
    let r = w.reply(note(QUIET, 2), "refused at the gate");
    let QuickReply::Refused { id, .. } = r else {
        panic!("{r:?}");
    };
    let room = w.open(QUIET);
    let t = room.snapshot();
    let failed = |r: &rustket_ffi::MessageRow| matches!(r.delivery, Delivery::Failed { .. });
    assert!(row(&t, &id).is_some_and(failed));

    let w = world("quick-token-send");
    let gone = Reply::fixture(401, "error_not_logged_in.json");
    w.s.mock.route("POST", SEND, gone);
    let r = w.reply(note(QUIET, 2), "x");
    assert!(matches!(r, QuickReply::NotSent { .. }), "{r:?}");
}

/// A mark the gateway stopped was not made, and says no end of the sign-in;
/// the server's own word does.
#[test]
fn a_gateways_page_fails_a_mark_only() {
    let own = || Reply::fixture(401, "error_not_logged_in.json");
    for (n, at_look) in [true, false].into_iter().enumerate() {
        for (m, page) in [gateway(), own()].into_iter().enumerate() {
            let w = world(&format!("quick-gateway-read-{n}-{m}"));
            w.sub_is(QUIET, 2, T0 + 500);
            if at_look {
                w.s.mock.route("GET", SUB, page);
            } else {
                w.s.mock.route("POST", READ, page);
            }
            let QuickRead::Failed { error } = w.read(note(QUIET, 2)) else {
                panic!("marked");
            };
            let over = matches!(error.kind, ErrorKind::Unauthorized { .. });
            assert_eq!(over, m == 1, "{at_look}: {error:?}");
            assert_eq!(w.reads(), usize::from(!at_look));
        }
    }
}

/// A bound too short to begin with asks nobody, and the text is not lost: it
/// is in the message field, also when the account is read only later. Red with
/// the refusal alone.
#[test]
fn a_reply_without_time_goes_into_the_field() {
    let store = Arc::new(HostStore::default());
    let w = awake_with("quick-no-time", &store, true);
    let sid = w.s.account.server_id();
    wait_until("the stored token", || {
        store.entries().contains_key(&token_entry(&sid))
    });
    w.suspend();
    let asked = w.s.mock.requests().len();
    for ms in [0, 1_999] {
        let r = reply_within(&w.s.account, note(QUIET, 2), "no time", ms);
        assert_eq!(r, QuickReply::InField, "{ms}");
    }
    let r = reply_within(&w.s.account, note(RO, 0), "no time", 0);
    assert!(matches!(r, QuickReply::NotSent { .. }), "read-only: {r:?}");
    let other = QuickNote {
        user_id: "u-other".into(),
        ..note(QUIET, 2)
    };
    let r = reply_within(&w.s.account, other, "no time", 0);
    assert!(matches!(r, QuickReply::NotSent { .. }), "another's: {r:?}");
    assert_eq!(w.s.mock.requests().len(), asked);
    assert_eq!(w.draft(QUIET), "no time\nno time");

    let next = w.next_process("quick-no-time-next");
    let (entered_tx, entered) = std::sync::mpsc::channel();
    let (release, release_rx) = std::sync::mpsc::channel();
    *store.get_gate.lock().unwrap() = Some((entered_tx, release_rx));
    let rk = Rustket::with_host_secrets(next, store.clone()).unwrap();
    rk.set_keep_unsent(rustket_ffi::KeepUnsent::ALL);
    rk.begin_suspended();
    let r = rk.clone();
    block_on_foreign(async move { r.start().await }).unwrap();
    let account = rk.account(sid).unwrap();
    entered.recv_timeout(WAIT).unwrap();
    let r = reply_within(&account, note(OTHER, 0), "early", 0);
    assert_eq!(r, QuickReply::InField);
    release.send(()).unwrap();
    let draft = || {
        let room = open(&account, OTHER, &RoomRec::new()).ok()?;
        call("draft", async move { room.draft().await }).ok()
    };
    wait_until("the field", || draft().as_deref() == Some("early"));
    assert!(w.sent().is_empty());
}

/// The same where the saved data does not name the room (a new direct message):
/// the text waits for the server's rooms. Red without that.
#[test]
fn a_text_for_a_room_the_device_does_not_know_waits_for_it() {
    let store = Arc::new(HostStore::default());
    let w = awake_with("quick-new-room", &store, true);
    let sid = w.s.account.server_id();
    wait_until("the stored token", || {
        store.entries().contains_key(&token_entry(&sid))
    });
    w.suspend();
    let next = support::dirs("quick-new-room-next");
    copy(Path::new(&w.dirs.config_dir), Path::new(&next.config_dir));
    let (entered_tx, entered) = std::sync::mpsc::channel();
    let (release, release_rx) = std::sync::mpsc::channel();
    *store.get_gate.lock().unwrap() = Some((entered_tx, release_rx));
    let rk = Rustket::with_host_secrets(next, store.clone()).unwrap();
    rk.set_keep_unsent(rustket_ffi::KeepUnsent::ALL);
    rk.begin_suspended();
    let r = rk.clone();
    block_on_foreign(async move { r.start().await }).unwrap();
    let account = rk.account(sid).unwrap();
    entered.recv_timeout(WAIT).unwrap();
    let r = reply_within(&account, note(OTHER, 0), "early", 0);
    assert_eq!(r, QuickReply::InField);
    release.send(()).unwrap();
    // The account is there, without rooms.
    let a = account.clone();
    let offer = async move { a.reply_offered(OTHER.into(), 20_000).await };
    assert!(call("reply_offered", offer).unwrap());
    rk.resume();
    let draft = || {
        let room = open(&account, OTHER, &RoomRec::new()).ok()?;
        call("draft", async move { room.draft().await }).ok()
    };
    wait_until("the field", || draft().as_deref() == Some("early"));
    assert!(w.sent().is_empty());
}

/// A row that went while its request was not answered: the server may have it
/// or not. Red with a missing row counted as sent.
#[test]
fn a_reply_whose_row_went_is_not_called_sent() {
    for discarded in [true, false] {
        let w = awake(&format!("quick-row-{discarded}"));
        let room = w.open(QUIET);
        let gate = Gate::new();
        *w.s.rooms.send_gate.lock().unwrap() = Some(gate.clone());
        let a = w.s.account.clone();
        let r = begun(async move { a.quick_reply(note(QUIET, 2), "gone".into(), BOUND).await });
        w.s.mock.wait_request(|r| r.is("POST", SEND));
        if discarded {
            let id = w.sent()[0]["_id"].as_str().unwrap().to_owned();
            room.discard(id);
        } else {
            let event = format!("{UID}/subscriptions-changed");
            let args = json!(["removed", sub_event(QUIET)]);
            w.s.mock.stream("stream-notify-user", &event, args);
        }
        let r = join_within(r).unwrap();
        assert!(matches!(r, QuickReply::Unsure { .. }), "{discarded}: {r:?}");
        gate.open();
    }
}

/// Without a connection the reply stays in its room, on the disk, and goes out
/// once after the resume; `Unsure` where nothing is kept on the disk.
#[test]
fn a_reply_without_a_connection_is_kept() {
    let w = awake("quick-kept");
    w.suspend();
    w.s.mock.shut();
    let r = w.reply(note(QUIET, 2), "a kept reply");
    let QuickReply::Kept { id } = r else {
        panic!("{r:?}");
    };
    assert!(on_disk(&w.dirs.data_dir, "a kept reply"));
    w.s.mock.reopen();
    w.come_back();
    let room = w.open(QUIET);
    wait_until("it goes out", || is_sent(&room.snapshot(), &id));
    assert_eq!(w.sent().len(), 1);

    let w = awake_with("quick-unsure", &Arc::default(), false);
    w.suspend();
    w.s.mock.shut();
    let r = w.reply(note(QUIET, 2), "not on the disk");
    assert!(matches!(r, QuickReply::Unsure { .. }), "{r:?}");
}

/// What a kept reply answers is still looked for before it goes: not there, it
/// is left to the person. Red without the look.
#[test]
fn a_kept_reply_looks_for_its_message_before_it_goes() {
    let w = world("quick-kept-look");
    w.s.mock.shut();
    let n = QuickNote {
        message_id: mid(MAIN, 3),
        ..note(QUIET, 2)
    };
    let id = match w.reply(n, "to whom") {
        QuickReply::Kept { id } | QuickReply::Unsure { id } => id,
        other => panic!("{other:?}"),
    };
    w.s.mock.reopen();
    w.come_back();
    let room = w.open(QUIET);
    let gone = ErrorKind::Refused {
        refusal: Refusal::MessageGone,
    };
    wait_until("left to the person", || {
        let t = room.snapshot();
        matches!(row(&t, &id).map(|r| &r.delivery),
            Some(Delivery::Failed { error }) if error.kind == gone)
    });
    assert!(w.sent().is_empty());
    retry(&room, &id).unwrap();
    wait_until("sent on the person's word", || {
        is_sent(&room.snapshot(), &id)
    });
}

/// The app is suspended again while what a kept reply answers is looked for:
/// it does not go out on that answer, but after the next sync, once. Red with a
/// look that still sends.
#[test]
fn a_kept_reply_does_not_go_on_a_look_across_a_suspension() {
    let w = world("quick-kept-suspended");
    w.s.mock.shut();
    let id = match w.reply(note(QUIET, 2), "a kept reply") {
        QuickReply::Kept { id } | QuickReply::Unsure { id } => id,
        other => panic!("{other:?}"),
    };
    let gate = Gate::new();
    let there = json!({"_id": mid(QUIET, 2), "rid": QUIET, "msg": "there",
        "ts": "2026-01-01T00:00:00.000Z", "u": {"_id": "u-bob", "username": "bob"}});
    let found = Reply::json(200, json!({"message": there, "success": true}));
    let missing = Reply::json(400, json!({"success": false}));
    let (held, asked) = (gate.clone(), mid(QUIET, 2));
    w.s.mock.route_fn("GET", LOOK, move |r| {
        if r.query_param("msgId").as_deref() == Some(asked.as_str()) {
            found.clone().held(&held)
        } else {
            missing.clone()
        }
    });
    w.s.mock.reopen();
    w.come_back();
    w.s.mock.wait_request(|r| r.is("GET", LOOK));
    w.suspend();
    gate.open();
    std::thread::sleep(WINDOW);
    assert!(w.sent().is_empty(), "sent while suspended");
    w.come_back();
    let room = w.open(QUIET);
    wait_until("it goes out", || is_sent(&room.snapshot(), &id));
    std::thread::sleep(WINDOW);
    assert_eq!(w.sent().len(), 1);
}

/// The bound holds against a server that is silent, before and at the send;
/// a request that left is asked about, not repeated.
#[test]
fn a_call_ends_within_its_bound() {
    let w = world("quick-bound");
    w.s.mock.route("GET", INFO, Reply::hang());
    let begun = Instant::now();
    let r = reply_within(&w.s.account, note(QUIET, 2), "slow look", 3_000);
    assert!(
        matches!(r, QuickReply::Kept { .. } | QuickReply::Unsure { .. }),
        "{r:?}"
    );
    assert!(begun.elapsed() < Duration::from_secs(6));
    assert!(w.sent().is_empty(), "no word, nothing leaves");

    let w = world("quick-bound-send");
    let gate = Gate::new();
    *w.s.rooms.send_gate.lock().unwrap() = Some(gate.clone());
    let r = reply_within(&w.s.account, note(QUIET, 2), "slow send", 3_000);
    let QuickReply::Unsure { id } = r else {
        panic!("it may have arrived: {r:?}");
    };
    gate.open();
    w.come_back();
    let room = w.open(QUIET);
    wait_until("it arrived", || is_sent(&room.snapshot(), &id));
    std::thread::sleep(WINDOW);
    let copies = w.sent().iter().filter(|m| m["_id"] == *id).count();
    assert_eq!(copies, 1);
}

/// Two replies of one room go out in their order.
#[test]
fn replies_of_a_room_keep_their_order() {
    let w = world("quick-order");
    let gate = Gate::new();
    *w.s.rooms.send_gate.lock().unwrap() = Some(gate.clone());
    let a = w.s.account.clone();
    let first = begun(async move { a.quick_reply(note(QUIET, 2), "first".into(), BOUND).await });
    w.s.mock.wait_request(|r| r.is("POST", SEND));
    let a = w.s.account.clone();
    let second = begun(async move { a.quick_reply(note(QUIET, 2), "second".into(), BOUND).await });
    std::thread::sleep(WINDOW);
    assert_eq!(w.sent().len(), 1, "the second waits");
    gate.open();
    for r in [first, second] {
        let r = join_within(r).unwrap();
        assert!(matches!(r, QuickReply::Sent { .. }), "{r:?}");
    }
    let texts: Vec<Value> = w.sent().iter().map(|m| m["msg"].clone()).collect();
    assert_eq!(texts, ["first", "second"]);
}

/// A process a push started, suspended from the start (as the phone's app does
/// it) or not: the call waits for the account to be read and needs no session.
#[test]
fn a_reply_in_a_process_that_just_started() {
    let store = Arc::new(HostStore::default());
    let w = awake_with("quick-start", &store, true);
    let sid = w.s.account.server_id();
    wait_until("the stored token", || {
        store.entries().contains_key(&token_entry(&sid))
    });
    w.suspend();
    w.s.mock.refuse_websocket(true);
    for (n, suspended) in [false, true].into_iter().enumerate() {
        let next = w.next_process(&format!("quick-start-{n}"));
        let rk = Rustket::with_host_secrets(next, store.clone()).unwrap();
        rk.set_keep_unsent(rustket_ffi::KeepUnsent::ALL);
        if suspended {
            rk.begin_suspended();
        }
        let r = rk.clone();
        block_on_foreign(async move { r.start().await }).unwrap();
        let account = rk.account(sid.clone()).unwrap();
        let sessions = w.s.mock.ddp_connections();
        let r = reply_within(&account, note(QUIET, 2), "from the start", BOUND);
        assert!(matches!(r, QuickReply::Sent { .. }), "{suspended}: {r:?}");
        assert_eq!(w.sent().len(), n + 1);
        assert!(!suspended || w.s.mock.ddp_connections() == sessions);
    }
}

/// A signed-out account sends and marks nothing.
#[test]
fn a_signed_out_account_answers_so() {
    let w = awake("quick-signed-out");
    let a = w.s.account.clone();
    call("logout", async move { a.logout(false).await }).unwrap();
    assert!(!w.offered(QUIET));
    let QuickReply::NotSent { error } = w.reply(note(QUIET, 2), "x") else {
        panic!("sent");
    };
    assert_eq!(error.kind, ErrorKind::NotSignedIn);
    let QuickRead::Failed { error } = w.read(note(QUIET, 2)) else {
        panic!("read");
    };
    assert_eq!(error.kind, ErrorKind::NotSignedIn);
}

#[test]
fn a_reply_is_offered_where_it_may_work() {
    let w = world("quick-offered");
    let of = [QUIET, ENC, RO, "never-heard-of"].map(|r| w.offered(r));
    assert_eq!(of, [true, false, false, true]);
}

/// The phone's secrets cannot be read yet: an offer waits for its bound, a
/// reply until they can, and one whose bound ends sends nothing later. Red
/// without the wait.
#[test]
fn a_reply_waits_for_the_accounts_secrets() {
    let store = Arc::new(HostStore::default());
    let w = awake_with("quick-secrets", &store, true);
    let sid = w.s.account.server_id();
    wait_until("the stored token", || {
        store.entries().contains_key(&token_entry(&sid))
    });
    w.suspend();
    let next = w.next_process("quick-secrets-next");
    store
        .unavailable
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let rk = Rustket::with_host_secrets(next, store.clone()).unwrap();
    rk.set_keep_unsent(rustket_ffi::KeepUnsent::ALL);
    rk.begin_suspended();
    let r = rk.clone();
    block_on_foreign(async move { r.start().await }).unwrap();
    let account = rk.account(sid).unwrap();
    let r = reply_within(&account, note(QUIET, 2), "too late", 2_000);
    assert!(matches!(r, QuickReply::NotSent { .. }), "{r:?}");
    let a = account.clone();
    let offer = begun(async move { a.reply_offered(RO.into(), 20_000).await });
    let a = account.clone();
    let waiting = begun(async move {
        a.quick_reply(note(QUIET, 2), "in time".into(), 20_000)
            .await
    });
    store
        .unavailable
        .store(false, std::sync::atomic::Ordering::SeqCst);
    let r = rk.clone();
    block_on_foreign(async move { r.secrets_status().await }).unwrap();
    assert!(!join_within(offer).unwrap(), "the room is read-only");
    let r = join_within(waiting).unwrap();
    assert!(matches!(r, QuickReply::Sent { .. }), "{r:?}");
    let texts: Vec<Value> = w.sent().iter().map(|m| m["msg"].clone()).collect();
    assert_eq!(texts, ["in time"], "the first never leaves");
    let room = open(&account, QUIET, &RoomRec::new()).unwrap();
    let draft = call("draft", async move { room.draft().await }).unwrap();
    assert_eq!(draft, "too late");
}

/// The room is marked when nothing came after what was shown; the person's own
/// messages and the server's notes count for nothing.
#[test]
fn a_room_with_nothing_newer_is_read() {
    let w = world("quick-read");
    w.sub_is(QUIET, 2, T0 + 500);
    assert_eq!(w.read(note(QUIET, 2)), QuickRead::Read);
    assert_eq!(w.reads(), 1);
    let body = w.s.mock.requests_to("POST", READ)[0].json();
    assert_eq!(body["rid"], QUIET);
    assert_ne!(body["readThreads"], json!(true));
    let (own, note_ts) = (T0 + 5_000, T0 + 6_000);
    w.arrives(
        QUIET,
        message(QUIET, "own", own, (UID, "alice"), "mine"),
        own,
    );
    let mut joined = message(QUIET, "joined", note_ts, (BOB, "bob"), "bob");
    joined["t"] = json!("uj");
    w.arrives(QUIET, joined, note_ts);
    assert_eq!(w.read(note(QUIET, 2)), QuickRead::Read);
    assert_eq!(w.reads(), 2);
    // Read elsewhere: no request.
    w.sub_is(QUIET, 0, T0 + 9_000);
    assert_eq!(w.read(note(QUIET, 2)), QuickRead::Read);
    assert_eq!(w.reads(), 2);
}

/// Something newer, a message that is not where the notification said, and a
/// room the person marked unread: nothing is marked. Red with each look left
/// out.
#[test]
fn nothing_is_marked_that_was_not_shown() {
    let w = world("quick-left");
    w.sub_is(QUIET, 2, T0 + 500);
    assert_eq!(w.read(note(QUIET, 1)), QuickRead::LeftUnread, "newer");
    let elsewhere = QuickNote {
        message_id: mid(MAIN, 119),
        ..note(QUIET, 2)
    };
    assert_eq!(w.read(elsewhere), QuickRead::LeftUnread, "another room's");
    let gone = QuickNote {
        message_id: "gone".into(),
        ..note(QUIET, 2)
    };
    assert_eq!(w.read(gone), QuickRead::LeftUnread, "deleted");
    w.sub_is(THREADS, 2, T0 + 500);
    let mut m = message(THREADS, "late", T0 + 200_000, (BOB, "bob"), "t");
    m["tmid"] = json!(mid(THREADS, 0));
    w.arrives(THREADS, m, T0 + 200_000);
    let as_the_rooms = QuickNote {
        message_id: "late".into(),
        ..note(THREADS, 0)
    };
    assert_eq!(w.read(as_the_rooms), QuickRead::LeftUnread);
    // Marked unread from the shown message, and from an earlier one.
    for ts in [T0 + 2_000, T0 + 1_000] {
        w.sub_is(QUIET, 1, ts - 1);
        assert_eq!(w.read(note(QUIET, 2)), QuickRead::LeftUnread, "by hand");
    }
    // From one far above the page that is read.
    w.sub_is(MAIN, 1, T0 + 10_000 - 1);
    assert_eq!(w.read(note(MAIN, 119)), QuickRead::LeftUnread, "far above");
    w.sub_is(MAIN, 1, T0 + 10_500);
    assert_eq!(w.read(note(MAIN, 50)), QuickRead::LeftUnread, "not reached");
    assert_eq!(w.reads(), 0);
    assert_eq!(w.read(note(MAIN, 119)), QuickRead::Read);
    assert_eq!(w.reads(), 1);
}

/// A thread is marked by itself, and not when a newer reply is there.
#[test]
fn a_thread_is_read_by_itself() {
    let w = world("quick-read-thread");
    let parent = |tlm: i64| {
        let mut m = message(THREADS, &mid(THREADS, 0), T0, (BOB, "bob"), "t");
        m["tlm"] = json!(iso(tlm));
        m["tcount"] = json!(50);
        let mut set = w.threads.message_reply.lock().unwrap();
        let r = Reply::json(200, json!({"message": m, "success": true}));
        set.insert(mid(THREADS, 0), r);
    };
    let n = || QuickNote {
        thread_id: Some(mid(THREADS, 0)),
        ..note(THREADS, 59)
    };
    parent(T0 + 60_000);
    assert_eq!(w.read(n()), QuickRead::LeftUnread);
    let marks = || w.s.mock.requests_to("POST", READ_THREAD).len();
    assert_eq!(marks(), 0);
    parent(T0 + 59_000);
    assert_eq!(w.read(n()), QuickRead::Read);
    assert_eq!((marks(), w.reads()), (1, 0));
}

/// A mark that fails says so and is not tried again later.
#[test]
fn a_failed_mark_is_not_repeated() {
    let w = world("quick-read-fails");
    w.sub_is(QUIET, 2, T0 + 500);
    w.s.rooms
        .read_fail
        .store(1, std::sync::atomic::Ordering::Relaxed);
    assert!(matches!(w.read(note(QUIET, 2)), QuickRead::Failed { .. }));
    w.s.mock.shut();
    assert!(matches!(w.read(note(QUIET, 2)), QuickRead::Failed { .. }));
    w.s.mock.reopen();
    w.come_back();
    std::thread::sleep(WINDOW);
    assert_eq!(w.reads(), 1);
}

/// A mark ends with its call: beside a mark that hangs, of the open room too,
/// nothing leaves once the call was answered, and its own request is given up.
/// Red with a mark that waits behind the room's, and with a task left running.
#[test]
fn a_mark_ends_with_its_call() {
    let w = awake("quick-mark-ends");
    let _room = w.open(QUIET);
    w.suspend();
    w.sub_is(QUIET, 2, T0 + 500);
    w.s.mock.route("POST", READ, Reply::hang());
    let mark = || {
        let a = w.s.account.clone();
        begun(async move { a.quick_read(note(QUIET, 2), 2_500).await })
    };
    for r in [mark(), mark()] {
        let r = join_within(r).unwrap();
        assert!(matches!(r, QuickRead::Failed { .. }), "{r:?}");
    }
    let left = w.reads();
    wait_until("both given up", || w.s.mock.abandoned() == left);
    w.s.mock
        .route("POST", READ, Reply::json(200, json!({"success": true})));
    std::thread::sleep(WINDOW);
    assert_eq!(w.reads(), left, "nothing later");
}

/// Nothing of a reply reaches a log line.
#[test]
fn no_word_of_a_reply_in_a_log() {
    let logs = logs();
    let w = world("quick-logs");
    let text = "persimmon secret words";
    assert!(matches!(
        w.reply(note(QUIET, 2), text),
        QuickReply::Sent { .. }
    ));
    w.room_is(QUIET, json!({"encrypted": true}));
    assert_eq!(w.reply(note(QUIET, 2), text), QuickReply::InField);
    logs.with_flushed(|lines| {
        assert!(
            lines
                .iter()
                .any(|l| l.contains("a reply from a notification"))
        );
        assert!(!lines.iter().any(|l| l.contains("persimmon")));
    });
}

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let to = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy(&e.path(), &to);
        } else {
            // Windows copies no file another program has locked a part of.
            let copied = || match std::fs::copy(e.path(), &to) {
                Ok(_) => true,
                Err(err) if cfg!(windows) && err.raw_os_error() == Some(33) => false,
                Err(err) => panic!("{}: {err}", e.path().display()),
            };
            wait_until("a copy of the saved data", copied);
        }
    }
}

/// The process ends with a kept reply: the next one still looks for what it
/// answers before it goes. Red with the look kept in memory only.
#[test]
fn a_kept_reply_looks_also_after_the_process_ended() {
    let store = Arc::new(HostStore::default());
    let w = awake_with("quick-killed", &store, true);
    let sid = w.s.account.server_id();
    wait_until("the stored token", || {
        store.entries().contains_key(&token_entry(&sid))
    });
    w.suspend();
    w.s.mock.shut();
    let wrong = QuickNote {
        message_id: mid(MAIN, 3),
        ..note(QUIET, 2)
    };
    let kept = |n| match w.reply(n, "over the end") {
        QuickReply::Kept { id } => id,
        other => panic!("{other:?}"),
    };
    let (lost, found) = (kept(wrong), kept(note(OTHER, 0)));
    let next = w.next_process("quick-killed-next");
    w.s.mock.reopen();
    let rk = Rustket::with_host_secrets(next, store.clone()).unwrap();
    rk.set_keep_unsent(rustket_ffi::KeepUnsent::ALL);
    let r = rk.clone();
    block_on_foreign(async move { r.start().await }).unwrap();
    let account = rk.account(sid).unwrap();
    wait_until("online", || online(&account.state()));
    let room = open(&account, OTHER, &RoomRec::new()).unwrap();
    wait_until("the one that is found goes", || {
        is_sent(&room.snapshot(), &found)
    });
    let room = open(&account, QUIET, &RoomRec::new()).unwrap();
    wait_until("the other is left to the person", || {
        let t = room.snapshot();
        row(&t, &lost).is_some_and(|r| matches!(r.delivery, Delivery::Failed { .. }))
    });
    assert_eq!(w.sent().len(), 1);
}

/// While the app runs and its room is open, the workspace is enough for a
/// reply, and a mark goes the way of the room's own.
#[test]
fn an_open_app_needs_no_look() {
    let w = awake("quick-live");
    let room = w.open(OTHER);
    let asked = w.s.mock.requests_to("GET", INFO).len();
    let QuickReply::Sent { id } = w.reply(note(OTHER, 0), "live") else {
        panic!("not sent");
    };
    wait_until("the row", || is_sent(&room.snapshot(), &id));
    assert_eq!(w.s.mock.requests_to("GET", INFO).len(), asked);
    w.sub_is(OTHER, 1, T0 - 500);
    assert_eq!(w.read(note(OTHER, 0)), QuickRead::Read);
    assert_eq!(w.reads(), 1);
}
