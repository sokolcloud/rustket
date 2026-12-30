//! Actions on a message (`Room.message_actions`, `react`, `edit_source`,
//! `edit`, `delete_message`, `message_link`, `who_reacted`) against the mock
//! server: what goes out, what is refused before anything goes out, and that
//! a call answers only after the timeline that shows its effect.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::sync::{Arc, Mutex};

use rocketchat::RcDate;
use rustket_ffi::{
    Delivery, FfiError, MessageAction, MessageBody, Refusal, Room, TimelineSnapshot, WhoReacted,
};
use serde_json::{Value, json};
use support::mock_rc::{Gate, MockRc, Reply, UID};
use support::rooms::*;

/// Alice's own messages, newest in the room: `mine-0` … `mine-3`.
fn own(i: usize) -> String {
    format!("mine-{i}")
}

/// What the mock's action routes answer.
#[derive(Default)]
struct Routes {
    /// The next `chat.react` / `chat.update` / `chat.delete` fails with
    /// this error type (400).
    react_error: Mutex<Option<String>>,
    update_error: Mutex<Option<String>>,
    delete_error: Mutex<Option<String>>,
    /// What `chat.getMessage` answers (the read-back after a delete or a
    /// reaction): the message as the server has it, or the server's "No
    /// message found" failure when `None`.
    read_back: Mutex<Option<Value>>,
}

fn failure(error_type: &str) -> Reply {
    Reply::json(
        400,
        json!({"success": false, "error": "refused [x]", "errorType": error_type}),
    )
}

fn install(mock: &MockRc, routes: &Arc<Routes>) {
    mock.route(
        "GET",
        "/api/v1/permissions.listAll",
        Reply::json(
            200,
            json!({"update": [
                {"_id": "delete-own-message", "roles": ["user"], "_updatedAt": iso(T0)},
                {"_id": "edit-message", "roles": ["moderator"], "_updatedAt": iso(T0)},
                {"_id": "delete-message", "roles": ["moderator"], "_updatedAt": iso(T0)},
            ], "remove": [], "success": true}),
        ),
    );
    mock.set_setting("Message_AllowEditing", json!(true));
    mock.set_setting("Message_AllowDeleting", json!(true));
    let r = routes.clone();
    mock.route_fn("POST", "/api/v1/chat.react", move |_| {
        match r.react_error.lock().unwrap().take() {
            Some(e) => failure(&e),
            None => Reply::json(200, json!({"success": true})),
        }
    });
    let r = routes.clone();
    mock.route_fn("POST", "/api/v1/chat.update", move |req| {
        if let Some(e) = r.update_error.lock().unwrap().take() {
            return failure(&e);
        }
        let b = req.json();
        let now = RcDate::now().timestamp_millis();
        let mut m = message(
            b["roomId"].as_str().unwrap(),
            b["msgId"].as_str().unwrap(),
            T0 + 200_000,
            (UID, "alice"),
            b["text"].as_str().unwrap(),
        );
        m["_updatedAt"] = json!(iso(now));
        m["editedAt"] = json!(iso(now));
        m["editedBy"] = json!({"_id": UID, "username": "alice"});
        Reply::json(200, json!({"message": m, "success": true}))
    });
    let r = routes.clone();
    mock.route_fn("POST", "/api/v1/chat.delete", move |_| {
        match r.delete_error.lock().unwrap().take() {
            Some(e) => failure(&e),
            None => Reply::json(200, json!({"success": true})),
        }
    });
    let r = routes.clone();
    mock.route_fn("GET", "/api/v1/chat.getMessage", move |_| {
        match r.read_back.lock().unwrap().clone() {
            Some(m) => Reply::json(200, json!({"message": m, "success": true})),
            None => Reply::json(
                400,
                json!({"success": false, "error": "No message found with the id of \"x\"."}),
            ),
        }
    });
}

struct World {
    s: Setup,
    routes: Arc<Routes>,
    room: Arc<Room>,
    _obs: Arc<RoomRec>,
}

/// Signs in, adds alice's messages and a reacted message of bob's to the
/// main room, opens it and waits for them.
fn world(name: &str) -> World {
    world_with(name, |_| {}, |_| {})
}

/// [`world`] with `prepare` run on the mock before the login and `extra`
/// messages added to the main room's history.
fn world_with(
    name: &str,
    prepare: impl FnOnce(&MockRc),
    extra: impl FnOnce(&mut Vec<(i64, Value)>),
) -> World {
    let routes = Arc::new(Routes::default());
    let r = routes.clone();
    let s = setup_with(name, move |m| {
        install(m, &r);
        prepare(m);
    });
    {
        let mut h = s.rooms.history.lock().unwrap();
        let main = h.get_mut(MAIN).unwrap();
        extra(main);
        for i in 0..4 {
            let ts = T0 + 200_000 + i as i64 * 1000;
            main.push((
                ts,
                message(MAIN, &own(i), ts, (UID, "alice"), &format!("mine {i}")),
            ));
        }
        let ts = T0 + 210_000;
        let mut reacted = message(MAIN, "reacted", ts, (BOB, "bob"), "react to me");
        reacted["reactions"] = json!({
            ":gone_custom:": {"usernames": ["bob"]},
            ":+1:": {"usernames": ["bob", "carol"], "names": ["Bob", "Carol"]},
        });
        main.push((ts, reacted));
        let ts = T0 + 211_000;
        main.push((
            ts,
            message(MAIN, "long", ts, (UID, "alice"), &"x".repeat(5001)),
        ));
    }
    let obs = RoomRec::new();
    let room = open(&s.account, MAIN, &obs).unwrap();
    obs.wait_timeline("alice's messages", |t| row(t, "long").is_some());
    World {
        s,
        routes,
        room,
        _obs: obs,
    }
}

fn actions(room: &Arc<Room>, id: &str) -> Result<Vec<MessageAction>, FfiError> {
    let (r, id) = (room.clone(), id.to_owned());
    call(
        "message_actions",
        async move { r.message_actions(id).await },
    )
}

fn react(room: &Arc<Room>, id: &str, reaction: &str, on: bool) -> Result<(), FfiError> {
    let (r, id, reaction) = (room.clone(), id.to_owned(), reaction.to_owned());
    call("react", async move { r.react(id, reaction, on).await })
}

fn edit_source(room: &Arc<Room>, id: &str) -> Result<String, FfiError> {
    let (r, id) = (room.clone(), id.to_owned());
    call("edit_source", async move { r.edit_source(id).await })
}

fn edit(room: &Arc<Room>, id: &str, text: &str) -> Result<(), FfiError> {
    edit_of(room, id, text, None)
}

/// `edit` with what the edit began with.
fn edit_of(room: &Arc<Room>, id: &str, text: &str, base: Option<&str>) -> Result<(), FfiError> {
    let (r, id, text) = (room.clone(), id.to_owned(), text.to_owned());
    let base = base.map(str::to_owned);
    call("edit", async move { r.edit(id, text, base).await })
}

fn delete(room: &Arc<Room>, id: &str) -> Result<(), FfiError> {
    let (r, id) = (room.clone(), id.to_owned());
    call("delete_message", async move { r.delete_message(id).await })
}

fn link(room: &Arc<Room>, id: &str) -> Result<String, FfiError> {
    let (r, id) = (room.clone(), id.to_owned());
    call("message_link", async move { r.message_link(id).await })
}

fn who(room: &Arc<Room>, id: &str) -> Result<WhoReacted, FfiError> {
    let (r, id) = (room.clone(), id.to_owned());
    call("who_reacted", async move { r.who_reacted(id).await })
}

fn refused(r: Result<impl std::fmt::Debug, FfiError>) -> Refusal {
    match r {
        Err(FfiError::Refused { refusal }) => refusal,
        other => panic!("not refused: {other:?}"),
    }
}

/// The reactions of row `id` as (key, count, mine).
fn reactions(t: &TimelineSnapshot, id: &str) -> Vec<(String, u32, bool)> {
    row(t, id)
        .unwrap()
        .reactions
        .iter()
        .map(|r| (r.key.clone(), r.count, r.mine))
        .collect()
}

#[test]
fn the_list_names_what_the_user_may_do() {
    use MessageAction::*;
    let w = world("actions-list");
    assert_eq!(
        actions(&w.room, &own(0)).unwrap(),
        [
            React,
            ReplyInThread,
            Quote,
            CopyLink,
            Forward,
            Edit,
            Star,
            Follow,
            Delete
        ]
    );
    assert_eq!(
        actions(&w.room, &mid(MAIN, 119)).unwrap(),
        [
            React,
            ReplyInThread,
            Quote,
            CopyLink,
            Forward,
            Star,
            MarkUnread,
            Follow,
            Report,
            ReportUser
        ]
    );
    assert_eq!(
        actions(&w.room, "reacted").unwrap(),
        [
            React,
            ReplyInThread,
            Quote,
            Reactions,
            CopyLink,
            Forward,
            Star,
            MarkUnread,
            Follow,
            Report,
            ReportUser
        ]
    );
    // A source over the server's limit is not offered for editing.
    assert_eq!(
        actions(&w.room, "long").unwrap(),
        [
            React,
            ReplyInThread,
            Quote,
            CopyLink,
            Forward,
            Star,
            Follow,
            Delete
        ]
    );
    assert_eq!(
        refused(actions(&w.room, "no-such-id")),
        Refusal::MessageGone
    );
    assert_eq!(
        refused(actions(&w.room, &"x".repeat(300))),
        Refusal::MessageGone
    );
    // A message on its way takes no action, and the calls say why.
    let gate = Gate::new();
    *w.s.rooms.send_gate.lock().unwrap() = Some(gate.clone());
    let pending = send(&w.room, "on its way").unwrap();
    assert_eq!(actions(&w.room, &pending).unwrap(), []);
    assert_eq!(refused(link(&w.room, &pending)), Refusal::NotSent);
    assert_eq!(
        refused(react(&w.room, &pending, "👍", true)),
        Refusal::NotSent
    );
    assert_eq!(refused(edit_source(&w.room, &pending)), Refusal::NotSent);
    assert_eq!(refused(delete(&w.room, &pending)), Refusal::NotSent);
    gate.open();
    // Sent before the next send fails: the held request may reach the mock
    // only now.
    w._obs
        .wait_timeline("the held message sent", |t| is_sent(t, &pending));
    // A failed message: the same.
    w.s.rooms
        .send_fail
        .store(1, std::sync::atomic::Ordering::SeqCst);
    let failed = send(&w.room, "fails").unwrap();
    w._obs.wait_timeline("the failed row", |t| {
        row(t, &failed).is_some_and(|r| matches!(r.delivery, Delivery::Failed { .. }))
    });
    assert_eq!(actions(&w.room, &failed).unwrap(), []);
    assert_eq!(
        refused(react(&w.room, &failed, "👍", true)),
        Refusal::NotSent
    );
    assert_eq!(refused(edit_source(&w.room, &failed)), Refusal::NotSent);
    assert_eq!(refused(delete(&w.room, &failed)), Refusal::NotSent);
    assert_eq!(refused(link(&w.room, &failed)), Refusal::NotSent);
}

#[test]
fn reactions_are_set_and_removed_idempotently() {
    let w = world("actions-react");
    let id = mid(MAIN, 119);
    let calls = || w.s.mock.requests_to("POST", "/api/v1/chat.react");
    // Set: the snapshot shows it when the call answers.
    react(&w.room, &id, "👍", true).unwrap();
    assert_eq!(
        reactions(&w.room.snapshot(), &id),
        [(":thumbsup:".to_owned(), 1, true)]
    );
    // Set again: the server is asked (it does nothing), nothing changes.
    react(&w.room, &id, "thumbsup", true).unwrap();
    assert_eq!(
        reactions(&w.room.snapshot(), &id),
        [(":thumbsup:".to_owned(), 1, true)]
    );
    react(&w.room, &id, ":thumbsup:", false).unwrap();
    assert!(reactions(&w.room.snapshot(), &id).is_empty());
    react(&w.room, &id, ":thumbsup:", false).unwrap();
    assert!(reactions(&w.room.snapshot(), &id).is_empty());
    let sent: Vec<Value> = calls().iter().map(|r| r.json()).collect();
    assert_eq!(
        sent,
        [
            json!({"messageId": id, "emoji": ":thumbsup:", "shouldReact": true}),
            json!({"messageId": id, "emoji": ":thumbsup:", "shouldReact": true}),
            json!({"messageId": id, "emoji": ":thumbsup:", "shouldReact": false}),
            json!({"messageId": id, "emoji": ":thumbsup:", "shouldReact": false}),
        ]
    );
    // A key the message carries goes back unchanged (the mock takes any
    // key; the real server refuses one it does not know: `NotAllowed`).
    react(&w.room, "reacted", ":gone_custom:", true).unwrap();
    react(&w.room, "reacted", ":+1:", true).unwrap();
    let mut got = reactions(&w.room.snapshot(), "reacted");
    got.sort();
    assert_eq!(
        got,
        [
            (":+1:".to_owned(), 3, true),
            (":gone_custom:".to_owned(), 2, true)
        ]
    );
    let last: Vec<String> = calls()[4..]
        .iter()
        .map(|r| r.json()["emoji"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(last, [":gone_custom:", ":+1:"]);
    // Unknown: refused, nothing sent.
    let before = calls().len();
    for bad in ["no_such_emoji", "", "hello world", &"x".repeat(300)] {
        assert_eq!(
            refused(react(&w.room, &id, bad, true)),
            Refusal::UnknownEmoji
        );
    }
    assert_eq!(calls().len(), before);
    // Refused by the server: the timeline does not change.
    *w.routes.react_error.lock().unwrap() = Some("error-not-allowed".into());
    assert_eq!(
        refused(react(&w.room, &id, "👍", true)),
        Refusal::NotAllowed
    );
    assert!(reactions(&w.room.snapshot(), &id).is_empty());
}

#[test]
fn edits_follow_the_send_rules() {
    let w = world("actions-edit");
    let id = own(1);
    let updates = || w.s.mock.requests_to("POST", "/api/v1/chat.update");
    assert_eq!(edit_source(&w.room, &id).unwrap(), "mine 1");
    // Empty, unchanged, a command, too long: nothing sent.
    assert!(matches!(
        edit(&w.room, &id, "  \n "),
        Err(FfiError::InvalidArgument { .. })
    ));
    edit(&w.room, &id, " mine 1\n").unwrap();
    assert_eq!(
        refused(edit(&w.room, &id, "/leave")),
        Refusal::CommandNotSent
    );
    assert_eq!(
        refused(edit(
            &w.room,
            &id,
            "[ ](http://localhost:3000/channel/main?msg=x)\n/leave"
        )),
        Refusal::CommandNotSent
    );
    // Blank lines between the quote links and the command too.
    assert_eq!(
        refused(edit(
            &w.room,
            &id,
            "[ ](http://localhost:3000/channel/main?msg=x)\n\n/leave"
        )),
        Refusal::CommandNotSent
    );
    assert!(matches!(
        edit(&w.room, &id, &"y".repeat(5001)),
        Err(FfiError::MessageTooLong { max: 5000 })
    ));
    assert!(updates().is_empty());
    // A change: the edited message is in the snapshot when the call answers.
    edit(&w.room, &id, "changed ```\ncode").unwrap();
    let t = w.room.snapshot();
    let r = row(&t, &id).unwrap();
    assert!(r.edited);
    assert!(matches!(&r.body, MessageBody::Rich { .. }));
    let sent = updates();
    assert_eq!(sent.len(), 1);
    assert_eq!(
        sent[0].json(),
        json!({"roomId": MAIN, "msgId": id, "text": "changed ```\ncode\n```"})
    );
    // Refused by the check: another user's message, a source over the limit.
    assert_eq!(
        refused(edit_source(&w.room, &mid(MAIN, 119))),
        Refusal::NotAllowed
    );
    assert_eq!(
        refused(edit(&w.room, &mid(MAIN, 119), "x")),
        Refusal::NotAllowed
    );
    assert!(matches!(
        edit_source(&w.room, "long"),
        Err(FfiError::MessageTooLong { max: 5000 })
    ));
    assert_eq!(updates().len(), 1);
    // Refused by the server.
    *w.routes.update_error.lock().unwrap() = Some("error-message-editing-blocked".into());
    assert_eq!(refused(edit(&w.room, &id, "again")), Refusal::MessageLocked);
    *w.routes.update_error.lock().unwrap() = Some("error-message-not-found".into());
    assert_eq!(refused(edit(&w.room, &id, "again")), Refusal::MessageGone);
}

/// An answer lost after the request arrived leaves the outcome open, a
/// connection never made is `NotConnected`; neither changes what is shown.
/// Seen red with `of_action` in place of `of_write` (the second).
#[test]
fn a_write_without_an_answer_says_whether_it_may_have_happened() {
    let w = world("actions-outcome");
    let id = own(1);
    type Write = Box<dyn Fn(&World) -> Result<(), FfiError>>;
    let writes: [(&str, Write); 3] = [
        ("chat.react", {
            let id = id.clone();
            Box::new(move |w| react(&w.room, &id, "👍", true))
        }),
        ("chat.update", {
            let id = id.clone();
            Box::new(move |w| edit(&w.room, &id, "changed"))
        }),
        ("chat.delete", {
            let id = id.clone();
            Box::new(move |w| delete(&w.room, &id))
        }),
    ];
    let before = row(&w.room.snapshot(), &id).unwrap().clone();
    let shown = || row(&w.room.snapshot(), &id).cloned();
    let asked = |path: &str| w.s.mock.requests_to("POST", path).len();
    for (name, write) in &writes {
        let path = format!("/api/v1/{name}");
        w.s.mock.route("POST", &path, Reply::cut());
        let e = write(&w).unwrap_err();
        assert!(e.may_have_happened(), "{name}: {e:?}");
        assert_eq!(asked(&path), 1, "{name}");
        assert_eq!(shown().as_ref(), Some(&before), "{name}");
    }
    w.s.mock.close();
    for (name, write) in &writes {
        assert_eq!(write(&w), Err(FfiError::NotConnected), "{name}");
        assert_eq!(asked(&format!("/api/v1/{name}")), 1, "{name}");
        assert_eq!(shown().as_ref(), Some(&before), "{name}");
    }
}

/// An edit past 1 MiB of UTF-8 is refused as a send is, where the server
/// allows more characters: nothing is sent.
#[test]
fn edits_refused_past_one_mib_of_text() {
    let w = world_with(
        "actions-edit-bytes",
        |m| m.set_setting("Message_MaxAllowedSize", json!(2_000_000)),
        |_| {},
    );
    assert_eq!(
        edit(&w.room, &own(1), &"y".repeat((1 << 20) + 1)),
        Err(FfiError::MessageTooLong { max: 349_525 })
    );
    assert!(
        w.s.mock
            .requests_to("POST", "/api/v1/chat.update")
            .is_empty()
    );
}

#[test]
fn deletes_show_what_the_server_kept() {
    let w = world("actions-delete");
    let deletes = || w.s.mock.requests_to("POST", "/api/v1/chat.delete");
    // Gone: the row is gone when the call answers.
    delete(&w.room, &own(2)).unwrap();
    assert!(row(&w.room.snapshot(), &own(2)).is_none());
    assert_eq!(
        deletes()[0].json(),
        json!({"roomId": MAIN, "msgId": own(2)})
    );
    // Kept as removed (show-deleted, a thread parent).
    let mut rm = message(MAIN, &own(3), T0 + 203_000, (UID, "alice"), "");
    rm["t"] = json!("rm");
    rm["_updatedAt"] = json!(iso(RcDate::now().timestamp_millis()));
    *w.routes.read_back.lock().unwrap() = Some(rm);
    delete(&w.room, &own(3)).unwrap();
    let t = w.room.snapshot();
    let r = row(&t, &own(3)).unwrap();
    assert!(matches!(r.body, MessageBody::Removed), "{:?}", r.body);
    assert_eq!(r.delivery, Delivery::Sent);
    assert_eq!(actions(&w.room, &own(3)).unwrap(), []);
    assert_eq!(refused(delete(&w.room, &own(3))), Refusal::MessageGone);
    // Refused by the check and by the server: the row stays.
    assert_eq!(
        refused(delete(&w.room, &mid(MAIN, 119))),
        Refusal::NotAllowed
    );
    assert_eq!(deletes().len(), 2);
    *w.routes.delete_error.lock().unwrap() = Some("error-action-not-allowed".into());
    assert_eq!(refused(delete(&w.room, &own(0))), Refusal::NotAllowed);
    assert!(row(&w.room.snapshot(), &own(0)).is_some());
}

#[test]
fn links_and_who_reacted() {
    let w = world("actions-link");
    let base = w.s.mock.url();
    assert_eq!(
        link(&w.room, &own(0)).unwrap(),
        format!("{}/channel/main?msg={}", base.trim_end_matches('/'), own(0))
    );
    assert_eq!(refused(link(&w.room, "no-such-id")), Refusal::MessageGone);
    let who = who(&w.room, "reacted").unwrap();
    assert_eq!(who.more_reactions, 0);
    assert_eq!(who.reactions[0].key, ":+1:");
    let names: Vec<&str> = who.reactions[0]
        .users
        .iter()
        .map(|u| u.username.as_str())
        .collect();
    assert_eq!(names, ["bob", "carol"]);
    assert_eq!(who.reactions[1].key, ":gone_custom:");
    assert!(
        who_empty(&w.room, &own(0)),
        "a message without reactions has an empty list"
    );
}

fn who_empty(room: &Arc<Room>, id: &str) -> bool {
    who(room, id).unwrap().reactions.is_empty()
}

/// Neither the user's text (an edit), nor its base, nor a reaction, nor the server's
/// refusal text reaches an error or a log line.
#[test]
fn no_edit_text_or_server_text_in_errors_or_logs() {
    let logs = support::account::logs();
    let w = world("actions-logs");
    const TYPED: &str = "edit-body-3f9a";
    const BASE: &str = "edit-base-5d2b";
    const SERVER: &str = "server-text-c0de";
    const EMOJI: &str = "emoji-name-77e1";
    let mut errors = Vec::new();
    errors.push(edit(&w.room, &own(0), &format!("/{TYPED}")).unwrap_err());
    errors.push(edit(&w.room, &own(0), &TYPED.repeat(1000)).unwrap_err());
    let r = edit_of(&w.room, &own(0), TYPED, Some(BASE));
    assert_eq!(
        r,
        Err(FfiError::Refused {
            refusal: Refusal::ChangedMeanwhile
        })
    );
    errors.push(r.unwrap_err());
    errors.push(edit(&w.room, &mid(MAIN, 119), TYPED).unwrap_err());
    errors.push(react(&w.room, &own(0), EMOJI, true).unwrap_err());
    errors.push(edit(&w.room, TYPED, TYPED).unwrap_err());
    for path in ["chat.update", "chat.react", "chat.delete"] {
        w.s.mock.route(
            "POST",
            &format!("/api/v1/{path}"),
            Reply::json(
                400,
                json!({"success": false, "error": SERVER, "errorType": format!("{SERVER}-type")}),
            ),
        );
    }
    errors.push(edit(&w.room, &own(0), TYPED).unwrap_err());
    errors.push(react(&w.room, &own(0), "👍", true).unwrap_err());
    errors.push(delete(&w.room, &own(0)).unwrap_err());
    for e in &errors {
        for text in [format!("{e}"), format!("{e:?}")] {
            for secret in [TYPED, BASE, SERVER, EMOJI] {
                assert!(!text.contains(secret), "{secret} in {text}");
            }
        }
    }
    // A log line from the account, then nothing of the above in any.
    w.s.rooms
        .send_fail
        .store(1, std::sync::atomic::Ordering::SeqCst);
    let _ = send(&w.room, "fails");
    support::account::wait_log(&logs, &w.s.account.server_id(), "sending a message failed");
    for out in logs.flushed() {
        for secret in [TYPED, BASE, SERVER, EMOJI, support::mock_rc::TOKEN] {
            assert!(!out.contains(secret), "{secret} in {out}");
        }
    }
}

/// An encrypted room whose keys are not loaded refuses an edit of its
/// plaintext message (`EncryptionRequired`) and of an encrypted message it
/// does not show decrypted (`EditUnreadable`, the desktop's order); an
/// encrypted message is `Encrypted` for its link; nothing is sent.
#[test]
fn encrypted_rooms_and_messages_refuse_edits_and_links() {
    let routes = Arc::new(Routes::default());
    let r = routes.clone();
    let s = setup_with("actions-enc", move |m| {
        install(m, &r);
        m.set_setting("E2E_Enable", json!(true));
    });
    {
        let mut h = s.rooms.history.lock().unwrap();
        let enc = h.entry(ENC.to_owned()).or_default();
        let ts = T0 + 1000;
        enc.push((ts, message(ENC, "plain-own", ts, (UID, "alice"), "plain")));
        let ts = T0 + 2000;
        let mut e2e = message(ENC, "e2e-own", ts, (UID, "alice"), "");
        e2e["t"] = json!("e2e");
        e2e["content"] = json!({"algorithm": "rc.v2.aes-sha2", "ciphertext": "x"});
        enc.push((ts, e2e));
    }
    let obs = RoomRec::new();
    let room = open(&s.account, ENC, &obs).unwrap();
    obs.wait_timeline("the encrypted room's messages", |t| {
        row(t, "e2e-own").is_some() && row(t, "plain-own").is_some()
    });
    assert!(matches!(
        edit_source(&room, "plain-own"),
        Err(FfiError::EncryptionRequired)
    ));
    assert!(matches!(
        edit(&room, "plain-own", "new"),
        Err(FfiError::EncryptionRequired)
    ));
    assert_eq!(
        refused(edit_source(&room, "e2e-own")),
        Refusal::EditUnreadable
    );
    assert_eq!(refused(link(&room, "e2e-own")), Refusal::Encrypted);
    assert!(s.mock.requests_to("POST", "/api/v1/chat.update").is_empty());
}

/// A read-only room refuses a reaction before any request; a
/// shown system message takes no action and no reaction; a system message
/// the room hides and a `command` message are no rows (`MessageGone`).
#[test]
fn read_only_rooms_and_system_messages_refuse_reactions() {
    let routes = Arc::new(Routes::default());
    let r = routes.clone();
    let s = setup_with("actions-ro-sys", move |m| install(m, &r));
    let ro_obs = RoomRec::new();
    let ro = open(&s.account, RO, &ro_obs).unwrap();
    ro_obs.wait_timeline("the read-only room", |t| row(t, &mid(RO, 0)).is_some());
    assert_eq!(
        actions(&ro, &mid(RO, 0)).unwrap(),
        [
            MessageAction::CopyLink,
            MessageAction::Forward,
            MessageAction::Star,
            MessageAction::MarkUnread,
            MessageAction::Follow,
            MessageAction::Report,
            MessageAction::ReportUser
        ]
    );
    assert_eq!(
        refused(react(&ro, &mid(RO, 0), "👍", true)),
        Refusal::RoomNotWritable
    );
    let sys_obs = RoomRec::new();
    let sys = open(&s.account, SYS, &sys_obs).unwrap();
    sys_obs.wait_timeline("the system messages", |t| row(t, &mid(SYS, 1)).is_some());
    assert_eq!(actions(&sys, &mid(SYS, 1)).unwrap(), []);
    assert_eq!(
        refused(react(&sys, &mid(SYS, 1), "👍", true)),
        Refusal::NotAllowed
    );
    // `au` is hidden by the room's `sysMes`, `command` never shown.
    assert_eq!(refused(actions(&sys, &mid(SYS, 2))), Refusal::MessageGone);
    assert_eq!(refused(actions(&sys, &mid(SYS, 4))), Refusal::MessageGone);
    assert!(s.mock.requests_to("POST", "/api/v1/chat.react").is_empty());
}

/// A message only this client sees (the server's reply to a
/// command, over `{uid}/message`) takes no action and is `NotSent` for
/// every call.
#[test]
fn ephemeral_messages_take_no_action() {
    let w = world("actions-ephemeral");
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/f1/f1_ephemeral_frames.json");
    let frames: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let mut m = frames[0]["fields"]["args"][0].clone();
    m["rid"] = json!(MAIN);
    let id = m["_id"].as_str().unwrap().to_owned();
    w.s.mock
        .stream("stream-notify-user", &format!("{UID}/message"), json!([m]));
    w._obs
        .wait_timeline("the ephemeral row", |t| row(t, &id).is_some());
    assert_eq!(actions(&w.room, &id).unwrap(), []);
    assert_eq!(refused(react(&w.room, &id, "👍", true)), Refusal::NotSent);
    assert_eq!(refused(delete(&w.room, &id)), Refusal::NotSent);
    assert_eq!(refused(link(&w.room, &id)), Refusal::NotSent);
}

/// What `chat.getMessage` gives after a delete decides the row:
/// a message the server hid (`Message_KeepHistory` without "show deleted":
/// `_hidden`, which `chat.getMessage` still returns) or another message is
/// no reason to keep it; the server's own "No message found" answer (8.9,
/// no `errorType`) is `MessageGone`.
#[test]
fn deletes_read_back_hidden_and_not_found() {
    let w = world("actions-delete-hidden");
    let mut hidden = message(MAIN, &own(1), T0 + 201_000, (UID, "alice"), "mine 1");
    hidden["_hidden"] = json!(true);
    *w.routes.read_back.lock().unwrap() = Some(hidden);
    delete(&w.room, &own(1)).unwrap();
    assert!(row(&w.room.snapshot(), &own(1)).is_none());
    let mut elsewhere = message(OTHER, &own(2), T0 + 202_000, (UID, "alice"), "");
    elsewhere["t"] = json!("rm");
    *w.routes.read_back.lock().unwrap() = Some(elsewhere);
    delete(&w.room, &own(2)).unwrap();
    assert!(row(&w.room.snapshot(), &own(2)).is_none());
    // A record without the `rm` mark is a read that raced the delete.
    let mut raced = message(MAIN, &own(3), T0 + 203_000, (UID, "alice"), "mine 3");
    raced["_updatedAt"] = json!(iso(RcDate::now().timestamp_millis()));
    *w.routes.read_back.lock().unwrap() = Some(raced);
    delete(&w.room, &own(3)).unwrap();
    assert!(row(&w.room.snapshot(), &own(3)).is_none());
    w.s.mock.route(
        "POST",
        "/api/v1/chat.delete",
        Reply::json(
            400,
            json!({"success": false, "error": "No message found with the id of \"mine-0\"."}),
        ),
    );
    assert_eq!(refused(delete(&w.room, &own(0))), Refusal::MessageGone);
}

/// `WhoReacted.mine` follows the user's own reaction.
#[test]
fn who_reacted_marks_the_users_own() {
    let w = world("actions-who-mine");
    assert!(
        !who(&w.room, "reacted")
            .unwrap()
            .reactions
            .iter()
            .any(|r| r.mine)
    );
    react(&w.room, "reacted", ":+1:", true).unwrap();
    let who = who(&w.room, "reacted").unwrap();
    let up = who.reactions.iter().find(|r| r.key == ":+1:").unwrap();
    assert!(up.mine);
    assert_eq!(up.count, 3);
}

/// The server's record read back after a reaction is what the snapshot
/// shows when the call answers, not the facade's own patch: another
/// device's change in between (here: the reaction gone again, another one
/// set) is not undone.
#[test]
fn reactions_answer_with_the_servers_record() {
    let w = world("actions-react-read-back");
    let id = mid(MAIN, 119);
    let mut server = message(MAIN, &id, T0, (BOB, "bob"), "x");
    server["reactions"] = json!({":smile:": {"usernames": ["carol"]}});
    server["_updatedAt"] = json!(iso(RcDate::now().timestamp_millis()));
    *w.routes.read_back.lock().unwrap() = Some(server);
    react(&w.room, &id, "👍", true).unwrap();
    assert_eq!(
        reactions(&w.room.snapshot(), &id),
        [(":smile:".to_owned(), 1, false)]
    );
    assert_eq!(
        w.s.mock.requests_to("GET", "/api/v1/chat.getMessage").len(),
        1
    );
}

/// The edit and delete time limits: past them the list loses Edit and
/// Delete and both calls are refused by the check, with nothing sent.
#[test]
fn time_limits_end_edits_and_deletes() {
    let now = RcDate::now().timestamp_millis();
    let w = world_with(
        "actions-time-limits",
        |m| {
            m.set_setting("Message_AllowEditing_BlockEditInMinutes", json!(1));
            m.set_setting("Message_AllowDeleting_BlockDeleteInMinutes", json!(1));
        },
        |main| main.push((now, message(MAIN, "fresh", now, (UID, "alice"), "fresh"))),
    );
    w._obs
        .wait_timeline("the fresh message", |t| row(t, "fresh").is_some());
    use MessageAction::*;
    assert_eq!(
        actions(&w.room, "fresh").unwrap(),
        [
            React,
            ReplyInThread,
            Quote,
            CopyLink,
            Forward,
            Edit,
            Star,
            Follow,
            Delete
        ]
    );
    w.s.account
        .advance_reading_clock_for_tests(std::time::Duration::from_secs(150));
    assert_eq!(
        actions(&w.room, "fresh").unwrap(),
        [React, ReplyInThread, Quote, CopyLink, Forward, Star, Follow]
    );
    assert_eq!(
        refused(edit_source(&w.room, "fresh")),
        Refusal::MessageLocked
    );
    assert_eq!(
        refused(edit(&w.room, "fresh", "late")),
        Refusal::MessageLocked
    );
    assert_eq!(refused(delete(&w.room, "fresh")), Refusal::MessageLocked);
    assert!(
        w.s.mock
            .requests_to("POST", "/api/v1/chat.update")
            .is_empty()
    );
    assert!(
        w.s.mock
            .requests_to("POST", "/api/v1/chat.delete")
            .is_empty()
    );
}

/// The edit field holds what was typed (formatting and quote links as
/// written), and a file's caption, which is what the server edits.
#[test]
fn edit_sources_are_what_was_typed() {
    const FORMATTED: &str =
        "[ ](http://localhost:3000/channel/main?msg=x)\n*bold* _it_ `code` ~~s~~\n> quoted";
    let w = world_with(
        "actions-edit-source",
        |_| {},
        |main| {
            let ts = T0 + 212_000;
            main.push((
                ts,
                message(MAIN, "formatted", ts, (UID, "alice"), FORMATTED),
            ));
            let ts = T0 + 213_000;
            let mut file = message(MAIN, "captioned", ts, (UID, "alice"), "");
            file["file"] = json!({"_id": "f1", "name": "notes.txt", "type": "text/plain"});
            file["attachments"] = json!([{
                "title": "notes.txt", "type": "file", "description": "the caption",
                "title_link": "/file-upload/f1/notes.txt"
            }]);
            main.push((ts, file));
            let ts = T0 + 214_000;
            let mut both = message(MAIN, "both", ts, (UID, "alice"), "visible text");
            both["attachments"] = json!([{"title": "a.txt", "description": "hidden caption"}]);
            main.push((ts, both));
        },
    );
    w._obs
        .wait_timeline("the messages", |t| row(t, "both").is_some());
    let updates = || w.s.mock.requests_to("POST", "/api/v1/chat.update");
    assert_eq!(edit_source(&w.room, "formatted").unwrap(), FORMATTED);
    edit(&w.room, "formatted", &format!("{FORMATTED}\n")).unwrap();
    assert_eq!(edit_source(&w.room, "captioned").unwrap(), "the caption");
    assert_eq!(edit_source(&w.room, "both").unwrap(), "hidden caption");
    // The caption unchanged: nothing sent; the message's own text is not
    // what an edit replaces.
    edit(&w.room, "captioned", " the caption ").unwrap();
    assert!(updates().is_empty());
    edit(&w.room, "both", "hidden caption").unwrap();
    assert!(updates().is_empty());
    edit(&w.room, "captioned", "new caption").unwrap();
    assert_eq!(
        updates()[0].json(),
        json!({"roomId": MAIN, "msgId": "captioned", "text": "new caption"})
    );
}

/// `m` as the server sends it after an edit made elsewhere.
fn edited_elsewhere(mut m: Value) -> Value {
    let now = iso(RcDate::now().timestamp_millis());
    m["_updatedAt"] = json!(now);
    m["editedAt"] = json!(now);
    m["editedBy"] = json!({"_id": UID, "username": "alice"});
    m
}

/// A text changed elsewhere while it is edited here: the save that names the
/// text it began with is refused, nothing is sent and the timeline stays; the
/// text of now is no change, whatever the save names; without a base, or with
/// the text of now as one, it is sent. The checks of before come first. Seen
/// red without the comparison (the save went out), and with it before the one
/// for an unchanged text.
#[test]
fn an_edit_that_names_its_base_replaces_nothing_newer() {
    let w = world("actions-edit-base");
    let id = own(1);
    let updates = || w.s.mock.requests_to("POST", "/api/v1/chat.update");
    let base = edit_source(&w.room, &id).unwrap();
    let m = message(MAIN, &id, T0 + 201_000, (UID, "alice"), "of elsewhere\n");
    push_message(&w.s.mock, edited_elsewhere(m));
    w._obs.wait_timeline("the change made elsewhere", |t| {
        row(t, &id).is_some_and(|r| r.edited)
    });
    let before = w.room.snapshot();
    let r = edit_of(&w.room, &id, "of here", Some(&base));
    assert!(!r.as_ref().unwrap_err().may_have_happened());
    assert_eq!(refused(r), Refusal::ChangedMeanwhile);
    // An edit that was not changed here is one too.
    assert_eq!(
        refused(edit_of(&w.room, &id, &base, Some(&base))),
        Refusal::ChangedMeanwhile
    );
    // Compared as it is.
    assert_eq!(
        refused(edit_of(&w.room, &id, "of here", Some("of elsewhere"))),
        Refusal::ChangedMeanwhile
    );
    assert_eq!(edit_of(&w.room, &id, "of elsewhere", Some(&base)), Ok(()));
    assert!(matches!(
        edit_of(&w.room, &id, " ", Some(&base)),
        Err(FfiError::InvalidArgument { .. })
    ));
    assert_eq!(
        refused(edit_of(&w.room, &id, "/leave", Some(&base))),
        Refusal::CommandNotSent
    );
    assert_eq!(
        refused(edit_of(&w.room, &mid(MAIN, 119), "x", Some("y"))),
        Refusal::NotAllowed
    );
    assert!(updates().is_empty());
    assert_eq!(w.room.snapshot(), before);
    assert_eq!(edit(&w.room, &id, "of here"), Ok(()));
    assert_eq!(edit_of(&w.room, &id, "again", Some("of here")), Ok(()));
    let sent: Vec<Value> = updates().iter().map(|r| r.json()["text"].clone()).collect();
    assert_eq!(sent, ["of here", "again"]);
}

/// An edit that goes on after a save of its own replaces its own text: after
/// a lost answer whose edit arrived, after an answer that says the message is
/// stored in another way, and after a save that found nothing to change. A
/// change by somebody else is refused then too, and a new edit begins without
/// any of it. Seen red without `Edits::is_own`.
#[test]
fn an_edit_that_goes_on_replaces_its_own_text() {
    let w = world("actions-edit-goes-on");
    let id = own(1);
    let updates = || w.s.mock.requests_to("POST", "/api/v1/chat.update");
    let shows = |text: &str| {
        w._obs.wait_timeline("the change", |t| {
            row(t, &id).is_some_and(|r| format!("{:?}", r.body).contains(text))
        });
    };
    let elsewhere = |text: &str| {
        let m = message(MAIN, &id, T0 + 201_000, (UID, "alice"), text);
        push_message(&w.s.mock, edited_elsewhere(m));
        shows(text);
    };
    let base = edit_source(&w.room, &id).unwrap();
    let save = |text: &str| edit_of(&w.room, &id, text, Some(&base));
    let (routes, before) = (w.routes.clone(), updates().len());
    w.s.mock.route("POST", "/api/v1/chat.update", Reply::cut());
    assert!(save("lost-one").unwrap_err().may_have_happened());
    install(&w.s.mock, &routes);
    elsewhere("lost-one");
    assert_eq!(save("lost-one goes on"), Ok(()));
    assert_eq!(save("lost-one goes on again"), Ok(()));
    elsewhere("of-the-moderator");
    assert_eq!(refused(save("mine")), Refusal::ChangedMeanwhile);
    // The person's own text by now.
    assert_eq!(save("of-the-moderator"), Ok(()));
    assert_eq!(save("mine"), Ok(()));
    // The server answers with another text than was sent.
    let stored = message(MAIN, &id, T0 + 201_000, (UID, "alice"), "as-stored");
    let answer = json!({"message": edited_elsewhere(stored), "success": true});
    w.s.mock
        .route("POST", "/api/v1/chat.update", Reply::json(200, answer));
    assert_eq!(save("as sent"), Ok(()));
    install(&w.s.mock, &routes);
    assert_eq!(save("and on"), Ok(()));
    assert_eq!(updates().len() - before, 6);
    // An edit begun anew knows nothing of the one before.
    assert_eq!(edit_source(&w.room, &id).unwrap(), "and on");
    // The text that comes now was shown before: not to be taken for the change.
    shows("and on");
    elsewhere("as-stored");
    let r = edit_of(&w.room, &id, "new", Some("and on"));
    assert_eq!(refused(r), Refusal::ChangedMeanwhile);
    assert_eq!(updates().len() - before, 6);
}

/// Back after a lost connection, with what was missed still on its way: a
/// save that names its base waits (`CatchingUp`, nothing sent), and is
/// compared with what came. Seen red without `is_catching_up` in
/// `is_current`: it went out over the change.
#[test]
fn a_base_waits_for_the_catch_up() {
    let w = world("actions-edit-catch-up");
    w.s.rooms.answer_syncs(&w.s.mock);
    let id = own(1);
    let base = edit_source(&w.room, &id).unwrap();
    let gate = Gate::new();
    *w.s.rooms.sync_gate.lock().unwrap() = Some(gate.clone());
    for (ts, m) in w.s.rooms.history.lock().unwrap().get_mut(MAIN).unwrap() {
        if m["_id"] == id.as_str() {
            *m = edited_elsewhere(m.take());
            m["msg"] = json!("of-the-moderator");
            *ts = RcDate::now().timestamp_millis();
        }
    }
    w.s.mock.kill();
    w.s.mock.wait_request(|r| r.path.contains("syncMessages"));
    let r = edit_of(&w.room, &id, "mine", Some(&base));
    assert_eq!(refused(r), Refusal::CatchingUp);
    gate.open();
    w._obs
        .wait_timeline("the change", |t| row(t, &id).is_some_and(|r| r.edited));
    support::account::wait_until("the end of the catch-up", || {
        refused(edit_of(&w.room, &id, "mine", Some(&base))) != Refusal::CatchingUp
    });
    let r = edit_of(&w.room, &id, "mine", Some(&base));
    assert_eq!(refused(r), Refusal::ChangedMeanwhile);
    let updates = w.s.mock.requests_to("POST", "/api/v1/chat.update");
    assert!(updates.is_empty());
}

/// The base of a file's edit is its caption, not the message's text.
#[test]
fn an_edit_of_a_caption_names_the_caption() {
    let file = |caption: &str| {
        let mut m = message(MAIN, "captioned", T0 + 213_000, (UID, "alice"), "");
        m["file"] = json!({"_id": "f1", "name": "notes.txt", "type": "text/plain"});
        m["attachments"] = json!([{
            "title": "notes.txt", "type": "file", "description": caption,
            "title_link": "/file-upload/f1/notes.txt"
        }]);
        m
    };
    let first = file("the caption");
    let w = world_with(
        "actions-edit-base-caption",
        |_| {},
        |main| main.push((T0 + 213_000, first)),
    );
    w._obs
        .wait_timeline("the file", |t| row(t, "captioned").is_some());
    let base = edit_source(&w.room, "captioned").unwrap();
    push_message(&w.s.mock, edited_elsewhere(file("another caption")));
    w._obs.wait_timeline("the change made elsewhere", |t| {
        row(t, "captioned").is_some_and(|r| r.edited)
    });
    let updates = || w.s.mock.requests_to("POST", "/api/v1/chat.update");
    assert_eq!(
        refused(edit_of(&w.room, "captioned", "mine", Some(&base))),
        Refusal::ChangedMeanwhile
    );
    assert_eq!(
        edit_of(&w.room, "captioned", "another caption", Some(&base)),
        Ok(())
    );
    assert!(updates().is_empty());
    let now = Some("another caption");
    assert_eq!(edit_of(&w.room, "captioned", "mine", now), Ok(()));
    assert_eq!(updates().len(), 1);
}

/// The react answer comes after a newer
/// stream record (the reaction removed elsewhere, another one set): the
/// snapshot at the answer must show that record, not the user's reaction.
#[test]
fn late_react_answer_after_a_newer_stream_record() {
    let w = world("late-answer");
    let id = own(0);
    let now = RcDate::now().timestamp_millis();
    let mut r3 = message(MAIN, &id, T0 + 200_000, (UID, "alice"), "mine 0");
    r3["reactions"] = json!({":smile:": {"usernames": ["carol"]}});
    r3["_updatedAt"] = json!(iso(now + 1000));
    // The read-back after the late answer is the server's state now: r3.
    *w.routes.read_back.lock().unwrap() = Some(r3.clone());
    let gate = Gate::new();
    w.s.mock.route(
        "POST",
        "/api/v1/chat.react",
        Reply::json(200, json!({"success": true})).held(&gate),
    );
    let room = w.room.clone();
    let id2 = id.clone();
    let t = std::thread::spawn(move || react(&room, &id2, "👍", true));
    // Wait until the request is at the mock, then the stream record.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while w
        .s
        .mock
        .requests_to("POST", "/api/v1/chat.react")
        .is_empty()
    {
        assert!(std::time::Instant::now() < deadline, "no react request");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    push_message(&w.s.mock, r3);
    w._obs.wait_timeline("r3 applied", |t| {
        reactions(t, &id) == [(":smile:".to_owned(), 1, false)]
    });
    gate.open();
    t.join().unwrap().unwrap();
    assert_eq!(
        reactions(&w.room.snapshot(), &id),
        [(":smile:".to_owned(), 1, false)]
    );
}

/// The read-back itself is late and older than a stream record
/// that came meanwhile: it must not replace it.
#[test]
fn stale_read_back_loses_to_a_newer_stream_record() {
    let w = world("stale-read-back");
    let id = own(1);
    let now = RcDate::now().timestamp_millis();
    let mut r2 = message(MAIN, &id, T0 + 201_000, (UID, "alice"), "mine 1");
    r2["reactions"] = json!({":thumbsup:": {"usernames": ["alice"]}});
    r2["_updatedAt"] = json!(iso(now));
    let mut r3 = message(MAIN, &id, T0 + 201_000, (UID, "alice"), "mine 1");
    r3["reactions"] = json!({":smile:": {"usernames": ["carol"]}});
    r3["_updatedAt"] = json!(iso(now + 1000));
    let gate = Gate::new();
    w.s.mock.route(
        "GET",
        "/api/v1/chat.getMessage",
        Reply::json(200, json!({"message": r2, "success": true})).held(&gate),
    );
    let room = w.room.clone();
    let id2 = id.clone();
    let t = std::thread::spawn(move || react(&room, &id2, "👍", true));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while w
        .s
        .mock
        .requests_to("GET", "/api/v1/chat.getMessage")
        .is_empty()
    {
        assert!(std::time::Instant::now() < deadline, "no read-back request");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    push_message(&w.s.mock, r3);
    w._obs.wait_timeline("r3 applied", |t| {
        reactions(t, &id) == [(":smile:".to_owned(), 1, false)]
    });
    gate.open();
    t.join().unwrap().unwrap();
    assert_eq!(
        reactions(&w.room.snapshot(), &id),
        [(":smile:".to_owned(), 1, false)]
    );
}
