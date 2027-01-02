//! A room's notification settings (`RoomDetails.notifications`,
//! `Room.save_notifications`) against the mock server of
//! `support/mock_rc.rs`, with the rooms of `support/rooms.rs`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use rustket_ffi::{
    FfiError, PhoneAlert, Refusal, Room, RoomNotifications, RoomNotificationsChanges,
};
use serde_json::{Value, json};
use support::account::*;
use support::details::details;
use support::find::Scripted;
use support::mock_rc::{Gate, Reply, UID, fixture};
use support::rooms::*;

const PATH: &str = "/api/v1/rooms.saveNotification";

/// Bounds a window in which something must not happen.
const QUIET_WINDOW: Duration = Duration::from_millis(300);

type Changes = RoomNotificationsChanges;

fn ok() -> Reply {
    Reply::json(200, json!({"success": true}))
}

fn refusal(code: &str) -> Reply {
    Reply::json(
        400,
        json!({"success": false, "error": format!("secret words [{code}]"), "errorType": code}),
    )
}

/// A signed-in account whose preference for phones is "mentions", and the
/// route of the saves.
fn setup_notify(name: &str) -> (Setup, Arc<Scripted>) {
    let s = setup_with(name, |mock| {
        let mut me: Value = serde_json::from_str(&fixture("me.json")).unwrap();
        me["settings"]["preferences"]["pushNotifications"] = json!("mentions");
        mock.route("GET", "/api/v1/me", Reply::json(200, me));
    });
    let route = Scripted::install(&s.mock, "POST", PATH, ok());
    (s, route)
}

/// The session's stream brings a newer copy of the user's subscription to
/// `rid`, changed by `change`.
fn sub_changed(s: &Setup, rid: &str, change: impl FnOnce(&mut Value)) {
    static STAMP: AtomicI64 = AtomicI64::new(1);
    let mut e = sub_event(rid);
    e["_updatedAt"] = json!({"$date": T0 + STAMP.fetch_add(1, Ordering::SeqCst)});
    change(&mut e);
    s.mock.stream(
        "stream-notify-user",
        &format!("{UID}/subscriptions-changed"),
        json!(["updated", e]),
    );
}

fn sub_removed(s: &Setup, rid: &str) {
    s.mock.stream(
        "stream-notify-user",
        &format!("{UID}/subscriptions-changed"),
        json!(["removed", sub_event(rid)]),
    );
}

fn shown(room: &Arc<Room>) -> RoomNotifications {
    details(room).unwrap().notifications.expect("offered")
}

fn muted(s: &Setup, rid: &str) -> Option<bool> {
    let list = s.account.room_list();
    let mut rows = list.sections.iter().flat_map(|s| &s.rooms);
    rows.find(|r| r.rid == rid).map(|r| r.muted)
}

fn save(room: &Arc<Room>, changes: Changes) -> Result<(), FfiError> {
    let r = room.clone();
    call("save_notifications", async move {
        r.save_notifications(changes).await
    })
}

/// `save` on a thread of its own, and what the caller reads once it returned.
fn save_in_thread(
    room: &Arc<Room>,
    changes: Changes,
) -> std::thread::JoinHandle<(Result<(), FfiError>, Option<RoomNotifications>)> {
    let r = room.clone();
    std::thread::spawn(move || {
        call("save_notifications", async move {
            let result = r.save_notifications(changes).await;
            (result, r.details().await.ok().and_then(|d| d.notifications))
        })
    })
}

fn on(on: bool) -> Changes {
    Changes {
        on: Some(on),
        ..Changes::default()
    }
}

/// The `notifications` object of every save asked.
fn sent(s: &Setup) -> Vec<Value> {
    s.mock
        .requests_to("POST", PATH)
        .iter()
        .map(|r| r.json()["notifications"].clone())
        .collect()
}

fn not_allowed() -> FfiError {
    FfiError::Refused {
        refusal: Refusal::NotAllowed,
    }
}

/// A room without settings of its own shows the defaults, with what the
/// default for phones is; the header's digest follows a change made
/// elsewhere, and a value of the server that is not known is none of ours.
#[test]
fn what_the_room_holds_is_shown() {
    let (s, _route) = setup_notify("notify-shown");
    let obs = RoomRec::new();
    let room = open(&s.account, MAIN, &obs).unwrap();
    let plain = RoomNotifications {
        on: true,
        phones: Some(PhoneAlert::Default),
        phones_default: Some(PhoneAlert::Mentions),
        mute_group_mentions: false,
        show_counter: true,
        show_mentions: true,
    };
    assert_eq!(shown(&room), plain);
    let digest = room.snapshot().header.details_digest;
    sub_changed(&s, MAIN, |e| {
        e["disableNotifications"] = json!(true);
        e["mobilePushNotifications"] = json!("nothing");
        e["mobilePrefOrigin"] = json!("subscription");
        e["muteGroupMentions"] = json!(true);
        e["hideUnreadStatus"] = json!(true);
        e["hideMentionStatus"] = json!(true);
    });
    wait_until("another digest", || {
        room.snapshot().header.details_digest != digest
    });
    assert_eq!(
        shown(&room),
        RoomNotifications {
            on: false,
            phones: Some(PhoneAlert::Nothing),
            phones_default: Some(PhoneAlert::Mentions),
            mute_group_mentions: true,
            show_counter: false,
            show_mentions: false,
        }
    );
    assert_eq!(muted(&s, MAIN), Some(true));
    sub_changed(&s, MAIN, |e| {
        e["mobilePushNotifications"] = json!("loud");
        e["mobilePrefOrigin"] = json!("subscription");
    });
    wait_until("the unknown value", || shown(&room).phones.is_none());
}

/// Only the fields that differ go out: never those for computers and
/// e-mail, nothing for what the room has already. The call answers after the
/// server's answer and the copy that shows the change.
#[test]
fn only_what_changed_is_sent() {
    let (s, route) = setup_notify("notify-fields");
    let room = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    assert_eq!(save(&room, Changes::default()), Ok(()));
    let as_it_is = Changes {
        on: Some(true),
        phones: Some(PhoneAlert::Default),
        mute_group_mentions: Some(false),
        show_counter: Some(true),
        show_mentions: Some(true),
    };
    assert_eq!(save(&room, as_it_is), Ok(()));
    assert!(sent(&s).is_empty());

    let gate = Gate::new();
    route.push(ok().held(&gate));
    let pending = save_in_thread(
        &room,
        Changes {
            on: Some(false),
            ..as_it_is
        },
    );
    s.mock.wait_request(|r| r.is("POST", PATH));
    gate.open();
    std::thread::sleep(QUIET_WINDOW);
    assert!(!pending.is_finished(), "the change is not shown yet");
    sub_changed(&s, MAIN, |e| e["disableNotifications"] = json!(true));
    let (result, after) = join_within(pending);
    assert_eq!(result, Ok(()));
    assert!(!after.unwrap().on);
    assert_eq!(muted(&s, MAIN), Some(true));

    // The change does not come: applied after the wait.
    s.account
        .set_room_action_wait_for_tests(Duration::from_millis(100));
    let rest = Changes {
        on: None,
        phones: Some(PhoneAlert::Nothing),
        mute_group_mentions: Some(true),
        show_counter: Some(false),
        show_mentions: Some(false),
    };
    let (result, after) = join_within(save_in_thread(&room, rest));
    assert_eq!(result, Ok(()));
    let after = after.unwrap();
    assert_eq!(after.phones, Some(PhoneAlert::Nothing));
    assert!(after.mute_group_mentions && !after.show_counter && !after.show_mentions);
    assert!(!after.on, "kept");
    let default = Changes {
        phones: Some(PhoneAlert::Default),
        ..Changes::default()
    };
    assert_eq!(save(&room, default), Ok(()));
    assert_eq!(shown(&room).phones, Some(PhoneAlert::Default));
    assert_eq!(
        sent(&s),
        [
            json!({"disableNotifications": "1"}),
            json!({
                "mobilePushNotifications": "nothing", "muteGroupMentions": "1",
                "hideUnreadStatus": "1", "hideMentionStatus": "1"
            }),
            json!({"mobilePushNotifications": "default"}),
        ]
    );
    assert_eq!(s.mock.requests_to("POST", PATH)[0].json()["roomId"], MAIN);
}

/// A refusal by its code, an answer that broke off, a server that failed:
/// the room keeps what it had, each asked once, no text of the server.
#[test]
fn a_failed_save_changes_nothing() {
    let (s, route) = setup_notify("notify-failed");
    let room = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    let before = shown(&room);
    for (reply, want) in [
        (refusal("error-invalid-subscription"), not_allowed()),
        (
            refusal("error-invalid-settings"),
            FfiError::Refused {
                refusal: Refusal::Other,
            },
        ),
    ] {
        route.push(reply);
        let got = save(&room, on(false)).unwrap_err();
        assert_eq!(got, want);
        assert!(!format!("{got} {got:?}").contains("secret"));
    }
    route.push(
        Reply::raw(200, "application/json", "{\"success\"")
            .without_length()
            .header("content-length", "100"),
    );
    let e = save(&room, on(false)).unwrap_err();
    assert!(matches!(e, FfiError::Network { .. }), "{e:?}");
    route.push(Reply::json(500, json!({"error": "secret"})));
    let e = save(&room, on(false)).unwrap_err();
    assert!(matches!(e, FfiError::Server { .. }), "{e:?}");
    assert!(!e.to_string().contains("secret"));
    assert_eq!(sent(&s).len(), 4);
    assert_eq!(shown(&room), before);
    assert_eq!(muted(&s, MAIN), Some(false));
}

/// Another client changes the room while a save runs: at the bound the
/// newer copy stands, and the call answers `Ok`.
#[test]
fn a_change_from_elsewhere_stands() {
    let (s, route) = setup_notify("notify-elsewhere");
    s.account
        .set_room_action_wait_for_tests(Duration::from_millis(300));
    let room = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    let gate = Gate::new();
    route.push(ok().held(&gate));
    let pending = save_in_thread(&room, on(false));
    s.mock.wait_request(|r| r.is("POST", PATH));
    sub_changed(&s, MAIN, |e| e["muteGroupMentions"] = json!(true));
    wait_until("the newer copy", || shown(&room).mute_group_mentions);
    gate.open();
    let (result, after) = join_within(pending);
    assert_eq!(result, Ok(()));
    let after = after.unwrap();
    assert!(after.on && after.mute_group_mentions);
}

/// Changes made while one runs go out after it, in their order, each
/// compared with what the room holds at its turn.
#[test]
fn changes_keep_their_order() {
    let (s, route) = setup_notify("notify-order");
    s.account
        .set_room_action_wait_for_tests(Duration::from_millis(100));
    let room = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    let gate = Gate::new();
    route.push(ok().held(&gate));
    let r = room.clone();
    let all = std::thread::spawn(move || {
        call("three saves", async move {
            tokio::join!(biased;
                r.save_notifications(on(false)),
                r.save_notifications(on(true)),
                r.save_notifications(on(true)),
            )
        })
    });
    s.mock.wait_request(|r| r.is("POST", PATH));
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(sent(&s).len(), 1);
    gate.open();
    assert_eq!(join_within(all), (Ok(()), Ok(()), Ok(())));
    assert_eq!(
        sent(&s),
        [
            json!({"disableNotifications": "1"}),
            json!({"disableNotifications": "0"})
        ]
    );
    assert!(shown(&room).on);
}

/// The user leaves the room while the save runs: `UnknownRoom`, for the
/// call behind it too.
#[test]
fn a_room_left_meanwhile_is_unknown() {
    let (s, route) = setup_notify("notify-left");
    let room = open(&s.account, OTHER, &RoomRec::new()).unwrap();
    let gate = Gate::new();
    route.push(ok().held(&gate));
    let first = save_in_thread(&room, on(false));
    s.mock.wait_request(|r| r.is("POST", PATH));
    let behind = save_in_thread(&room, on(true));
    std::thread::sleep(QUIET_WINDOW);
    sub_removed(&s, OTHER);
    wait_until("the room left", || muted(&s, OTHER).is_none());
    gate.open();
    assert_eq!(join_within(first), (Err(FfiError::UnknownRoom), None));
    assert_eq!(join_within(behind), (Err(FfiError::UnknownRoom), None));
    assert_eq!(sent(&s).len(), 1);
}

/// A suspension: the save that runs answers with what the server confirmed
/// applied; the one behind it, and one made while suspended, is
/// `NotConnected` with nothing asked. The settings are still shown.
#[test]
fn a_suspension_meanwhile() {
    let (s, route) = setup_notify("notify-suspend");
    s.account
        .set_room_action_wait_for_tests(Duration::from_secs(60));
    let room = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    let gate = Gate::new();
    route.push(ok().held(&gate));
    let first = save_in_thread(&room, on(false));
    s.mock.wait_request(|r| r.is("POST", PATH));
    let behind = save_in_thread(&room, on(true));
    std::thread::sleep(QUIET_WINDOW);
    let rk = s.rk.clone();
    call("suspend", async move { rk.suspend().await }).unwrap();
    gate.open();
    let (result, after) = join_within(first);
    assert_eq!(result, Ok(()));
    assert!(!after.unwrap().on);
    assert_eq!(join_within(behind).0, Err(FfiError::NotConnected));
    assert_eq!(save(&room, on(true)), Err(FfiError::NotConnected));
    assert_eq!(sent(&s).len(), 1);
    assert!(!shown(&room).on);
    s.rk.resume();
}

/// The same of a room that is not open (`Account.save_room_notifications`).
#[test]
fn a_room_of_the_list_is_muted_without_opening_it() {
    let (s, _route) = setup_notify("notify-by-id");
    let before = s.mock.requests().len();
    let a = s.account.clone();
    let pending = std::thread::spawn(move || {
        call("save_room_notifications", async move {
            let done = a.save_room_notifications(MAIN.into(), on(false)).await;
            let now = a.room_details(MAIN.into()).await.unwrap().notifications;
            (done, now.map(|n| n.on))
        })
    });
    s.mock.wait_request(|r| r.is("POST", PATH));
    sub_changed(&s, MAIN, |e| e["disableNotifications"] = json!(true));
    assert_eq!(join_within(pending), (Ok(()), Some(false)));
    assert_eq!(muted(&s, MAIN), Some(true));
    assert_eq!(sent(&s), [json!({"disableNotifications": "1"})]);
    assert_eq!(s.mock.requests().len(), before + 1);
}
