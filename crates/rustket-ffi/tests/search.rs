//! Searching a room's messages (`Room.search`, the server's `chat.search`)
//! against the mock server of `support/mock_rc.rs`, with the rooms of
//! `support/rooms.rs` and the route and fixtures of `support/search.rs`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::sync::Arc;

use rustket_ffi::{FfiError, Refusal, Room, SearchPage};
use serde_json::json;
use support::account::*;
use support::mock_rc::{Gate, Reply, UID, WAIT};
use support::proxied;
use support::rooms::*;
use support::search::*;

fn refused(refusal: Refusal) -> FfiError {
    FfiError::Refused { refusal }
}

/// A signed-in account with the search route, and a handle of `rid`.
fn setup_search(
    name: &str,
    rid: &str,
) -> (Setup, Arc<support::find::Scripted>, Arc<Room>, Arc<RoomRec>) {
    let s = setup(name);
    let route = install(&s.mock);
    let obs = RoomRec::new();
    let room = open(&s.account, rid, &obs).unwrap();
    (s, route, room, obs)
}

/// Runs `search` on a thread of its own; its result comes on the channel.
fn search_in_thread(
    room: &Arc<Room>,
    text: &str,
) -> std::sync::mpsc::Receiver<Result<SearchPage, FfiError>> {
    let (tx, rx) = std::sync::mpsc::channel();
    let (r, text) = (room.clone(), text.to_owned());
    std::thread::spawn(move || {
        let _ = tx.send(search(&r, &text, 0));
    });
    rx
}

/// The captured page: the request as the desktop's panel makes it, the two
/// hits as small records (the reply with its thread, the text as one plain
/// line, the author as the timeline names it), no next page.
#[test]
fn a_page_of_hits() {
    if proxied() {
        return;
    }
    let (s, route, room, _obs) = setup_search("search-page", MAIN);
    route.push(captured_page(MAIN));
    let page = search(&room, "  zebra ", 0).unwrap();
    assert_eq!(
        searches(&s.mock),
        [("zebra".to_owned(), "0".to_owned(), MAIN.to_owned())]
    );
    let req = s.mock.wait_request(|r| r.is("GET", SEARCH_PATH));
    assert_eq!(req.query_param("count").as_deref(), Some("25"));
    assert_eq!(page.next_offset, None);
    assert_eq!(page.hits.len(), 2);
    let (reply, parent) = (&page.hits[0], &page.hits[1]);
    assert_eq!(reply.message_id, CAPTURED_REPLY);
    assert_eq!(reply.thread_id.as_deref(), Some(CAPTURED_PARENT));
    assert_eq!(reply.text, "zebra in thread");
    assert_eq!(parent.message_id, CAPTURED_PARENT);
    assert_eq!(parent.thread_id, None);
    // Markup is not rendered: the plain text of `hello **zebra** one`.
    assert_eq!(parent.text, "hello zebra one");
    assert_eq!(parent.files, 0);
    assert!(!parent.edited);
    assert!(parent.ts_ms < reply.ts_ms);
    assert_eq!(parent.ts_ms, 1_797_340_350_347);
    assert_eq!(parent.author.user_id, UID);
    assert_eq!(parent.author.username.as_deref(), Some("alice"));
    assert!(parent.author.is_me);
    assert!(parent.author.avatar_url.is_some());
}

/// A full page names the next offset; the next page is asked from it and,
/// not full, ends the search.
#[test]
fn the_second_page_follows_next_offset() {
    if proxied() {
        return;
    }
    let (s, route, room, _obs) = setup_search("search-pages", MAIN);
    route.push(page_of(found(MAIN, "a", 25, T0)));
    route.push(page_of(found(MAIN, "b", 3, T0)));
    let first = search(&room, "found", 0).unwrap();
    assert_eq!(first.hits.len(), 25);
    assert_eq!(first.next_offset, Some(25));
    let second = search(&room, "found", first.next_offset.unwrap()).unwrap();
    assert_eq!(second.hits.len(), 3);
    assert_eq!(second.next_offset, None);
    let offsets: Vec<String> = searches(&s.mock).into_iter().map(|q| q.1).collect();
    assert_eq!(offsets, ["0", "25"]);
}

/// A blank text answers an empty page and asks nothing; a text over 256
/// characters is refused before anything reads it.
#[test]
fn texts_refused_or_answered_without_a_request() {
    if proxied() {
        return;
    }
    let (s, _route, room, _obs) = setup_search("search-blank", MAIN);
    let page = search(&room, " \n\t ", 0).unwrap();
    assert!(page.hits.is_empty());
    assert_eq!(page.next_offset, None);
    let long = "é".repeat(257);
    assert!(matches!(
        search(&room, &long, 0),
        Err(FfiError::InvalidArgument { reason }) if !reason.contains('é')
    ));
    assert!(searches(&s.mock).is_empty());
    // 256 characters pass.
    search(&room, &"é".repeat(256), 0).unwrap();
    assert_eq!(searches(&s.mock).len(), 1);
}

/// A hostile answer: 10,000 hits, a megabyte of text, an id and a thread id
/// longer than 255 bytes, a hit of another room, system and command
/// messages. At most 25 hits, none of what is left out, each text one line
/// of at most 1,000 characters; the next offset a page on.
#[test]
fn hits_are_bounded() {
    if proxied() {
        return;
    }
    let (_s, route, room, _obs) = setup_search("search-bounds", MAIN);
    let mut all = Vec::new();
    all.push(message(OTHER, "of-another-room", T0, ("u-bob", "bob"), "x"));
    all.push(message(MAIN, &"i".repeat(256), T0, ("u-bob", "bob"), "x"));
    let mut long_thread = message(MAIN, "long-thread", T0, ("u-bob", "bob"), "x");
    long_thread["tmid"] = json!("t".repeat(256));
    all.push(long_thread);
    let mut empty_thread = message(MAIN, "empty-thread", T0, ("u-bob", "bob"), "x");
    empty_thread["tmid"] = json!("");
    all.push(empty_thread);
    let mut system = message(MAIN, "system", T0, ("u-bob", "bob"), "x");
    system["t"] = json!("uj");
    all.push(system);
    let mut command = message(MAIN, "command", T0, ("u-bob", "bob"), "x");
    command["t"] = json!("command");
    all.push(command);
    let huge = format!("big\n{}", "w ".repeat(512 * 1024));
    all.push(message(MAIN, "huge", T0, ("u-bob", "bob"), &huge));
    all.extend(found(MAIN, "many", 10_000, T0));
    route.push(page_of(all));
    let page = search(&room, "x", 0).unwrap();
    assert_eq!(page.hits.len(), 25);
    assert_eq!(page.next_offset, Some(25));
    let ids: Vec<&str> = page.hits.iter().map(|h| h.message_id.as_str()).collect();
    // An empty `tmid` is no thread, as in `Room.locate`.
    assert_eq!(ids[0], "empty-thread");
    assert_eq!(page.hits[0].thread_id, None);
    assert_eq!(ids[1], "huge");
    for left_out in ["of-another-room", "long-thread", "system", "command"] {
        assert!(!ids.contains(&left_out), "{left_out}");
    }
    assert!(ids.iter().all(|id| id.len() <= 255));
    let huge = &page.hits[1].text;
    assert!(huge.starts_with("big w w"));
    assert_eq!(huge.chars().count(), 1000);
    assert!(huge.ends_with('…'));
    assert!(!huge.contains('\n'));
}

/// Files are counted, the server's thumbnail of one is not, and the edited mark is carried.
#[test]
fn files_and_edits() {
    if proxied() {
        return;
    }
    let (_s, route, room, _obs) = setup_search("search-files", MAIN);
    let mut two = message(MAIN, "two-files", T0, ("u-bob", "bob"), "");
    two["files"] = json!([
        {"_id": "f1", "name": "a.png", "type": "image/png", "size": 1},
        {"_id": "f2", "name": "b.png", "type": "image/png", "size": 1}
    ]);
    two["file"] = json!({"_id": "f1", "name": "a.png", "type": "image/png", "size": 1});
    let mut one = message(MAIN, "one-file", T0, ("u-bob", "bob"), "caption");
    one["file"] = json!({"_id": "f3", "name": "c.txt", "type": "text/plain", "size": 1});
    let mut picture = message(MAIN, "picture", T0, ("u-bob", "bob"), "");
    picture["files"] = json!([
        {"_id": "f4", "name": "d.png", "type": "image/png", "size": 9},
        {"_id": "f5", "name": "thumb-d.png", "type": "image/png", "size": 1}
    ]);
    picture["file"] = picture["files"][0].clone();
    let mut edited = message(MAIN, "edited", T0, ("u-bob", "bob"), "changed");
    edited["editedAt"] = json!(iso(T0 + 1000));
    edited["editedBy"] = json!({"_id": "u-bob", "username": "bob"});
    route.push(page_of(vec![two, one, picture, edited]));
    let page = search(&room, "x", 0).unwrap();
    let by = |id: &str| page.hits.iter().find(|h| h.message_id == id).unwrap();
    assert_eq!(by("two-files").files, 2);
    assert_eq!(by("two-files").text, "");
    assert_eq!(by("one-file").files, 1);
    assert_eq!(by("picture").files, 1, "the thumbnail counted");
    assert!(by("edited").edited);
    assert!(!by("one-file").edited);
}

/// An encrypted room and a thread's handle are refused without a request.
#[test]
fn refusals_without_a_request() {
    if proxied() {
        return;
    }
    let (s, _route, enc, _obs) = setup_search("search-refusals", ENC);
    assert_eq!(search(&enc, "x", 0), Err(refused(Refusal::Encrypted)));
    let threads = ThreadRoutes::install(&s.mock, &s.rooms);
    let room_obs = RoomRec::new();
    let _room = open(&s.account, THREADS, &room_obs).unwrap();
    room_obs.wait_timeline("the room's first page", first_page);
    let th = open_thread(&s.account, THREADS, &mid(THREADS, 0), &RoomRec::new()).unwrap();
    assert!(matches!(
        search(&th, "x", 0),
        Err(FfiError::InvalidArgument { .. })
    ));
    enc.detach();
    assert_eq!(search(&enc, "x", 0), Err(FfiError::UnknownRoom));
    assert!(searches(&s.mock).is_empty());
    drop(threads);
}

/// The server's refusals: a room the user may not read, a pattern its
/// database refuses (never with its sentence), a rate limit with its wait.
#[test]
fn the_servers_refusals() {
    if proxied() {
        return;
    }
    let (_s, route, room, _obs) = setup_search("search-server", MAIN);
    route.push(Reply::raw(
        400,
        "application/json",
        fixture("search_not_allowed.json"),
    ));
    assert_eq!(search(&room, "x", 0), Err(refused(Refusal::NotAllowed)));
    route.push(Reply::json(
        403,
        json!({"success": false, "error": "error-not-allowed"}),
    ));
    assert_eq!(search(&room, "x", 0), Err(refused(Refusal::NotAllowed)));
    route.push(Reply::raw(
        400,
        "application/json",
        fixture("search_bad_pattern.json"),
    ));
    let bad = |e: &FfiError| matches!(e, FfiError::InvalidArgument { reason } if !reason.contains("secret"));
    assert!(bad(&search(&room, "/\\k/", 0).unwrap_err()));
    route.push(Reply::json(
        400,
        json!({"success": false,
               "error": "Regular expression is invalid: missing ) in /(secret-word/"}),
    ));
    assert!(bad(&search(&room, "/(secret-word/", 0).unwrap_err()));
    route.push(Reply::rate_limited(30_000));
    match search(&room, "x", 0) {
        Err(FfiError::RateLimited {
            retry_after_ms: Some(ms),
        }) => assert!(ms > 20_000 && ms <= 30_000, "{ms}"),
        other => panic!("{other:?}"),
    }
}

/// A cancelled call (Kotlin) stops its request: the call ends, the client
/// closes the request that never answers, and it holds nothing back. Seen
/// to catch: no `reply.closed()` arm in the search's task (the reviewer's
/// mutant S11: the request stayed open until the client's timeout).
#[test]
fn a_cancelled_search() {
    if proxied() {
        return;
    }
    let (s, route, room, _obs) = setup_search("search-cancel", MAIN);
    route.push(Reply::hang());
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
    let r = room.clone();
    let thread = std::thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async move {
                tokio::select! {
                    r = r.search("hang".into(), 0) => panic!("the search ended: {r:?}"),
                    _ = stop_rx => {}
                }
            });
    });
    s.mock.wait_request(|r| r.is("GET", SEARCH_PATH));
    assert_eq!(s.mock.abandoned(), 0);
    stop_tx.send(()).unwrap();
    join_within(thread);
    wait_until("the request closed", || s.mock.abandoned() == 1);
    route.push(captured_page(MAIN));
    assert_eq!(search(&room, "zebra", 0).unwrap().hits.len(), 2);
}

/// A sign-out answers a search in flight at once (`NotSignedIn`): the
/// request that never ends is stopped, not waited for. A page held until
/// after the sign-out is not answered as one.
#[test]
fn a_sign_out_ends_a_search() {
    if proxied() {
        return;
    }
    let (s, route, room, _obs) = setup_search("search-signout", MAIN);
    route.push(Reply::hang());
    let running = search_in_thread(&room, "hang");
    s.mock.wait_request(|r| r.is("GET", SEARCH_PATH));
    let a = s.account.clone();
    call("logout", async move { a.logout(false).await }).unwrap();
    assert_eq!(running.recv_timeout(WAIT), Ok(Err(FfiError::NotSignedIn)));
    assert!(matches!(
        search(&room, "x", 0),
        Err(FfiError::NotSignedIn | FfiError::UnknownRoom)
    ));
}

/// A page whose answer is held keeps the call waiting, and the call gets
/// the page once the server answers.
#[test]
fn a_held_page_answers_when_it_arrives() {
    if proxied() {
        return;
    }
    let (s, route, room, _obs) = setup_search("search-held", MAIN);
    let gate = Gate::new();
    route.push(captured_page(MAIN).held(&gate));
    let running = search_in_thread(&room, "zebra");
    s.mock.wait_request(|r| r.is("GET", SEARCH_PATH));
    gate.open();
    let page = running.recv_timeout(WAIT).unwrap().unwrap();
    assert_eq!(page.hits.len(), 2);
}

/// The search text and the hits' texts reach no log line, and a page's
/// `Debug` shows no text.
#[test]
fn search_texts_are_not_logged() {
    if proxied() {
        return;
    }
    let logs = logs();
    let (_s, route, room, _obs) = setup_search("search-logs", MAIN);
    route.push(page_of(vec![message(
        MAIN,
        "m1",
        T0,
        ("u-bob", "bob"),
        "secret-hit-9",
    )]));
    let page = search(&room, "secret-query-7", 0).unwrap();
    assert_eq!(page.hits[0].text, "secret-hit-9");
    assert!(!format!("{page:?}").contains("secret"));
    route.push(Reply::json(
        500,
        json!({"success": false, "error": "no secret-query-7"}),
    ));
    let e = search(&room, "secret-query-7", 0).unwrap_err();
    assert!(!format!("{e:?} {e}").contains("secret"));
    route.push(Reply::json(
        400,
        json!({"success": false, "error": "no secret-query-7"}),
    ));
    let e = search(&room, "secret-query-7", 0).unwrap_err();
    assert!(!format!("{e:?} {e}").contains("secret"));
    let lines = logs.flushed_since_start();
    let leaked: Vec<&String> = lines.iter().filter(|l| l.contains("secret")).collect();
    assert!(leaked.is_empty(), "{leaked:?}");
}

/// The next offset counts what the server sent, the hits left out too (22
/// of this room and 3 of another fill the page). Seen to catch: counting
/// only the hits kept (the reviewer's mutant S6).
#[test]
fn the_next_offset_counts_the_left_out() {
    if proxied() {
        return;
    }
    let (_s, route, room, _obs) = setup_search("search-left-out", MAIN);
    let mut all = found(MAIN, "a", 22, T0);
    all.extend(found(OTHER, "o", 3, T0));
    route.push(page_of(all));
    let page = search(&room, "x", 0).unwrap();
    assert_eq!(page.hits.len(), 22);
    assert_eq!(page.next_offset, Some(25));
}

/// An encrypted message's hit carries no text (never the ciphertext).
/// Seen to catch: the text of an `e2e` message kept (mutant S19).
#[test]
fn an_encrypted_hit_has_no_text() {
    if proxied() {
        return;
    }
    let (_s, route, room, _obs) = setup_search("search-e2e", MAIN);
    let mut m = message(MAIN, "e1", T0, ("u-bob", "bob"), "Q2lwaGVydGV4dA==");
    m["t"] = json!("e2e");
    route.push(page_of(vec![m]));
    let page = search(&room, "x", 0).unwrap();
    assert_eq!(page.hits.len(), 1);
    assert_eq!(page.hits[0].message_id, "e1");
    assert_eq!(page.hits[0].text, "");
}

/// The quote links a quoting message starts with (`[ ](permalink)` of one
/// of its quotes, as the timeline leaves them out of its text) are not in
/// a hit's text: a quote before "hello" gives "hello", a message that is
/// only quotes gives an empty text; a link with a label, and a blank-labelled
/// link to no quote of the message (in front or not), stay. The same for
/// `Room.message_list`, built by the same function.
#[test]
fn quote_links_are_left_out_of_the_text() {
    if proxied() {
        return;
    }
    let (s, route, room, _obs) = setup_search("search-quote-links", MAIN);
    let base = s.mock.url();
    let quote = format!("{base}/channel/x?msg=abc");
    let other = format!("{base}/channel/x?msg=zzz");
    let link = |src: &str, label: &str| {
        json!({"type": "LINK", "value": {"src": {"type": "PLAIN_TEXT", "value": src},
                                          "label": [{"type": "PLAIN_TEXT", "value": label}]}})
    };
    let plain = |t: &str| json!({"type": "PLAIN_TEXT", "value": t});
    let para = |v: Vec<serde_json::Value>| json!({"type": "PARAGRAPH", "value": v});
    let quoting = |id: &str, md: Vec<serde_json::Value>| {
        let mut m = message(MAIN, id, T0, ("u-bob", "bob"), "raw");
        m["md"] = json!(md);
        m["attachments"] =
            json!([{"message_link": quote, "text": "quoted", "author_name": "carol"}]);
        m
    };
    route.push(page_of(vec![
        quoting(
            "q-hello",
            vec![para(vec![link(&quote, " ")]), para(vec![plain("hello")])],
        ),
        quoting("q-only", vec![para(vec![link(&quote, " ")])]),
        quoting(
            "q-label",
            vec![para(vec![link(&quote, "see"), plain(" hello")])],
        ),
        quoting(
            "q-later",
            vec![para(vec![plain("hello "), link(&other, " ")])],
        ),
        quoting(
            "q-front",
            vec![para(vec![link(&other, " "), plain(" hello")])],
        ),
    ]));
    let page = search(&room, "x", 0).unwrap();
    let text = |id: &str| {
        page.hits
            .iter()
            .find(|h| h.message_id == id)
            .unwrap()
            .text
            .clone()
    };
    assert_eq!(text("q-hello"), "hello");
    assert_eq!(text("q-only"), "");
    assert_eq!(text("q-label"), "see hello");
    assert_eq!(text("q-later"), format!("hello {other}"));
    assert_eq!(text("q-front"), format!("{other} hello"));
}

/// A message without a tree (an older server, a bot): its raw text loses
/// its leading `[ ](link)` lines by the timeline's rule for the raw text; a
/// link not in front stays.
#[test]
fn quote_lines_are_left_out_of_a_text_without_a_tree() {
    if proxied() {
        return;
    }
    let (s, route, room, _obs) = setup_search("search-quote-lines", MAIN);
    let base = s.mock.url();
    let quote = format!("{base}/channel/x?msg=abc");
    let raw = |id: &str, text: &str| {
        let mut m = message(MAIN, id, T0, ("u-bob", "bob"), text);
        m["attachments"] =
            json!([{"message_link": quote, "text": "quoted", "author_name": "carol"}]);
        m
    };
    route.push(page_of(vec![
        raw("r-hello", &format!("[ ]({quote})\nhello")),
        raw("r-only", &format!("[ ]({quote})\n")),
        raw("r-later", &format!("hello [ ]({quote})\n")),
    ]));
    let page = search(&room, "x", 0).unwrap();
    let text = |id: &str| {
        page.hits
            .iter()
            .find(|h| h.message_id == id)
            .unwrap()
            .text
            .clone()
    };
    assert_eq!(text("r-hello"), "hello");
    assert_eq!(text("r-only"), "");
    assert_eq!(text("r-later"), format!("hello [ ]({quote})"));
}

/// A hit names a mentioned user as the timeline does: by the real name where
/// those are shown (a label, however long), else by the user name; everybody,
/// a user without a name and a room stay as written.
#[test]
fn mentions_are_named_as_in_the_timeline() {
    if proxied() {
        return;
    }
    let (s, route, room, _obs) = setup_search("search-mentions", MAIN);
    let mention = |kind: &str, name: &str| json!({"type": kind, "value": {"type": "PLAIN_TEXT", "value": name}});
    let plain = |t: &str| json!({"type": "PLAIN_TEXT", "value": t});
    let mut m = message(MAIN, "m-1", T0, ("u-bob", "bob"), "raw");
    m["md"] = json!([{"type": "PARAGRAPH", "value": [
        mention("MENTION_USER", "nadia"), plain(" "), mention("MENTION_USER", "all"), plain(" "),
        mention("MENTION_USER", "omar"), plain(" "), mention("MENTION_CHANNEL", "nadia"),
    ]}]);
    m["mentions"] = json!([
        {"_id": "u-nadia", "username": "nadia", "name": "Nadia Ali"},
        {"_id": "all", "username": "all", "name": "Everybody"},
        {"_id": "u-omar", "username": "omar"},
    ]);
    let mut long = message(MAIN, "m-2", T0, ("u-bob", "bob"), "raw");
    long["md"] = json!([{"type": "PARAGRAPH", "value": [mention("MENTION_USER", "nadia")]}]);
    long["mentions"] = json!([{"_id": "u-nadia", "username": "nadia", "name": "x".repeat(5_000)}]);
    let texts = |real_names: bool| {
        let mut prefs = s.rk.room_list_prefs();
        prefs.real_names = Some(real_names);
        s.rk.set_room_list_prefs(prefs);
        route.push(page_of(vec![m.clone(), long.clone()]));
        let page = search(&room, "x", 0).unwrap();
        page.hits.into_iter().map(|h| h.text).collect::<Vec<_>>()
    };
    assert_eq!(texts(false), ["@nadia @all @omar #nadia", "@nadia"]);
    let named = texts(true);
    assert_eq!(named[0], "@Nadia Ali @all @omar #nadia");
    assert!(named[1].starts_with("@xxx") && named[1].chars().count() <= 301);
}
