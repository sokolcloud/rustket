//! What the first Android screens had to guess and the facade now says: the
//! room list's first load, a folded section's mark, a room's own name, the
//! server's version, a room's reading state and its first unread row, drafts,
//! the parent's discussions in `AvatarChanged`, and the debug lines of the
//! reading rule. Against the mock server of `support/mock_rc.rs` with the
//! rooms of `support/rooms.rs`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::sync::Arc;
use std::time::Duration;

use rustket_ffi::room::Room;
use rustket_ffi::{
    AccountNotice, AccountPhase, BadgeVariant, FfiError, FoldedMark, RoomListSnapshot, RoomReading,
    RoomRow, SyncStatus, TimelineSnapshot,
};
use serde_json::{Value, json};
use support::account::*;
use support::mock_rc::{Gate, MockRc, Reply, UID};
use support::proxied;
use support::rooms::*;

/// How long something that must not happen is waited for.
const WINDOW: Duration = Duration::from_millis(300);

fn rows(l: &RoomListSnapshot) -> impl Iterator<Item = &RoomRow> {
    l.sections.iter().flat_map(|s| &s.rooms)
}

fn row_of<'a>(l: &'a RoomListSnapshot, rid: &str) -> Option<&'a RoomRow> {
    rows(l).find(|r| r.rid == rid)
}

fn stream_sub(mock: &MockRc, sub: Value) {
    mock.stream(
        "stream-notify-user",
        &format!("{UID}/subscriptions-changed"),
        json!(["updated", sub]),
    );
}

fn subscriptions_route(mock: &MockRc, subs: Vec<Value>) -> Reply {
    let _ = mock;
    Reply::json(200, json!({"update": subs, "remove": [], "success": true}))
}

/// How many states and lists `rec` has seen so far: what a wait after an
/// action looks at starts there.
fn marks(rec: &Recorder) -> (usize, usize) {
    let seen = rec.seen.lock().unwrap();
    (seen.states.len(), seen.lists.len())
}

/// Waits for a list among those published from position `from` on.
fn wait_list_from(
    rec: &Recorder,
    from: usize,
    what: &str,
    pred: impl Fn(&RoomListSnapshot) -> bool,
) -> RoomListSnapshot {
    rec.wait(what, |s| {
        s.lists[from..].iter().rev().find(|x| pred(x)).cloned()
    })
}

/// The list says `loaded` only once the first load of the sign-in was
/// applied: not while it is held (the list is empty and the sync `Loading`),
/// for every list after it (also an empty one, and across a reconnect), and
/// no more once signed out. Seen to catch: `loaded` set at the sign-in
/// (before the load) or kept after a sign-out.
#[test]
fn the_list_says_when_the_first_load_was_applied() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let _rooms = RoomsMock::install(&mock);
    let gate = Gate::new();
    mock.route(
        "GET",
        "/api/v1/subscriptions.get",
        subscriptions_route(&mock, vec![subscription(MAIN), subscription(QUIET)]).held(&gate),
    );
    let (_rk, account, _dirs) = account_on(&mock, "fields-loaded");
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    assert!(!account.room_list().loaded);
    assert_eq!(
        login(&account, "alice", "pw"),
        Ok(rustket_ffi::LoginOutcome::SignedIn)
    );
    rec.wait_state("the first load running", |s| {
        s.phase == AccountPhase::SignedIn && s.sync == SyncStatus::Loading
    });
    std::thread::sleep(WINDOW);
    assert!(!account.room_list().loaded, "loaded before the load");
    assert!(
        rec.seen.lock().unwrap().lists.iter().all(|l| !l.loaded),
        "a list said loaded before the load"
    );
    gate.open();
    let l = rec.wait_list("the loaded list", |l| l.loaded);
    assert!(
        row_of(&l, MAIN).is_some(),
        "the loaded list lacks its rooms"
    );
    assert!(account.room_list().loaded);
    // A reconnect keeps it: every list from the drop to the end of the
    // reconnect's delta sync says loaded.
    let (states, lists) = marks(&rec);
    let gate = Gate::new();
    mock.route(
        "GET",
        "/api/v1/subscriptions.get",
        subscriptions_route(&mock, vec![subscription(MAIN), subscription(QUIET)]).held(&gate),
    );
    mock.kill();
    let offline = rec.wait("offline", |s| {
        s.states[states..]
            .iter()
            .position(|x| !online(x))
            .map(|at| states + at)
    });
    // The reconnect's catch-up, held, then online once it was applied.
    let catching_up = rec.wait("the catch-up", |s| {
        s.states[offline..]
            .iter()
            .position(|x| x.sync == SyncStatus::Loading)
            .map(|at| offline + at)
    });
    std::thread::sleep(WINDOW);
    assert!(account.room_list().loaded, "not loaded during the catch-up");
    gate.open();
    rec.wait("online after the catch-up", |s| {
        s.states[catching_up..].iter().find(|x| online(x)).cloned()
    });
    // A barrier: a call the actor answers after it published its batches.
    let obs = RoomRec::new();
    open(&account, MAIN, &obs).unwrap().detach();
    let all_loaded = rec.seen.lock().unwrap().lists[lists..]
        .iter()
        .all(|l| l.loaded);
    assert!(all_loaded, "a list during the reconnect did not say loaded");
    assert!(account.room_list().loaded);
    let (_, lists) = marks(&rec);
    let a = account.clone();
    call("logout", async move { a.logout(false).await }).unwrap();
    wait_list_from(&rec, lists, "signed out", |l| {
        !l.loaded && l.sections.is_empty()
    });
    assert!(!account.room_list().loaded);
}

/// A server without rooms: the loaded list is empty and says so.
#[test]
fn an_empty_list_can_be_loaded() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let _rooms = RoomsMock::install(&mock);
    mock.route(
        "GET",
        "/api/v1/subscriptions.get",
        subscriptions_route(&mock, Vec::new()),
    );
    mock.route(
        "GET",
        "/api/v1/rooms.get",
        Reply::json(200, json!({"update": [], "remove": [], "success": true})),
    );
    let (_rk, account, _dirs) = account_on(&mock, "fields-empty");
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    assert_eq!(
        login(&account, "alice", "pw"),
        Ok(rustket_ffi::LoginOutcome::SignedIn)
    );
    let l = rec.wait_list("the loaded list", |l| l.loaded);
    assert!(l.sections.is_empty());
}

/// `subscription(MAIN)` (unread 2) and `OTHER` with a mention it hides
/// (`hideUnreadStatus`): its row shows the mention, its folded section
/// skips it, as Rocket.Chat's `useRoomList` and the desktop do.
fn hidden_other() -> Vec<Value> {
    let mut other = subscription(OTHER);
    other["hideUnreadStatus"] = json!(true);
    other["userMentions"] = json!(1);
    subscriptions_with(other)
}

/// The folded mark of a section, under the Rocket.Chat scheme: the sum of
/// the counted rooms' numbers, a room that hides its unread state skipped
/// even when its row shows a mention badge. Seen to catch: a mark summed
/// from the rows' indicators (counts OTHER's mention).
#[test]
fn folded_mark_skips_rooms_that_hide_their_unread_state() {
    if proxied() {
        return;
    }
    let s = setup_with("fields-folded-rc", |m| {
        m.route(
            "GET",
            "/api/v1/subscriptions.get",
            subscriptions_route(m, hidden_other()),
        );
    });
    let l = s.rec.wait_list("the list", |l| row_of(l, OTHER).is_some());
    let other = row_of(&l, OTHER).unwrap();
    assert_eq!(other.indicator.count, 1, "OTHER's row shows its mention");
    let section = l
        .sections
        .iter()
        .find(|sec| sec.rooms.iter().any(|r| r.rid == MAIN))
        .unwrap();
    assert_eq!(
        section.folded,
        Some(FoldedMark {
            count: 2,
            variant: BadgeVariant::Unread,
            dot: false,
            rooms: 1,
        })
    );
    // A section with nothing unread has no mark.
    for sec in &l.sections {
        if sec
            .rooms
            .iter()
            .all(|r| !r.indicator.marked && r.indicator.count == 0)
        {
            assert_eq!(sec.folded, None, "{}", sec.id);
        }
    }
}

/// The unread messages of all rooms together, whatever the filter shows:
/// also of rooms it hides, also while it is set. Seen red with the total
/// summed from the snapshot's rows.
#[test]
fn the_unread_total_ignores_the_filter() {
    if proxied() {
        return;
    }
    let s = setup_with("fields-total-filter", |_| {});
    let l = s.rec.wait_list("the list", |l| l.loaded);
    assert_eq!(l.unread_total, 3, "MAIN's 2 and OTHER's 1");
    s.account.set_room_filter("quiet".into());
    let l = s
        .rec
        .wait_list("the filtered list", |l| l.filter == "quiet");
    assert!(row_of(&l, MAIN).is_none(), "the filter shows MAIN");
    assert_eq!(l.unread_total, 3);
    let from = marks(&s.rec).1;
    let mut sub = sub_event(MAIN);
    sub["unread"] = json!(5);
    sub["_updatedAt"] = json!({"$date": T0 + 500_000});
    stream_sub(&s.mock, sub);
    let l = wait_list_from(&s.rec, from, "the new total", |l| l.unread_total == 6);
    assert_eq!(l.filter, "quiet");
    let a = s.account.clone();
    support::block_on_foreign(async move { a.logout(false).await }).unwrap();
    let l = s.rec.wait_list("signed out", |l| !l.loaded);
    assert_eq!(l.unread_total, 0);
}

/// An unread thread adds no number, although its room's row shows one. Seen
/// red with the total summed from the rows' indicators.
#[test]
fn the_unread_total_ignores_the_threads() {
    if proxied() {
        return;
    }
    let s = setup_with("fields-total-threads", |m| {
        let mut quiet = subscription(QUIET);
        quiet["tunread"] = json!(["t-1", "t-2"]);
        quiet["alert"] = json!(true);
        m.route(
            "GET",
            "/api/v1/subscriptions.get",
            subscriptions_route(m, subscriptions_with(quiet)),
        );
    });
    let l = s.rec.wait_list("the list", |l| l.loaded);
    let shown = row_of(&l, QUIET).unwrap().indicator.count;
    assert_eq!(shown, 2, "the row counts its threads");
    assert_eq!(l.unread_total, 3);
}

/// A room whose counter the user hid adds nothing. Seen red with the
/// subscriptions' numbers simply summed.
#[test]
fn the_unread_total_ignores_the_hidden_rooms() {
    if proxied() {
        return;
    }
    let s = setup_with("fields-total-hidden", |m| {
        m.route(
            "GET",
            "/api/v1/subscriptions.get",
            subscriptions_route(m, hidden_other()),
        );
    });
    let l = s.rec.wait_list("the list", |l| l.loaded);
    assert_eq!(l.unread_total, 2, "MAIN's alone");
}

/// Under the Rustket scheme (the config's `ui.indicator_scheme`) a folded
/// section shows a dot of the strongest counted room and the number of such
/// rooms. Seen to catch: the Rocket.Chat rule used whatever the scheme.
#[test]
fn folded_mark_follows_the_rustket_scheme() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let _rooms = RoomsMock::install(&mock);
    let dirs = support::dirs("fields-folded-rk");
    std::fs::write(
        std::path::Path::new(&dirs.config_dir).join("config.toml"),
        "[ui]\nindicator_scheme = \"rustket\"\n",
    )
    .unwrap();
    let rk = start(&dirs);
    let account = rk.add_server(probe(&rk, mock.url()).unwrap()).unwrap();
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    let l = rec.wait_list("the list", |l| row_of(l, MAIN).is_some());
    let section = l
        .sections
        .iter()
        .find(|sec| sec.rooms.iter().any(|r| r.rid == MAIN))
        .unwrap();
    let counted = section
        .rooms
        .iter()
        .filter(|r| {
            (r.indicator.count > 0 || r.indicator.dot)
                && r.indicator.variant != Some(BadgeVariant::Muted)
        })
        .count() as u64;
    assert!(counted >= 2, "MAIN and OTHER are unread");
    let mark = section.folded.unwrap();
    assert!(mark.dot);
    assert_eq!(mark.count, 0);
    assert_eq!(mark.rooms, counted);
    assert_eq!(mark.variant, BadgeVariant::Unread);
}

/// A row carries the room's own name: a channel's `name` (also when the
/// display name is its `fname`), for a direct message the other user's user
/// name, as a link's path names them. Full names are shown (special
/// characters allowed in room names, real names on), so the display names
/// differ from the rooms' own. Seen to catch: the display name.
#[test]
fn rows_carry_the_rooms_own_name() {
    if proxied() {
        return;
    }
    let s = setup_with("fields-names", |m| {
        m.set_setting("UI_Allow_room_names_with_special_chars", json!(true));
        m.set_setting("UI_Use_Real_Name", json!(true));
        let mut main = subscription(MAIN);
        main["fname"] = json!("The Main Room");
        let mut subs = subscriptions_with(main);
        subs.push(json!({
            "_id": "s-dm", "rid": "r-dm", "name": "bob", "fname": "Bob Builder", "t": "d",
            "open": true, "unread": 0, "alert": false, "userMentions": 0, "groupMentions": 0,
            "ts": iso(T0), "_updatedAt": iso(T0),
            "u": {"_id": UID, "username": "alice", "name": "Alice"},
        }));
        m.route(
            "GET",
            "/api/v1/subscriptions.get",
            subscriptions_route(m, subs),
        );
    });
    let l = s.rec.wait_list("the rows with full names", |l| {
        row_of(l, MAIN).is_some_and(|r| r.name == "The Main Room")
            && row_of(l, "r-dm").is_some_and(|r| r.name == "Bob Builder")
    });
    assert_eq!(row_of(&l, MAIN).unwrap().room_name, "main");
    assert_eq!(row_of(&l, "r-dm").unwrap().room_name, "bob");
}

/// `AccountInfo.server_version`: the probe's (`8.9`) while signed out and
/// while signed in before the first load, the one `/api/info` reports with
/// the session (`8.9.1`) once the load brought it; the login options' again
/// after a sign-out. Seen to catch: the version not kept, `None` during the
/// load, or kept from the session after the sign-out. That it is set before
/// the state of the same change is published is not pinned here (the
/// observer runs on another thread): `Actor::publish_state` does it.
#[test]
fn the_account_knows_its_servers_version() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let _rooms = RoomsMock::install(&mock);
    let gate = Gate::new();
    mock.route(
        "GET",
        "/api/v1/subscriptions.get",
        subscriptions_route(&mock, vec![subscription(MAIN)]).held(&gate),
    );
    mock.route_fn("GET", "/api/info", |r| {
        let signed_in = r.header("x-auth-token").is_some();
        Reply::json(
            200,
            if signed_in {
                json!({"version": "8.9", "info": {"version": "8.9.1"}, "success": true})
            } else {
                json!({"version": "8.9", "success": true})
            },
        )
    });
    let (_rk, account, _dirs) = account_on(&mock, "fields-version");
    assert_eq!(account.info().server_version.as_deref(), Some("8.9"));
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    assert_eq!(
        login(&account, "alice", "pw"),
        Ok(rustket_ffi::LoginOutcome::SignedIn)
    );
    rec.wait_state("the first load running", |s| {
        s.phase == AccountPhase::SignedIn && s.sync == SyncStatus::Loading
    });
    assert_eq!(
        account.info().server_version.as_deref(),
        Some("8.9"),
        "the version during the first load"
    );
    gate.open();
    rec.wait_state("online", online);
    assert_eq!(account.info().server_version.as_deref(), Some("8.9.1"));
    let a = account.clone();
    call("logout", async move { a.logout(false).await }).unwrap();
    wait_until("the options' version", || {
        account.info().server_version.as_deref() == Some("8.9")
    });
}

fn reading_is(r: RoomReading) -> impl Fn(&TimelineSnapshot) -> bool {
    move |t| t.reading == r
}

/// `MAIN` with forty unread messages (m080 to m119), under rule B, with the
/// trace-level log sink installed.
fn setup_forty(name: &str) -> Setup {
    let _ = logs();
    let s = setup_with(name, |m| {
        let mut sub = subscription(MAIN);
        sub["unread"] = json!(40);
        sub["alert"] = json!(true);
        sub["ls"] = json!(iso(T0 + 79_500));
        m.route(
            "GET",
            "/api/v1/subscriptions.get",
            subscriptions_route(m, subscriptions_with(sub)),
        );
    });
    s.rk.set_mark_read_on_open(false);
    s.rooms.answer_syncs(&s.mock);
    s
}

fn open_shown(s: &Setup, rid: &str) -> (Arc<Room>, Arc<RoomRec>) {
    let obs = RoomRec::new();
    let room = open(&s.account, rid, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    room.set_visible(true);
    (room, obs)
}

/// The reading state follows the table: waiting for the first unread
/// (m080, named by `first_unread_id`) while only the newest rows are
/// reported; nothing once its row was reported and the mark went out
/// (`first_unread_id` gone with it, while the divider stays on m080); the
/// first unread again for a new message after the server's read, which the
/// divider does not name. Rule A never waits. Seen to catch: the state not
/// republished on a report (it is not part of the timeline), the first
/// unread measured without the mark sent from here.
#[test]
fn the_timeline_says_what_the_room_waits_for() {
    if proxied() {
        return;
    }
    let s = setup_forty("fields-reading");
    let (room, obs) = open_shown(&s, MAIN);
    let t = obs.wait_timeline("waiting for m080", reading_is(RoomReading::FirstUnread));
    assert_eq!(t.first_unread_id.as_deref(), Some(mid(MAIN, 80).as_str()));
    for i in 108..120 {
        shown(&room, mid(MAIN, i));
    }
    let t = obs.wait_timeline("still waiting", |t| t.reading == RoomReading::FirstUnread);
    assert_eq!(t.first_unread_id.as_deref(), Some(mid(MAIN, 80).as_str()));
    shown(&room, mid(MAIN, 80));
    let t = obs.wait_timeline("not waiting", |t| {
        t.reading == RoomReading::NotWaiting && t.first_unread_id.is_none()
    });
    assert_eq!(t.unread_divider_id.as_deref(), Some(mid(MAIN, 80).as_str()));
    wait_until("the mark", || {
        !s.mock
            .requests_to("POST", "/api/v1/subscriptions.read")
            .is_empty()
    });
    // The server's read, then a new message from bob.
    let mut sub = sub_event(MAIN);
    sub["unread"] = json!(0);
    sub["alert"] = json!(false);
    sub["ls"] = json!({"$date": T0 + 119_000});
    sub["_updatedAt"] = json!({"$date": T0 + 500_000});
    stream_sub(&s.mock, sub);
    push_message(&s.mock, live_message(MAIN, "m-new", T0 + 600_000, "new"));
    let mut sub = sub_event(MAIN);
    sub["unread"] = json!(1);
    sub["alert"] = json!(true);
    sub["ls"] = json!({"$date": T0 + 119_000});
    sub["_updatedAt"] = json!({"$date": T0 + 600_001});
    stream_sub(&s.mock, sub);
    let t = obs.wait_timeline("waiting for the new message", |t| {
        t.first_unread_id.as_deref() == Some("m-new")
    });
    assert_eq!(t.reading, RoomReading::FirstUnread);
    assert_eq!(t.unread_divider_id.as_deref(), Some(mid(MAIN, 80).as_str()));
    // Rule A waits for nothing: the room is marked, and what the mark
    // covers is no first unread any more.
    s.rk.set_mark_read_on_open(true);
    obs.wait_timeline("rule A", |t| {
        t.reading == RoomReading::NotWaiting && t.first_unread_id.is_none()
    });
    wait_until("rule A's mark", || {
        s.mock
            .requests_to("POST", "/api/v1/subscriptions.read")
            .len()
            == 2
    });
}

/// Row (b): unread messages older than the loaded page wait for
/// `load_older` (`OlderMessages`, no first unread row yet); row (a): while a
/// reconnect's room sync is held the room catches up (`CatchingUp`); row
/// (e): an unread state no loaded row explains asks the server
/// (`AskingServer` while its answer is held). Seen to catch: the rows mapped
/// to the wrong state, or (a) and (e) never published.
#[test]
fn the_reading_state_names_each_wait() {
    if proxied() {
        return;
    }
    let s = setup_with("fields-reading-rows", |m| {
        let mut sub = subscription(MAIN);
        sub["unread"] = json!(110);
        sub["alert"] = json!(true);
        sub["ls"] = json!(iso(T0 + 9_500));
        let mut other = subscription(OTHER);
        // Read after its only message: nothing loaded explains the alert.
        other["ls"] = json!(iso(T0 + 5_000));
        let subs: Vec<Value> = subscriptions_with(sub)
            .into_iter()
            .map(|x| if x["rid"] == OTHER { other.clone() } else { x })
            .collect();
        m.route(
            "GET",
            "/api/v1/subscriptions.get",
            subscriptions_route(m, subs),
        );
    });
    s.rk.set_mark_read_on_open(false);
    s.rooms.answer_syncs(&s.mock);
    let (room, obs) = open_shown(&s, MAIN);
    let t = obs.wait_timeline("older messages", reading_is(RoomReading::OlderMessages));
    assert_eq!(t.first_unread_id, None);
    // A reconnect: the room catches up until its room sync is applied.
    let gate = Gate::new();
    *s.rooms.sync_gate.lock().unwrap() = Some(gate.clone());
    s.mock.kill();
    obs.wait_timeline("catching up", reading_is(RoomReading::CatchingUp));
    gate.open();
    obs.wait_timeline("caught up", |t| t.reading != RoomReading::CatchingUp);
    room.detach();

    let gate = Gate::new();
    *s.rooms.sync_gate.lock().unwrap() = Some(gate.clone());
    let (_other, obs) = open_shown(&s, OTHER);
    obs.wait_timeline("asking", reading_is(RoomReading::AskingServer));
    gate.open();
    obs.wait_timeline("answered", reading_is(RoomReading::NotWaiting));
}

/// A room's draft: set through its handle, read back, shown in the list's
/// `has_draft`, kept when the room is closed and opened again, cleared by
/// white space; never in a log line. Seen to catch: `has_draft` not
/// following (the workspace's drafts not changed).
#[test]
fn drafts_are_set_through_the_room() {
    if proxied() {
        return;
    }
    let logs = logs();
    let s = setup("fields-drafts");
    let obs = RoomRec::new();
    let room = open(&s.account, QUIET, &obs).unwrap();
    let draft = |room: &Arc<Room>| {
        let r = room.clone();
        call("draft", async move { r.draft().await }).unwrap()
    };
    assert_eq!(draft(&room), "");
    room.set_draft("a draft only alice has typed".into());
    s.rec.wait_list("the draft's mark", |l| {
        row_of(l, QUIET).is_some_and(|r| r.has_draft)
    });
    assert_eq!(draft(&room), "a draft only alice has typed");
    room.detach();
    let room = open(&s.account, QUIET, &RoomRec::new()).unwrap();
    assert_eq!(draft(&room), "a draft only alice has typed");
    let (_, lists) = marks(&s.rec);
    room.set_draft(" \n ".into());
    wait_list_from(&s.rec, lists, "no draft", |l| {
        row_of(l, QUIET).is_some_and(|r| !r.has_draft)
    });
    assert_eq!(draft(&room), "");
    room.detach();
    let r = room.clone();
    assert_eq!(
        call("draft", async move { r.draft().await }),
        Err(FfiError::UnknownRoom)
    );
    logs.with_flushed(|lines| {
        assert!(
            lines.iter().all(|l| !l.contains("alice has typed")),
            "a draft in a log line"
        );
    });
}

/// A room's new picture is also its discussions' (and theirs'):
/// `AvatarChanged` names them. Seen to catch: only the parent named.
#[test]
fn avatar_change_names_the_discussions() {
    if proxied() {
        return;
    }
    let s = setup("fields-avatar");
    for (rid, prid) in [
        ("r-disc", MAIN),
        ("r-disc2", "r-disc"),
        ("r-elsewhere", QUIET),
    ] {
        s.mock.stream(
            "stream-notify-user",
            &format!("{UID}/rooms-changed"),
            json!([
                "inserted",
                room_event(
                    MAIN,
                    json!({"_id": rid, "name": rid, "fname": rid, "prid": prid})
                )
            ]),
        );
    }
    // A discussion whose room record lacks `prid`: its subscription has it.
    let mut sub = sub_event(QUIET);
    for (k, v) in [
        ("_id", json!("s-disc3")),
        ("rid", json!("r-disc3")),
        ("name", json!("r-disc3")),
        ("fname", json!("r-disc3")),
        ("prid", json!(MAIN)),
    ] {
        sub[k] = v;
    }
    s.mock.stream(
        "stream-notify-user",
        &format!("{UID}/subscriptions-changed"),
        json!(["inserted", sub]),
    );
    s.mock.stream(
        "stream-notify-user",
        &format!("{UID}/rooms-changed"),
        json!([
            "inserted",
            room_event(
                MAIN,
                json!({"_id": "r-disc3", "name": "r-disc3", "fname": "r-disc3"})
            )
        ]),
    );
    // The events come in order over one connection: they are applied once
    // a later one shows.
    let mut marker = sub_event(QUIET);
    marker["f"] = json!(true);
    stream_sub(&s.mock, marker);
    s.rec.wait_list("the marker", |l| {
        row_of(l, QUIET).is_some_and(|r| r.favorite)
    });
    s.mock.stream(
        "stream-notify-logged",
        "updateAvatar",
        json!([{"rid": MAIN, "etag": "e2"}]),
    );
    let discussions = s.rec.wait("the notice", |seen| {
        seen.notices.iter().find_map(|n| match n {
            AccountNotice::AvatarChanged {
                rid: Some(rid),
                discussions,
                ..
            } if rid == MAIN => Some(discussions.clone()),
            _ => None,
        })
    });
    assert_eq!(discussions, ["r-disc", "r-disc2", "r-disc3"]);
}

/// The debug line of an automatic mark names the rule, the table's row and
/// the positions it judged by (ids and times), a visibility change has its
/// line and every reported row a trace line; no message text in any.
/// Seen to catch: a mark without its line, a line without its row.
#[test]
fn automatic_marks_say_why() {
    if proxied() {
        return;
    }
    let logs = logs();
    let s = setup_forty("fields-mark-lines");
    let sid = s.account.server_id();
    let (room, _obs) = open_shown(&s, MAIN);
    // An id the facade does not know is the host's input: not logged.
    shown(&room, "host-input-7f3a");
    shown(&room, mid(MAIN, 119));
    shown(&room, mid(MAIN, 80));
    wait_log(&logs, &sid, "automatic mark");
    let lines = logs.flushed();
    let server = format!("server={sid}");
    let mark: Vec<&String> = lines
        .iter()
        .filter(|l| l.contains(&server) && l.contains("automatic mark"))
        .collect();
    assert_eq!(mark.len(), 1, "{mark:?}");
    let m = mark[0];
    for part in [
        "cause=report",
        "rule=B",
        "row=(c) first unread in the range",
        &format!("first_unread=Some(\"{}\")", mid(MAIN, 80)),
        &format!("oldest_reported=Some(\"{}\")", mid(MAIN, 80)),
        &format!("newest_reported=Some(\"{}\")", mid(MAIN, 119)),
    ] {
        assert!(m.contains(part), "{part} missing in {m}");
    }
    assert!(lines.iter().any(|l| l.contains(&server)
        && l.contains("handle visibility")
        && l.contains("visible=true")));
    assert!(lines.iter().any(|l| l.starts_with("Trace")
        && l.contains(&server)
        && l.contains("row reported")
        && l.contains(&mid(MAIN, 80))));
    assert!(
        lines
            .iter()
            .filter(|l| l.contains(&server))
            .all(|l| !l.contains("main 80") && !l.contains("main 119")),
        "message text in a log line"
    );
    assert!(
        lines
            .iter()
            .any(|l| l.contains(&server) && l.contains("row reported: not a shown row"))
    );
    assert!(
        lines.iter().all(|l| !l.contains("host-input-7f3a")),
        "a host's id echoed in a log line"
    );
}

/// Under rule A a room never waits, also while its handle is hidden (no
/// mark goes out then) and its first unread is named; once visible it is
/// marked, and the mark's line names no row of rule B's table. Seen to
/// catch: rule A's reading computed by rule B's table, a rule-B row in a
/// rule-A line.
#[test]
fn rule_a_never_waits_also_hidden() {
    if proxied() {
        return;
    }
    let logs = logs();
    let s = setup_forty("fields-rule-a");
    s.rk.set_mark_read_on_open(true);
    let sid = s.account.server_id();
    let obs = RoomRec::new();
    let room = open(&s.account, MAIN, &obs).unwrap();
    let t = obs.wait_timeline("the first unread named", |t| {
        first_page(t) && t.first_unread_id.is_some()
    });
    assert_eq!(t.first_unread_id.as_deref(), Some(mid(MAIN, 80).as_str()));
    assert_eq!(t.reading, RoomReading::NotWaiting);
    room.set_visible(true);
    wait_log(&logs, &sid, "automatic mark");
    let server = format!("server={sid}");
    let lines = logs.flushed_since_start();
    let mark = lines
        .iter()
        .find(|l| l.contains(&server) && l.contains("automatic mark"))
        .unwrap();
    assert!(mark.contains("rule=A") && mark.contains("row=-"), "{mark}");
}

/// A room unread only by its threads (`alert` with unread threads, no
/// count) is not unread for the table: no first unread row, nothing waited
/// for, though a message newer than `ls` is loaded. Seen to catch: the
/// first unread named by `unread > 0 || alert`.
#[test]
fn a_room_unread_by_its_threads_names_no_first_unread() {
    if proxied() {
        return;
    }
    let s = setup_with("fields-threads-only", |m| {
        let mut other = subscription(OTHER);
        other["unread"] = json!(0);
        other["alert"] = json!(true);
        other["tunread"] = json!(["t-1"]);
        m.route(
            "GET",
            "/api/v1/subscriptions.get",
            subscriptions_route(m, subscriptions_with(other)),
        );
    });
    s.rk.set_mark_read_on_open(false);
    let (_room, obs) = open_shown(&s, OTHER);
    let t = obs.wait_timeline("the page", |t| row(t, &mid(OTHER, 0)).is_some());
    assert_eq!(t.reading, RoomReading::NotWaiting);
    assert_eq!(t.first_unread_id, None);
}

/// A mark sent from here succeeded, and before its subscription change came
/// the unread state changed otherwise. A count that rose without a new last
/// seen time: the room shows that it waits (`AskingServer`, so a host offers
/// its mark). A "mark unread" elsewhere from an older message, the mark's
/// change lost: it waits for that row. It marks nothing by itself. Seen to
/// catch: every room with a mark's `ls` due shown as `NotWaiting`, and the
/// mark's `ls` due kept after a "mark unread".
#[test]
fn a_changed_state_after_a_mark_shows_the_wait() {
    if proxied() {
        return;
    }
    let s = setup_forty("fields-mark-changed");
    let (room, obs) = open_shown(&s, MAIN);
    obs.wait_timeline("waiting for m080", reading_is(RoomReading::FirstUnread));
    shown(&room, mid(MAIN, 80));
    wait_until("the mark", || {
        s.mock
            .requests_to("POST", "/api/v1/subscriptions.read")
            .len()
            == 1
    });
    // Its change did not come: the room waits for it, which is no wait.
    obs.wait_timeline("the mark's change due", reading_is(RoomReading::NotWaiting));
    let mut sub = sub_event(MAIN);
    sub["unread"] = json!(41);
    sub["alert"] = json!(true);
    sub["ls"] = json!({"$date": T0 + 79_500});
    sub["_updatedAt"] = json!({"$date": T0 + 600_000});
    stream_sub(&s.mock, sub);
    obs.wait_timeline("the wait shown", reading_is(RoomReading::AskingServer));
    let mut sub = sub_event(MAIN);
    sub["unread"] = json!(1);
    sub["alert"] = json!(true);
    sub["ls"] = json!({"$date": T0 + 99_500});
    sub["_updatedAt"] = json!({"$date": T0 + 700_000});
    stream_sub(&s.mock, sub);
    obs.wait_timeline("waiting for m100", |t| {
        t.reading == RoomReading::FirstUnread
            && t.first_unread_id.as_deref() == Some(mid(MAIN, 100).as_str())
    });
    std::thread::sleep(WINDOW);
    assert_eq!(
        s.mock
            .requests_to("POST", "/api/v1/subscriptions.read")
            .len(),
        1,
        "marked by itself after a mark unread"
    );
}

/// A network error's reason (`ErrorInfo.reason` for hosts, which may log
/// it) names no address: reqwest's "for url (…)" is cut. Seen to catch: the
/// reason taken from the error text as it is.
#[test]
fn a_network_reason_has_no_address() {
    let dirs = support::dirs("fields-reason");
    let rk = start(&dirs);
    // A port nothing listens on.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let err = probe(&rk, format!("http://127.0.0.1:{port}/sub/?token=s3cr3t"))
        .err()
        .expect("refused");
    match &err {
        FfiError::Network { reason } | FfiError::Internal { reason } => {
            assert!(
                !reason.contains("s3cr3t") && !reason.contains("://"),
                "{reason}"
            );
        }
        other => panic!("not a network error: {other:?}"),
    }
}

/// A history page whose answer breaks off (a `Network` error): the error
/// the call returns and the one the timeline shows name no address. Seen to
/// catch: the reason taken from reqwest's text as it is.
#[test]
fn a_failed_page_names_no_address() {
    if proxied() {
        return;
    }
    let s = setup("fields-page-error");
    let obs = RoomRec::new();
    let room = open(&s.account, MAIN, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    s.mock.route(
        "GET",
        "/api/v1/rooms.history",
        // The body ends before its announced length: reqwest's read error,
        // which quotes the request's address.
        Reply::raw(200, "application/json", "{\"messages\": [")
            .without_length()
            .header("content-length", "100000"),
    );
    let e = older(&room).unwrap_err();
    let reason = match &e {
        FfiError::Network { reason } | FfiError::Internal { reason } => reason.clone(),
        other => panic!("not a network or internal error: {other:?}"),
    };
    assert!(!reason.contains("://"), "{reason}");
    let shown = room.snapshot().history_error.expect("the error is shown");
    assert!(
        shown.reason.as_deref().is_some_and(|r| !r.contains("://")),
        "{shown:?}"
    );
}
