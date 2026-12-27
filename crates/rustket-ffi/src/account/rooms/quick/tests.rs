//! Unit tests of `quick`: what lets a reply's request leave.

use super::*;

fn said(encrypted: bool) -> RoomSaid {
    let room = Room {
        encrypted: Some(encrypted),
        ..Default::default()
    };
    RoomSaid::of(&room, Moment::now())
}

/// The send's task and the bound's end decide once, whoever comes first.
#[test]
fn a_request_leaves_or_stays_once() {
    let l = Leave::new(said(false));
    assert!(l.leaves());
    assert!(!l.stays(), "it left");
    let l = Leave::new(said(false));
    assert!(l.stays());
    assert!(!l.leaves(), "it was answered as not sent");
    assert!(!Leave::new(said(true)).leaves());
}

#[test]
fn a_look_leaves_time_for_the_send() {
    let now = Instant::now();
    assert!(look_for(now + LEAST).is_some());
    assert_eq!(look_for(now + Duration::from_secs(60)), Some(LOOK));
    assert_eq!(look_for(now + Duration::from_millis(500)), None);
}

fn note() -> QuickNote {
    QuickNote {
        user_id: "me".into(),
        room_id: "r1".into(),
        thread_id: None,
        message_id: "m1".into(),
        sender_username: Some("bob".into()),
        room_kind: Some(RoomKind::Channel),
        room_name: Some("dev".into()),
    }
}

/// What the notification said is compared with the server's room; a name the
/// push cut is compared as cut.
#[test]
fn a_room_is_the_one_the_notification_named() {
    let room = |id: &str, t, name: &str| Room {
        id: id.into(),
        t,
        name: Some(name.into()),
        ..Default::default()
    };
    let n = note();
    assert!(is_room(&n, &room("r1", RoomType::Channel, "dev")));
    assert!(!is_room(&n, &room("r2", RoomType::Channel, "dev")));
    assert!(!is_room(&n, &room("r1", RoomType::Private, "dev")));
    assert!(!is_room(&n, &room("r1", RoomType::Channel, "other")));
    let silent = QuickNote {
        room_kind: None,
        room_name: None,
        ..note()
    };
    assert!(is_room(&silent, &room("r1", RoomType::Direct, "x")));
    let long = "n".repeat(MAX_LABEL * 3);
    let cut = QuickNote {
        room_name: Some(label(&long, MAX_LABEL)),
        ..note()
    };
    assert!(is_room(&cut, &room("r1", RoomType::Channel, &long)));
}
