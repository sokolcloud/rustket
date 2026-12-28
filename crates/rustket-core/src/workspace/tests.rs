#![allow(clippy::unwrap_used)]
use super::*;
use crate::sidebar_layout::ThreadsMode;
use crate::sync::{DeltaData, InitialData, RoomSync};
use crate::test_util::{fixture_workspace, me, msg, room, sub, ts};
use rocketchat::models::{Paginated, Permission};

#[test]
fn initial_from_fixtures() {
    let mut ws = fixture_workspace();
    assert!(ws.me().is_some());
    assert!(ws.rooms().len() >= 3);
    assert!(ws.room("GENERAL").unwrap().sub.is_some());
    assert!(!ws.permissions().is_empty());
    let c = ws.take_changes();
    assert!(c.areas.contains(Dirty::ROOMS | Dirty::SETTINGS));
    assert!(ws.take_changes().is_empty());
}

#[test]
fn messages_are_rewritten_in_place() {
    let mut ws = Workspace::new();
    let mut r = room("r1", "one", RoomType::Private);
    r.last_message = Some(Box::new(msg("last", "r1", 5, "u")));
    ws.apply_room(Change::Inserted, r);
    ws.open_room("r1");
    ws.apply_message(msg("a", "r1", 1, "u"));
    ws.open_thread("r1", "a");
    let mut reply = msg("b", "r1", 2, "u");
    reply.tmid = Some("a".into());
    ws.apply_message(reply);
    ws.take_changes();
    let v = ws.timeline("r1").unwrap().version();
    assert_eq!(ws.rooms_with_timelines(), HashSet::from(["r1".to_owned()]));
    let changed = ws.rewrite_messages("r1", &mut |m| {
        m.msg = m.msg.to_uppercase();
        true
    });
    assert!(changed);
    let c = ws.take_changes();
    assert!(c.timelines.contains("r1") && c.threads.contains("a") && c.rooms.contains("r1"));
    assert!(ws.timeline("r1").unwrap().version() > v);
    assert_eq!(
        ws.timeline("r1").unwrap().get("a").unwrap().message.msg,
        "TEXT A"
    );
    assert_eq!(
        ws.thread("a").unwrap().get("b").unwrap().message.msg,
        "TEXT B"
    );
    assert_eq!(ws.thread("a").unwrap().parent().unwrap().msg, "TEXT A");
    // Nothing changed: no marks, no new version.
    assert!(!ws.rewrite_messages("r1", &mut |_| false));
    assert!(ws.take_changes().is_empty());
    assert!(ws.rewrite_last_messages(&mut |m| {
        m.msg.clear();
        true
    }));
    assert!(ws.take_changes().rooms.contains("r1"));
    let entry = ws.room("r1").unwrap();
    assert_eq!(
        entry
            .room
            .as_ref()
            .unwrap()
            .last_message
            .as_ref()
            .unwrap()
            .msg,
        ""
    );
}

#[test]
fn subscription_and_room_changes() {
    let mut ws = Workspace::new();
    ws.apply_subscription(Change::Inserted, sub("r1", "one", RoomType::Channel));
    let c = ws.take_changes();
    assert!(c.areas.contains(Dirty::ROOMS));
    assert!(c.rooms.contains("r1"));
    // Same data again: no change.
    ws.apply_subscription(Change::Updated, sub("r1", "one", RoomType::Channel));
    assert!(ws.take_changes().is_empty());
    let rev = ws.revision(Dirty::ROOMS);
    ws.apply_room(Change::Inserted, room("r1", "one", RoomType::Channel));
    assert!(ws.revision(Dirty::ROOMS) > rev);
    assert!(ws.room("r1").unwrap().room.is_some());
    ws.open_room("r1");
    ws.apply_subscription(Change::Removed, sub("r1", "one", RoomType::Channel));
    assert!(ws.room("r1").is_none());
    assert!(ws.timeline("r1").is_none());
}

#[test]
fn unread_divider_follows_ls_on_request() {
    let mut ws = Workspace::new();
    let mut s = sub("r1", "one", RoomType::Channel);
    s.ls = Some(ts(1000));
    ws.apply_subscription(Change::Inserted, s.clone());
    ws.open_room("r1");
    ws.take_changes();
    // A newer `ls` alone leaves the divider captured at open.
    s.ls = Some(ts(5000));
    ws.apply_subscription(Change::Updated, s);
    ws.take_changes();
    assert_eq!(ws.timeline("r1").unwrap().unread_since(), Some(ts(1000)));
    ws.refresh_unread_since("r1");
    assert_eq!(ws.timeline("r1").unwrap().unread_since(), Some(ts(5000)));
    assert!(ws.take_changes().timelines.contains("r1"));
    // Unchanged: no mark; closed rooms are ignored.
    ws.refresh_unread_since("r1");
    assert!(ws.take_changes().is_empty());
    ws.refresh_unread_since("unknown");
}

#[test]
fn previewed_rooms_are_forgotten_joined_ones_kept() {
    let mut ws = Workspace::new();
    ws.apply_room(Change::Updated, room("p1", "preview", RoomType::Channel));
    ws.open_room("p1");
    ws.apply_message(msg("m1", "p1", 1000, "u"));
    ws.take_changes();
    assert!(ws.forget_preview("p1"));
    assert!(ws.room("p1").is_none());
    assert!(ws.timeline("p1").is_none());
    assert!(ws.take_changes().rooms.contains("p1"));
    // Joined: kept.
    ws.apply_room(Change::Updated, room("r1", "one", RoomType::Channel));
    ws.apply_subscription(Change::Inserted, sub("r1", "one", RoomType::Channel));
    assert!(!ws.forget_preview("r1"));
    assert!(ws.room("r1").is_some());
    assert!(!ws.forget_preview("unknown"));
}

#[test]
fn messages_go_to_open_timelines_only() {
    let mut ws = Workspace::new();
    ws.apply_message(msg("m0", "r1", 1, "u"));
    assert!(ws.timeline("r1").is_none());
    let mut s = sub("r1", "one", RoomType::Channel);
    s.ls = Some(ts(1500));
    ws.apply_subscription(Change::Inserted, s);
    ws.open_room("r1");
    ws.take_changes();
    ws.apply_message(msg("m1", "r1", 1000, "u"));
    ws.apply_message(msg("m2", "r1", 2000, "u"));
    let c = ws.take_changes();
    assert!(c.timelines.contains("r1"));
    let t = ws.timeline("r1").unwrap();
    assert_eq!(t.len(), 2);
    assert_eq!(t.unread_divider("me"), Some("m2"));
    ws.apply_message_deleted("r1", "m1");
    assert_eq!(ws.timeline("r1").unwrap().len(), 1);
}

#[test]
fn threads() {
    let mut ws = Workspace::new();
    ws.apply_subscription(Change::Inserted, sub("r1", "one", RoomType::Channel));
    ws.open_room("r1");
    ws.apply_message(msg("p", "r1", 1000, "u"));
    ws.open_thread("r1", "p");
    assert_eq!(ws.thread("p").unwrap().parent().unwrap().id, "p");
    let mut reply = msg("c1", "r1", 2000, "v");
    reply.tmid = Some("p".into());
    ws.apply_message(reply);
    let mut parent = msg("p", "r1", 1000, "u");
    parent.tcount = Some(1);
    parent.replies = Some(vec!["v".into()]);
    ws.apply_message(parent);
    let c = ws.take_changes();
    assert!(c.threads.contains("p"));
    assert_eq!(ws.thread("p").unwrap().len(), 1);
    assert_eq!(ws.thread("p").unwrap().parent().unwrap().tcount, Some(1));
    let room = ws.timeline("r1").unwrap();
    assert_eq!(room.len(), 1, "reply not in main timeline");
    assert_eq!(room.get("p").unwrap().message.tcount, Some(1));
    ws.apply_message_deleted("r1", "c1");
    assert!(ws.thread("p").unwrap().is_empty());
}

#[test]
fn pending_flow() {
    let mut ws = Workspace::new();
    ws.apply_me(me("me", "me"));
    ws.apply_subscription(Change::Inserted, sub("r1", "one", RoomType::Channel));
    ws.open_room("r1");
    let local = ws.new_local_message("r1", "hi", None, false);
    let id = local.id.clone();
    ws.add_pending(local.clone());
    assert!(ws.timeline("r1").unwrap().get(&id).unwrap().is_pending());
    ws.mark_pending_failed("r1", None, &id, "offline");
    ws.mark_pending_sending("r1", None, &id);
    let mut echo = local;
    echo.temp = None;
    ws.apply_message(echo);
    assert!(!ws.timeline("r1").unwrap().get(&id).unwrap().is_pending());
}

#[test]
fn typing_and_presence() {
    let mut ws = Workspace::new();
    ws.apply_me(me("me", "me"));
    let now = Instant::now();
    ws.apply_user_activity_at("r1", "me", &["user-typing".into()], None, now);
    assert!(
        ws.typing_label("r1", None, now).is_none(),
        "own activity ignored"
    );
    ws.apply_user_activity_at("r1", "bob", &["user-typing".into()], None, now);
    assert_eq!(ws.typing_label("r1", None, now).unwrap().usernames, ["bob"]);
    // Bob's message stops his typing.
    let mut m = msg("m", "r1", 1, "bobid");
    m.u.username = Some("bob".into());
    ws.apply_message(m);
    assert!(ws.typing_label("r1", None, now).is_none());

    ws.apply_user_status("me", Some("me"), UserStatus::Busy, Some("focus"));
    assert_eq!(ws.my_status(), UserStatus::Busy);
    assert_eq!(ws.me().unwrap().status_text.as_deref(), Some("focus"));
    assert!(
        ws.take_changes()
            .areas
            .contains(Dirty::PRESENCE | Dirty::ME | Dirty::TYPING)
    );
}

/// Settings, permissions and roles changed in realtime while a snapshot
/// loaded are not overwritten by it; older changes are.
#[test]
fn realtime_config_survives_snapshots() {
    let mut ws = Workspace::new();
    let before = Instant::now();
    // Changed before the snapshot started: the snapshot wins.
    ws.apply_setting(
        Change::Updated,
        Setting {
            id: "Old".into(),
            value: serde_json::json!("realtime"),
            ..Default::default()
        },
    );
    std::thread::sleep(std::time::Duration::from_millis(2));
    let started = Instant::now();
    assert!(started > before);
    ws.apply_setting(
        Change::Updated,
        Setting {
            id: "Site_Name".into(),
            value: serde_json::json!("New name"),
            ..Default::default()
        },
    );
    ws.apply_permission(
        Change::Updated,
        Permission {
            id: "create-c".into(),
            roles: vec!["admin".into(), "user".into()],
            ..Default::default()
        },
    );
    ws.apply_role(
        Change::Removed,
        Role {
            id: "moderator".into(),
            ..Default::default()
        },
    );
    let data = InitialData {
        me: me("me", "me"),
        settings: Some(vec![
            Setting {
                id: "Site_Name".into(),
                value: serde_json::json!("Stale"),
                ..Default::default()
            },
            Setting {
                id: "Old".into(),
                value: serde_json::json!("snapshot"),
                ..Default::default()
            },
        ]),
        permissions: Some(vec![Permission {
            id: "create-c".into(),
            roles: vec!["admin".into()],
            ..Default::default()
        }]),
        roles: Some(vec![Role {
            id: "moderator".into(),
            name: "Moderator".into(),
            ..Default::default()
        }]),
        started_at: Some(started),
        ..Default::default()
    };
    ws.apply_initial(data);
    assert_eq!(ws.settings().str("Site_Name"), Some("New name"));
    assert_eq!(ws.settings().str("Old"), Some("snapshot"));
    assert_eq!(
        ws.permission_roles("create-c"),
        Some(&["admin".to_owned(), "user".to_owned()][..])
    );
    assert!(!ws.roles().contains_key("moderator"));
    // A later snapshot (started after those changes) wins again.
    let data = InitialData {
        me: me("me", "me"),
        settings: Some(vec![Setting {
            id: "Site_Name".into(),
            value: serde_json::json!("Fresh"),
            ..Default::default()
        }]),
        started_at: Some(Instant::now()),
        ..Default::default()
    };
    ws.apply_initial(data);
    assert_eq!(ws.settings().str("Site_Name"), Some("Fresh"));
}

/// A status text the stream cut after a `me` snapshot started is kept with
/// its mark when that stale snapshot lands: the text and its lock go
/// together.
#[test]
fn snapshot_me_keeps_stream_cut() {
    let mut ws = Workspace::new();
    ws.apply_initial(InitialData {
        me: me("me", "me"),
        next_since: Some(ts(1)),
        ..Default::default()
    });
    let started = Instant::now();
    ws.apply_user_status_marked("me", Some("me"), UserStatus::Busy, Some("kept…"), true);
    let mut stale = me("me", "me");
    stale.status = Some(UserStatus::Online);
    stale.status_text = Some("before".into());
    ws.apply_delta(DeltaData {
        me: Some(stale),
        next_since: Some(ts(2)),
        started_at: Some(started),
        ..Default::default()
    });
    let m = ws.me().unwrap();
    assert_eq!(m.status_text.as_deref(), Some("kept…"));
    assert!(m.bounded.status_text_cut);
}

/// A resync that brings what is known already marks nothing but itself.
#[test]
fn a_delta_with_nothing_new_marks_nothing() {
    use rocketchat::models::{CustomUserStatus, Role, ServerInfo};
    let setting = |v: bool| {
        serde_json::from_value(serde_json::json!({"_id": "UI_Use_Real_Name", "value": v})).unwrap()
    };
    let delta = |changed: bool| {
        let name = if changed { "new" } else { "old" };
        DeltaData {
            me: Some(me("me", "me")),
            server_info: Some(ServerInfo {
                version: Some(name.into()),
                ..Default::default()
            }),
            settings: Some(vec![setting(changed)]),
            roles: Some(vec![Role {
                id: "r".into(),
                name: name.into(),
                ..Default::default()
            }]),
            custom_statuses: Some(vec![CustomUserStatus {
                id: "s".into(),
                name: name.into(),
                ..Default::default()
            }]),
            custom_emoji: Some(rocketchat::models::UpdatedSince {
                update: vec![
                    serde_json::from_value(
                        serde_json::json!({"_id": "e", "name": name, "extension": "png"}),
                    )
                    .unwrap(),
                ],
                ..Default::default()
            }),
            custom_emoji_full: true,
            next_since: Some(ts(2)),
            ..Default::default()
        }
    };
    let areas = [
        Dirty::ME,
        Dirty::SERVER_INFO,
        Dirty::SETTINGS,
        Dirty::ROLES,
        Dirty::CUSTOM_STATUSES,
        Dirty::EMOJI,
        Dirty::PERMISSIONS,
        Dirty::PRESENCE,
        Dirty::ROOMS,
        Dirty::TIMELINES,
    ];
    let mut ws = Workspace::new();
    ws.apply_delta(delta(false));
    let before = areas.map(|a| ws.revision(a));
    ws.apply_delta(delta(false));
    assert_eq!(areas.map(|a| ws.revision(a)), before);
    ws.apply_delta(delta(true));
    for (area, before) in areas.iter().zip(before).skip(1).take(5) {
        assert_ne!(ws.revision(*area), before, "{area:?}");
    }
}

#[test]
fn delta_removes_by_subscription_id() {
    let mut ws = Workspace::new();
    ws.apply_subscription(Change::Inserted, sub("r1", "one", RoomType::Channel));
    ws.apply_subscription(Change::Inserted, sub("r2", "two", RoomType::Channel));
    // The delta request starts after these realtime inserts.
    let mut d = DeltaData {
        next_since: Some(ts(99)),
        started_at: Some(Instant::now()),
        ..Default::default()
    };
    d.subscriptions.remove.push(rocketchat::models::Removed {
        id: "sub-r1".into(),
        rid: None,
        deleted_at: None,
    });
    d.rooms.remove.push(rocketchat::models::Removed {
        id: "r2".into(),
        rid: None,
        deleted_at: None,
    });
    ws.apply_delta(d);
    assert!(ws.rooms().is_empty());
    assert_eq!(ws.last_sync(), Some(ts(99)));
}

#[test]
fn room_sync_and_read_receipts() {
    let mut ws = Workspace::new();
    ws.apply_subscription(Change::Inserted, sub("r1", "one", RoomType::Channel));
    ws.open_room("r1");
    let mut a = msg("a", "r1", 1000, "u");
    a.unread = Some(true);
    let mut b = msg("b", "r1", 2000, "u");
    b.unread = Some(true);
    ws.apply_room_sync(RoomSync {
        rid: "r1".into(),
        updated: vec![a, b, msg("c", "r1", 3000, "u")],
        deleted: vec!["c".into()],
        dropped: 0,
        refused: 0,
        raw_newest_updated: None,
    });
    assert_eq!(ws.timeline("r1").unwrap().len(), 2);
    ws.apply_messages_read("r1", Some(ts(1001)), None);
    let t = ws.timeline("r1").unwrap();
    assert_eq!(t.get("a").unwrap().message.unread, None);
    assert_eq!(t.get("b").unwrap().message.unread, Some(true));
}

/// A room with an open thread `p`: the parent `p`, a plain reply `a`, a
/// `tshow` reply `b` (in both timelines), and a room message `c`, all unread.
fn read_receipts_room() -> Workspace {
    let mut ws = Workspace::new();
    ws.apply_subscription(Change::Inserted, sub("r1", "one", RoomType::Channel));
    ws.open_room("r1");
    let unread = |id: &str, ms: i64, tmid: Option<&str>, tshow: bool| {
        let mut m = msg(id, "r1", ms, "u");
        m.unread = Some(true);
        m.tmid = tmid.map(Into::into);
        m.tshow = tshow.then_some(true);
        m
    };
    ws.apply_message(unread("p", 1000, None, false));
    ws.open_thread("r1", "p");
    ws.apply_message(unread("a", 1100, Some("p"), false));
    ws.apply_message(unread("b", 1200, Some("p"), true));
    ws.apply_message(unread("c", 1300, None, false));
    ws.take_changes();
    ws
}

fn unread_in(t: &Timeline, id: &str) -> Option<bool> {
    t.get(id).unwrap().message.unread
}

#[test]
fn room_event_clears_tshow_and_thread_copies() {
    let mut ws = read_receipts_room();
    ws.apply_messages_read("r1", Some(ts(5000)), None);
    let room = ws.timeline("r1").unwrap();
    for id in ["p", "b", "c"] {
        assert_eq!(unread_in(room, id), None, "{id}");
    }
    let th = ws.thread("p").unwrap();
    assert_eq!(th.parent().unwrap().unread, None);
    assert_eq!(unread_in(th, "b"), None);
    assert_eq!(
        unread_in(th, "a"),
        Some(true),
        "a plain reply needs a thread event"
    );
    let c = ws.take_changes();
    assert!(c.timelines.contains("r1") && c.threads.contains("p"));
}

#[test]
fn thread_event_clears_replies_and_room_tshow_copy() {
    let mut ws = read_receipts_room();
    ws.apply_messages_read("r1", Some(ts(5000)), Some("p"));
    let th = ws.thread("p").unwrap();
    assert_eq!(unread_in(th, "a"), None);
    assert_eq!(unread_in(th, "b"), None);
    assert_eq!(th.parent().unwrap().unread, Some(true), "parent untouched");
    let room = ws.timeline("r1").unwrap();
    assert_eq!(unread_in(room, "b"), None);
    assert_eq!(unread_in(room, "p"), Some(true));
    assert_eq!(unread_in(room, "c"), Some(true));
    let c = ws.take_changes();
    assert!(c.timelines.contains("r1") && c.threads.contains("p"));
}

#[test]
fn events_raise_the_floor_for_later_copies() {
    let mut ws = read_receipts_room();
    ws.apply_messages_read("r1", Some(ts(5000)), None);
    ws.apply_messages_read("r1", Some(ts(5000)), Some("p"));
    // Copies asked before the events: same `_updatedAt`, still unread.
    let stale = |id: &str, ms: i64, tmid: Option<&str>| {
        let mut m = msg(id, "r1", ms, "u");
        m.unread = Some(true);
        m.tmid = tmid.map(Into::into);
        m
    };
    ws.apply_message(stale("c", 1300, None));
    ws.apply_message(stale("a", 1100, Some("p")));
    assert_eq!(unread_in(ws.timeline("r1").unwrap(), "c"), None);
    assert_eq!(unread_in(ws.thread("p").unwrap(), "a"), None);
}

#[test]
fn events_stay_in_their_room_and_thread() {
    let mut ws = read_receipts_room();
    let mut q = msg("q", "r1", 1400, "u");
    q.unread = Some(true);
    let mut d = msg("d", "r1", 1500, "u");
    d.unread = Some(true);
    d.tmid = Some("q".into());
    d.tshow = Some(true);
    ws.apply_message(q);
    ws.apply_message(d);
    ws.apply_messages_read("r2", Some(ts(5000)), None);
    let th = ws.thread("p").unwrap();
    assert_eq!(th.parent().unwrap().unread, Some(true));
    assert_eq!(unread_in(th, "b"), Some(true));
    ws.apply_messages_read("r1", Some(ts(5000)), Some("p"));
    assert_eq!(
        unread_in(ws.timeline("r1").unwrap(), "d"),
        Some(true),
        "other thread"
    );
}

#[test]
fn missing_until_changes_nothing() {
    let mut ws = read_receipts_room();
    let (vr, vt) = (
        ws.timeline("r1").unwrap().version(),
        ws.thread("p").unwrap().version(),
    );
    ws.apply_messages_read("r1", None, None);
    ws.apply_messages_read("r1", None, Some("p"));
    assert_eq!(ws.timeline("r1").unwrap().version(), vr);
    assert_eq!(ws.thread("p").unwrap().version(), vt);
    assert!(ws.take_changes().is_empty());
    // An event with nothing to clear marks nothing either.
    ws.apply_messages_read("r1", Some(ts(1)), None);
    assert!(ws.take_changes().is_empty());
}

#[test]
fn drafts_and_settings() {
    let mut ws = Workspace::new();
    ws.set_draft("r1", None, "hello");
    ws.set_draft("r1", Some("t"), "in thread");
    assert_eq!(ws.draft("r1", None), Some("hello"));
    assert_eq!(ws.draft("r1", Some("t")), Some("in thread"));
    ws.set_draft("r1", None, "  ");
    assert_eq!(ws.draft("r1", None), None);
    assert_eq!(ws.take_draft("r1", Some("t")).as_deref(), Some("in thread"));

    ws.apply_setting(
        Change::Updated,
        Setting {
            id: "UI_Use_Real_Name".into(),
            value: serde_json::json!(true),
            ..Default::default()
        },
    );
    assert!(ws.use_real_names(None));
    assert!(!ws.use_real_names(Some(false)));
}

#[test]
fn role_changes() {
    let mut ws = Workspace::new();
    ws.apply_me(me("me", "me"));
    ws.apply_subscription(Change::Inserted, sub("r1", "one", RoomType::Channel));
    ws.apply_user_role_change("me", "admin", true, Some("Users"));
    assert!(ws.me().unwrap().has_role("admin"));
    ws.apply_user_role_change("me", "owner", true, Some("r1"));
    assert_eq!(
        ws.subscription("r1").unwrap().roles.as_deref(),
        Some(&["owner".to_owned()][..])
    );
    ws.apply_user_role_change("me", "admin", false, None);
    assert!(!ws.me().unwrap().has_role("admin"));
    ws.apply_user_role_change("other", "admin", true, None);
    assert!(!ws.me().unwrap().has_role("admin"));
}

fn thread_parent(id: &str, rid: &str, tlm: i64, replies: &[&str], updated: i64) -> Message {
    let mut m = msg(id, rid, 1, "bob");
    m.tcount = Some(1);
    m.tlm = Some(ts(tlm));
    m.replies = Some(replies.iter().map(|r| (*r).to_owned()).collect());
    m.updated_at = Some(ts(updated));
    m
}

fn threads_ws(mode: ThreadsMode) -> Workspace {
    let mut ws = Workspace::new();
    ws.apply_me(me("me", "me"));
    ws.apply_subscription(Change::Inserted, sub("r", "room", RoomType::Channel));
    ws.set_thread_config(mode, []);
    ws.take_changes();
    ws
}

fn followed(ws: &Workspace, rid: &str) -> Vec<String> {
    ws.thread_index()
        .followed(rid)
        .map(|f| f.tmids.iter().cloned().collect())
        .unwrap_or_default()
}

#[test]
fn live_parent_updates_keep_followed_sets_current() {
    let mut ws = threads_ws(ThreadsMode::Following);
    ws.apply_followed(
        "r",
        vec![thread_parent("a", "r", 10, &["me"], 10)],
        None,
        Instant::now(),
    );
    assert_eq!(followed(&ws, "r"), ["a"]);
    // A reply in a thread the user joins re-broadcasts its parent.
    ws.apply_message(thread_parent("b", "r", 20, &["bob", "me"], 20));
    assert_eq!(followed(&ws, "r"), ["a", "b"]);
    assert!(ws.thread_index().parent("b").is_some());
    // Unfollowed elsewhere: the parent arrives without "me".
    ws.apply_message(thread_parent("a", "r", 10, &["bob"], 30));
    assert_eq!(followed(&ws, "r"), ["b"]);
    // A reply bumps the parent's activity.
    let mut reply = msg("x", "r", 40, "bob");
    reply.tmid = Some("b".into());
    ws.apply_message(reply);
    assert_eq!(ws.thread_index().parent("b").unwrap().tlm, Some(ts(40)));
    // Deleting a parent with replies turns it into `t: "rm"`.
    let mut rm = thread_parent("b", "r", 40, &["bob", "me"], 50);
    rm.t = Some("rm".into());
    rm.msg = String::new();
    ws.apply_message(rm);
    assert!(followed(&ws, "r").is_empty());
    assert!(
        ws.thread_index().parent("b").is_none(),
        "not unread or kept"
    );
    // A plain deletion removes it too.
    ws.apply_message(thread_parent("c", "r", 60, &["me"], 60));
    assert_eq!(followed(&ws, "r"), ["c"]);
    ws.apply_message_deleted("r", "c");
    assert!(followed(&ws, "r").is_empty());
    assert!(ws.thread_index().parent("c").is_none());
    // Parents of uncrawled rooms are stored, not added to any set.
    ws.apply_subscription(Change::Inserted, sub("s", "other", RoomType::Channel));
    ws.apply_message(thread_parent("d", "s", 70, &["me"], 70));
    assert!(ws.thread_index().followed("s").is_none());
    assert!(ws.thread_index().parent("d").is_some());
    // Leaving the room drops its parents and set.
    ws.apply_subscription(Change::Removed, sub("r", "room", RoomType::Channel));
    assert!(ws.thread_index().followed("r").is_none());
    assert!(ws.thread_index().parents().all(|p| p.rid != "r"));
}

#[test]
fn a_followed_set_keeps_live_changes_made_during_the_request() {
    let mut ws = threads_ws(ThreadsMode::Following);
    let started = Instant::now();
    // While the request runs: "a" is unfollowed, "b" followed, "c" replied to.
    ws.apply_message(thread_parent("a", "r", 10, &["bob"], 30));
    ws.apply_message(thread_parent("b", "r", 20, &["me"], 30));
    ws.apply_message(thread_parent("c", "r", 25, &["me"], 30));
    // The response was read before: "a" followed (older copy), "b" not.
    ws.apply_followed(
        "r",
        vec![
            thread_parent("a", "r", 10, &["me"], 10),
            thread_parent("c", "r", 5, &["me"], 5),
        ],
        Some(ts(99)),
        started,
    );
    assert_eq!(followed(&ws, "r"), ["b", "c"]);
    assert_eq!(
        ws.thread_index().parent("c").unwrap().tlm,
        Some(ts(25)),
        "the older REST copy does not replace the live one"
    );
    assert_eq!(
        ws.thread_index().followed("r").unwrap().synced_activity,
        Some(ts(99))
    );
}

#[test]
fn hidden_parents_are_gone() {
    let mut ws = threads_ws(ThreadsMode::Following);
    ws.apply_followed(
        "r",
        vec![thread_parent("a", "r", 10, &["me"], 10)],
        None,
        Instant::now(),
    );
    let mut h = thread_parent("a", "r", 10, &["me"], 20);
    h.hidden = Some(true);
    ws.apply_message(h.clone());
    assert!(ws.thread_index().is_gone("a"));
    assert!(ws.thread_index().parent("a").is_none());
    assert!(followed(&ws, "r").is_empty());
    // A hidden REST result too.
    h.id = "b".into();
    ws.apply_thread_parents(vec![h]);
    assert!(ws.thread_index().is_gone("b"));
    // A visible copy brings it back.
    ws.apply_thread_parents(vec![thread_parent("b", "r", 10, &[], 30)]);
    assert!(!ws.thread_index().is_gone("b"));
}

#[test]
fn a_live_follow_in_a_full_room_replaces_the_oldest() {
    let mut ws = threads_ws(ThreadsMode::Following);
    let n = crate::thread_index::FOLLOWED_PER_ROOM as i64;
    let crawl = (0..n)
        .map(|i| thread_parent(&format!("t{i:02}"), "r", 100 + i, &["me"], 100 + i))
        .collect();
    ws.apply_followed("r", crawl, None, Instant::now());
    ws.take_changes();
    ws.apply_message(thread_parent("new", "r", 500, &["bob", "me"], 500));
    let set = followed(&ws, "r");
    assert_eq!(set.len(), n as usize);
    assert!(set.contains(&"new".to_owned()) && !set.contains(&"t00".to_owned()));
    assert!(ws.take_changes().areas.contains(Dirty::THREAD_INDEX));
}

#[test]
fn a_hidden_parent_is_not_revived_by_an_older_rest_copy() {
    let mut ws = threads_ws(ThreadsMode::Following);
    let started = Instant::now();
    ws.apply_followed(
        "r",
        vec![thread_parent("a", "r", 10, &["me"], 10)],
        None,
        started,
    );
    let mut h = thread_parent("a", "r", 10, &["me"], 20);
    h.hidden = Some(true);
    ws.apply_message(h);
    // Read on the server before the hide, applied after it.
    ws.apply_followed(
        "r",
        vec![thread_parent("a", "r", 10, &["me"], 10)],
        None,
        started,
    );
    ws.apply_thread_parents(vec![thread_parent("a", "r", 10, &["me"], 10)]);
    assert!(ws.thread_index().is_gone("a"));
    assert!(ws.thread_index().parent("a").is_none());
    assert!(followed(&ws, "r").is_empty());
}

#[test]
fn pages_and_cached_parents_do_not_change_followed_sets() {
    let mut ws = threads_ws(ThreadsMode::Following);
    ws.apply_followed(
        "r",
        vec![thread_parent("a", "r", 10, &["me"], 10)],
        None,
        Instant::now(),
    );
    // Unfollowed elsewhere; a stale cached copy still lists "me".
    ws.apply_message(thread_parent("a", "r", 10, &["bob"], 30));
    // A crawl in flight while the cache is seeded.
    let started = Instant::now();
    ws.open_thread("r", "b");
    ws.seed_cached_messages(
        "r",
        Some("b"),
        Some(thread_parent("b", "r", 10, &["me"], 5)),
        Vec::new(),
    );
    assert!(followed(&ws, "r").is_empty());
    ws.apply_followed("r", Vec::new(), None, started);
    assert!(followed(&ws, "r").is_empty(), "no live mark recorded");
}

/// A kept thread of the config whose rid or tmid is over the id bound (an
/// older build stored what a server sent) is ignored; the others are kept.
#[test]
fn kept_threads_over_the_id_bound_are_ignored() {
    let mut ws = threads_ws(ThreadsMode::UnreadKept);
    let long = "k".repeat(rocketchat::bound::MAX_ID + 1);
    let edge = "e".repeat(rocketchat::bound::MAX_ID);
    ws.set_thread_config(
        ThreadsMode::UnreadKept,
        [
            ("r", "k"),
            ("r", long.as_str()),
            (long.as_str(), "k2"),
            ("r", edge.as_str()),
        ],
    );
    let mut kept: Vec<(&str, &str)> = ws.thread_index().kept().collect();
    kept.sort();
    assert_eq!(kept, [("r", edge.as_str()), ("r", "k")]);
}

#[test]
fn unread_and_kept_parents_are_indexed_from_pages_and_threads() {
    let mut ws = threads_ws(ThreadsMode::UnreadKept);
    let mut s = sub("r", "room", RoomType::Channel);
    s.tunread = Some(vec!["u".into()]);
    ws.apply_subscription(Change::Updated, s);
    ws.set_thread_config(ThreadsMode::UnreadKept, [("r", "k")]);
    ws.open_room("r");
    let c = ws.begin_load_older("r").unwrap();
    ws.finish_load_older(
        "r",
        c,
        Ok(vec![
            thread_parent("u", "r", 10, &[], 10),
            thread_parent("k", "r", 10, &[], 10),
            thread_parent("other", "r", 10, &[], 10),
        ]),
    );
    let idx = ws.thread_index();
    assert!(idx.parent("u").is_some() && idx.parent("k").is_some());
    assert!(idx.parent("other").is_none(), "nothing refers to it");
    // Opening a thread indexes its parent, and seeds it from the index.
    ws.open_thread("r", "other");
    assert!(ws.thread_index().parent("other").is_some());
    ws.close_room("r");
    ws.close_thread("other");
    ws.open_thread("r", "u");
    assert_eq!(ws.thread("u").unwrap().parent().unwrap().id, "u");
    // A thread page's replies bump the parent's activity.
    ws.begin_load_thread("u").unwrap();
    let mut reply = msg("x", "r", 50, "bob");
    reply.tmid = Some("u".into());
    ws.finish_load_thread(
        "u",
        Ok(Paginated {
            items: vec![reply],
            ..Default::default()
        }),
    );
    assert_eq!(ws.thread_index().parent("u").unwrap().tlm, Some(ts(50)));
}

#[test]
fn thread_index_is_marked_only_on_real_changes() {
    let mut ws = threads_ws(ThreadsMode::Unread);
    let mut s = sub("r", "room", RoomType::Channel);
    s.tunread = Some(vec!["a".into()]);
    ws.apply_subscription(Change::Updated, s.clone());
    ws.take_changes();
    let rev = ws.revision(Dirty::THREAD_INDEX);
    let p = thread_parent("a", "r", 10, &[], 10);
    ws.apply_message(p.clone());
    assert!(ws.take_changes().areas.contains(Dirty::THREAD_INDEX));
    ws.apply_message(p.clone());
    assert!(!ws.take_changes().areas.contains(Dirty::THREAD_INDEX));
    // Unrelated parents and messages.
    ws.apply_message(thread_parent("z", "r", 10, &["me"], 10));
    ws.apply_message(msg("m", "r", 5, "bob"));
    ws.set_thread_config(ThreadsMode::Unread, []);
    assert!(!ws.take_changes().areas.contains(Dirty::THREAD_INDEX));
    assert_eq!(ws.revision(Dirty::THREAD_INDEX), rev + 1);
    // Off: nothing is indexed, everything is dropped.
    ws.set_thread_config(ThreadsMode::Off, []);
    assert!(ws.thread_index().is_empty());
    ws.take_changes();
    ws.apply_message(thread_parent("a", "r", 20, &[], 20));
    assert!(ws.thread_index().is_empty());
    assert!(!ws.take_changes().areas.contains(Dirty::THREAD_INDEX));
    assert!(Dirty::ALL.contains(Dirty::THREAD_INDEX));
}

/// A change of either area shows in the counter of both, however far apart they
/// are.
#[test]
fn the_revision_of_several_areas_moves_with_each() {
    let both = Dirty::SETTINGS | Dirty::PERMISSIONS;
    let mut ws = Workspace::new();
    for _ in 0..3 {
        ws.mark(Dirty::SETTINGS);
    }
    let mut last = ws.revision(both);
    for d in [
        Dirty::PERMISSIONS,
        Dirty::SETTINGS,
        Dirty::PERMISSIONS,
        both,
    ] {
        ws.mark(d);
        assert!(ws.revision(both) > last, "{d:?}");
        last = ws.revision(both);
    }
    ws.mark(Dirty::ROOMS);
    assert_eq!(ws.revision(both), last);
}

#[test]
fn reserved_dirty_bits_have_their_own_revisions() {
    let all = [
        Dirty::FLAGS,
        Dirty::LATER,
        Dirty::REMINDERS,
        Dirty::MENTION_GROUPS,
        Dirty::FEEDS,
        Dirty::DELETED,
    ];
    let mut ws = Workspace::new();
    for (i, d) in all.into_iter().enumerate() {
        assert!(Dirty::ALL.contains(d));
        assert!(all[..i].iter().all(|o| !o.intersects(d)), "{i}");
        let rev = ws.revision(d);
        ws.mark(d);
        assert_eq!(ws.revision(d), rev + 1);
        assert!(ws.take_changes().areas.contains(d));
    }
    assert_eq!(Dirty::ALL.bits().count_ones() as usize, Dirty::BITS);
}

fn starred(mut m: Message, by: &[&str]) -> Message {
    m.starred = Some(
        by.iter()
            .map(|u| rocketchat::models::IdRef {
                id: (*u).to_owned(),
            })
            .collect(),
    );
    m
}

fn starred_tmids(ws: &Workspace) -> Vec<&str> {
    ws.thread_index().starred().map(|(_, t)| t).collect()
}

#[test]
fn starred_parents_are_tracked_with_threads_off() {
    let mut ws = threads_ws(ThreadsMode::Off);
    ws.set_starred_threads(true);
    assert!(ws.take_changes().areas.contains(Dirty::THREAD_INDEX));
    // Someone else's star (realtime copies list every member's stars).
    ws.apply_message(starred(thread_parent("o", "r", 10, &[], 10), &["bob"]));
    // A starred message without replies is not a thread.
    let mut plain = starred(msg("p", "r", 5, "bob"), &["me"]);
    plain.updated_at = Some(ts(5));
    ws.apply_message(plain);
    assert!(ws.thread_index().is_empty());
    ws.apply_message(starred(
        thread_parent("s", "r", 10, &[], 10),
        &["bob", "me"],
    ));
    assert_eq!(starred_tmids(&ws), ["s"]);
    assert!(ws.thread_index().parent("s").is_some());
    // A reply bumps its activity.
    let mut reply = msg("x", "r", 40, "bob");
    reply.tmid = Some("s".into());
    ws.apply_message(reply);
    assert_eq!(ws.thread_index().parent("s").unwrap().tlm, Some(ts(40)));
    // Unstarred: dropped (nothing else needs it with Threads off).
    ws.apply_message(starred(thread_parent("s", "r", 40, &[], 50), &[]));
    assert!(starred_tmids(&ws).is_empty());
    assert!(ws.thread_index().is_empty());
    // An older copy (read before the unstar) does not star it again.
    ws.set_thread_starred("r", "s", true);
    ws.apply_message(starred(thread_parent("s", "r", 40, &[], 60), &[]));
    ws.apply_thread_parents(vec![starred(thread_parent("s", "r", 40, &[], 55), &["me"])]);
    assert!(starred_tmids(&ws).is_empty());
    // Starring a parent shown elsewhere keeps it when Threads go off.
    let mut ws = threads_ws(ThreadsMode::Following);
    ws.set_starred_threads(true);
    ws.apply_message(starred(thread_parent("a", "r", 10, &["me"], 10), &["me"]));
    ws.apply_message(thread_parent("b", "r", 10, &["me"], 10));
    ws.set_thread_config(ThreadsMode::Off, []);
    assert!(ws.thread_index().parent("a").is_some());
    assert!(ws.thread_index().parent("b").is_none());
}

/// A scan requested after an own (un)star but read on the server before
/// it does not undo it once the echo confirmed it.
#[test]
fn star_echoes_outlast_scans_read_before_them() {
    for mode in [ThreadsMode::Off, ThreadsMode::Following] {
        let mut ws = threads_ws(mode);
        ws.set_starred_threads(true);
        // Starred, its parent not loaded (e.g. known from a scan).
        ws.set_thread_starred("r", "x", true);
        assert_eq!(starred_tmids(&ws), ["x"]);
        // Unstarred from the panel, then a scan starts, then the echo.
        ws.set_thread_starred("r", "x", false);
        let started = Instant::now();
        ws.apply_message(starred(thread_parent("x", "r", 10, &[], 20), &[]));
        assert!(starred_tmids(&ws).is_empty(), "{mode:?}");
        // The page was read before the unstar write.
        let stale = vec![starred(thread_parent("x", "r", 10, &[], 10), &["me"])];
        let found = ws.apply_starred_page("r", stale, started);
        ws.finish_starred_scan("r", found, started, Some(ts(10)));
        assert!(starred_tmids(&ws).is_empty(), "{mode:?}");

        // The mirror case: starred, scan started, echo, stale page.
        ws.set_thread_starred("r", "x", true);
        let started = Instant::now();
        ws.apply_message(starred(thread_parent("x", "r", 10, &[], 30), &["me"]));
        let stale = vec![starred(thread_parent("x", "r", 10, &[], 20), &[])];
        let found = ws.apply_starred_page("r", stale, started);
        ws.finish_starred_scan("r", found, started, Some(ts(10)));
        assert_eq!(starred_tmids(&ws), ["x"], "{mode:?}");
    }
}

#[test]
fn starred_threads_need_starring_and_threads_on_the_server() {
    for id in ["Message_AllowStarring", "Threads_enabled"] {
        let mut ws = threads_ws(ThreadsMode::Off);
        ws.apply_setting(
            Change::Updated,
            Setting {
                id: id.into(),
                value: serde_json::json!(false),
                ..Default::default()
            },
        );
        ws.set_starred_threads(true);
        assert!(!ws.thread_index().indexing(), "{id}");
        ws.apply_message(starred(thread_parent("s", "r", 10, &[], 10), &["me"]));
        assert!(ws.thread_index().is_empty(), "{id}");
    }
    let mut ws = threads_ws(ThreadsMode::Off);
    ws.set_starred_threads(false);
    ws.apply_message(starred(thread_parent("s", "r", 10, &[], 10), &["me"]));
    assert!(ws.thread_index().is_empty());
}

#[test]
fn starred_scans_and_gone_parents() {
    let mut ws = threads_ws(ThreadsMode::Off);
    ws.set_starred_threads(true);
    ws.set_thread_starred("r", "old", true);
    let started = Instant::now();
    let page = vec![
        starred(thread_parent("a", "r", 10, &[], 10), &["me"]),
        // Starred, but not a thread: ignored.
        starred(msg("m", "r", 5, "bob"), &["me"]),
        // Another room's message: ignored.
        starred(thread_parent("z", "other", 10, &[], 10), &["me"]),
    ];
    let found = ws.apply_starred_page("r", page, started);
    assert_eq!(found, ["a"]);
    assert_eq!(
        starred_tmids(&ws),
        ["a", "old"],
        "shown before the scan ends"
    );
    ws.finish_starred_scan("r", found, started, Some(ts(10)));
    assert_eq!(starred_tmids(&ws), ["a"]);
    let scan = ws.thread_index().starred_scan("r").unwrap();
    assert_eq!(scan.lm, Some(ts(10)));
    assert!(scan.scanned_at.is_some());
    assert!(ws.thread_index().parent("a").is_some());
    assert!(ws.thread_index().parent("m").is_none());
    // Not found: no longer starred.
    ws.thread_gone("a");
    assert!(starred_tmids(&ws).is_empty());
    // Hidden: no longer starred.
    ws.set_thread_starred("r", "h", true);
    let mut h = thread_parent("h", "r", 10, &[], 10);
    h.hidden = Some(true);
    ws.apply_message(h);
    assert!(starred_tmids(&ws).is_empty());
    // Deleted with replies (`t: "rm"`): stays while starred.
    let mut rm = starred(thread_parent("d", "r", 10, &[], 10), &["me"]);
    rm.t = Some("rm".into());
    ws.apply_message(rm);
    assert_eq!(starred_tmids(&ws), ["d"]);
    assert!(ws.thread_index().parent("d").is_some());
    ws.forget_starred_scan("r");
    assert!(ws.thread_index().starred_scan("r").is_none());
    // Logging out forgets them.
    ws.apply_logged_out();
    assert!(starred_tmids(&ws).is_empty());
}

#[test]
fn connection_clears_typing() {
    let mut ws = Workspace::new();
    let now = Instant::now();
    ws.apply_user_activity_at("r", "bob", &["user-typing".into()], None, now);
    ws.apply_connection(ConnectionState::Connected);
    ws.apply_connection(ConnectionState::Reconnecting {
        attempt: 1,
        reason: None,
    });
    assert!(ws.typing_label("r", None, now).is_none());
    ws.apply_logged_out();
    assert_eq!(ws.connection(), &ConnectionState::LoggedOut);
}

/// A room someone else got created in the user's name (`teams.create` with
/// `owner` whose team insert failed) has the shape of a service room. Its
/// flags count only once the account's own preferences bind it.
#[test]
fn unbound_service_rooms_hold_no_flags() {
    use crate::flags::FlagColor;
    use rocketchat::models::{FLAGS_KEY, ServiceFields, UNBOUND_CUTOFF_MS};
    use serde_json::json;

    let mut fields = ServiceFields::new("u1");
    fields.set(
        FLAGS_KEY,
        json!({ "rooms": { "A": { "c": "red", "t": 5 } } }),
    );
    let mut svc = sub("SVC", "rustket-sync-u1", RoomType::Private);
    svc.u.id = "u1".into();
    svc.open = false;
    svc.roles = Some(vec!["owner".into()]);
    svc.custom_fields = Some(fields.to_custom_fields());
    let mut svc_room = crate::test_util::service_room(&svc, "u1", 1);
    svc_room.ts = Some(ts(UNBOUND_CUTOFF_MS + 1));
    let bound = |rid: &str| {
        let mut u = me("u1", "alice");
        u.settings = serde_json::from_value(json!({
            "preferences": { "dontAskAgainList": [
                { "action": "hideRoom", "label": "Hide room" },
                { "action": format!("rustket-service-room:{rid}"), "label": "Rustket sync" },
            ] },
        }))
        .unwrap();
        u
    };

    let mut ws = Workspace::new();
    ws.apply_me(me("u1", "alice"));
    ws.apply_subscription(Change::Inserted, sub("A", "a", RoomType::Channel));
    ws.apply_subscription(Change::Inserted, svc);
    ws.apply_room(Change::Inserted, svc_room);
    assert!(ws.is_service_room("SVC"), "its shape keeps it out of lists");
    assert!(ws.service_rooms().is_empty());
    assert_eq!(ws.room_flag("A"), None);

    // Another room is bound: still not this one.
    ws.apply_me(bound("OTHER"));
    assert!(ws.service_rooms().is_empty());
    assert_eq!(ws.room_flag("A"), None);

    // The account binds it (a `/me` re-read after the preference change).
    ws.apply_me(bound("SVC"));
    assert_eq!(ws.service_rooms(), ["SVC"]);
    assert_eq!(ws.room_flag("A"), Some(FlagColor::Red));

    // The binding is removed again.
    ws.apply_me(me("u1", "alice"));
    assert!(ws.service_rooms().is_empty());
    assert_eq!(ws.room_flag("A"), None);
}

/// Mention groups come from the bound service room, with this device's
/// pending edits on top.
#[test]
fn mention_groups_come_from_the_service_room_and_the_overlay() {
    use crate::mention_groups::{MentionGroupBlob, MentionGroupEdit};
    use rocketchat::models::{MENTION_GROUPS_KEY, ServiceFields, UNBOUND_CUTOFF_MS};
    use serde_json::json;

    let mut fields = ServiceFields::new("u1");
    fields.set(
        MENTION_GROUPS_KEY,
        json!({ "v": 1, "groups": {
            "g1": { "n": "backend", "u": ["bob", "alice"], "t": 5, "d": "a" }
        } }),
    );
    let mut svc = sub("SVC", "rustket-sync-u1", RoomType::Private);
    svc.u.id = "u1".into();
    svc.open = false;
    svc.roles = Some(vec!["owner".into()]);
    svc.custom_fields = Some(fields.to_custom_fields());
    let mut svc_room = crate::test_util::service_room(&svc, "u1", 1);
    svc_room.ts = Some(ts(UNBOUND_CUTOFF_MS + 1));
    let mut bound = me("u1", "alice");
    bound.settings = serde_json::from_value(json!({
        "preferences": { "dontAskAgainList": [
            { "action": "rustket-service-room:SVC", "label": "Rustket sync" },
        ] },
    }))
    .unwrap();

    let mut ws = Workspace::new();
    ws.apply_me(me("u1", "alice"));
    ws.apply_subscription(Change::Inserted, svc);
    ws.apply_room(Change::Inserted, svc_room);
    assert!(ws.mention_groups().is_empty(), "not bound: not trusted");
    let rev = ws.revision(Dirty::MENTION_GROUPS);
    ws.apply_me(bound);
    assert!(ws.revision(Dirty::MENTION_GROUPS) > rev);
    assert_eq!(
        ws.mention_groups().get("backend").unwrap().members,
        ["alice", "bob"]
    );

    let mut overlay = MentionGroupBlob::default();
    let edit = MentionGroupEdit::Upsert {
        id: "g2".into(),
        name: "qa".into(),
        members: vec!["carol".into()],
    };
    overlay
        .edit(ws.mention_group_blob(), &edit, 20, "dev")
        .unwrap();
    ws.set_mention_group_overlay(overlay);
    assert_eq!(ws.mention_groups().all().len(), 2);
    assert_eq!(ws.mention_group_overlay().groups.len(), 1);
}

/// Later and reminders come from the bound service room (one pass with
/// the other keys), with this device's pending edits on top.
#[test]
fn later_and_reminders_come_from_the_service_room() {
    use crate::later::LaterStatus;
    use crate::reminders::ReminderEdit;
    use rocketchat::models::{LATER_KEY, REMINDERS_KEY, ServiceFields, UNBOUND_CUTOFF_MS};
    use serde_json::json;

    let far = chrono::Utc::now().timestamp_millis() + 3_600_000;
    let mut fields = ServiceFields::new("u1");
    fields.set(
        LATER_KEY,
        json!({ "v": 1, "seeded": {"t": 1000, "d": "a"}, "status": {
            "m1": { "r": "A", "s": "done", "t": 5, "d": "a" }
        }, "due": {} }),
    );
    fields.set(
        REMINDERS_KEY,
        json!({ "v": 1, "items": { "m2": { "r": "A", "at": far, "t": 5, "d": "a" } } }),
    );
    let mut svc = sub("SVC", "rustket-sync-u1", RoomType::Private);
    svc.u.id = "u1".into();
    svc.open = false;
    svc.roles = Some(vec!["owner".into()]);
    svc.custom_fields = Some(fields.to_custom_fields());
    let mut svc_room = crate::test_util::service_room(&svc, "u1", 1);
    svc_room.ts = Some(ts(UNBOUND_CUTOFF_MS + 1));
    let mut bound = me("u1", "alice");
    bound.settings = serde_json::from_value(json!({
        "preferences": { "dontAskAgainList": [
            { "action": "rustket-service-room:SVC", "label": "Rustket sync" },
        ] },
    }))
    .unwrap();

    let mut ws = Workspace::new();
    ws.apply_me(me("u1", "alice"));
    ws.apply_subscription(Change::Inserted, sub("A", "a", RoomType::Channel));
    ws.apply_subscription(Change::Inserted, svc);
    ws.apply_room(Change::Inserted, svc_room);
    assert!(ws.reminders().is_empty(), "not bound: not trusted");
    let (later_rev, rem_rev) = (ws.revision(Dirty::LATER), ws.revision(Dirty::REMINDERS));
    ws.apply_me(bound);
    assert!(ws.revision(Dirty::LATER) > later_rev);
    assert!(ws.revision(Dirty::REMINDERS) > rem_rev);
    assert_eq!(ws.later().status_of("m1", None), LaterStatus::Done);
    assert_eq!(
        ws.later().status_of("old", Some(999)),
        LaterStatus::Archived
    );
    assert_eq!(ws.reminders().get("m2").unwrap().at_ms, far);
    // Nothing is due yet; an overlay edit shows at once.
    assert_eq!(ws.overdue_reminders(far - 1), 0);
    assert_eq!(ws.overdue_reminders(far), 1);
    let mut overlay = ws.reminder_overlay().clone();
    overlay
        .edit(
            ws.reminder_blob(),
            &ReminderEdit::Clear { mid: "m2".into() },
            far,
            "dev",
        )
        .unwrap();
    ws.set_reminder_overlay(overlay);
    assert!(ws.reminders().is_empty());
}

/// Later and the starred threads each need their own scan of a room: with
/// both on, a room one of them has not scanned (the starred threads turned
/// off and on again) counts as never scanned.
#[test]
fn starred_scans_combine_later_and_the_starred_threads() {
    use crate::thread_index::StarredScan;
    let mut ws = Workspace::new();
    ws.apply_me(me("u1", "alice"));
    for r in ["A", "B"] {
        ws.apply_subscription(Change::Inserted, sub(r, r, RoomType::Channel));
        ws.apply_room(Change::Inserted, room(r, r, RoomType::Channel));
    }
    ws.set_starred_threads(true);
    ws.set_later_tracking(true);
    let scan = |ws: &mut Workspace| {
        let started = Instant::now();
        ws.apply_starred_page("A", Vec::new(), started);
        ws.finish_starred_scan("A", Vec::<String>::new(), started, None);
    };
    scan(&mut ws);
    assert!(ws.starred_scan("A").is_some());
    assert!(ws.starred_scan("B").is_none());
    ws.set_starred_threads(false);
    assert!(ws.starred_scan("A").is_some(), "Later's alone");
    ws.set_starred_threads(true);
    assert!(
        ws.starred_scan("A").is_none(),
        "none of the starred threads"
    );
    assert_eq!(
        ws.starred_scans(),
        vec![("A".to_owned(), StarredScan::default())]
    );
    // One scan serves both again.
    scan(&mut ws);
    assert!(ws.starred_scan("A").is_some());
    ws.set_later_tracking(false);
    assert!(ws.starred_scan("A").is_some(), "the starred threads' alone");
}

/// Later entries of messages a newer complete scan did not find starred
/// are orphans (unstarred elsewhere); entries of starred messages and of
/// rooms not scanned since are not.
#[test]
fn later_orphans_need_a_newer_scan_without_the_star() {
    use crate::later::{LaterBlob, LaterEdit, LaterStatus};
    let mut ws = Workspace::new();
    ws.apply_me(me("u1", "alice"));
    for r in ["A", "B"] {
        ws.apply_subscription(Change::Inserted, sub(r, r, RoomType::Channel));
        ws.apply_room(Change::Inserted, room(r, r, RoomType::Channel));
    }
    ws.set_later_tracking(true);
    let mut starred = msg("s1", "A", 1, "u2");
    starred.starred = Some(vec![rocketchat::models::IdRef { id: "u1".into() }]);
    let started = Instant::now();
    ws.apply_starred_page("A", vec![starred], started);
    ws.finish_starred_scan("A", Vec::<String>::new(), started, None);
    let mut overlay = LaterBlob::default();
    let entry = |rid: &str, mid: &str| LaterEdit::Status {
        rid: rid.into(),
        mid: mid.into(),
        ts_ms: None,
        status: LaterStatus::Done,
    };
    // Written long before the scan.
    for (rid, mid) in [("A", "s1"), ("A", "x"), ("B", "y")] {
        overlay
            .edit(&LaterBlob::default(), &entry(rid, mid), 1000, "dev")
            .unwrap();
    }
    let due = LaterEdit::Due {
        rid: "A".into(),
        mid: "z".into(),
        at_ms: Some(5000),
    };
    overlay
        .edit(&LaterBlob::default(), &due, 1000, "dev")
        .unwrap();
    // Written after it: the scan may have missed a fresh star.
    let fresh = chrono::Utc::now().timestamp_millis() + 60_000;
    overlay
        .edit(&LaterBlob::default(), &entry("A", "w"), fresh, "dev")
        .unwrap();
    ws.set_later_overlay(overlay);
    assert_eq!(ws.later_orphans(), ["x", "z"]);
    ws.set_later_tracking(false);
    assert!(ws.later_orphans().is_empty());
}

/// Thread parents restored from the offline cache past the index's byte
/// budget are evicted at once (heaviest referenced ones dropped).
#[test]
fn restored_thread_parents_are_bounded_by_bytes() {
    let mut ws = Workspace::new();
    ws.apply_me(me("u1", "alice"));
    let mut s = sub("A", "a", RoomType::Channel);
    s.tunread = Some(vec!["p1".into(), "p2".into()]);
    ws.apply_subscription(Change::Inserted, s);
    ws.apply_room(Change::Inserted, room("A", "a", RoomType::Channel));
    ws.set_thread_config(crate::sidebar_layout::ThreadsMode::Unread, []);
    let heavy = |id: &str| {
        let mut m = msg(id, "A", 1, "u2");
        m.tcount = Some(1);
        m.weight = 40 * 1024 * 1024;
        m
    };
    ws.restore_threads(crate::cache::CachedThreads {
        parents: vec![heavy("p1"), heavy("p2")],
        ..Default::default()
    });
    let idx = ws.thread_index();
    assert_eq!(idx.len(), 1);
    assert!(idx.dropped("p1").is_some() || idx.dropped("p2").is_some());
}

/// A starred message dropped from memory for the Later index's byte budget
/// keeps its row in every tab count and row list (so it can still be
/// removed from Later), and no Later entry is an orphan while messages were
/// dropped (nothing is forgotten on the server because of a drop).
#[test]
fn later_rows_keep_messages_dropped_for_weight() {
    use crate::later::{LaterBlob, LaterEdit, LaterStatus};
    use crate::workspace::LaterTab;
    let mut ws = Workspace::new();
    ws.apply_me(me("u1", "alice"));
    ws.apply_subscription(Change::Inserted, sub("A", "a", RoomType::Channel));
    ws.apply_room(Change::Inserted, room("A", "a", RoomType::Channel));
    ws.set_later_tracking(true);
    let star = |id: &str, t: i64| {
        let mut m = msg(id, "A", t, "u2");
        m.starred = Some(vec![rocketchat::models::IdRef { id: "u1".into() }]);
        m.weight = 30 * 1024 * 1024;
        m
    };
    let started = Instant::now();
    ws.apply_starred_page(
        "A",
        vec![star("s1", 1), star("s2", 2), star("s3", 3)],
        started,
    );
    ws.finish_starred_scan("A", Vec::<String>::new(), started, None);
    assert!(ws.later_message("s1").is_none() && ws.later_message("s3").is_some());
    let mut overlay = LaterBlob::default();
    let done = LaterEdit::Status {
        rid: "A".into(),
        mid: "s1".into(),
        ts_ms: None,
        status: LaterStatus::Done,
    };
    overlay
        .edit(&LaterBlob::default(), &done, 1000, "dev")
        .unwrap();
    let gone = LaterEdit::Status {
        rid: "A".into(),
        mid: "x".into(),
        ts_ms: None,
        status: LaterStatus::Done,
    };
    overlay
        .edit(&LaterBlob::default(), &gone, 1000, "dev")
        .unwrap();
    ws.set_later_overlay(overlay);
    let done_rows = ws.later_rows(LaterTab::Done);
    assert_eq!(done_rows.len(), 1);
    assert_eq!(
        (done_rows[0].mid.as_str(), done_rows[0].starred),
        ("s1", true)
    );
    assert_eq!(done_rows[0].ts_ms, Some(1));
    assert_eq!(ws.later_rows(LaterTab::InProgress).len(), 2);
    assert_eq!(ws.later_counts(), [2, 0, 1, 0]);
    assert!(ws.later_row_of("s1").is_some_and(|r| r.starred));
    assert!(ws.later_orphans().is_empty(), "x may be one of the dropped");
}

/// Reminders of rooms the user is not in stay synced but are not active:
/// they neither fire nor count as overdue.
#[test]
fn reminders_of_rooms_left_are_not_active() {
    use crate::reminders::{ReminderBlob, ReminderEdit};
    let mut ws = Workspace::new();
    ws.apply_me(me("u1", "alice"));
    ws.apply_subscription(Change::Inserted, sub("A", "a", RoomType::Channel));
    ws.apply_room(Change::Inserted, room("A", "a", RoomType::Channel));
    let now = chrono::Utc::now().timestamp_millis();
    let mut overlay = ReminderBlob::default();
    for (mid, rid) in [("m1", "A"), ("m2", "GONE")] {
        let set = ReminderEdit::Set {
            rid: rid.into(),
            tmid: None,
            mid: mid.into(),
            at_ms: now + 1000,
        };
        overlay
            .edit(&ReminderBlob::default(), &set, now, "dev")
            .unwrap();
    }
    ws.set_reminder_overlay(overlay);
    assert_eq!(ws.reminders().len(), 2);
    let active = ws.active_reminders();
    assert!(active.get("m1").is_some() && active.get("m2").is_none());
    assert_eq!(ws.overdue_reminders(now + 1000), 1);
}

/// Starred-message scans feed Later with the starred threads off; live
/// updates follow stars, deletions and rooms left; Later's index takes part
/// in message rewrites (E2E, renames).
#[test]
fn later_index_follows_scans_and_live_updates() {
    let mut ws = Workspace::new();
    ws.apply_me(me("u1", "alice"));
    ws.apply_subscription(Change::Inserted, sub("A", "a", RoomType::Channel));
    ws.apply_room(Change::Inserted, room("A", "a", RoomType::Channel));
    ws.set_starred_threads(false);
    assert!(!ws.scans_starred());
    ws.set_later_tracking(true);
    assert!(ws.scans_starred() && ws.later_tracking());
    let star = |id: &str, t: i64, on: bool| {
        let mut m = msg(id, "A", t, "u2");
        m.starred = on.then(|| vec![rocketchat::models::IdRef { id: "u1".into() }]);
        m
    };
    let started = Instant::now();
    ws.apply_starred_page(
        "A",
        vec![star("s1", 1, true), star("s2", 2, false)],
        started,
    );
    ws.finish_starred_scan("A", Vec::<String>::new(), started, None);
    assert!(ws.later_index().is_starred("s1"));
    assert!(!ws.later_index().is_starred("s2"));
    assert!(ws.starred_scan("A").is_some(), "Later's scan");
    assert_eq!(
        ws.later_rows(crate::workspace::LaterTab::InProgress).len(),
        1
    );
    // Live: a new star, an unstar, a deletion.
    ws.apply_message(star("s3", 3, true));
    ws.apply_message(star("s1", 1, false));
    assert!(ws.later_index().is_starred("s3") && !ws.later_index().is_starred("s1"));
    assert!(ws.rooms_with_timelines().contains("A"));
    assert!(ws.rewrite_messages("A", &mut |m| {
        m.msg = "renamed".into();
        true
    }));
    assert_eq!(ws.later_message("s3").unwrap().msg, "renamed");
    ws.apply_message_deleted("A", "s3");
    assert!(ws.later_message("s3").is_none());
    ws.apply_message(star("s4", 4, true));
    ws.apply_subscription(Change::Removed, sub("A", "a", RoomType::Channel));
    assert!(ws.later_message("s4").is_none());
    // Tracking off forgets everything.
    ws.set_later_tracking(false);
    assert!(ws.later_index().starred().next().is_none());
}

/// Every thread parent applied as a message reaches `Changes::parents`
/// (latest copy), open timeline or not; replies, plain and hidden messages
/// do not.
#[test]
fn applied_thread_parents_are_listed_in_changes() {
    let mut ws = Workspace::new();
    ws.take_changes();
    let mut p = msg("p", "r1", 1, "u");
    p.tcount = Some(1);
    p.replies = Some(vec!["u".into()]);
    ws.apply_message(p.clone());
    p.replies = Some(vec!["u".into(), "me".into()]);
    ws.apply_message(p.clone());
    let mut reply = msg("c", "r1", 2, "u");
    reply.tmid = Some("p".into());
    ws.apply_message(reply);
    ws.apply_message(msg("plain", "r1", 3, "u"));
    let mut hidden = msg("h", "r1", 4, "u");
    hidden.tcount = Some(2);
    hidden.hidden = Some(true);
    ws.apply_message(hidden);
    let c = ws.take_changes();
    assert!(c.areas.contains(Dirty::PARENTS));
    assert_eq!(c.parents.len(), 1);
    assert_eq!(c.parents["p"], p);
    assert!(ws.take_changes().parents.is_empty());
}

/// A room whose marker the gate made unreadable (its `customFields` dropped
/// on both records) is the service room only when the account's binding
/// names it, never by its shape alone: unbound it stays listed, and the
/// synced data is neither frozen nor written to it. Also when the binding
/// arrives after the rooms, is removed again, or the room stops having the
/// shape.
#[test]
fn unreadable_room_is_a_service_room_only_when_bound() {
    use crate::flags::FlagColor;
    use rocketchat::models::{FLAGS_KEY, ServiceFields};
    use serde_json::json;

    let bound = |rids: &[&str]| {
        let mut u = me("u1", "alice");
        let list: Vec<_> = rids
            .iter()
            .map(|r| json!({ "action": format!("rustket-service-room:{r}"), "label": "Rustket sync" }))
            .collect();
        u.settings =
            serde_json::from_value(json!({ "preferences": { "dontAskAgainList": list } })).unwrap();
        u
    };
    // The account's real service room, bound, with a flag.
    let mut fields = ServiceFields::new("u1");
    fields.set(
        FLAGS_KEY,
        json!({ "rooms": { "A": { "c": "red", "t": 5 } } }),
    );
    let mut svc = sub("SVC", "rustket-sync-u1", RoomType::Private);
    svc.u.id = "u1".into();
    svc.open = false;
    svc.roles = Some(vec!["owner".into()]);
    svc.custom_fields = Some(fields.to_custom_fields());
    let svc_room = crate::test_util::service_room(&svc, "u1", 1);
    // A solo private group the user made long ago (before the unbound
    // cutoff), its custom fields past their bounds on both records.
    let mut notes = sub("N", "notes", RoomType::Private);
    notes.u.id = "u1".into();
    notes.roles = Some(vec!["owner".into()]);
    notes.bounded.custom_fields_dropped = true;
    let mut notes_room = crate::test_util::service_room(&notes, "u1", 1);
    notes_room.bounded.custom_fields_dropped = true;

    // No binding at all: listed, nothing frozen.
    let mut ws = Workspace::new();
    ws.apply_me(me("u1", "alice"));
    ws.apply_subscription(Change::Inserted, sub("A", "a", RoomType::Channel));
    ws.apply_subscription(Change::Inserted, notes.clone());
    ws.apply_room(Change::Inserted, notes_room.clone());
    assert!(!ws.is_service_room("N"));
    assert!(!ws.service_data_unreadable());
    assert!(ws.service_rooms().is_empty());

    // The binding arrives after the rooms and names the real service room.
    ws.apply_subscription(Change::Inserted, svc.clone());
    ws.apply_room(Change::Inserted, svc_room.clone());
    ws.apply_me(bound(&["SVC"]));
    assert!(!ws.is_service_room("N"));
    assert!(ws.is_service_room("SVC"));
    assert!(!ws.service_data_unreadable());
    assert_eq!(ws.service_rooms(), ["SVC"]);
    assert_eq!(ws.room_flag("A"), Some(FlagColor::Red));

    // Bound as well: hidden, first in the service rooms, the blobs kept.
    // The room list is told (the binding alone moved it).
    ws.take_changes();
    let rev = ws.revision(Dirty::ROOMS);
    ws.apply_me(bound(&["SVC", "N"]));
    let c = ws.take_changes();
    assert!(c.areas.contains(Dirty::ROOMS));
    assert!(ws.revision(Dirty::ROOMS) > rev);
    assert!(c.rooms.contains("N"), "{:?}", c.rooms);
    assert!(ws.is_service_room("N"));
    assert!(ws.service_data_unreadable());
    assert_eq!(ws.service_rooms(), ["N", "SVC"]);
    assert_eq!(ws.room_flag("A"), Some(FlagColor::Red));

    // A member joins: no longer the shape, listed again.
    ws.apply_room(
        Change::Updated,
        Room {
            users_count: Some(2),
            ..notes_room.clone()
        },
    );
    assert!(!ws.is_service_room("N"));
    assert!(!ws.service_data_unreadable());
    assert_eq!(ws.service_rooms(), ["SVC"]);
    // Alone again, then the binding drops it: listed, not frozen.
    ws.apply_room(Change::Updated, notes_room.clone());
    assert!(ws.is_service_room("N"));
    ws.apply_me(bound(&["SVC"]));
    assert!(!ws.is_service_room("N"));
    assert!(!ws.service_data_unreadable());
    assert_eq!(ws.service_rooms(), ["SVC"]);
    assert_eq!(ws.room_flag("A"), Some(FlagColor::Red));

    // A bound room that arrives after the binding, already unreadable.
    ws.apply_me(bound(&["SVC", "M"]));
    let mut m = notes.clone();
    m.rid = "M".into();
    m.id = "M-sub".into();
    let mut m_room = notes_room.clone();
    m_room.id = "M".into();
    ws.apply_subscription(Change::Inserted, m);
    ws.apply_room(Change::Inserted, m_room);
    assert!(ws.is_service_room("M"));
    assert!(ws.service_data_unreadable());
    assert_eq!(ws.service_rooms(), ["M", "SVC"]);
    assert_eq!(ws.room_flag("A"), Some(FlagColor::Red));
}

// --- service data kept across a restart (the fallback copies) -------------------

/// `u1` with a binding that names `rids`.
fn bound_me(rids: &[&str]) -> User {
    let mut u = me("u1", "alice");
    let list: Vec<_> = rids
        .iter()
        .map(|r| serde_json::json!({ "action": format!("rustket-service-room:{r}"), "label": "Rustket sync" }))
        .collect();
    u.settings =
        serde_json::from_value(serde_json::json!({ "preferences": { "dontAskAgainList": list } }))
            .unwrap();
    u
}

/// `u1`'s service room `rid` (sub and room), holding `fields`, or as the
/// gate leaves it when its `customFields` are past their bounds (`None`).
fn svc_parts(
    rid: &str,
    fields: Option<&rocketchat::models::ServiceFields>,
) -> (Subscription, Room) {
    let mut s = sub(rid, &format!("rustket-sync-u1-{rid}"), RoomType::Private);
    s.u.id = "u1".into();
    s.open = false;
    s.roles = Some(vec!["owner".into()]);
    s.custom_fields = fields.map(rocketchat::models::ServiceFields::to_custom_fields);
    s.bounded.custom_fields_dropped = fields.is_none();
    let mut r = crate::test_util::service_room(&s, "u1", 1);
    r.bounded.custom_fields_dropped = fields.is_none();
    (s, r)
}

/// Service fields of `u1` with a flag on room `A` (`color`), a mention
/// group, a Later status and a reminder in an hour.
fn svc_fields(color: &str) -> rocketchat::models::ServiceFields {
    use rocketchat::models::{FLAGS_KEY, LATER_KEY, MENTION_GROUPS_KEY, REMINDERS_KEY};
    use serde_json::json;
    let far = chrono::Utc::now().timestamp_millis() + 3_600_000;
    let mut f = rocketchat::models::ServiceFields::new("u1");
    f.set(
        FLAGS_KEY,
        json!({ "rooms": { "A": { "c": color, "t": 5 } } }),
    );
    f.set(
        MENTION_GROUPS_KEY,
        json!({ "v": 1, "groups": { "g1": { "n": "backend", "u": ["bob"], "t": 5, "d": "a" } } }),
    );
    f.set(
        LATER_KEY,
        json!({ "v": 1, "seeded": {"t": 1000, "d": "a"}, "status": {
            "m1": { "r": "A", "s": "done", "t": 5, "d": "a" }
        }, "due": {} }),
    );
    f.set(
        REMINDERS_KEY,
        json!({ "v": 1, "items": { "m2": { "r": "A", "at": far, "t": 5, "d": "a" } } }),
    );
    f
}

fn copies_of(ws: &Workspace) -> Vec<(String, rocketchat::models::ServiceFields)> {
    ws.service_copies()
        .map(|(r, f)| (r.to_owned(), f.clone()))
        .collect()
}

type Shown = (
    crate::flags::Flags,
    crate::mention_groups::MentionGroups,
    crate::later::LaterBlob,
    crate::reminders::Reminders,
);

fn shown(ws: &Workspace) -> Shown {
    (
        ws.flags().clone(),
        ws.mention_groups().clone(),
        ws.later().clone(),
        ws.reminders().clone(),
    )
}

/// A bound service room read once keeps a copy of its fields; after a
/// restart in which the cache holds it unreadable (the gate dropped its
/// `customFields`), flags, mention groups, Later and reminders show that
/// copy, also once the server's data is in and the room is still
/// unreadable. When it reads again, its own data replaces the copy.
#[test]
fn unreadable_bound_room_shows_the_last_readable_data_after_a_restart() {
    use crate::cache::CachedState;
    use crate::flags::FlagColor;
    let fields = svc_fields("red");
    let (s, r) = svc_parts("SVC", Some(&fields));
    let mut ws = Workspace::new();
    ws.apply_me(bound_me(&["SVC"]));
    ws.apply_subscription(Change::Inserted, sub("A", "a", RoomType::Channel));
    ws.apply_subscription(Change::Inserted, s);
    ws.apply_room(Change::Inserted, r);
    assert_eq!(ws.room_flag("A"), Some(FlagColor::Red));
    assert!(ws.take_changes().areas.contains(Dirty::SERVICE));
    let copies = copies_of(&ws);
    assert_eq!(copies, [("SVC".to_owned(), fields.clone())]);
    let before = shown(&ws);
    assert!(!before.1.is_empty() && !before.3.is_empty());
    assert!(before.2.is_seeded());

    // The restart: the cached rows are the unreadable ones.
    let (us, ur) = svc_parts("SVC", None);
    let state = CachedState {
        me: Some(bound_me(&["SVC"])),
        subscriptions: vec![sub("A", "a", RoomType::Channel), us.clone()],
        rooms: vec![ur.clone()],
        service_copies: copies.clone(),
        ..Default::default()
    };
    let mut ws = Workspace::new();
    assert!(ws.apply_cached(state.clone()));
    assert!(ws.service_data_unreadable());
    assert_eq!(ws.service_rooms(), ["SVC"]);
    assert_eq!(shown(&ws), before);
    // Without a copy: nothing to show (as before copies were kept).
    let mut bare = Workspace::new();
    bare.apply_cached(CachedState {
        service_copies: Vec::new(),
        ..state
    });
    assert!(bare.service_data_unreadable());
    assert!(bare.flags().is_empty() && bare.reminders().is_empty());

    // The server's data: still unreadable, still the copy.
    ws.take_changes();
    ws.apply_initial(InitialData {
        me: bound_me(&["SVC"]),
        subscriptions: vec![sub("A", "a", RoomType::Channel), us],
        rooms: vec![ur],
        next_since: Some(ts(1)),
        ..Default::default()
    });
    assert!(ws.service_data_unreadable());
    assert_eq!(shown(&ws), before);
    assert_eq!(copies_of(&ws), copies);

    // It reads again, with newer data: shown, and kept as the copy.
    let newer = svc_fields("blue");
    let (s, r) = svc_parts("SVC", Some(&newer));
    ws.take_changes();
    ws.apply_subscription(Change::Updated, s);
    ws.apply_room(Change::Updated, r);
    assert!(!ws.service_data_unreadable());
    assert_eq!(ws.room_flag("A"), Some(FlagColor::Blue));
    assert_eq!(copies_of(&ws), [("SVC".to_owned(), newer)]);
    assert!(ws.take_changes().areas.contains(Dirty::SERVICE));
}

/// A stored copy (forged, or left over) shows nothing unless its room is
/// bound, reads as unreadable and the copy's marker names the user: a copy
/// of an unbound room, of a readable room, of a room the binding dropped
/// (across a restart, or while running) or of another owner goes, and the
/// readable room's own data wins.
#[test]
fn fallback_is_used_only_for_a_bound_unreadable_room() {
    use crate::cache::CachedState;
    use crate::flags::FlagColor;
    use rocketchat::models::{FLAGS_KEY, ServiceFields};
    let mut forged = ServiceFields::new("u1");
    forged.set(
        FLAGS_KEY,
        serde_json::json!({ "rooms": { "F": { "c": "green", "t": 9 } } }),
    );
    let real = svc_fields("red");
    let (svc, svc_room) = svc_parts("SVC", Some(&real));
    // N: unreadable and of the shape, never bound.
    let (n, n_room) = svc_parts("N", None);
    // M: bound and unreadable.
    let (m, m_room) = svc_parts("M", None);
    let state = |binding: &[&str], copies: Vec<(String, ServiceFields)>| CachedState {
        me: Some(bound_me(binding)),
        subscriptions: vec![
            sub("A", "a", RoomType::Channel),
            svc.clone(),
            n.clone(),
            m.clone(),
        ],
        rooms: vec![svc_room.clone(), n_room.clone(), m_room.clone()],
        service_copies: copies,
        ..Default::default()
    };

    // Copies of an unbound room and of a readable room: neither is shown,
    // the readable room's own fields replace its copy.
    let mut ws = Workspace::new();
    ws.apply_cached(state(
        &["SVC"],
        vec![("N".into(), forged.clone()), ("SVC".into(), forged.clone())],
    ));
    assert!(!ws.service_data_unreadable());
    assert_eq!(ws.room_flag("A"), Some(FlagColor::Red));
    assert_eq!(ws.room_flag("F"), None);
    assert_eq!(copies_of(&ws), [("SVC".to_owned(), real.clone())]);

    // A copy whose marker names another user, for the bound unreadable M:
    // not shown, and gone.
    let foreign = ServiceFields::parse(Some(&serde_json::json!({
        "rustketService": { "v": 1, "owner": "u2" },
        "rustketFlags": { "rooms": { "F": { "c": "green", "t": 9 } } },
    })))
    .unwrap();
    let mut ws = Workspace::new();
    ws.apply_cached(state(&["SVC", "M"], vec![("M".into(), foreign)]));
    assert!(ws.service_data_unreadable());
    assert_eq!(ws.room_flag("F"), None);
    assert!(ws.flags().is_empty(), "no copy of M: as before");
    assert_eq!(copies_of(&ws), [("SVC".to_owned(), real.clone())]);

    // A copy of M that outlived M's binding (the cached `/me` no longer
    // names it): M is an ordinary room, the copy goes.
    let mut ws = Workspace::new();
    ws.apply_cached(state(&["SVC"], vec![("M".into(), forged.clone())]));
    assert!(!ws.service_data_unreadable());
    assert!(!ws.is_service_room("M"));
    assert_eq!(ws.room_flag("F"), None);
    assert_eq!(copies_of(&ws), [("SVC".to_owned(), real.clone())]);

    // Bound, its copy is shown; the binding drops it while running: gone,
    // and the change is marked for the cache.
    let mut ws = Workspace::new();
    ws.apply_cached(state(&["SVC", "M"], vec![("M".into(), forged.clone())]));
    assert!(ws.service_data_unreadable());
    assert_eq!(ws.room_flag("F"), Some(FlagColor::Green));
    assert_eq!(ws.room_flag("A"), Some(FlagColor::Red));
    ws.take_changes();
    ws.apply_me(bound_me(&["SVC"]));
    assert!(!ws.service_data_unreadable());
    assert_eq!(ws.room_flag("F"), None);
    assert_eq!(copies_of(&ws), [("SVC".to_owned(), real)]);
    assert!(ws.take_changes().areas.contains(Dirty::SERVICE));
}

/// A bound service room whose cached rows were skipped at start (commit
/// 8a: past the read cap) is not there: nothing is shown from its copy,
/// which stays for when the server's rows arrive; nothing is pushed
/// meanwhile (`from_cache`). Once the server's data is in, a bound room
/// it no longer lists loses its copy.
#[test]
fn a_skipped_service_row_keeps_its_copy_until_the_server_answers() {
    use crate::cache::CachedState;
    use crate::flags::FlagColor;
    let fields = svc_fields("red");
    let (us, ur) = svc_parts("SVC", None);
    let state = CachedState {
        me: Some(bound_me(&["SVC"])),
        subscriptions: vec![sub("A", "a", RoomType::Channel)],
        rooms: Vec::new(),
        service_copies: vec![("SVC".into(), fields.clone())],
        ..Default::default()
    };
    let mut ws = Workspace::new();
    ws.apply_cached(state.clone());
    assert!(ws.from_cache());
    assert!(!ws.service_data_unreadable());
    assert!(ws.service_rooms().is_empty());
    assert!(ws.flags().is_empty());
    assert_eq!(copies_of(&ws), [("SVC".to_owned(), fields.clone())]);
    // The server lists it, unreadable: its copy shows.
    ws.apply_initial(InitialData {
        me: bound_me(&["SVC"]),
        subscriptions: vec![sub("A", "a", RoomType::Channel), us],
        rooms: vec![ur],
        next_since: Some(ts(1)),
        ..Default::default()
    });
    assert!(ws.service_data_unreadable());
    assert_eq!(ws.room_flag("A"), Some(FlagColor::Red));
    // The server does not list it: the copy goes.
    let mut ws = Workspace::new();
    ws.apply_cached(state);
    ws.apply_initial(InitialData {
        me: bound_me(&["SVC"]),
        subscriptions: vec![sub("A", "a", RoomType::Channel)],
        next_since: Some(ts(1)),
        ..Default::default()
    });
    assert!(copies_of(&ws).is_empty());
    assert!(ws.take_changes().areas.contains(Dirty::SERVICE));
}

/// Later entries shown from the copy of an unreadable service room yield
/// no orphans (a forget derived from them would be written once the room
/// reads again); the same entries read from the room do.
#[test]
fn later_orphans_wait_while_the_service_room_cannot_be_read() {
    use crate::cache::CachedState;
    use rocketchat::models::{LATER_KEY, ServiceFields};
    let mut fields = ServiceFields::new("u1");
    fields.set(
        LATER_KEY,
        serde_json::json!({ "v": 1, "seeded": {"t": 500, "d": "a"}, "status": {
            "x": { "r": "A", "s": "done", "t": 1000, "d": "a" }
        }, "due": {} }),
    );
    let (us, ur) = svc_parts("SVC", None);
    let mut ws = Workspace::new();
    ws.apply_cached(CachedState {
        me: Some(bound_me(&["SVC"])),
        subscriptions: vec![sub("A", "a", RoomType::Channel), us],
        rooms: vec![room("A", "a", RoomType::Channel), ur],
        service_copies: vec![("SVC".into(), fields.clone())],
        ..Default::default()
    });
    ws.set_later_tracking(true);
    // A complete scan of A after the entry, without the star.
    let started = Instant::now();
    ws.apply_starred_page("A", Vec::new(), started);
    ws.finish_starred_scan("A", Vec::<String>::new(), started, None);
    assert!(ws.service_data_unreadable());
    assert!(ws.later().status.contains_key("x"), "shown from the copy");
    assert!(ws.later_orphans().is_empty());
    let (s, r) = svc_parts("SVC", Some(&fields));
    ws.apply_subscription(Change::Updated, s);
    ws.apply_room(Change::Updated, r);
    assert!(!ws.service_data_unreadable());
    assert_eq!(ws.later_orphans(), ["x"]);
}

/// Lists kept elsewhere hear of every deletion, with the files of a message that
/// was held here; however it arrives.
#[test]
fn a_deletion_is_told_with_the_files() {
    let deleted = |ws: &mut Workspace, id: &str| {
        let c = ws.take_changes();
        assert!(c.areas.contains(Dirty::DELETED));
        c.deleted.get(id).cloned().unwrap()
    };
    let file = |id: &str| rocketchat::models::FileInfo {
        id: id.into(),
        ..Default::default()
    };
    let mut ws = Workspace::new();
    ws.open_room("r1");
    for id in ["a", "b"] {
        let mut m = msg(id, "r1", 1, "u");
        m.files = Some(vec![file(&format!("file-{id}"))]);
        ws.apply_message(m);
    }
    ws.take_changes();
    // The answer to one's own deletion, then the event.
    ws.note_deleted("r1", "a");
    ws.apply_message_deleted("r1", "a");
    ws.apply_message_deleted("r1", "a");
    let want = |files, erased| Deleted {
        rid: "r1".into(),
        files,
        erased,
    };
    let file_of = |id: &str| Some(vec![format!("file-{id}")]);
    assert_eq!(deleted(&mut ws, "a"), want(file_of("a"), true));
    // Its place is kept and says so.
    let mut left = msg("b", "r1", 1, "u");
    left.t = Some("rm".into());
    left.updated_at = Some(ts(9));
    ws.apply_message(left);
    // The answer comes after it: the copy has no files any more.
    ws.note_deleted("r1", "b");
    assert_eq!(deleted(&mut ws, "b"), want(file_of("b"), false));
    ws.apply_message_deleted("r1", "unknown");
    assert_eq!(deleted(&mut ws, "unknown"), want(None, true));
    ws.apply_message(msg("c", "r1", 3, "u"));
    assert!(ws.take_changes().deleted.is_empty());
}
