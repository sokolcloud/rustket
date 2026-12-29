//! Running a slash command (`Room.run_command`) against the mock server of
//! `support/mock_rc.rs`, with the rooms of `support/rooms.rs`: the request
//! as the desktop makes it, the refusals before anything is sent, the
//! server's list loaded on demand, the server's refusals by code, a caller
//! that stops waiting, two calls on one room, sign-out and suspension.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::future::Future;
use std::sync::Arc;
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use rustket_core::cache::TimelineKey;
use rustket_ffi::{Connection, FfiError, Refusal, Room};
use serde_json::{Value, json};
use support::account::*;
use support::details::{asked, page, posted};
use support::find::{Scripted, extra_rooms, serve_rooms};
use support::mock_rc::{Gate, MockRc, Reply, UID, WAIT};
use support::rooms::*;
use support::saved::wait_saved_rows;

const COMMANDS_PATH: &str = "/api/v1/commands.list";
const RUN_PATH: &str = "/api/v1/commands.run";

/// The server's commands: one for everyone, one for the room's owners,
/// one for admins, one of an app.
fn commands() -> Vec<Value> {
    vec![
        // Marked as the server marks it: it runs all the same.
        json!({"command": "shrug", "params": "your_message_optional", "clientOnly": true}),
        json!({"command": "topic", "permission": "edit-room", "params": "Slash_Topic_Params"}),
        json!({"command": "archive", "permission": "archive-room"}),
        json!({"command": "poll", "appId": "app-poll", "clientOnly": false}),
    ]
}

/// `edit-room` for owners, `archive-room` for admins.
fn permissions(mock: &MockRc) {
    let list: Vec<Value> = [
        ("edit-room", json!(["admin", "owner"])),
        ("archive-room", json!(["admin"])),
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

/// The routes of this slice: the list of commands and `commands.run`
/// (each the default answer unless a test queued its answers).
struct Routes {
    list: Arc<Scripted>,
    run: Arc<Scripted>,
}

impl Routes {
    fn install(mock: &MockRc) -> Self {
        Self {
            list: Scripted::install(mock, "GET", COMMANDS_PATH, page("commands", commands())),
            run: Scripted::install(mock, "POST", RUN_PATH, ran()),
        }
    }
}

fn ran() -> Reply {
    Reply::json(200, json!({"result": null, "success": true}))
}

/// A signed-in account with the rooms of `support::rooms` (the user owns
/// [`MAIN`]), the permissions and the routes.
fn setup_commands(name: &str) -> (Setup, Routes) {
    setup_commands_with(name, |_, _, _| {})
}

/// [`setup_commands`] with `extra` run on the mock, its subscriptions and
/// its rooms before the login.
fn setup_commands_with(
    name: &str,
    extra: impl FnOnce(&MockRc, &mut Vec<Value>, &mut Vec<Value>),
) -> (Setup, Routes) {
    let s = setup_with(name, |mock| {
        permissions(mock);
        let (subs, mut all) = extra_rooms();
        let mut subs: Vec<Value> = subs
            .into_iter()
            .map(|mut s| {
                if s["rid"] == MAIN {
                    s["roles"] = json!(["owner"]);
                }
                s
            })
            .collect();
        extra(mock, &mut subs, &mut all);
        serve_rooms(mock, subs, all);
    });
    let routes = Routes::install(&s.mock);
    (s, routes)
}

fn run(room: &Arc<Room>, text: &str) -> Result<(), FfiError> {
    let (r, t) = (room.clone(), text.to_owned());
    call("run_command", async move { r.run_command(t).await })
}

/// Runs `text` on a thread of its own; its answer comes on the receiver. The
/// account has been told of it when this returns: what the test asks next
/// comes after it.
fn run_later(room: &Arc<Room>, text: &str) -> std::sync::mpsc::Receiver<Result<(), FfiError>> {
    let (tx, rx) = std::sync::mpsc::channel();
    let (r, t) = (room.clone(), text.to_owned());
    let mut running = Box::pin(async move { r.run_command(t).await });
    match running
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
    {
        Poll::Ready(answer) => {
            let _ = tx.send(answer);
        }
        Poll::Pending => {
            std::thread::spawn(move || {
                let _ = tx.send(call("run_command", running));
            });
        }
    }
    rx
}

/// The bodies of the `commands.run` requests so far.
fn bodies(mock: &MockRc) -> Vec<Value> {
    mock.requests_to("POST", RUN_PATH)
        .iter()
        .map(|r| r.json())
        .collect()
}

fn refused(refusal: Refusal) -> Result<(), FfiError> {
    Err(FfiError::Refused { refusal })
}

/// A built-in command runs as the desktop runs it: the list loaded first
/// (once), then `commands.run` with the command in lower case and without
/// its slash, the parameters trimmed, the room and a fresh trigger id; the
/// call answers after the server.
#[test]
fn a_built_in_command_runs() {
    let (s, routes) = setup_commands("cmd-runs");
    let room = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    let gate = Gate::new();
    routes.run.push(ran().held(&gate));
    let rx = run_later(&room, "  /Topic   Release on Friday  ");
    s.mock.wait_request(|r| r.is("POST", RUN_PATH));
    // Not before the server's answer.
    assert!(rx.recv_timeout(Duration::from_millis(300)).is_err());
    gate.open();
    assert_eq!(rx.recv_timeout(WAIT), Ok(Ok(())));
    assert_eq!(run(&room, "/shrug ¯\\_(ツ)_/¯ 😀"), Ok(()));
    assert_eq!(asked(&s.mock, COMMANDS_PATH), 1);
    let sent = bodies(&s.mock);
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0]["command"], "topic");
    assert_eq!(sent[0]["params"], "Release on Friday");
    assert_eq!(sent[0]["roomId"], MAIN);
    assert!(sent[0].get("tmid").is_none());
    assert_eq!(sent[1]["command"], "shrug");
    assert_eq!(sent[1]["params"], "¯\\_(ツ)_/¯ 😀");
    let trigger = |b: &Value| b["triggerId"].as_str().unwrap().to_owned();
    assert_eq!(trigger(&sent[0]).len(), 17);
    assert_ne!(trigger(&sent[0]), trigger(&sent[1]));
    room.detach();
}

/// On a thread's handle the command runs in the thread (`tmid`).
#[test]
fn a_thread_runs_it_in_the_thread() {
    let (s, _threads) = thread_setup("cmd-thread");
    let _routes = Routes::install(&s.mock);
    let tmid = mid(THREADS, 0);
    let thread = open_thread(&s.account, THREADS, &tmid, &RoomRec::new()).unwrap();
    assert_eq!(run(&thread, "/shrug in the thread"), Ok(()));
    let sent = bodies(&s.mock);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["roomId"], THREADS);
    assert_eq!(sent[0]["tmid"], tmid.as_str());
    thread.detach();
}

/// Every refusal of the facade comes before anything is run.
#[test]
fn refusals_run_nothing() {
    let (s, _routes) = setup_commands("cmd-refused");
    let room = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    for text in ["hello", "", "  ", "/", "x /shrug", "//shrug"] {
        assert!(
            matches!(run(&room, text), Err(FfiError::InvalidArgument { .. })),
            "{text:?}"
        );
    }
    let huge = format!("/shrug {}", "x".repeat(1024 * 1024));
    assert!(matches!(
        run(&room, &huge),
        Err(FfiError::InvalidArgument { .. })
    ));
    let long = format!("/shrug {}", "x".repeat(5000));
    assert_eq!(
        run(&room, &long),
        Err(FfiError::MessageTooLong { max: 5000 })
    );
    assert_eq!(run(&room, "/nope"), refused(Refusal::UnknownCommand));
    assert_eq!(run(&room, "/poll Lunch?"), refused(Refusal::AppCommand));
    assert_eq!(run(&room, "/archive"), refused(Refusal::NotAllowed));
    let long_name = format!("/{}", "n".repeat(300));
    assert_eq!(run(&room, &long_name), refused(Refusal::UnknownCommand));
    room.detach();
    assert_eq!(run(&room, "/shrug"), Err(FfiError::UnknownRoom));
    let ro = open(&s.account, RO, &RoomRec::new()).unwrap();
    assert_eq!(run(&ro, "/shrug"), refused(Refusal::RoomNotWritable));
    ro.detach();
    let enc = open(&s.account, ENC, &RoomRec::new()).unwrap();
    assert_eq!(run(&enc, "/shrug"), Err(FfiError::EncryptionRequired));
    enc.detach();
    assert_eq!(posted(&s.mock, RUN_PATH), 0);
}

/// Saved rooms do not know whether a room was encrypted since: before the
/// first load is in, neither a command nor an edit leaves, and once it says
/// that the room is encrypted neither does later.
#[test]
fn nothing_typed_leaves_over_saved_rooms() {
    let mock = MockRc::start();
    let rooms_mock = RoomsMock::install(&mock);
    permissions(&mock);
    mock.set_setting("Message_AllowEditing", json!(true));
    let ts = T0 + 200_000;
    let mine = message(MAIN, "mine", ts, (UID, "alice"), "my words");
    let mut history = rooms_mock.history.lock().unwrap();
    history.get_mut(MAIN).unwrap().push((ts, mine));
    drop(history);
    let store = Arc::new(HostStore::default());
    let (rk, account, dirs) = account_with_store(&mock, "cmd-saved", &store);
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    let sid = account.server_id();
    wait_until("the stored token", || {
        store.entries().contains_key(&token_entry(&sid))
    });
    let obs = RoomRec::new();
    let room = open(&account, MAIN, &obs).unwrap();
    obs.wait_timeline("the own message", |t| row(t, "mine").is_some());
    wait_saved_rows(&dirs, &sid, &TimelineKey::room(MAIN), "mine");
    drop((room, rk, account));

    // Encrypted meanwhile; the first load that would say so waits.
    let routes = Routes::install(&mock);
    let gate = Gate::new();
    let subs = json!({"update": subscriptions(), "remove": [], "success": true});
    let held = Reply::json(200, subs).held(&gate);
    mock.route("GET", "/api/v1/subscriptions.get", held);
    let mut all = rooms();
    for r in &mut all {
        if r["_id"] == MAIN {
            r["encrypted"] = json!(true);
        }
    }
    let all = json!({"update": all, "remove": [], "success": true});
    mock.route("GET", "/api/v1/rooms.get", Reply::json(200, all));
    let rk = start_with_store(&dirs, &store);
    let account = rk.account(sid).unwrap();
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    rec.wait_state("the live connection", |s| {
        s.connection == Connection::Online
    });
    mock.wait_request(|r| r.is("GET", "/api/v1/subscriptions.get"));
    // They are opened beside the session: either may be first.
    rec.wait_list("the saved rooms", |l| !l.sections.is_empty());
    let obs = RoomRec::new();
    let room = open(&account, MAIN, &obs).unwrap();
    obs.wait_timeline("the saved row", |t| row(t, "mine").is_some());
    let edit = |text: &str| {
        let (r, t) = (room.clone(), text.to_owned());
        call("edit", async move { r.edit("mine".into(), t, None).await })
    };
    let nothing_left = || {
        assert_eq!(posted(&mock, RUN_PATH), 0);
        assert_eq!(posted(&mock, "/api/v1/chat.update"), 0);
    };
    assert_eq!(run(&room, "/shrug at home"), Err(FfiError::NotConnected));
    assert_eq!(edit("other words"), refused(Refusal::CatchingUp));
    nothing_left();
    gate.open();
    rec.wait_list("the loaded rooms", |l| l.loaded);
    assert_eq!(
        run(&room, "/shrug at home"),
        Err(FfiError::EncryptionRequired)
    );
    assert!(edit("other words").is_err());
    nothing_left();
    drop(routes);
}

/// An edit kept over the end of the process, in front of rows saved here: its
/// base is compared with none of them, neither before the load nor while the
/// first page is on its way (`CatchingUp`, nothing sent), and then with what
/// the server has. Seen red without `is_current`: a base newer than the saved
/// row was refused as changed, and one equal to it went out over the change.
#[test]
fn a_base_is_not_compared_with_saved_rows() {
    let mock = MockRc::start();
    let rooms_mock = RoomsMock::install(&mock);
    permissions(&mock);
    mock.set_setting("Message_AllowEditing", json!(true));
    let ts = T0 + 200_000;
    let mine = message(MAIN, "mine", ts, (UID, "alice"), "my words");
    let mut history = rooms_mock.history.lock().unwrap();
    history.get_mut(MAIN).unwrap().push((ts, mine));
    drop(history);
    let store = Arc::new(HostStore::default());
    let (rk, account, dirs) = account_with_store(&mock, "edit-base-saved", &store);
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    let sid = account.server_id();
    wait_until("the stored token", || {
        store.entries().contains_key(&token_entry(&sid))
    });
    let obs = RoomRec::new();
    let room = open(&account, MAIN, &obs).unwrap();
    obs.wait_timeline("the own message", |t| row(t, "mine").is_some());
    wait_saved_rows(&dirs, &sid, &TimelineKey::room(MAIN), "mine");
    drop((room, rk, account));

    // Changed elsewhere while nothing ran; the load and then the page wait.
    for (_, m) in rooms_mock.history.lock().unwrap().get_mut(MAIN).unwrap() {
        if m["_id"] == "mine" {
            m["msg"] = json!("of the moderator");
            m["_updatedAt"] = json!(iso(T0 + 500_000));
            m["editedAt"] = json!(iso(T0 + 500_000));
            m["editedBy"] = json!({"_id": "mod", "username": "mod"});
        }
    }
    let gate = Gate::new();
    let subs = json!({"update": subscriptions(), "remove": [], "success": true});
    let held = Reply::json(200, subs).held(&gate);
    mock.route("GET", "/api/v1/subscriptions.get", held);
    let page_gate = Gate::new();
    *rooms_mock.history_gate.lock().unwrap() = Some(page_gate.clone());
    let rk = start_with_store(&dirs, &store);
    let account = rk.account(sid).unwrap();
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    rec.wait_state("the live connection", |s| {
        s.connection == Connection::Online
    });
    mock.wait_request(|r| r.is("GET", "/api/v1/subscriptions.get"));
    rec.wait_list("the saved rooms", |l| !l.sections.is_empty());
    let obs = RoomRec::new();
    let room = open(&account, MAIN, &obs).unwrap();
    obs.wait_timeline("the saved row", |t| row(t, "mine").is_some());
    let edit = |base: &str| {
        let (r, b) = (room.clone(), Some(base.to_owned()));
        call("edit", async move {
            r.edit("mine".into(), "typed".into(), b).await
        })
    };
    assert_eq!(edit("my newer words"), refused(Refusal::CatchingUp));
    assert_eq!(edit("my words"), refused(Refusal::CatchingUp));
    gate.open();
    rec.wait_list("the caught up rooms", |l| l.caught_up);
    assert!(current(&room).saved_rows);
    assert_eq!(edit("my words"), refused(Refusal::CatchingUp));
    page_gate.open();
    obs.wait_timeline("the first page", |t| {
        !t.saved_rows && row(t, "mine").is_some_and(|r| r.edited)
    });
    assert_eq!(edit("my words"), refused(Refusal::ChangedMeanwhile));
    assert_eq!(posted(&mock, "/api/v1/chat.update"), 0);
}

/// An end-to-end encrypted room whose server allows unencrypted messages
/// (no key: the facade holds none): a command may post its parameters as
/// a message (`/shrug x`), and the facade sends no plain text into such a
/// room, so it is refused as `send` refuses a text there; `suggest`
/// offers nothing in it.
#[test]
fn no_command_in_an_encrypted_room_that_allows_plain_text() {
    let (s, _routes) = setup_commands_with("cmd-enc-allow", |mock, _, _| {
        mock.set_setting("E2E_Enable", json!(true));
        mock.set_setting("E2E_Allow_Unencrypted_Messages", json!(true));
    });
    let enc = open(&s.account, ENC, &RoomRec::new()).unwrap();
    assert_eq!(
        run(&enc, "/shrug in enc"),
        Err(FfiError::EncryptionRequired)
    );
    assert_eq!(run(&enc, "/me waves"), Err(FfiError::EncryptionRequired));
    let r = enc.clone();
    let offered = call(
        "suggest",
        async move { r.suggest("/".into(), 1, true).await },
    );
    assert_eq!(offered, Ok(None));
    enc.detach();
    assert_eq!(posted(&s.mock, RUN_PATH), 0);
}

/// The room becomes end-to-end encrypted (the stream's mark) while a call
/// waits for the server's list of commands: refused at its turn, nothing
/// run (the room's rule is asked at the call's turn, not when it came).
#[test]
fn a_room_encrypted_while_the_call_waits_is_refused_at_its_turn() {
    let (s, routes) = setup_commands_with("cmd-enc-late", |mock, _, _| {
        mock.set_setting("E2E_Enable", json!(true));
        mock.set_setting("E2E_Allow_Unencrypted_Messages", json!(true));
    });
    let obs = RoomRec::new();
    let room = open(&s.account, MAIN, &obs).unwrap();
    let gate = Gate::new();
    routes.list.push(page("commands", commands()).held(&gate));
    let rx = run_later(&room, "/shrug while waiting");
    s.mock.wait_request(|r| r.is("GET", COMMANDS_PATH));
    s.mock.stream(
        "stream-notify-user",
        &format!("{UID}/rooms-changed"),
        json!(["updated", room_event(MAIN, json!({"encrypted": true}))]),
    );
    // Texts may go unencrypted here (the header allows sending), commands not.
    obs.wait_timeline("encrypted", |t| t.header.encryption.encrypted);
    gate.open();
    assert_eq!(rx.recv_timeout(WAIT), Ok(Err(FfiError::EncryptionRequired)));
    assert_eq!(posted(&s.mock, RUN_PATH), 0);
    room.detach();
}

/// E2E on with unencrypted messages allowed, a room known only by its
/// subscription (no room object, no key): refused, nothing run.
#[test]
fn a_room_known_by_its_subscription_only_is_refused() {
    let (s, _routes) = setup_commands_with("cmd-subonly", |mock, subs, _| {
        mock.set_setting("E2E_Enable", json!(true));
        mock.set_setting("E2E_Allow_Unencrypted_Messages", json!(true));
        subs.push(sub("r-subonly", "p", 0, None));
    });
    let room = open(&s.account, "r-subonly", &RoomRec::new()).unwrap();
    assert_eq!(run(&room, "/shrug x"), Err(FfiError::EncryptionRequired));
    room.detach();
    assert_eq!(posted(&s.mock, RUN_PATH), 0);
}

/// Threads turned off while a thread's handle is open: the command is
/// refused as `send` refuses a reply there, nothing more is run.
#[test]
fn a_thread_refuses_the_command_once_threads_are_off() {
    let (s, _threads) = thread_setup("cmd-thread-off");
    let _routes = Routes::install(&s.mock);
    let tmid = mid(THREADS, 0);
    let thread = open_thread(&s.account, THREADS, &tmid, &RoomRec::new()).unwrap();
    assert_eq!(run(&thread, "/shrug on"), Ok(()));
    s.mock.stream(
        "stream-notify-all",
        "public-settings-changed",
        json!(["updated", {"_id": "Threads_enabled", "value": false}]),
    );
    wait_until("threads off in the header", || {
        let r = open(&s.account, THREADS, &RoomRec::new()).unwrap();
        let off = !r.snapshot().header.threads;
        r.detach();
        off
    });
    assert_eq!(run(&thread, "/shrug off"), refused(Refusal::ThreadsOff));
    assert_eq!(posted(&s.mock, RUN_PATH), 1);
    thread.detach();
}

/// The list is loaded when a command needs it; a failed load (or an empty
/// list: the server's Apps-Engine still starting) is the call's error, and
/// the next command tries again at once (no pause, unlike the
/// suggestions).
#[test]
fn the_list_is_loaded_on_demand_and_again_after_a_failure() {
    let (s, routes) = setup_commands("cmd-list");
    let room = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    routes.list.push(page("commands", Vec::new()));
    routes
        .list
        .push(Reply::json(500, json!({"success": false})));
    assert!(matches!(run(&room, "/shrug"), Err(FfiError::Server { .. })));
    assert!(matches!(run(&room, "/shrug"), Err(FfiError::Server { .. })));
    assert_eq!(asked(&s.mock, COMMANDS_PATH), 2);
    assert_eq!(posted(&s.mock, RUN_PATH), 0);
    assert_eq!(run(&room, "/shrug"), Ok(()));
    assert_eq!(asked(&s.mock, COMMANDS_PATH), 3);
    assert_eq!(posted(&s.mock, RUN_PATH), 1);
    // A suggestion's load is waited for, not started twice.
    let gate = Gate::new();
    routes.list.push(page("commands", commands()).held(&gate));
    s.account
        .advance_reading_clock_for_tests(Duration::from_secs(601));
    let r = room.clone();
    let first = call(
        "suggest",
        async move { r.suggest("/".into(), 1, false).await },
    )
    .unwrap()
    .unwrap();
    assert!(first.pending);
    let rx = run_later(&room, "/shrug again");
    assert!(rx.recv_timeout(Duration::from_millis(300)).is_err());
    gate.open();
    assert_eq!(rx.recv_timeout(WAIT), Ok(Ok(())));
    assert_eq!(asked(&s.mock, COMMANDS_PATH), 4);
    room.detach();
}

/// A command whose list cannot be loaded for want of a connection was not
/// sent: `NotConnected`, not the unknown outcome of a failed run (the
/// list's ten minutes are over, or it was never loaded, and the device is
/// offline).
#[test]
fn a_list_that_cannot_be_loaded_offline_is_not_connected() {
    let (s, _routes) = setup_commands("cmd-list-offline");
    let room = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    s.mock.close();
    assert_eq!(run(&room, "/shrug"), Err(FfiError::NotConnected));
    assert_eq!(posted(&s.mock, RUN_PATH), 0);
    room.detach();
}

/// The server's refusals by their code, never its text; the parameters
/// and the server's text reach no log line.
#[test]
fn server_refusals_by_code() {
    let logs = logs();
    let (s, routes) = setup_commands("cmd-server");
    let room = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    let no = |status: u16, body: Value| routes.run.push(Reply::json(status, body));
    no(
        400,
        json!({"success": false,
               "error": "The command provided does not exist (or is disabled)."}),
    );
    no(
        400,
        json!({"success": false, "error": "secret Not authorized",
               "errorType": "error-not-authorized"}),
    );
    no(403, json!({"success": false, "error": "secret forbidden"}));
    no(400, json!({"success": false, "error": "Invalid thread."}));
    no(
        400,
        json!({"success": false, "error": "secret must be string",
               "errorType": "invalid-params"}),
    );
    no(
        400,
        json!({"success": false, "error": "secret owner",
               "errorType": "error-you-are-last-owner"}),
    );
    no(500, json!({"success": false, "error": "secret crash"}));
    let want = [
        refused(Refusal::UnknownCommand),
        refused(Refusal::NotAllowed),
        refused(Refusal::NotAllowed),
        refused(Refusal::MessageGone),
        Err(FfiError::InvalidArgument {
            reason: "the server refused the command's parameters".into(),
        }),
        refused(Refusal::LastOwner),
        Err(FfiError::Server {
            reason: "the server failed (HTTP 500)".into(),
        }),
    ];
    for w in want {
        let got = run(&room, "/shrug secretparam");
        assert_eq!(got, w);
        assert!(!format!("{got:?}").contains("secret"));
    }
    assert_eq!(posted(&s.mock, RUN_PATH), 7);
    let lines = logs.flushed_since_start();
    // The parameter, not the bare word "secret": the keyring's debug line of a store write
    // has it on Windows.
    let leaked: Vec<&String> = lines.iter().filter(|l| l.contains("secretparam")).collect();
    assert!(leaked.is_empty(), "{leaked:?}");
    room.detach();
}

/// A caller that stops waiting (Kotlin) does not stop the command: its
/// request runs to its end, and the room's next command runs after it.
#[test]
fn a_cancelled_call_still_runs() {
    let (s, routes) = setup_commands("cmd-cancel");
    let room = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    let gate = Gate::new();
    routes.run.push(ran().held(&gate));
    let r = room.clone();
    poll_once_and_drop(async move { r.run_command("/shrug one".into()).await });
    s.mock.wait_request(|r| r.is("POST", RUN_PATH));
    let rx = run_later(&room, "/shrug two");
    assert!(rx.recv_timeout(Duration::from_millis(300)).is_err());
    assert_eq!(posted(&s.mock, RUN_PATH), 1);
    gate.open();
    assert_eq!(rx.recv_timeout(WAIT), Ok(Ok(())));
    let sent = bodies(&s.mock);
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0]["params"], "one");
    assert_eq!(sent[1]["params"], "two");
    room.detach();
}

/// One command of a room at a time: a second call waits behind the first
/// and runs after it; another room's command does not wait.
#[test]
fn two_calls_on_one_room_run_in_turn() {
    let (s, routes) = setup_commands("cmd-two");
    let room = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    let quiet = open(&s.account, QUIET, &RoomRec::new()).unwrap();
    let gate = Gate::new();
    routes.run.push(ran().held(&gate));
    let first = run_later(&room, "/shrug first");
    s.mock.wait_request(|r| r.is("POST", RUN_PATH));
    let second = run_later(&room, "/shrug second");
    assert_eq!(run(&quiet, "/shrug elsewhere"), Ok(()));
    assert!(second.recv_timeout(Duration::from_millis(300)).is_err());
    assert_eq!(posted(&s.mock, RUN_PATH), 2);
    gate.open();
    assert_eq!(first.recv_timeout(WAIT), Ok(Ok(())));
    assert_eq!(second.recv_timeout(WAIT), Ok(Ok(())));
    let params: Vec<Value> = bodies(&s.mock)
        .into_iter()
        .map(|b| b["params"].clone())
        .collect();
    assert_eq!(params, ["first", "elsewhere", "second"]);
    room.detach();
    quiet.detach();
}

/// A sign-out answers every call `NotSignedIn` at once: the one whose
/// request runs (it may still run on the server), the one waiting behind
/// it, and one waiting for the list.
#[test]
fn a_sign_out_ends_the_waiting_calls() {
    let (s, routes) = setup_commands("cmd-signout");
    let room = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    let quiet = open(&s.account, QUIET, &RoomRec::new()).unwrap();
    assert_eq!(run(&room, "/shrug warm"), Ok(()));
    routes.run.push(Reply::hang());
    let running = run_later(&room, "/shrug running");
    s.mock
        .wait_request(|r| r.is("POST", RUN_PATH) && r.json()["params"] == "running");
    let queued = run_later(&room, "/shrug queued");
    routes.list.push(Reply::hang());
    s.account
        .advance_reading_clock_for_tests(Duration::from_secs(601));
    let listing = run_later(&quiet, "/shrug listing");
    wait_until("the second load of the list", || {
        asked(&s.mock, COMMANDS_PATH) == 2
    });
    let a = s.account.clone();
    call("logout", async move { a.logout(false).await }).unwrap();
    for rx in [running, queued, listing] {
        assert_eq!(rx.recv_timeout(WAIT), Ok(Err(FfiError::NotSignedIn)));
    }
    assert_eq!(posted(&s.mock, RUN_PATH), 2);
}

/// A suspension answers the calls not sent yet `NotConnected`; the one
/// whose request runs answers as usual; while suspended nothing is sent.
#[test]
fn a_suspension_ends_the_calls_not_sent() {
    let (s, routes) = setup_commands("cmd-suspend");
    let room = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    let gate = Gate::new();
    routes.run.push(ran().held(&gate));
    let running = run_later(&room, "/shrug running");
    s.mock.wait_request(|r| r.is("POST", RUN_PATH));
    let queued = run_later(&room, "/shrug queued");
    assert!(queued.recv_timeout(Duration::from_millis(300)).is_err());
    let rk = s.rk.clone();
    call("suspend", async move { rk.suspend().await }).unwrap();
    assert_eq!(queued.recv_timeout(WAIT), Ok(Err(FfiError::NotConnected)));
    gate.open();
    assert_eq!(running.recv_timeout(WAIT), Ok(Ok(())));
    assert_eq!(run(&room, "/shrug later"), Err(FfiError::NotConnected));
    assert_eq!(posted(&s.mock, RUN_PATH), 1);
    room.detach();
}

/// What a transport failure says about the command: a connection that
/// could not be made sent nothing (`NotConnected`: the mock's port closed,
/// the session's socket open); an answer cut after the server read the
/// request leaves the outcome unknown (`Network`).
#[test]
fn a_connection_never_made_is_not_connected_and_a_cut_answer_is_network() {
    let (s, routes) = setup_commands("cmd-transport");
    let room = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    // The list is kept: the next calls go straight to `commands.run`.
    assert_eq!(run(&room, "/shrug warm"), Ok(()));
    routes.run.push(Reply::cut());
    let got = run(&room, "/shrug cut");
    assert!(matches!(got, Err(FfiError::Network { .. })), "{got:?}");
    assert_eq!(posted(&s.mock, RUN_PATH), 2);
    s.mock.close();
    assert_eq!(run(&room, "/shrug unsent"), Err(FfiError::NotConnected));
    assert_eq!(posted(&s.mock, RUN_PATH), 2);
    room.detach();
}
