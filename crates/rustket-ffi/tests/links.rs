//! Links to messages (`Account.link_target`, `Room.locate`) and
//! `Room.thread_is_gone`, which asks as `locate` does, against the mock server of `support/mock_rc.rs`, with the rooms of
//! `support/rooms.rs` and the `chat.getMessage` route of its
//! `ThreadRoutes`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::sync::Arc;

use rustket_ffi::{Account, FfiError, LinkTarget, MessagePlace, Refusal, Room, RoomTarget};
use serde_json::json;
use support::account::*;
use support::mock_rc::{Gate, Reply};
use support::rooms::*;

const GET_MESSAGE: &str = "/api/v1/chat.getMessage";
const SITE: &str = "https://chat.example.com";

fn gone() -> FfiError {
    FfiError::Refused {
        refusal: Refusal::MessageGone,
    }
}

fn link_target(account: &Arc<Account>, url: &str) -> Option<LinkTarget> {
    let (a, url) = (account.clone(), url.to_owned());
    call("link_target", async move { a.link_target(url).await })
}

fn locate(room: &Arc<Room>, id: &str) -> Result<MessagePlace, FfiError> {
    let (r, id) = (room.clone(), id.to_owned());
    call("locate", async move { r.locate(id).await })
}

fn thread_is_gone(room: &Arc<Room>, id: &str) -> Result<bool, FfiError> {
    let (r, id) = (room.clone(), id.to_owned());
    call("thread_is_gone", async move { r.thread_is_gone(id).await })
}

fn room_of(target: Option<LinkTarget>) -> Option<(String, String)> {
    match target? {
        LinkTarget {
            target: RoomTarget::Room { rid },
            message_id,
        } => Some((rid, message_id)),
        _ => None,
    }
}

fn name_of(target: Option<LinkTarget>) -> Option<(String, String)> {
    match target? {
        LinkTarget {
            target: RoomTarget::Name { name },
            message_id,
        } => Some((name, message_id)),
        _ => None,
    }
}

/// A signed-in account whose server names `SITE` as its `Site_Url`.
fn setup_links(name: &str) -> Setup {
    setup_with(name, |mock| {
        mock.set_setting("Site_Url", json!(SITE));
        // Besides the usual rooms a direct message with "bert" and a group,
        // both shown under the names of other rooms.
        let mut subs = subscriptions();
        for (rid, t, name, fname) in [
            ("r-dm", "d", "bert", "main"),
            ("r-shown", "p", "shown-1", "finance"),
        ] {
            let mut s = sub(rid, t, 0, None);
            s["name"] = json!(name);
            s["fname"] = json!(fname);
            subs.push(s);
        }
        mock.route(
            "GET",
            "/api/v1/subscriptions.get",
            Reply::json(200, json!({"update": subs, "remove": [], "success": true})),
        );
    })
}

/// Permalinks on the server's address and on its `Site_Url`, of a room the
/// account has (by its own name or id) and of a channel or group it
/// does not have (by name, decoded); and that nothing is asked.
#[test]
fn permalinks_of_this_server() {
    let s = setup_links("links-ours");
    let before = s.mock.requests().len();
    let base = s.mock.url();
    let a = &s.account;
    let ours = |rid: &str, id: &str| Some((rid.to_owned(), id.to_owned()));
    assert_eq!(
        room_of(link_target(a, &format!("{base}/channel/main?msg=m1"))),
        ours(MAIN, "m1")
    );
    assert_eq!(
        room_of(link_target(a, &format!("{base}/channel/r-main?msg=m2#x"))),
        ours(MAIN, "m2"),
        "by id, the fragment ignored"
    );
    assert_eq!(
        room_of(link_target(a, &format!("{SITE}/group/quiet?msg=m3"))),
        ours(QUIET, "m3"),
        "on Site_Url"
    );
    assert_eq!(
        room_of(link_target(a, &format!("{SITE}/direct/r-dm?msg=m4"))),
        ours("r-dm", "m4"),
        "a direct message by its id"
    );
    assert_eq!(
        room_of(link_target(a, &format!("{SITE}/direct/bert?msg=m4"))),
        ours("r-dm", "m4"),
        "and by its user name"
    );
    assert_eq!(
        name_of(link_target(a, &format!("{base}/group/finance?msg=m7"))),
        Some(("finance".to_owned(), "m7".to_owned())),
        "a shown name is no room's: the server is asked"
    );
    assert_eq!(
        name_of(link_target(a, &format!("{base}/channel/elsewhere?msg=m5"))),
        Some(("elsewhere".to_owned(), "m5".to_owned()))
    );
    assert_eq!(
        name_of(link_target(
            a,
            &format!("{SITE}/group/%D0%BA%D0%BE%D1%82?msg=m6")
        )),
        Some(("кот".to_owned(), "m6".to_owned())),
        "a group it does not have, decoded"
    );
    // Asked nothing: no request names the link's message or room.
    let asked: Vec<_> = s.mock.requests()[before..]
        .iter()
        .filter(|r| r.query.contains("m5") || r.query.contains("elsewhere"))
        .map(|r| r.path.clone())
        .collect();
    assert!(asked.is_empty(), "{asked:?}");
}

/// Links that are no permalink of this server, or that the facade cannot
/// open: `None`, so the host opens the browser.
#[test]
fn other_links_answer_nothing() {
    let s = setup_links("links-other");
    let base = s.mock.url();
    let a = &s.account;
    let none = |url: &str| assert!(link_target(a, url).is_none(), "{url}");
    none(&format!("{base}/direct/bob?msg=m1"));
    // A channel is no direct room, whichever way it is named.
    none(&format!("{base}/direct/r-main?msg=m1"));
    none(&format!("{base}/direct/main?msg=m1"));
    none(&format!("{base}/direct/quiet?msg=m1"));
    // A link does not pass for a mention, which may mean a shown name.
    none(&format!("{base}/channel/%23main?msg=m1"));
    let foreign = base.replace("http://", "http://127.0.0.1:1@");
    none(&format!("{foreign}.evil.example/channel/main?msg=m1"));
    none("https://evil.example/channel/main?msg=m1");
    none(&format!("{base}.evil.example/channel/main?msg=m1"));
    none(&format!("{base}/channel/main"));
    none(&format!("{base}/channel/main?msg="));
    none(&format!("{base}/live/main?msg=m1"));
    none(&format!("{base}/home?msg=m1"));
    none("rocketchat://room?host=x&rid=r-main&path=channel/main?msg=m1");
    none("");
    // A name longer than an id (`MAX_ID_LEN`) goes to the browser; one of
    // 255 bytes is read. Seen to catch: the name's bound removed (the
    // reviewer's mutant L12).
    none(&format!("{base}/group/{}?msg=m1", "g".repeat(300)));
    let longest = "g".repeat(255);
    assert_eq!(
        name_of(link_target(a, &format!("{base}/group/{longest}?msg=m1"))),
        Some((longest, "m1".to_owned()))
    );
    let filler = "x".repeat(8 * 1024);
    none(&format!("{base}/channel/main?msg=m1&p={filler}"));
    // Just under the bound it is read.
    let url = format!("{base}/channel/main?msg=m1&p=");
    let at_bound = format!("{url}{}", "x".repeat(8 * 1024 - url.len()));
    assert!(room_of(link_target(a, &at_bound)).is_some());
}

/// Signed out (before the first sign-in and after a sign-out): `None`.
#[test]
fn signed_out_answers_nothing() {
    let mock = support::mock_rc::MockRc::start();
    let _rooms = RoomsMock::install(&mock);
    let (_rk, account, _dirs) = account_on(&mock, "links-before");
    let url = format!("{}/channel/main?msg=m1", mock.url());
    assert!(link_target(&account, &url).is_none());
    let s = setup_links("links-signout");
    let url = format!("{}/channel/main?msg=m1", s.mock.url());
    assert!(link_target(&s.account, &url).is_some());
    let a = s.account.clone();
    call("logout", async move { a.logout(false).await }).unwrap();
    assert!(link_target(&s.account, &url).is_none());
}

/// A message of the room: its time and no thread (from the loaded
/// timeline without a request, else asked); a thread's reply: its
/// thread, on the room's handle and on the thread's alike; a reply also
/// sent to the room: its thread, as the desktop shows it.
#[test]
fn locate_answers_the_place() {
    let s = setup("links-locate");
    let threads = ThreadRoutes::install(&s.mock, &s.rooms);
    let main_obs = RoomRec::new();
    let main = open(&s.account, MAIN, &main_obs).unwrap();
    main_obs.wait_timeline("the room's first page", first_page);
    // Loaded: answered from the timeline, nothing asked.
    assert_eq!(
        locate(&main, &mid(MAIN, 119)).unwrap(),
        MessagePlace {
            thread_id: None,
            ts_ms: T0 + 119_000
        }
    );
    assert!(s.mock.requests_to("GET", GET_MESSAGE).is_empty());
    let place = locate(&main, &mid(MAIN, 5)).unwrap();
    assert_eq!(
        place,
        MessagePlace {
            thread_id: None,
            ts_ms: T0 + 5_000
        }
    );
    let req = s.mock.wait_request(|r| r.is("GET", GET_MESSAGE));
    assert_eq!(req.query_param("msgId"), Some(mid(MAIN, 5)));
    let obs = RoomRec::new();
    let room = open(&s.account, THREADS, &obs).unwrap();
    obs.wait_timeline("the room's first page", first_page);
    let reply = MessagePlace {
        thread_id: Some(mid(THREADS, 0)),
        ts_ms: T0 + 20_000,
    };
    assert_eq!(locate(&room, &mid(THREADS, 20)).unwrap(), reply);
    let th = open_thread(&s.account, THREADS, &mid(THREADS, 0), &RoomRec::new()).unwrap();
    assert_eq!(locate(&th, &mid(THREADS, 20)).unwrap(), reply);
    assert_eq!(
        locate(&th, &mid(THREADS, 0)).unwrap(),
        MessagePlace {
            thread_id: None,
            ts_ms: T0
        },
        "the thread's parent is the room's"
    );
    let mut tshow = message(THREADS, "tshow-1", T0 + 70_500, (BOB, "bob"), "both");
    tshow["tmid"] = json!(mid(THREADS, 0));
    tshow["tshow"] = json!(true);
    threads.message_reply.lock().unwrap().insert(
        "tshow-1".into(),
        Reply::json(200, json!({"message": tshow, "success": true})),
    );
    assert_eq!(
        locate(&room, "tshow-1").unwrap().thread_id,
        Some(mid(THREADS, 0))
    );
}

/// A message of another room, a missing one, a removed one and one the
/// user may not read are `MessageGone`, never with the server's text; a
/// rate limit passes with its wait.
#[test]
fn locate_refusals() {
    let s = setup("links-gone");
    let threads = ThreadRoutes::install(&s.mock, &s.rooms);
    let main = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    assert_eq!(locate(&main, &mid(QUIET, 0)), Err(gone()));
    assert_eq!(locate(&main, "no-such-message"), Err(gone()));
    let mut removed = message(MAIN, "rm-1", T0, (BOB, "bob"), "");
    removed["t"] = json!("rm");
    let other = message(MAIN, "not-the-asked-one", T0, (BOB, "bob"), "x");
    let replies = [
        (
            "another-id",
            Reply::json(200, json!({"message": other, "success": true})),
        ),
        (
            "rm-1",
            Reply::json(200, json!({"message": removed, "success": true})),
        ),
        (
            "hidden-1",
            Reply::json(
                400,
                json!({"success": false, "error": "Not allowed secret-7 [error-not-allowed]",
                       "errorType": "error-not-allowed"}),
            ),
        ),
        ("limited-1", Reply::rate_limited(30_000)),
    ];
    for (id, reply) in replies {
        threads
            .message_reply
            .lock()
            .unwrap()
            .insert(id.into(), reply);
    }
    assert_eq!(locate(&main, "rm-1"), Err(gone()));
    // An answer about another message (a hostile server). Seen to catch: the
    // answer's id not compared (the reviewer's finding X14).
    assert_eq!(locate(&main, "another-id"), Err(gone()));
    let e = locate(&main, "hidden-1").unwrap_err();
    assert_eq!(e, gone());
    assert!(!format!("{e:?} {e}").contains("secret"));
    assert!(matches!(
        locate(&main, "limited-1"),
        Err(FfiError::RateLimited { .. })
    ));
}

/// Ids are checked before anything is sent; a detached handle is
/// `UnknownRoom`; a signed-out account `NotSignedIn`.
#[test]
fn locate_checks_first() {
    let s = setup("links-ids");
    let _threads = ThreadRoutes::install(&s.mock, &s.rooms);
    let main = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    for id in [String::new(), "a".repeat(256)] {
        assert!(matches!(
            locate(&main, &id),
            Err(FfiError::InvalidArgument { reason }) if !reason.contains("aaa")
        ));
    }
    assert!(s.mock.requests_to("GET", GET_MESSAGE).is_empty());
    let other = open(&s.account, QUIET, &RoomRec::new()).unwrap();
    other.detach();
    assert_eq!(locate(&other, &mid(QUIET, 0)), Err(FfiError::UnknownRoom));
    let a = s.account.clone();
    call("logout", async move { a.logout(false).await }).unwrap();
    assert!(matches!(
        locate(&main, &mid(MAIN, 0)),
        Err(FfiError::NotSignedIn | FfiError::UnknownRoom)
    ));
    assert!(s.mock.requests_to("GET", GET_MESSAGE).is_empty());
}

/// `true` only for a first message the server does not have or has in another
/// room. Catches: a removed one, a refused access, a proxy's page or a server's
/// failure taken for a thread that is gone.
#[test]
fn a_thread_is_gone_only_without_its_first_message() {
    let logs = logs();
    let s = setup("thread-gone");
    let threads = ThreadRoutes::install(&s.mock, &s.rooms);
    let main = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    assert_eq!(thread_is_gone(&main, "secretgone7"), Ok(true));
    assert_eq!(thread_is_gone(&main, &mid(QUIET, 0)), Ok(true));
    assert_eq!(thread_is_gone(&main, &mid(MAIN, 5)), Ok(false));
    let mut removed = message(MAIN, "rm-1", T0, (BOB, "bob"), "");
    removed["t"] = json!("rm");
    removed["tcount"] = json!(1);
    let answer = |id: &str, reply: Reply| {
        threads
            .message_reply
            .lock()
            .unwrap()
            .insert(id.into(), reply);
    };
    answer(
        "rm-1",
        Reply::json(200, json!({"message": removed, "success": true})),
    );
    assert_eq!(thread_is_gone(&main, "rm-1"), Ok(false));
    let not_allowed = json!({"success": false, "error": "Not allowed secret-7 [error-not-allowed]",
                             "errorType": "error-not-allowed"});
    let other = message(MAIN, "not-the-asked-one", T0, (BOB, "bob"), "x");
    let other = Reply::json(200, json!({"message": other, "success": true}));
    let refused = |refusal| FfiError::Refused { refusal };
    type Is = fn(&FfiError) -> bool;
    let server: Is = |e| matches!(e, FfiError::Server { .. });
    let replies: [(Reply, Is); 7] = [
        (Reply::json(400, not_allowed), |e| {
            *e == FfiError::Refused {
                refusal: Refusal::NotAllowed,
            }
        }),
        (Reply::json(403, json!({"success": false})), |e| {
            matches!(e, FfiError::Refused { .. })
        }),
        (Reply::raw(403, "text/html", "<p>secret</p>"), |e| {
            matches!(e, FfiError::Refused { .. })
        }),
        (Reply::raw(404, "text/html", "<p>secret</p>"), |e| {
            matches!(e, FfiError::Refused { .. })
        }),
        (Reply::json(500, json!({"success": false})), server),
        (other, server),
        (Reply::rate_limited(30_000), |e| {
            matches!(e, FfiError::RateLimited { .. })
        }),
    ];
    for (n, (reply, is)) in replies.into_iter().enumerate() {
        answer("secretid7", reply);
        let e = thread_is_gone(&main, "secretid7").unwrap_err();
        assert!(is(&e), "{n}: {e:?}");
        assert_ne!(e, refused(Refusal::MessageGone), "{n}");
        assert!(!format!("{e:?} {e}").contains("secret"), "{n}");
    }
    let lines = logs.flushed_since_start();
    let leaked: Vec<&String> = lines.iter().filter(|l| l.contains("secret")).collect();
    assert!(leaked.is_empty(), "{leaked:?}");
}

/// What the account holds is not asked for. Catches: a row of the room or an
/// open thread's first message asked for all the same; one that was deleted
/// still counted as held.
#[test]
fn a_thread_whose_first_message_is_held_is_not_asked_for() {
    let s = setup("thread-held");
    let threads = ThreadRoutes::install(&s.mock, &s.rooms);
    let obs = RoomRec::new();
    let main = open(&s.account, MAIN, &obs).unwrap();
    obs.wait_timeline("the room's first page", first_page);
    let held = mid(MAIN, 119);
    assert_eq!(thread_is_gone(&main, &held), Ok(false));
    assert!(s.mock.requests_to("GET", GET_MESSAGE).is_empty());
    threads
        .message_reply
        .lock()
        .unwrap()
        .insert(held.clone(), Reply::json(400, json!({"success": false})));
    s.mock.stream(
        "stream-notify-room",
        &format!("{MAIN}/deleteMessage"),
        json!([{"_id": held}]),
    );
    obs.wait_timeline("the row gone", |t| t.rows.iter().all(|r| r.id != held));
    assert_eq!(thread_is_gone(&main, &held), Ok(true));
    assert_eq!(s.mock.requests_to("GET", GET_MESSAGE).len(), 1);

    // Above the room's first page, held by its thread alone.
    let parent = mid(MAIN, 5);
    let th_obs = RoomRec::new();
    let th = open_thread(&s.account, MAIN, &parent, &th_obs).unwrap();
    th_obs.wait_timeline("the first message", |t| {
        t.thread.as_ref().is_some_and(|i| i.parent.is_some())
    });
    let asked = s.mock.requests_to("GET", GET_MESSAGE).len();
    assert_eq!(thread_is_gone(&main, &parent), Ok(false));
    assert_eq!(thread_is_gone(&th, &parent), Ok(false));
    assert_eq!(s.mock.requests_to("GET", GET_MESSAGE).len(), asked);
}

/// Ids are checked before anything is sent; a detached handle is
/// `UnknownRoom`; a signed-out account `NotSignedIn`.
#[test]
fn thread_is_gone_checks_first() {
    let s = setup("thread-ids");
    let _threads = ThreadRoutes::install(&s.mock, &s.rooms);
    let main = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    for id in [String::new(), "a".repeat(256)] {
        assert!(matches!(
            thread_is_gone(&main, &id),
            Err(FfiError::InvalidArgument { reason }) if !reason.contains("aaa")
        ));
    }
    let other = open(&s.account, QUIET, &RoomRec::new()).unwrap();
    other.detach();
    assert_eq!(thread_is_gone(&other, "x"), Err(FfiError::UnknownRoom));
    let a = s.account.clone();
    call("logout", async move { a.logout(false).await }).unwrap();
    assert!(matches!(
        thread_is_gone(&main, "x"),
        Err(FfiError::NotSignedIn | FfiError::UnknownRoom)
    ));
    assert!(s.mock.requests_to("GET", GET_MESSAGE).is_empty());
}

/// A cancelled call (Kotlin drops the future) ends at once although the
/// server holds its answer; the next call is answered.
#[test]
fn a_cancelled_locate() {
    let s = setup("links-cancel");
    let threads = ThreadRoutes::install(&s.mock, &s.rooms);
    let main = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    let gate = Gate::new();
    threads
        .message_gate
        .lock()
        .unwrap()
        .insert(mid(MAIN, 1), gate.clone());
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
    let (r, id) = (main.clone(), mid(MAIN, 1));
    let thread = std::thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async move {
                tokio::select! {
                    r = r.locate(id) => panic!("the locate ended: {r:?}"),
                    _ = stop_rx => {}
                }
            });
    });
    s.mock.wait_request(|r| r.is("GET", GET_MESSAGE));
    stop_tx.send(()).unwrap();
    join_within(thread);
    gate.open();
    assert_eq!(
        locate(&main, &mid(MAIN, 2)).unwrap(),
        MessagePlace {
            thread_id: None,
            ts_ms: T0 + 2_000
        }
    );
}

/// Neither the link nor the message id reaches a log line.
#[test]
fn links_are_not_logged() {
    let logs = logs();
    let s = setup_links("links-logs");
    let threads = ThreadRoutes::install(&s.mock, &s.rooms);
    let base = s.mock.url();
    assert!(
        link_target(
            &s.account,
            &format!("{base}/channel/secretroom7?msg=secretid7")
        )
        .is_some()
    );
    assert!(link_target(&s.account, "https://evil.example/secretpath7?msg=x").is_none());
    let main = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    threads.message_reply.lock().unwrap().insert(
        "secretmsg7".into(),
        Reply::json(500, json!({"success": false, "error": "secret-7"})),
    );
    let e = locate(&main, "secretmsg7").unwrap_err();
    assert!(!format!("{e:?} {e}").contains("secret"));
    assert_eq!(locate(&main, "secretgone7"), Err(gone()));
    let lines = logs.flushed_since_start();
    let leaked: Vec<&String> = lines.iter().filter(|l| l.contains("secret")).collect();
    assert!(leaked.is_empty(), "{leaked:?}");
}

/// An empty `tmid`, or the message's own id, is no thread: the message is
/// revealed on the room's handle (as a search hit says). Seen to catch: the
/// empty `tmid` kept (the reviewer's mutant L10: a host would open the
/// thread "").
#[test]
fn locate_an_empty_thread_id_is_no_thread() {
    let s = setup("links-empty-tmid");
    let threads = ThreadRoutes::install(&s.mock, &s.rooms);
    let main = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    let mut empty = message(MAIN, "et-1", T0 + 7_000, (BOB, "bob"), "x");
    empty["tmid"] = json!("");
    let mut own = message(MAIN, "et-2", T0 + 8_000, (BOB, "bob"), "x");
    own["tmid"] = json!("et-2");
    for (id, m) in [("et-1", empty), ("et-2", own)] {
        threads.message_reply.lock().unwrap().insert(
            id.into(),
            Reply::json(200, json!({"message": m, "success": true})),
        );
    }
    let place = locate(&main, "et-1").unwrap();
    assert_eq!((place.thread_id, place.ts_ms), (None, T0 + 7_000));
    assert_eq!(locate(&main, "et-2").unwrap().thread_id, None);
}

fn quote_target(room: &Arc<Room>, id: &str, quoted: &str) -> Result<Option<LinkTarget>, FfiError> {
    let (r, id, quoted) = (room.clone(), id.to_owned(), quoted.to_owned());
    call(
        "quote_target",
        async move { r.quote_target(id, quoted).await },
    )
}

/// No target (`Ok(None)`).
fn none(r: Result<Option<LinkTarget>, FfiError>) -> bool {
    matches!(r, Ok(None))
}

/// A quote attachment of message `id` whose own link is `link`, with
/// `nested` inside it.
fn quote_of(link: &str, id: &str, nested: Vec<serde_json::Value>) -> serde_json::Value {
    json!({"message_link": link, "text": format!("quoted {id}"), "author_name": "carol",
           "attachments": nested})
}

/// `Room.quote_target`: the quote of a message of another room the account
/// has (`Room`), of a channel it does not have (`Name`), a nested quote;
/// `None` for a quote of this room, of another server, a quote the row does
/// not hold and a row the timeline does not hold; nothing asked; bad ids
/// refused.
#[test]
fn quote_targets() {
    let s = setup_links("links-quotes");
    let obs = RoomRec::new();
    let room = open(&s.account, MAIN, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    let base = s.mock.url();
    let mut m = live_message(MAIN, "q-row", T0 + 900_000, "see these");
    m["attachments"] = json!([
        quote_of(&format!("{base}/channel/main?msg=same1"), "same1", vec![]),
        quote_of(
            &format!("{base}/group/quiet?msg=had1"),
            "had1",
            vec![quote_of(
                &format!("{SITE}/channel/elsewhere?msg=deep1"),
                "deep1",
                vec![]
            ),]
        ),
        quote_of(
            &format!("{base}/channel/elsewhere?msg=name1"),
            "name1",
            vec![]
        ),
        quote_of(
            "https://other.example/channel/main?msg=far1",
            "far1",
            vec![]
        ),
    ]);
    push_message(&s.mock, m);
    obs.wait_timeline("the quoting row", |t| row(t, "q-row").is_some());
    let before = s.mock.requests().len();
    assert!(none(quote_target(&room, "q-row", "same1")));
    assert_eq!(
        room_of(quote_target(&room, "q-row", "had1").unwrap()),
        Some((QUIET.to_owned(), "had1".to_owned()))
    );
    assert_eq!(
        name_of(quote_target(&room, "q-row", "name1").unwrap()),
        Some(("elsewhere".to_owned(), "name1".to_owned()))
    );
    assert_eq!(
        name_of(quote_target(&room, "q-row", "deep1").unwrap()),
        Some(("elsewhere".to_owned(), "deep1".to_owned())),
        "a quote inside a quote, on Site_Url"
    );
    // Another server's link has no quoted id: no such quote.
    assert!(none(quote_target(&room, "q-row", "far1")));
    assert!(none(quote_target(&room, "q-row", "nothing")));
    assert!(none(quote_target(&room, "no-such-row", "had1")));
    assert_eq!(s.mock.requests().len(), before);
    for (id, quoted) in [("", "had1"), ("q-row", ""), (&*"i".repeat(256), "had1")] {
        assert!(matches!(
            quote_target(&room, id, quoted),
            Err(FfiError::InvalidArgument { .. })
        ));
    }
    room.detach();
    assert!(matches!(
        quote_target(&room, "q-row", "had1"),
        Err(FfiError::UnknownRoom)
    ));
}

/// `Room.quote_target` within the row's own bounds: `None` for a row of a
/// kind that shows no text (a system message); a quote nested to the depth
/// limit is found, one nested deeper is not; the attachments after the
/// 32nd looked at are not.
#[test]
fn quote_targets_are_bounded() {
    let s = setup_links("links-quotes-bounded");
    let obs = RoomRec::new();
    let room = open(&s.account, MAIN, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    let base = s.mock.url();
    let link = |id: &str| format!("{base}/group/quiet?msg={id}");
    let quiet = |id: &str| Some((QUIET.to_owned(), id.to_owned()));

    let mut system = live_message(MAIN, "q-system", T0 + 900_000, "bob");
    system["t"] = json!("uj");
    system["attachments"] = json!([quote_of(&link("sys1"), "sys1", vec![])]);
    push_message(&s.mock, system);
    let mut deep = live_message(MAIN, "q-deep", T0 + 900_100, "nested");
    deep["attachments"] = json!([quote_of(
        &link("d0"),
        "d0",
        vec![quote_of(
            &link("d1"),
            "d1",
            vec![quote_of(
                &link("d2"),
                "d2",
                vec![quote_of(&link("d3"), "d3", vec![])]
            )]
        )]
    )]);
    push_message(&s.mock, deep);
    let cards = |n: usize| -> Vec<serde_json::Value> {
        (0..n)
            .map(|i| json!({"title": format!("card {i}"), "text": "t"}))
            .collect()
    };
    for (id, n) in [("q-cap-in", 31), ("q-cap-out", 32)] {
        let mut m = live_message(MAIN, id, T0 + 900_200, "many");
        let mut list = cards(n);
        list.push(quote_of(&link("last"), "last", vec![]));
        m["attachments"] = json!(list);
        push_message(&s.mock, m);
    }
    obs.wait_timeline("the rows", |t| {
        ["q-deep", "q-cap-in", "q-cap-out"]
            .iter()
            .all(|id| row(t, id).is_some())
    });

    assert!(none(quote_target(&room, "q-system", "sys1")));
    assert_eq!(
        room_of(quote_target(&room, "q-deep", "d2").unwrap()),
        quiet("d2")
    );
    assert!(none(quote_target(&room, "q-deep", "d3")));
    assert_eq!(
        room_of(quote_target(&room, "q-cap-in", "last").unwrap()),
        quiet("last")
    );
    assert!(none(quote_target(&room, "q-cap-out", "last")));
}

/// `Room.quote_target` on a thread's handle for the thread's parent row
/// (fetched for the thread, the room not open): the parent's quote.
#[test]
fn quote_targets_in_a_thread_parent() {
    let s = setup_links("links-quote-parent");
    let threads = ThreadRoutes::install(&s.mock, &s.rooms);
    let base = s.mock.url();
    let pid = "tp-quoting";
    let mut parent = live_message(THREADS, pid, T0 + 1_000, "parent text");
    parent["tcount"] = json!(1);
    parent["tlm"] = json!({"$date": T0 + 2_000});
    parent["attachments"] = json!([quote_of(
        &format!("{base}/group/quiet?msg=had1"),
        "had1",
        vec![]
    )]);
    threads.message_reply.lock().unwrap().insert(
        pid.into(),
        Reply::json(200, json!({"message": parent, "success": true})),
    );
    let obs = RoomRec::new();
    let th = open_thread(&s.account, THREADS, pid, &obs).unwrap();
    obs.wait_timeline("the parent row", |t| {
        t.thread.as_ref().is_some_and(|i| i.parent.is_some())
    });
    assert_eq!(
        room_of(quote_target(&th, pid, "had1").unwrap()),
        Some((QUIET.to_owned(), "had1".to_owned()))
    );
}
