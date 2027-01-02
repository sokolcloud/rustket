//! The room actions of a room's handle (`Room.set_favorite`, `hide`,
//! `leave`) against the mock server of `support/mock_rc.rs`, with the rooms
//! of `support/rooms.rs` and the routes and captured refusals of
//! `support/details.rs`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use rustket_ffi::{Account, FfiError, Refusal, Room, RoomClosedReason, RoomNotificationsChanges};
use serde_json::{Value, json};
use support::account::*;
use support::details::*;
use support::find::{DM_JONAS, extra_rooms, listed, serve_rooms};
use support::mock_rc::{Gate, MockRc, Reply, UID};
use support::rooms::*;

/// Bounds a window in which something must not happen.
const QUIET_WINDOW: Duration = Duration::from_millis(300);

fn refused(refusal: Refusal) -> FfiError {
    FfiError::Refused { refusal }
}

fn ok() -> Reply {
    Reply::json(200, json!({"success": true}))
}

/// The permissions of the actions, granted to `user` (alice's role) unless
/// `except` names them.
fn permissions(mock: &MockRc, except: &[&str]) {
    let list: Vec<Value> = ["leave-c", "leave-p", "view-c-room", "view-d-room"]
        .into_iter()
        .map(|id| {
            let roles = if except.contains(&id) {
                json!(["admin"])
            } else {
                json!(["admin", "user"])
            };
            json!({"_id": id, "roles": roles, "_updatedAt": iso(T0)})
        })
        .collect();
    mock.route(
        "GET",
        "/api/v1/permissions.listAll",
        Reply::json(200, json!({"update": list, "remove": [], "success": true})),
    );
}

/// A signed-in account with the rooms of `support::rooms` and the hidden
/// direct message with jonas, the permissions but `except`, `prepare` run
/// before the login, and the routes of the actions.
fn setup_actions(
    name: &str,
    except: &'static [&'static str],
    prepare: impl FnOnce(&MockRc),
) -> (Setup, ActionRoutes) {
    let s = setup_with(name, move |mock| {
        permissions(mock, except);
        let (subs, all) = extra_rooms();
        serve_rooms(mock, subs, all);
        prepare(mock);
    });
    let routes = ActionRoutes::install(&s.mock);
    (s, routes)
}

/// Each streamed change is newer than the one before.
static STAMP: AtomicI64 = AtomicI64::new(1);

/// The session's stream brings the user's subscription to `rid`, changed by
/// `change`.
fn sub_changed(s: &Setup, rid: &str, change: impl FnOnce(&mut Value)) {
    let mut e = sub_event(rid);
    e["_updatedAt"] = json!({"$date": T0 + STAMP.fetch_add(1, Ordering::SeqCst)});
    change(&mut e);
    s.mock.stream(
        "stream-notify-user",
        &format!("{UID}/subscriptions-changed"),
        json!(["updated", e]),
    );
}

/// The session's stream says the user left `rid`.
fn sub_removed(s: &Setup, rid: &str) {
    s.mock.stream(
        "stream-notify-user",
        &format!("{UID}/subscriptions-changed"),
        json!(["removed", sub_event(rid)]),
    );
}

/// The favourite mark of `rid`'s row in the published room list.
fn favorite_of(account: &Arc<Account>, rid: &str) -> Option<bool> {
    account
        .room_list()
        .sections
        .iter()
        .flat_map(|s| &s.rooms)
        .find(|r| r.rid == rid)
        .map(|r| r.favorite)
}

fn is_listed(account: &Arc<Account>, rid: &str) -> bool {
    listed(&account.room_list(), rid)
}

/// What a caller reads when its call returns.
type Seen<T> = (Result<(), FfiError>, T);

/// The favourite mark of the room's row, and `details`' (`set_favorite`).
type Marks = (Option<bool>, Result<bool, FfiError>);

/// `set_favorite(on)`; its caller reads, once the call returned, the row's
/// mark and what `details` says.
fn favourite_seen(
    s: &Setup,
    room: &Arc<Room>,
    on: bool,
) -> impl Future<Output = Seen<Marks>> + Send + 'static {
    let (r, a) = (room.clone(), s.account.clone());
    let rid = room.rid();
    async move {
        let result = r.set_favorite(on).await;
        let row = favorite_of(&a, &rid);
        let details = r.details().await.map(|d| d.favorite);
        (result, (row, details))
    }
}

/// [`favourite_seen`] on a thread of its own.
fn favourite_in_thread(
    s: &Setup,
    room: &Arc<Room>,
    on: bool,
) -> std::thread::JoinHandle<Seen<Marks>> {
    let seen = favourite_seen(s, room, on);
    std::thread::spawn(move || call("set_favorite", seen))
}

/// `hide` or `leave`; its caller reads, once the call returned, whether the
/// room is listed and whether the handle still answers `details`.
fn away_seen(
    s: &Setup,
    room: &Arc<Room>,
    leave: bool,
) -> impl Future<Output = Seen<(bool, Result<(), FfiError>)>> + Send + 'static {
    let (r, a) = (room.clone(), s.account.clone());
    let rid = room.rid();
    async move {
        let result = if leave {
            r.leave().await
        } else {
            r.hide().await
        };
        let listed = is_listed(&a, &rid);
        let details = r.details().await.map(|_| ());
        (result, (listed, details))
    }
}

/// [`away_seen`] on a thread of its own.
fn away_in_thread(
    s: &Setup,
    room: &Arc<Room>,
    leave: bool,
) -> std::thread::JoinHandle<Seen<(bool, Result<(), FfiError>)>> {
    let seen = away_seen(s, room, leave);
    std::thread::spawn(move || call("hide or leave", seen))
}

fn suspend(s: &Setup) {
    let rk = s.rk.clone();
    call("suspend", async move { rk.suspend().await }).unwrap();
}

/// `set_favorite` answers once the room list's row and `details` show the
/// mark: after the stream's change when the server answered first; after
/// the server's answer when the change came first (one request either
/// way). Setting the mark the room has asks nothing.
#[test]
fn a_favourite_answers_after_its_change() {
    let (s, routes) = setup_actions("ra-favourite", &[], |_| {});
    let room = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    assert_eq!(favorite_of(&s.account, MAIN), Some(false));

    // The server's answer first.
    let gate = Gate::new();
    routes.favorite.push(ok().held(&gate));
    let pending = favourite_in_thread(&s, &room, true);
    s.mock.wait_request(|r| r.is("POST", FAVORITE_PATH));
    gate.open();
    std::thread::sleep(QUIET_WINDOW);
    assert!(!pending.is_finished());
    sub_changed(&s, MAIN, |e| e["f"] = json!(true));
    assert_eq!(join_within(pending), (Ok(()), (Some(true), Ok(true))));
    let asked = s.mock.requests_to("POST", FAVORITE_PATH);
    assert_eq!(asked[0].json(), json!({"roomId": MAIN, "favorite": true}));

    // The change first: the call still waits for the server's answer.
    let gate = Gate::new();
    routes.favorite.push(ok().held(&gate));
    let pending = favourite_in_thread(&s, &room, false);
    wait_until("the second request", || posted(&s.mock, FAVORITE_PATH) == 2);
    sub_changed(&s, MAIN, |e| e["f"] = json!(false));
    wait_until("the change listed", || {
        favorite_of(&s.account, MAIN) == Some(false)
    });
    std::thread::sleep(QUIET_WINDOW);
    assert!(!pending.is_finished());
    gate.open();
    assert_eq!(join_within(pending), (Ok(()), (Some(false), Ok(false))));

    // The mark the room has: nothing asked.
    assert_eq!(set_favorite(&room, false), Ok(()));
    assert_eq!(posted(&s.mock, FAVORITE_PATH), 2);
}

/// `hide` answers once the room is out of the room list, its handle still
/// open (its timeline goes on); `leave` once the room is out of the list and
/// its handles ended with `Gone`. Each after the stream's change that
/// follows the server's answer.
#[test]
fn hide_and_leave_answer_once_the_room_left_the_list() {
    let (s, routes) = setup_actions("ra-hide-leave", &[], |_| {});
    let obs = RoomRec::new();
    let room = open(&s.account, QUIET, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    assert!(is_listed(&s.account, QUIET));
    let gate = Gate::new();
    routes.hide.push(ok().held(&gate));
    let pending = away_in_thread(&s, &room, false);
    s.mock.wait_request(|r| r.is("POST", HIDE_PATH));
    gate.open();
    std::thread::sleep(QUIET_WINDOW);
    assert!(!pending.is_finished());
    sub_changed(&s, QUIET, |e| e["open"] = json!(false));
    assert_eq!(join_within(pending), (Ok(()), (false, Ok(()))));
    assert_eq!(
        s.mock.requests_to("POST", HIDE_PATH)[0].json(),
        json!({"roomId": QUIET})
    );
    // The handle of the hidden room goes on.
    push_message(
        &s.mock,
        live_message(QUIET, "q-after-hide", T0 + 500_000, "still here"),
    );
    obs.wait_timeline("the new message", |t| row(t, "q-after-hide").is_some());
    assert!(obs.closed().is_empty());
    // A hidden room: nothing asked.
    assert_eq!(hide(&room), Ok(()));
    assert_eq!(posted(&s.mock, HIDE_PATH), 1);

    let obs = RoomRec::new();
    let room = open(&s.account, OTHER, &obs).unwrap();
    let other = RoomRec::new();
    let _second = open(&s.account, OTHER, &other).unwrap();
    let gate = Gate::new();
    routes.leave.push(ok().held(&gate));
    let pending = away_in_thread(&s, &room, true);
    s.mock.wait_request(|r| r.is("POST", LEAVE_PATH));
    gate.open();
    std::thread::sleep(QUIET_WINDOW);
    assert!(!pending.is_finished());
    sub_removed(&s, OTHER);
    assert_eq!(
        join_within(pending),
        (Ok(()), (false, Err(FfiError::UnknownRoom)))
    );
    for o in [&obs, &other] {
        wait_until("the handle ended", || {
            o.closed() == vec![RoomClosedReason::Gone]
        });
    }
}

/// A change that does not arrive within the wait after the server's answer
/// is applied by the account itself, and the call answers with the state
/// that shows it.
#[test]
fn a_change_that_does_not_arrive_is_applied() {
    let logs = logs();
    let (s, _routes) = setup_actions("ra-applied", &[], |_| {});
    s.account
        .set_room_action_wait_for_tests(Duration::from_millis(300));
    let main = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    let pending = favourite_in_thread(&s, &main, true);
    assert_eq!(join_within(pending), (Ok(()), (Some(true), Ok(true))));
    wait_log(
        &logs,
        &s.account.server_id(),
        "a room action's change did not arrive in time",
    );
    let quiet = open(&s.account, QUIET, &RoomRec::new()).unwrap();
    assert_eq!(
        join_within(away_in_thread(&s, &quiet, false)),
        (Ok(()), (false, Ok(())))
    );
    let obs = RoomRec::new();
    let other = open(&s.account, OTHER, &obs).unwrap();
    assert_eq!(
        join_within(away_in_thread(&s, &other, true)),
        (Ok(()), (false, Err(FfiError::UnknownRoom)))
    );
    wait_until("the handle ended", || {
        obs.closed() == vec![RoomClosedReason::Gone]
    });
}

/// Refused without a request where the rule does not offer the action; the
/// server's refusals by their code, never its text; answers that say the
/// action holds already are no failure.
#[test]
fn room_action_refusals() {
    let (s, routes) = setup_actions("ra-refusals", &["leave-c"], |_| {});
    s.account
        .set_room_action_wait_for_tests(Duration::from_millis(300));
    let main = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    assert!(!details(&main).unwrap().actions.leave);
    assert_eq!(leave(&main), Err(refused(Refusal::NotAllowed)));
    let dm = open(&s.account, DM_JONAS, &RoomRec::new()).unwrap();
    assert_eq!(leave(&dm), Err(refused(Refusal::NotAllowed)));
    assert_eq!(posted(&s.mock, LEAVE_PATH), 0);

    // The server's refusals.
    let group = open(&s.account, ENC, &RoomRec::new()).unwrap();
    routes.leave.push(refusal("leave_last_owner.json"));
    let e = leave(&group).unwrap_err();
    assert_eq!(e, refused(Refusal::LastOwner));
    assert!(!format!("{e} {e:?}").contains("new owner"));
    assert!(is_listed(&s.account, ENC));
    routes.favorite.push(refusal("favorite_not_member.json"));
    assert_eq!(set_favorite(&main, true), Err(refused(Refusal::NotAllowed)));
    routes.hide.push(Reply::json(
        401,
        json!({"success": false, "error": "unauthorized"}),
    ));
    assert_eq!(hide(&main), Err(refused(Refusal::NotAllowed)));
    routes.favorite.push(Reply::rate_limited(1500));
    let e = set_favorite(&main, true).unwrap_err();
    assert!(
        matches!(
            e,
            FfiError::RateLimited {
                retry_after_ms: Some(_)
            }
        ),
        "{e:?}"
    );
    routes.hide.push(Reply::json(
        500,
        json!({"success": false, "error": "secret"}),
    ));
    let e = hide(&main).unwrap_err();
    assert!(matches!(e, FfiError::Server { .. }), "{e:?}");
    assert!(!e.to_string().contains("secret"));
    assert_eq!(favorite_of(&s.account, MAIN), Some(false));
    assert!(is_listed(&s.account, MAIN));

    // Hidden before, or not in the room on the server: done.
    routes.hide.push(refusal("hide_already.json"));
    assert_eq!(hide(&main), Ok(()));
    assert!(!is_listed(&s.account, MAIN));
    routes.leave.push(refusal("leave_not_member.json"));
    assert_eq!(leave(&group), Ok(()));
    assert!(!is_listed(&s.account, ENC));

    // A detached handle.
    let quiet = open(&s.account, QUIET, &RoomRec::new()).unwrap();
    quiet.detach();
    assert_eq!(set_favorite(&quiet, true), Err(FfiError::UnknownRoom));
    assert_eq!(hide(&quiet), Err(FfiError::UnknownRoom));
}

/// With favourites turned off on the server (`Favorite_Rooms`), the
/// favourite is not offered and refused without a request.
#[test]
fn favourites_turned_off() {
    let (s, _routes) = setup_actions("ra-no-favourites", &[], |mock| {
        mock.set_setting("Favorite_Rooms", json!(false));
    });
    let main = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    assert!(!details(&main).unwrap().actions.favorite);
    assert_eq!(set_favorite(&main, true), Err(refused(Refusal::NotAllowed)));
    assert_eq!(posted(&s.mock, FAVORITE_PATH), 0);
}

/// Two calls on one room at once: the same action is answered with the one
/// running (one request); another waits and runs after it.
#[test]
fn two_actions_of_a_room_never_race() {
    let (s, routes) = setup_actions("ra-two", &[], |_| {});
    let room = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    let gate = Gate::new();
    routes.favorite.push(ok().held(&gate));
    let first = favourite_in_thread(&s, &room, true);
    s.mock.wait_request(|r| r.is("POST", FAVORITE_PATH));
    // The second favourite is asked before the hide (polled in order).
    let (second, hiding) = (favourite_seen(&s, &room, true), away_seen(&s, &room, false));
    let both = std::thread::spawn(move || {
        call("a favourite and a hide", async move {
            tokio::join!(biased; second, hiding)
        })
    });
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(posted(&s.mock, HIDE_PATH), 0);
    assert!(!first.is_finished() && !both.is_finished());
    gate.open();
    sub_changed(&s, MAIN, |e| e["f"] = json!(true));
    assert_eq!(join_within(first), (Ok(()), (Some(true), Ok(true))));
    s.mock.wait_request(|r| r.is("POST", HIDE_PATH));
    sub_changed(&s, MAIN, |e| {
        e["f"] = json!(true);
        e["open"] = json!(false);
    });
    let (second, hiding) = join_within(both);
    assert_eq!(second, (Ok(()), (Some(true), Ok(true))));
    assert_eq!(hiding, (Ok(()), (false, Ok(()))));
    assert_eq!(posted(&s.mock, FAVORITE_PATH), 1);
    assert_eq!(posted(&s.mock, HIDE_PATH), 1);
}

/// A caller that stops waiting (Kotlin) does not stop the action: it ends,
/// the state shows it, and the room's next action runs.
#[test]
fn a_dropped_caller_does_not_stop_the_action() {
    let (s, routes) = setup_actions("ra-dropped", &[], |_| {});
    let room = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    let gate = Gate::new();
    routes.favorite.push(ok().held(&gate));
    let r = room.clone();
    poll_once_and_drop(async move {
        let _ = r.set_favorite(true).await;
    });
    s.mock.wait_request(|r| r.is("POST", FAVORITE_PATH));
    gate.open();
    sub_changed(&s, MAIN, |e| e["f"] = json!(true));
    wait_until("the favourite listed", || {
        favorite_of(&s.account, MAIN) == Some(true)
    });
    s.account
        .set_room_action_wait_for_tests(Duration::from_millis(300));
    assert_eq!(
        join_within(away_in_thread(&s, &room, false)),
        (Ok(()), (false, Ok(())))
    );
    assert_eq!(posted(&s.mock, FAVORITE_PATH), 1);
}

/// A suspension applies what the server confirmed at once (no session
/// brings the change), whether it answers meanwhile or answered before; a
/// sign-out answers `NotSignedIn` at once, the request running or the call
/// waiting for its change.
#[test]
fn a_suspension_or_a_sign_out_meanwhile() {
    let (s, routes) = setup_actions("ra-suspend", &[], |_| {});
    s.account
        .set_room_action_wait_for_tests(Duration::from_secs(60));
    let main = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    let gate = Gate::new();
    routes.favorite.push(ok().held(&gate));
    let pending = favourite_in_thread(&s, &main, true);
    s.mock.wait_request(|r| r.is("POST", FAVORITE_PATH));
    suspend(&s);
    gate.open();
    assert_eq!(join_within(pending), (Ok(()), (Some(true), Ok(true))));
    s.rk.resume();

    let quiet = open(&s.account, QUIET, &RoomRec::new()).unwrap();
    let pending = away_in_thread(&s, &quiet, false);
    s.mock.wait_request(|r| r.is("POST", HIDE_PATH));
    std::thread::sleep(QUIET_WINDOW);
    assert!(!pending.is_finished());
    suspend(&s);
    assert_eq!(join_within(pending), (Ok(()), (false, Ok(()))));
    s.rk.resume();

    // Signed out: the call waiting for its change and the one whose
    // request runs.
    let ro = open(&s.account, RO, &RoomRec::new()).unwrap();
    let r = ro.clone();
    let waiting = std::thread::spawn(move || set_favorite(&r, true));
    s.mock
        .wait_request(|r| r.is("POST", FAVORITE_PATH) && r.json()["roomId"] == RO);
    let other = open(&s.account, OTHER, &RoomRec::new()).unwrap();
    let gate = Gate::new();
    routes.leave.push(ok().held(&gate));
    let o = other.clone();
    let leaving = std::thread::spawn(move || leave(&o));
    s.mock.wait_request(|r| r.is("POST", LEAVE_PATH));
    let a = s.account.clone();
    call("logout", async move { a.logout(false).await }).unwrap();
    assert_eq!(join_within(waiting), Err(FfiError::NotSignedIn));
    assert_eq!(join_within(leaving), Err(FfiError::NotSignedIn));
    gate.open();
}

/// On a thread's handle the actions act on the thread's room.
#[test]
fn a_thread_handle_acts_on_its_room() {
    let (s, _routes) = setup_actions("ra-thread", &[], |_| {});
    let threads = ThreadRoutes::install(&s.mock, &s.rooms);
    let obs = RoomRec::new();
    let _room = open(&s.account, THREADS, &obs).unwrap();
    obs.wait_timeline("the room's first page", first_page);
    let th = open_thread(&s.account, THREADS, &mid(THREADS, 0), &RoomRec::new()).unwrap();
    let pending = favourite_in_thread(&s, &th, true);
    let asked = s.mock.wait_request(|r| r.is("POST", FAVORITE_PATH));
    assert_eq!(asked.json(), json!({"roomId": THREADS, "favorite": true}));
    sub_changed(&s, THREADS, |e| e["f"] = json!(true));
    assert_eq!(join_within(pending), (Ok(()), (Some(true), Ok(true))));
    drop(threads);
}

/// Calls keep their order: favourite on (its request running), off, on
/// again. The third does not join the first past the second: three
/// requests, each call answered for its own turn, the room ends favourited.
#[test]
fn calls_keep_their_order() {
    let (s, routes) = setup_actions("ra-order", &[], |_| {});
    let room = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    let gate = Gate::new();
    routes.favorite.push(ok().held(&gate));
    let first = favourite_in_thread(&s, &room, true);
    s.mock.wait_request(|r| r.is("POST", FAVORITE_PATH));
    // Off, then on again (polled in order).
    let (second, third) = (
        favourite_seen(&s, &room, false),
        favourite_seen(&s, &room, true),
    );
    let later = std::thread::spawn(move || {
        call("off and on again", async move {
            tokio::join!(biased; second, third)
        })
    });
    std::thread::sleep(QUIET_WINDOW);
    gate.open();
    // The stream brings each request's change after its answer.
    for n in 1..=3 {
        wait_until("the request", || posted(&s.mock, FAVORITE_PATH) >= n);
        let on = s.mock.requests_to("POST", FAVORITE_PATH)[n - 1].json()["favorite"]
            .as_bool()
            .unwrap();
        sub_changed(&s, MAIN, |e| e["f"] = json!(on));
    }
    assert_eq!(join_within(first).0, Ok(()));
    let (second, third) = join_within(later);
    assert_eq!(second.0, Ok(()));
    assert_eq!(third, (Ok(()), (Some(true), Ok(true))));
    let asked: Vec<Value> = s
        .mock
        .requests_to("POST", FAVORITE_PATH)
        .iter()
        .map(|r| r.json()["favorite"].clone())
        .collect();
    assert_eq!(asked, [json!(true), json!(false), json!(true)]);
}

/// At the bound the account applies what the server confirmed only to the
/// copy the request started from: when the stream brought a newer copy
/// meanwhile (another client set the mark again after this call's change,
/// which was lost), that copy stays and the call answers `Ok`.
#[test]
fn a_newer_copy_stands_at_the_bound() {
    let (s, routes) = setup_actions("ra-newer-copy", &[], |_| {});
    s.account
        .set_room_action_wait_for_tests(Duration::from_millis(300));
    let room = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    sub_changed(&s, MAIN, |e| e["f"] = json!(true));
    wait_until("the mark", || favorite_of(&s.account, MAIN) == Some(true));
    let gate = Gate::new();
    routes.favorite.push(ok().held(&gate));
    let pending = favourite_in_thread(&s, &room, false);
    s.mock.wait_request(|r| r.is("POST", FAVORITE_PATH));
    // The newer copy (renamed too, to be seen) is in before the answer.
    sub_changed(&s, MAIN, |e| {
        e["f"] = json!(true);
        e["name"] = json!("renamed");
    });
    wait_until("the newer copy", || {
        details(&room).is_ok_and(|d| d.name == "renamed")
    });
    gate.open();
    assert_eq!(join_within(pending), (Ok(()), (Some(true), Ok(true))));
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(favorite_of(&s.account, MAIN), Some(true));
}

/// The server's "already hidden" and "not in the room" change nothing on
/// the server, so no change will come: the account applies them at once,
/// without waiting for the bound.
#[test]
fn already_so_answers_at_once() {
    let (s, routes) = setup_actions("ra-already", &[], |_| {});
    s.account
        .set_room_action_wait_for_tests(Duration::from_secs(60));
    let main = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    routes.hide.push(refusal("hide_already.json"));
    assert_eq!(
        join_within(away_in_thread(&s, &main, false)),
        (Ok(()), (false, Ok(())))
    );
    let obs = RoomRec::new();
    let group = open(&s.account, ENC, &obs).unwrap();
    routes.leave.push(refusal("leave_not_member.json"));
    assert_eq!(
        join_within(away_in_thread(&s, &group, true)),
        (Ok(()), (false, Err(FfiError::UnknownRoom)))
    );
    wait_until("the handle ended", || {
        obs.closed() == vec![RoomClosedReason::Gone]
    });
}

/// Calls queued behind a `leave` whose room is gone at their turn answer
/// `UnknownRoom` and ask nothing; a favourite whose room the user left while
/// its request ran answers `UnknownRoom` too.
#[test]
fn a_room_gone_meanwhile_is_unknown() {
    let (s, routes) = setup_actions("ra-gone", &[], |_| {});
    let room = open(&s.account, OTHER, &RoomRec::new()).unwrap();
    let gate = Gate::new();
    routes.leave.push(ok().held(&gate));
    let r = room.clone();
    let leaving = std::thread::spawn(move || leave(&r));
    s.mock.wait_request(|r| r.is("POST", LEAVE_PATH));
    let r = room.clone();
    let favourite = std::thread::spawn(move || set_favorite(&r, true));
    let r = room.clone();
    let hiding = std::thread::spawn(move || hide(&r));
    std::thread::sleep(QUIET_WINDOW);
    gate.open();
    sub_removed(&s, OTHER);
    assert_eq!(join_within(leaving), Ok(()));
    assert_eq!(join_within(favourite), Err(FfiError::UnknownRoom));
    assert_eq!(join_within(hiding), Err(FfiError::UnknownRoom));
    assert_eq!(posted(&s.mock, FAVORITE_PATH), 0);
    assert_eq!(posted(&s.mock, HIDE_PATH), 0);

    let room = open(&s.account, QUIET, &RoomRec::new()).unwrap();
    let gate = Gate::new();
    routes.favorite.push(ok().held(&gate));
    let r = room.clone();
    let favourite = std::thread::spawn(move || set_favorite(&r, true));
    s.mock.wait_request(|r| r.is("POST", FAVORITE_PATH));
    sub_removed(&s, QUIET);
    wait_until("the room left", || !is_listed(&s.account, QUIET));
    gate.open();
    assert_eq!(join_within(favourite), Err(FfiError::UnknownRoom));
}

/// The calls of the account for a room that is not open: what the room's
/// own calls do, in the same queue, with no request but the action's.
#[test]
fn the_room_list_acts_without_opening_a_room() {
    let (s, routes) = setup_actions("ra-by-id", &[], |_| {});
    let a = s.account.clone();
    let details_of = |rid: &str| {
        let (a, rid) = (a.clone(), rid.to_owned());
        call("room_details", async move { a.room_details(rid).await })
    };
    let before = s.mock.requests().len();

    // What the room's own handle says, asked of nobody.
    let of_list = details_of(MAIN).unwrap();
    assert!(!of_list.favorite && of_list.actions.favorite && of_list.actions.leave);
    assert!(!details_of(DM_JONAS).unwrap().actions.leave);
    let notifications = of_list.notifications.as_ref().unwrap();
    assert!(notifications.on);

    // Answered once the row shows it; a second room waits for nothing.
    let gate = Gate::new();
    routes.favorite.push(ok().held(&gate));
    let pending = {
        let a = a.clone();
        std::thread::spawn(move || {
            call("set_room_favorite", async move {
                let done = a.set_room_favorite(MAIN.into(), true).await;
                let row = favorite_of(&a, MAIN);
                (
                    done,
                    row,
                    a.room_details(MAIN.into()).await.unwrap().favorite,
                )
            })
        })
    };
    s.mock.wait_request(|r| r.is("POST", FAVORITE_PATH));
    routes.hide.push(ok());
    let hidden = {
        let a = a.clone();
        std::thread::spawn(move || {
            call("hide_room", async move {
                (a.hide_room(QUIET.into()).await, is_listed(&a, QUIET))
            })
        })
    };
    s.mock.wait_request(|r| r.is("POST", HIDE_PATH));
    sub_changed(&s, QUIET, |e| e["open"] = json!(false));
    assert_eq!(join_within(hidden), (Ok(()), false));
    assert!(!pending.is_finished());
    gate.open();
    sub_changed(&s, MAIN, |e| e["f"] = json!(true));
    assert_eq!(join_within(pending), (Ok(()), Some(true), true));
    let asked = &s.mock.requests()[before..];
    let paths: Vec<_> = asked.iter().map(|r| r.path.as_str()).collect();
    assert_eq!(paths, [FAVORITE_PATH, HIDE_PATH]);

    // With an open handle: one queue, and a leave ends the handle.
    let obs = RoomRec::new();
    let room = open(&a, OTHER, &obs).unwrap();
    assert_eq!(details(&room), details_of(OTHER));
    let gate = Gate::new();
    routes.favorite.push(ok().held(&gate));
    let first = favourite_in_thread(&s, &room, true);
    wait_until("the request", || posted(&s.mock, FAVORITE_PATH) == 2);
    routes.leave.push(ok());
    let left = {
        let a = a.clone();
        std::thread::spawn(move || {
            call("leave_room", async move {
                (a.leave_room(OTHER.into()).await, is_listed(&a, OTHER))
            })
        })
    };
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(posted(&s.mock, LEAVE_PATH), 0);
    gate.open();
    sub_changed(&s, OTHER, |e| e["f"] = json!(true));
    assert_eq!(join_within(first).0, Ok(()));
    s.mock.wait_request(|r| r.is("POST", LEAVE_PATH));
    sub_removed(&s, OTHER);
    assert_eq!(join_within(left), (Ok(()), false));
    wait_until("the handle ended", || {
        obs.closed() == vec![RoomClosedReason::Gone]
    });
    assert_eq!(details_of(OTHER), Err(FfiError::UnknownRoom));
}

/// The refusals of these calls, each with nothing asked.
#[test]
fn a_room_that_is_not_there_is_refused_by_its_id() {
    let (s, _routes) = setup_actions("ra-by-id-refused", &["leave-c"], |_| {});
    let a = s.account.clone();
    let muted = RoomNotificationsChanges {
        on: Some(false),
        ..RoomNotificationsChanges::default()
    };
    let all = |rid: &str| {
        let (a, rid, muted) = (a.clone(), rid.to_owned(), muted);
        call("by id", async move {
            [
                a.room_details(rid.clone()).await.map(|_| ()),
                a.set_room_favorite(rid.clone(), true).await,
                a.hide_room(rid.clone()).await,
                a.leave_room(rid.clone()).await,
                a.save_room_notifications(rid, muted).await,
            ]
        })
    };
    let before = s.mock.requests().len();
    for rid in [String::new(), "r".repeat(256)] {
        for answer in all(&rid) {
            assert!(
                matches!(answer, Err(FfiError::InvalidArgument { .. })),
                "{answer:?}"
            );
        }
    }
    assert_eq!(
        all("no-such-room"),
        [(); 5].map(|()| Err(FfiError::UnknownRoom))
    );
    let rid = MAIN.to_owned();
    let b = a.clone();
    assert_eq!(
        call("leave_room", async move { b.leave_room(rid).await }),
        Err(refused(Refusal::NotAllowed))
    );
    assert_eq!(s.mock.requests().len(), before);

    let b = a.clone();
    call("logout", async move { b.logout(false).await }).unwrap();
    let before = s.mock.requests().len();
    assert_eq!(all(MAIN), [(); 5].map(|()| Err(FfiError::NotSignedIn)));
    assert_eq!(s.mock.requests().len(), before);
}
