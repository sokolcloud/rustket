//! A lot of a session's events leaves the app as the same events one by one.
#![allow(clippy::unwrap_used)]

use std::sync::Arc;

use rocketchat::models::{RoomType, Subscription, UserStatus};
use rocketchat::session::{
    BulkDelete, ChangeKind, ConnectionState as Conn, NotificationPayload, ResyncReason,
};
use rocketchat::{RcDate, SessionEvent};
use rustket_core::ServerId;
use serde_json::json;

use super::App;
use super::dm_reply_tests::{room_of, sub};
use crate::desktop::notifications::{MockNotifier, Notifications, Outgoing};
use crate::message::Message;
use crate::room::panel::{Kind, Message as PanelMsg};
use crate::session::{LOT_MAX, ServerEvent};
use crate::workspace::sidebar;

/// Messages from here on are new.
const T0: i64 = 3_000_000;

fn at(s: i64) -> Option<RcDate> {
    RcDate::from_millis(T0 + s * 1000)
}

fn event(e: SessionEvent) -> ServerEvent {
    ServerEvent::Event(Box::new(e))
}

/// The subscription of `rid` as the server changed it at second `s`.
fn counted(rid: &str, s: i64, unread: u64) -> Subscription {
    let kind = if rid.starts_with('D') {
        RoomType::Direct
    } else {
        RoomType::Channel
    };
    Subscription {
        unread,
        alert: unread > 0,
        ls: at(-1),
        updated_at: at(s),
        ..sub(rid, rid, kind)
    }
}

fn sub_event(sub: Subscription) -> ServerEvent {
    kind_event(ChangeKind::Updated, sub)
}

fn kind_event(kind: ChangeKind, sub: Subscription) -> ServerEvent {
    event(SessionEvent::SubscriptionChanged {
        kind,
        sub: Box::new(sub),
    })
}

fn told(rid: &str, id: &str, s: i64, tmid: Option<&str>) -> ServerEvent {
    let mut m = json!({
        "_id": id, "rid": rid, "msg": format!("text of {id} at {s}"),
        "ts": at(s).unwrap().to_iso(), "_updatedAt": at(s).unwrap().to_iso(),
        "u": {"_id": "bob", "username": "bob"},
    });
    if let Some(t) = tmid {
        m["tmid"] = json!(t);
    }
    event(SessionEvent::Message {
        message: Box::new(serde_json::from_value(m).unwrap()),
        room_participant: true,
    })
}

fn deleted(rid: &str, id: &str) -> ServerEvent {
    event(SessionEvent::MessageDeleted {
        rid: rid.into(),
        id: id.into(),
    })
}

fn notified(rid: &str, id: &str) -> ServerEvent {
    let kind = counted(rid, 0, 0).t;
    event(SessionEvent::Notification(Box::new(
        rocketchat::session::DesktopNotification {
            title: rid.into(),
            text: format!("bob: {id}"),
            payload: NotificationPayload {
                id: id.into(),
                rid: rid.into(),
                room_type: Some(kind),
                ..Default::default()
            },
            ..Default::default()
        },
    )))
}

fn status(uid: &str, status: UserStatus) -> ServerEvent {
    event(SessionEvent::UserStatus {
        uid: uid.into(),
        username: uid.into(),
        status,
        status_text: None,
        status_text_cut: false,
        status_expires_at: None,
    })
}

fn setting(id: &str, value: serde_json::Value) -> ServerEvent {
    event(SessionEvent::SettingChanged {
        kind: ChangeKind::Updated,
        setting: Box::new(rocketchat::models::Setting {
            id: id.into(),
            value,
            ..Default::default()
        }),
        public: true,
    })
}

struct Rig {
    app: App,
    sid: ServerId,
    generation: u64,
    shown: Arc<std::sync::Mutex<Vec<Outgoing>>>,
}

impl Rig {
    /// Room "R1" is open on screen at its end, its first page loaded and its
    /// thread "H" beside it; `rooms` more rooms, every fourth a direct one.
    fn new(rooms: usize) -> Self {
        let (mut app, sid) = super::rooms::tests::app();
        let notifier = MockNotifier::default();
        let shown = notifier.shown.clone();
        app.desktop.notifications = Notifications::with_backend(Arc::new(notifier));
        app.config.ui.unread_on_top = true;
        app.config.ui.sidebar_threads = rustket_core::config::ThreadsMode::Unread;
        let s = app.servers.get_mut(&sid).unwrap();
        s.workspace
            .apply_connection(rustket_core::workspace::ConnectionState::Connected);
        for rid in names(rooms) {
            let sub = counted(&rid, -1, 0);
            let mut room = room_of(&rid, &rid, sub.t);
            room.usernames = Some(vec!["me".into(), format!("u{rid}")]);
            room.uids = Some(vec!["me".into(), format!("u{rid}")]);
            s.workspace
                .apply_subscription(rustket_core::Change::Inserted, sub);
            s.workspace.apply_room(rustket_core::Change::Inserted, room);
        }
        let generation = s.generation;
        let mut rig = Self {
            app,
            sid,
            generation,
            shown,
        };
        rig.update(Message::Sidebar(
            rig.sid.clone(),
            sidebar::Message::OpenThread {
                rid: "R1".into(),
                tmid: "H".into(),
            },
        ));
        rig.one(sub_event(counted("R1", -1, 0)));
        let panel = &rig.app.servers[&rig.sid].rooms["R1"].panel;
        rig.update(Message::Room(
            rig.sid.clone(),
            rig.generation,
            "R1".into(),
            crate::room::Message::Panel(PanelMsg::Activate(panel.generation())),
        ));
        let ws = &mut rig.app.servers.get_mut(&rig.sid).unwrap().workspace;
        ws.reset_room_timelines("R1");
        let (c, t) = ws.begin_load_older_ticket("R1").unwrap();
        let row = |id: &str, s| match told("R1", id, s, None) {
            ServerEvent::Event(e) => match *e {
                SessionEvent::Message { message, .. } => *message,
                _ => unreachable!(),
            },
            _ => unreachable!(),
        };
        let page = vec![row("H", -9), row("old", -8)];
        assert!(ws.finish_load_older_ticket("R1", t, c, Ok(page)));
        let (_, t) = ws.begin_load_thread_ticket("H").unwrap();
        assert!(ws.finish_load_thread_ticket("H", t, Ok(Default::default())));
        let s = rig.app.servers.get_mut(&rig.sid).unwrap();
        let mut ctx = crate::room::UpdateCtx {
            server_id: &s.id,
            server: &s.url,
            rid: "R1",
            workspace: &mut s.workspace,
            session: None,
            images: &rig.app.images,
            prefs: &rig.app.config.ui,
        };
        let to_end = crate::room::timeline::Message::JumpToLatest;
        let rv = s.rooms.get_mut("R1").unwrap();
        let _ = rv.timeline.update(to_end, &mut ctx);
        rig.update(Message::Noop);
        rig.answer_marks();
        let rv = &rig.app.servers[&rig.sid].rooms["R1"];
        assert_eq!(rv.panel.kind(), Some(&Kind::Thread("H".into())));
        assert!(rv.is_visible() && rv.timeline.at_bottom());
        assert!(rv.readable(&rig.app.servers[&rig.sid].workspace));
        rig
    }

    fn update(&mut self, m: Message) {
        let _ = self.app.update(m);
    }

    fn one(&mut self, e: ServerEvent) {
        self.lot(vec![e]);
    }

    fn lot(&mut self, events: Vec<ServerEvent>) {
        self.update(Message::Server(
            self.sid.clone(),
            self.generation,
            events.into(),
        ));
    }

    /// The server took the read marks sent so far.
    fn answer_marks(&mut self) {
        use crate::room::Message as InRoom;
        use crate::room::panel::{BodyMsg, thread};
        let Some(rv) = self.app.servers[&self.sid].rooms.get("R1") else {
            return;
        };
        let g = rv.panel.generation();
        for _ in 0..2 {
            let of_thread = BodyMsg::Thread(thread::Msg::MarkedRead(Ok(())));
            for m in [
                InRoom::MarkedRead(Ok(())),
                InRoom::Panel(PanelMsg::Body(g, of_thread)),
            ] {
                let (sid, rid) = (self.sid.clone(), "R1".into());
                self.update(Message::Room(sid, self.generation, rid, m));
            }
        }
    }

    /// The first unread message is drawn on screen.
    fn draw(&mut self) {
        let s = &self.app.servers[&self.sid];
        let Some(rv) = s.rooms.get("R1") else { return };
        let Some(m) = rv.timeline.first_unread(&s.workspace) else {
            return;
        };
        let shown =
            crate::room::timeline::Message::UnreadShown(m.id.clone(), rv.timeline.generation());
        self.update(Message::Room(
            self.sid.clone(),
            self.generation,
            "R1".into(),
            crate::room::Message::Timeline(shown),
        ));
    }

    fn computed(&self) -> u64 {
        self.app.servers[&self.sid].sidebar.computed()
    }

    fn read_state(&self) -> String {
        let s = &self.app.servers[&self.sid];
        let rv = s.rooms.get("R1");
        rv.map_or("closed".into(), |r| r.read_state(&s.workspace))
    }

    fn marked(&self) -> (Option<i64>, Option<i64>) {
        let rv = self.app.servers[&self.sid].rooms.get("R1");
        rv.map_or((None, None), |r| r.marked())
    }

    fn entries(&self) -> Vec<String> {
        let all = self.app.desktop.notifications.entries();
        all.iter().map(|e| e.replace(&self.sid.0, "s")).collect()
    }

    /// Everything the two ways are compared by.
    fn state(&self) -> Vec<(String, String)> {
        let s = &self.app.servers[&self.sid];
        let (ws, rv) = (&s.workspace, s.rooms.get("R1"));
        let mut all: Vec<(String, String)> = Vec::new();
        let mut put = |k: &str, v: String| all.push((k.to_owned(), v));
        for (rid, e) in ws.rooms() {
            put(&format!("room {rid}"), format!("{e:?}"));
        }
        for t in ws.timeline("R1").into_iter().chain(ws.thread("H")) {
            let of = t.tmid().unwrap_or("R1");
            for i in t.iter() {
                put(&format!("{of} {}", i.message.id), format!("{i:?}"));
            }
            put(&format!("{of} since"), format!("{:?}", t.unread_since()));
            put(&format!("{of} page"), format!("{:?}", t.pagination));
        }
        put("connection", format!("{:?}", ws.connection()));
        put("up to date", format!("{}", ws.is_up_to_date()));
        put("me", format!("{:?} {:?}", ws.me(), ws.my_status()));
        for u in ["uD0", "uD4", "bob"] {
            put(u, format!("{:?}", ws.presence().get(u)));
        }
        put("sections", format!("{:?}", s.sidebar.sections));
        put("kept", s.sidebar.kept());
        put(
            "active",
            format!("{:?} {:?}", s.active_room, s.rooms.keys()),
        );
        put("read", self.read_state());
        put("marked", format!("{:?}", rv.map(|r| r.marked().0)));
        put("entries", format!("{:?}", self.entries()));
        put("shown", format!("{:?}", self.shown.lock().unwrap()));
        put("tray", format!("{:?}", self.app.desktop.tray.state()));
        put("totals", format!("{:?}", self.app.last_unread));
        put("signed in", format!("{}", s.is_logged_in()));
        put("toasts", format!("{}", self.app.toasts.len()));
        all.sort();
        all
    }
}

fn names(rooms: usize) -> impl Iterator<Item = String> {
    (0..rooms).map(|i| format!("{}{i}", if i % 4 == 0 { "D" } else { "C" }))
}

#[track_caller]
fn assert_same(one: &Rig, lots: &Rig, what: &str) {
    let (a, b) = (one.state(), lots.state());
    for (a, b) in a.iter().zip(&b) {
        assert_eq!(a, b, "{what}");
    }
    assert_eq!(a.len(), b.len(), "{what}");
}

/// Applies `events` one by one to one app and as one lot to the other.
#[track_caller]
fn both(events: &[ServerEvent]) -> (Rig, Rig) {
    let (mut one, mut lot) = (Rig::new(8), Rig::new(8));
    for e in events {
        one.one(e.clone());
    }
    lot.lot(events.to_vec());
    for r in [&mut one, &mut lot] {
        r.answer_marks();
    }
    (one, lot)
}

fn new_topic(rid: &str, s: i64) -> ServerEvent {
    let mut room = room_of(rid, rid, counted(rid, s, 0).t);
    (room.updated_at, room.lm) = (at(s), at(s));
    room.topic = Some(format!("topic {s}"));
    event(SessionEvent::RoomChanged {
        kind: ChangeKind::Updated,
        room: Box::new(room),
    })
}

struct Dice(u64);

impl Dice {
    fn next(&mut self, n: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        (self.0 >> 33) % n
    }
}

/// One event of any kind at second `s`.
fn any_event(d: &mut Dice, s: i64) -> ServerEvent {
    let rid = match d.next(3) {
        0 => names(8).nth(d.next(8) as usize).unwrap(),
        _ => "R1".into(),
    };
    let id = format!("m{}", s - d.next(6) as i64);
    let changed = || Some(at(s).unwrap());
    match d.next(28) {
        0..=5 => {
            let mut sub = counted(&rid, s, d.next(3));
            sub.ls = at(s - d.next(8) as i64).filter(|_| d.next(4) > 0);
            if rid == "R1" && d.next(3) == 0 {
                sub.tunread = Some(vec!["H".into()]);
            }
            sub.alert |= sub.tunread.is_some();
            sub_event(sub)
        }
        6..=10 => told(&rid, &format!("m{s}"), s, None),
        11 | 12 => told("R1", &format!("m{s}"), s, Some("H")),
        13 => told("R1", &id, s, None),
        14 | 15 => deleted("R1", &id),
        16 | 17 => notified(&rid, &id),
        18 => status(["uD0", "uD4", "bob", "me"][d.next(4) as usize], {
            [UserStatus::Online, UserStatus::Away][d.next(2) as usize]
        }),
        19 => {
            let kind = [ChangeKind::Removed, ChangeKind::Inserted][d.next(2) as usize];
            let rid = if rid == "R1" { "C1".into() } else { rid };
            kind_event(kind, counted(&rid, s, 1))
        }
        20 => new_topic(&rid, s),
        21 => event(SessionEvent::MessagesDeletedBulk(Box::new(BulkDelete {
            rid,
            ids: Some(vec![id, format!("m{}", s - 7)]),
            ..Default::default()
        }))),
        22 => event(SessionEvent::MessagesRead {
            rid,
            until: changed(),
            tmid: None,
        }),
        23 => event(SessionEvent::Connection(match d.next(2) {
            0 => Conn::Connected,
            _ => Conn::Reconnecting {
                attempt: 1,
                retry_in: std::time::Duration::from_secs(1),
                reason: "gone".into(),
                failure: None,
            },
        })),
        24 => setting("Message_GroupingPeriod", json!(d.next(600))),
        25 => event(SessionEvent::UserNameChanged {
            uid: "bob".into(),
            username: Some("bob".into()),
            name: Some(format!("Bob {s}")),
            username_over: false,
            name_cut: false,
        }),
        26 => event(SessionEvent::Resync {
            reason: match d.next(2) {
                0 => ResyncReason::Reconnected,
                _ => ResyncReason::Lagged {
                    stream: "x".into(),
                    dropped: 1,
                },
            },
            complete: true,
        }),
        _ => match d.next(6) {
            0 => event(SessionEvent::Degraded { streams: vec![] }),
            1 => event(SessionEvent::AvatarUpdated {
                username: Some("bob".into()),
                rid: None,
                etag: None,
            }),
            2 => event(SessionEvent::UserActivity {
                rid,
                username: "bob".into(),
                activities: vec!["user-typing".into()],
                tmid: None,
            }),
            3 => match told(&rid, &format!("e{s}"), s, None) {
                ServerEvent::Event(e) => match *e {
                    SessionEvent::Message { message, .. } => {
                        event(SessionEvent::EphemeralMessage(message))
                    }
                    _ => unreachable!(),
                },
                _ => unreachable!(),
            },
            4 => event(SessionEvent::UserDeleted {
                uid: "eve".into(),
                message_erasure_type: Some("Delete".into()),
                replace_by_user: None,
            }),
            _ => event(SessionEvent::RolesChanged(Box::new(
                rocketchat::session::RoleAssignment {
                    kind: "added".into(),
                    role: "moderator".into(),
                    user: None,
                    scope: Some(rid),
                },
            ))),
        },
    }
}

/// Any events in any lots: the same rooms, messages, lists, read marks,
/// notifications and badge as one by one.
#[tokio::test]
async fn lots_of_any_events_leave_the_same_state() {
    for seed in 1..=60 {
        let mut d = Dice(seed * 7919);
        let (mut one, mut lots) = (Rig::new(8), Rig::new(8));
        let mut s = 10;
        for round in 0..6 {
            let n = 1 + d.next(LOT_MAX as u64) as i64;
            let events: Vec<_> = (0..n).map(|i| any_event(&mut d, s + i)).collect();
            s += n;
            // By itself: a view hears of it with its next change, here at once.
            let receipts = setting("Message_Read_Receipt_Enabled", json!(d.next(2) == 0));
            let focused = d.next(3) > 0;
            for r in [&mut one, &mut lots] {
                r.one(receipts.clone());
                r.one(new_topic("R1", s));
                r.answer_marks();
                r.update(Message::WindowFocused(focused));
            }
            for e in &events {
                one.one(e.clone());
            }
            lots.lot(events.clone());
            for r in [&mut one, &mut lots] {
                r.answer_marks();
                if round % 2 == 0 {
                    r.draw();
                }
            }
            let kinds: Vec<_> = events.iter().map(brief).collect();
            let what = format!("seed {seed} round {round}: {kinds:#?}");
            assert_same(&one, &lots, &what);
            // What changed since the last pass counts here, not since the last
            // event: a listed thread may be marked up to a newer reply.
            assert!(lots.marked().1 >= one.marked().1, "{what}");
        }
        assert!(!one.shown.lock().unwrap().is_empty());
    }
}

fn brief(e: &ServerEvent) -> String {
    match e {
        ServerEvent::Event(e) => match &**e {
            SessionEvent::SubscriptionChanged { kind, sub } => format!(
                "sub {kind:?} {} unread {} ls {:?} threads {:?}",
                sub.rid, sub.unread, sub.ls, sub.tunread
            ),
            SessionEvent::Message { message: m, .. } => {
                format!("message {} {} {:?}", m.rid, m.id, m.tmid)
            }
            e => format!("{e:?}").chars().take(150).collect(),
        },
        e => format!("{e:?}"),
    }
}

/// "Mark all read": the lists are computed once per lot, and the end is the
/// same.
#[tokio::test]
async fn a_burst_of_subscriptions_computes_the_lists_once_per_lot() {
    let (mut one, mut lots) = (Rig::new(100), Rig::new(100));
    let unread: Vec<_> = names(100).map(|r| sub_event(counted(&r, 1, 2))).collect();
    let read: Vec<_> = names(100)
        .map(|r| {
            let ls = at(2);
            sub_event(Subscription {
                ls,
                ..counted(&r, 2, 0)
            })
        })
        .collect();
    for events in [unread, read] {
        let (before_one, before) = (one.computed(), lots.computed());
        for e in &events {
            one.one(e.clone());
        }
        for lot in events.chunks(LOT_MAX) {
            lots.lot(lot.to_vec());
        }
        assert_eq!(one.computed() - before_one, 100);
        assert_eq!(lots.computed() - before, 2);
        assert_same(&one, &lots, "marked");
    }
}

/// What follows a sign-out in its lot is dropped, and what was learnt before
/// it is saved first.
#[tokio::test]
async fn a_sign_out_ends_its_lot() {
    for out in [
        event(SessionEvent::LoggedOut {
            reason: "gone".into(),
        }),
        event(SessionEvent::ForceLogout { session_id: None }),
    ] {
        let mut rig = Rig::new(8);
        rig.lot(vec![
            notified("C1", "m1"),
            out,
            notified("C2", "m2"),
            event(SessionEvent::Connection(Conn::Connected)),
            sub_event(counted("C3", 5, 3)),
        ]);
        let s = &rig.app.servers[&rig.sid];
        assert!(s.credentials.is_none() && s.login.is_some());
        assert_eq!(s.workspace.rooms().len(), 0);
        assert_eq!(rig.shown.lock().unwrap().len(), 1);
    }
}

/// The rooms seen encrypted are kept over a sign-out of the same lot.
#[tokio::test]
async fn what_was_learnt_before_a_sign_out_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let mut rig = Rig::new(8);
    rig.app.kept_rooms = Some(crate::e2e::kept::KeptRooms::new(dir.path()));
    let entry = rig.app.config.server_mut(&rig.sid).unwrap();
    entry.user_id = Some("me".into());
    rig.update(Message::Noop);
    let mut room = room_of("C1", "C1", RoomType::Channel);
    (room.encrypted, room.updated_at) = (Some(true), at(1));
    rig.lot(vec![
        event(SessionEvent::RoomChanged {
            kind: ChangeKind::Updated,
            room: Box::new(room),
        }),
        event(SessionEvent::LoggedOut {
            reason: "gone".into(),
        }),
    ]);
    rig.app.kept_rooms.as_ref().unwrap().finish();
    let entry = rig.app.config.server(&rig.sid).unwrap();
    assert!(entry.encrypted_rooms_kept);
}

/// A lot of a session that is over, and the rest of one whose session ended
/// within it, are dropped; the token goes with them.
#[tokio::test]
async fn a_new_generation_drops_the_old_lot() {
    let mut rig = Rig::new(8);
    let (tx, mut applied) = tokio::sync::oneshot::channel();
    let mut lot = crate::session::Lot::from(vec![sub_event(counted("C1", 1, 4))]);
    lot.token = Some(crate::session::LotToken::new(tx));
    let old = rig.generation;
    rig.app.servers.get_mut(&rig.sid).unwrap().generation += 1;
    rig.update(Message::Server(rig.sid.clone(), old, lot));
    let ws = &rig.app.servers[&rig.sid].workspace;
    assert_eq!(ws.subscription("C1").unwrap().unread, 0);
    let closed = applied.try_recv();
    assert_eq!(
        closed,
        Err(tokio::sync::oneshot::error::TryRecvError::Closed)
    );
}

/// A room left and joined again within a lot is a new one: its view closes.
#[tokio::test]
async fn a_room_removed_and_added_again_closes_its_view() {
    let gone = || kind_event(ChangeKind::Removed, counted("R1", 1, 0));
    let back = || kind_event(ChangeKind::Inserted, counted("R1", 2, 1));
    let (one, lot) = both(&[gone(), back(), told("R1", "m3", 3, None)]);
    assert_same(&one, &lot, "removed and added");
    assert_eq!(lot.read_state(), "closed");
}

/// Read elsewhere and marked unread again: the open room keeps the mark.
#[tokio::test]
async fn an_unread_mark_made_elsewhere_survives_its_lot() {
    let read = Subscription {
        ls: at(5),
        ..counted("R1", 5, 0)
    };
    let (one, lot) = both(&[
        sub_event(counted("R1", 3, 1)),
        told("R1", "m3", 3, None),
        sub_event(read),
        sub_event(counted("R1", 6, 1)),
    ]);
    assert_eq!(lot.marked(), one.marked());
    assert_same(&one, &lot, "marked unread");
}

/// The room is marked unread elsewhere from a message on that was on screen:
/// what came after it in the lot was not, and is not read with it.
#[tokio::test]
async fn what_comes_with_an_unread_mark_is_not_read_unseen() {
    let (mut one, mut lot) = (Rig::new(8), Rig::new(8));
    let events = [
        told("R1", "m4", 4, None),
        sub_event(Subscription {
            ls: at(2),
            ..counted("R1", 5, 2)
        }),
        status("bob", UserStatus::Away),
    ];
    for r in [&mut one, &mut lot] {
        r.one(told("R1", "m3", 3, None));
        r.draw();
        r.answer_marks();
    }
    for e in &events {
        one.one(e.clone());
    }
    lot.lot(events.to_vec());
    assert_eq!(lot.marked(), one.marked());
    assert!(lot.marked().0 < Some(T0 + 4000));
    assert_same(&one, &lot, "unread from what was seen");
}

/// A message that came and went on screen was read all the same.
#[tokio::test]
async fn a_message_deleted_in_its_lot_was_read() {
    let unseen = Subscription {
        ls: None,
        ..counted("R1", 3, 1)
    };
    let (one, lot) = both(&[
        sub_event(unseen),
        told("R1", "m3", 3, None),
        deleted("R1", "m3"),
        told("R1", "m4", 4, Some("H")),
        deleted("R1", "H"),
    ]);
    assert_eq!(lot.marked(), one.marked());
    assert_eq!(lot.marked().0, Some(T0 + 3000));
    assert_same(&one, &lot, "deleted");
}

/// A notification of a room that was read and got unread again within a lot
/// closes like one by one.
#[tokio::test]
async fn a_notification_closes_when_its_room_was_read_in_the_lot() {
    let read = Subscription {
        ls: at(2),
        ..counted("C1", 2, 0)
    };
    let (one, lot) = both(&[
        notified("C1", "m1"),
        sub_event(counted("C1", 1, 1)),
        sub_event(read),
        sub_event(counted("C1", 3, 1)),
    ]);
    assert_eq!(lot.entries(), Vec::<String>::new());
    assert_same(&one, &lot, "read and unread");
}

/// A reconnect within a lot is seen as one (the "away" state is sent again).
#[tokio::test]
async fn a_reconnect_within_a_lot_is_seen() {
    let down = || {
        event(SessionEvent::Connection(Conn::Reconnecting {
            attempt: 1,
            retry_in: std::time::Duration::from_secs(1),
            reason: "gone".into(),
            failure: None,
        }))
    };
    let up = || event(SessionEvent::Connection(Conn::Connected));
    let mut rig = Rig::new(8);
    let away = |r: &mut Rig| {
        let ws = &r.app.servers[&r.sid].workspace;
        let idle = std::time::Duration::from_secs(36_000);
        r.app.desktop.idle_calls(idle, [(&r.sid, ws)]).len()
    };
    assert_eq!(away(&mut rig), 1);
    assert_eq!(away(&mut rig), 0, "sent already");
    rig.lot(vec![down(), up(), status("bob", UserStatus::Away)]);
    assert_eq!(away(&mut rig), 1);
}

/// Omnichannel switched on: the next event of the lot already counts for it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn omnichannel_switched_on_takes_the_next_inquiry() {
    use rocketchat::models::{
        AgentStatus, Inquiry, InquiryEventKind, InquiryStatus, RoutingConfig,
    };
    use rocketchat::session::OmnichannelEvent;
    use rustket_core::Change;
    let mut live = super::dm_reply_tests::Live::start(RoomType::Channel).await;
    let s = live.server();
    s.omni.state.set_routing(Some(RoutingConfig {
        show_queue: true,
        ..Default::default()
    }));
    let mut me = s.workspace.me().unwrap().clone();
    me.roles = Some(vec!["livechat-agent".into()]);
    me.status_livechat = Some(AgentStatus::Available);
    s.workspace.apply_me(me);
    for id in ["view-l-room", "view-livechat-queue"] {
        let p = rocketchat::models::Permission {
            id: id.into(),
            roles: vec!["livechat-agent".into()],
            updated_at: None,
        };
        s.workspace.apply_permission(Change::Inserted, p);
    }
    let (sid, generation) = (live.sid.clone(), live.server().generation);
    let _ = live.app.update(Message::Noop);
    let inquiry = Inquiry {
        id: "i1".into(),
        rid: "l1".into(),
        name: "Visitor".into(),
        status: InquiryStatus::Queued,
        ts: at(1),
        updated_at: at(1),
        ..Default::default()
    };
    let lot = vec![
        setting("Livechat_enabled", json!(true)),
        event(SessionEvent::Omnichannel(OmnichannelEvent::InquiryQueue {
            key: "public".into(),
            kind: InquiryEventKind::Added,
            inquiry: Box::new(inquiry),
        })),
    ];
    let _ = live
        .app
        .update(Message::Server(sid, generation, lot.into()));
    assert_eq!(live.server().omni.state.queue.items().len(), 1);
}

/// The view of a room that went takes no part in what follows.
#[tokio::test]
async fn a_notification_after_a_removal_finds_the_room_closed() {
    let (one, lot) = both(&[
        kind_event(ChangeKind::Removed, counted("R1", 1, 0)),
        notified("R1", "m2"),
        status("bob", UserStatus::Away),
    ]);
    assert_same(&one, &lot, "removed, then notified");
    assert_eq!(lot.shown.lock().unwrap().len(), 1);
}
