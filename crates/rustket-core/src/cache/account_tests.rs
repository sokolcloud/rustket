#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::cell::Cell;

use rocketchat::RcDate;
use rocketchat::models::{Paginated, RoomType, Subscription};
use tempfile::TempDir;

use super::*;
use crate::cache::CacheDb;
use crate::config::ThreadsMode;
use crate::sync::InitialData;
use crate::test_util::{me, msg, room, sub, ts};
use crate::workspace::Change;

const UID: &str = "me";
/// Longest wait for the cache worker in these tests.
const WAIT: Duration = Duration::from_secs(10);

fn m(id: &str, rid: &str, ms: i64) -> RcMessage {
    msg(id, rid, ms, "u2")
}

fn reply(id: &str, rid: &str, tmid: &str, ms: i64) -> RcMessage {
    RcMessage {
        tmid: Some(tmid.into()),
        ..m(id, rid, ms)
    }
}

fn parent(id: &str, rid: &str, ms: i64) -> RcMessage {
    RcMessage {
        tcount: Some(1),
        tlm: Some(ts(ms + 1)),
        ..m(id, rid, ms)
    }
}

/// The initial load: subscribed rooms `rids`.
fn load_initial(ws: &mut Workspace, rids: &[&str]) {
    ws.apply_initial(InitialData {
        me: me(UID, UID),
        subscriptions: rids.iter().map(|r| sub(r, r, RoomType::Channel)).collect(),
        rooms: rids.iter().map(|r| room(r, r, RoomType::Channel)).collect(),
        next_since: Some(ts(1)),
        ..Default::default()
    });
}

fn live_ws(rids: &[&str]) -> Workspace {
    let mut ws = Workspace::new();
    load_initial(&mut ws, rids);
    ws
}

/// Rooms `rids` as an earlier run left them.
fn cached_rooms(rids: &[&str]) -> CachedState {
    CachedState {
        me: Some(me(UID, UID)),
        subscriptions: rids.iter().map(|r| sub(r, r, RoomType::Channel)).collect(),
        rooms: rids.iter().map(|r| room(r, r, RoomType::Channel)).collect(),
        saved_at: Some(1_234),
        ..Default::default()
    }
}

/// Opens room `rid` and gives it its first page.
fn first_page(ws: &mut Workspace, rid: &str, page: Vec<RcMessage>) {
    ws.open_room(rid);
    let (cursor, ticket) = ws.begin_load_older_ticket(rid).unwrap();
    assert!(ws.finish_load_older_ticket(rid, ticket, cursor, Ok(page)));
    assert!(ws.timeline(rid).unwrap().pagination.loaded);
}

/// Opens thread `tmid` of `rid` and gives it its first page.
fn thread_page(ws: &mut Workspace, rid: &str, tmid: &str, page: Vec<RcMessage>) {
    ws.open_thread(rid, tmid);
    let (_, ticket) = ws.begin_load_thread_ticket(tmid).unwrap();
    let page = Paginated {
        count: page.len() as u64,
        total: page.len() as u64,
        raw_len: page.len(),
        items: page,
        ..Default::default()
    };
    assert!(ws.finish_load_thread_ticket(tmid, ticket, Ok(page)));
    assert!(ws.thread(tmid).unwrap().pagination.loaded);
}

fn keys(b: &Batch) -> Vec<TimelineKey> {
    b.timelines.iter().map(|t| t.key.clone()).collect()
}

fn ids(t: &CachedTimeline) -> Vec<&str> {
    t.messages.iter().map(|m| m.id.as_str()).collect()
}

/// A cache base directory with one server in it.
struct Fx {
    _tmp: TempDir,
    base: PathBuf,
    sid: ServerId,
    /// The server's cache directory.
    dir: PathBuf,
    purged: PurgedDirs,
}

impl Fx {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().join("offline");
        let sid = ServerId("s1".into());
        let dir = server_dir(&base, &sid);
        Self {
            _tmp: tmp,
            base,
            sid,
            dir,
            purged: PurgedDirs::default(),
        }
    }

    /// A pass for [`UID`] that asks to open; the open's result.
    async fn open(&self, c: &mut AccountCache) -> Result<Opened, String> {
        let Pass::Open(req) = c.pass(&self.base, &self.sid, Some(UID), None, &self.purged) else {
            panic!("asks to open");
        };
        CacheHandle::open(req.dir, req.user, req.preload)
            .await
            .map_err(|e| e.to_string())
    }

    /// A state with the cache of [`UID`] installed.
    async fn installed(&mut self, ws: &mut Workspace) -> AccountCache {
        let mut c = AccountCache::default();
        let r = self.open(&mut c).await;
        let out = c.opened(
            ws,
            UID.into(),
            Some(UID),
            r,
            Some(&self.dir),
            &mut self.purged,
        );
        assert!(matches!(out, OpenOutcome::Ready(_)));
        c
    }

    /// A second connection to the server's cache file.
    fn db(&self) -> CacheDb {
        CacheDb::open(&self.dir, UID).unwrap().0
    }
}

/// Waits until the writes queued on `c` so far are in the file.
fn flush(c: &AccountCache) {
    assert!(
        c.handle().unwrap().flush_blocking(WAIT),
        "queued writes done"
    );
}

/// Waits until `ok` holds (polling), at most [`WAIT`].
async fn wait_until(what: &str, mut ok: impl FnMut() -> bool) {
    let until = Instant::now() + WAIT;
    while !ok() {
        assert!(Instant::now() < until, "timed out waiting: {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

// --- Moved from the desktop's cache tests. ---

/// A timeline write takes the newest messages up to
/// [`FLUSH_BYTES_PER_TIMELINE`] (at least the newest one), not all of
/// [`MESSAGES_PER_TIMELINE`] whatever they weigh; pending ones stay out.
#[test]
fn newest_stops_at_the_byte_budget_and_keeps_one() {
    let at = |id: &str, ms: i64, mib: u32| RcMessage {
        id: id.into(),
        rid: "r".into(),
        ts: rocketchat::RcDate::from_millis(ms),
        weight: mib * 1024 * 1024,
        ..Default::default()
    };
    let mut t = Timeline::new_room("r");
    t.extend((0..10).map(|n| at(&format!("m{n}"), 1000 + n, 3)));
    t.insert_pending(at("p", 5000, 30));
    let ids: Vec<String> = newest(&t).into_iter().map(|m| m.id).collect();
    assert_eq!(ids, ["m5", "m6", "m7", "m8", "m9"]);
    t.extend([at("big", 2000, 40)]);
    let ids: Vec<String> = newest(&t).into_iter().map(|m| m.id).collect();
    assert_eq!(ids, ["big"]);
    let mut light = Timeline::new_room("r");
    light.extend((0..150).map(|n| at(&format!("l{n}"), 1000 + n, 0)));
    assert_eq!(newest(&light).len(), MESSAGES_PER_TIMELINE);
}

/// The service copies are written when they change, in the batch of
/// the room rows that changed them, and with every full write; a row
/// that changes without changing them (the room turned unreadable)
/// leaves the stored copies alone.
#[test]
fn service_copies_go_out_with_the_rows_that_changed_them() {
    use crate::workspace::Change;
    use rocketchat::models::{RoomType, ServiceFields, Subscription, UserRef};
    let me = UserRef {
        id: "me".into(),
        username: Some("me".into()),
        name: None,
    };
    let mut user = rocketchat::models::User {
        id: "me".into(),
        username: Some("me".into()),
        ..Default::default()
    };
    user.settings = serde_json::from_value(serde_json::json!({
        "preferences": { "dontAskAgainList": [
            { "action": "rustket-service-room:svc", "label": "Rustket sync" },
        ] },
    }))
    .unwrap();
    let fields = ServiceFields::new("me");
    let svc = |readable: bool| {
        let cf = readable.then(|| fields.to_custom_fields());
        let mut sub = Subscription {
            id: "sub-svc".into(),
            rid: "svc".into(),
            name: "rustket-sync-me".into(),
            t: RoomType::Private,
            u: me.clone(),
            roles: Some(vec!["owner".into()]),
            custom_fields: cf.clone(),
            ..Default::default()
        };
        sub.bounded.custom_fields_dropped = !readable;
        let mut room = rocketchat::models::Room {
            id: "svc".into(),
            t: RoomType::Private,
            u: Some(me.clone()),
            users_count: Some(1),
            custom_fields: cf,
            ..Default::default()
        };
        room.bounded.custom_fields_dropped = !readable;
        (sub, room)
    };
    let mut ws = Workspace::new();
    ws.apply_me(user);
    ws.take_changes();
    let (sub, room) = svc(true);
    ws.apply_subscription(Change::Inserted, sub);
    ws.apply_room(Change::Inserted, room);
    let mut batch = Batch::default();
    collect_documents(&ws, false, &mut batch);
    assert_eq!(
        batch.service_copies,
        Some(vec![("svc".into(), fields.clone())])
    );
    assert!(
        batch
            .rooms
            .iter()
            .any(|(rid, s, _)| rid == "svc" && s.is_some())
    );
    ws.take_changes();
    let (sub, room) = svc(false);
    ws.apply_subscription(Change::Updated, sub);
    ws.apply_room(Change::Updated, room);
    assert!(ws.service_data_unreadable());
    let mut batch = Batch::default();
    collect_documents(&ws, false, &mut batch);
    assert!(batch.rooms.iter().any(|(rid, _, _)| rid == "svc"));
    assert_eq!(batch.service_copies, None);
    let mut batch = Batch::default();
    collect_documents(&ws, true, &mut batch);
    assert!(batch.full.is_some());
    assert_eq!(batch.service_copies.map(|c| c.len()), Some(1));
}

/// Writing everything again forgets what Later wrote: the next Later
/// write is whole, not a delta.
#[test]
fn writing_all_again_rewrites_later_in_full() {
    let ws = live_ws(&["a"]);
    let mut c = AccountCache::default();
    c.later_keys.insert("gone".into(), 1);
    c.captured.insert(TimelineKey::room("a"), ((1, 1), 1));
    c.rewrite_all();
    assert!(c.needs_full && c.captured.is_empty());
    let l = later_write(&ws, &mut c.later_keys, false);
    assert!(!l.delta, "a full Later write, not a delta");
    assert!(l.removed.is_empty());
}

fn thread_parent(id: &str, tcount: u64) -> RcMessage {
    RcMessage {
        id: id.into(),
        rid: "a".into(),
        ts: RcDate::from_millis(1),
        tlm: RcDate::from_millis(10),
        tcount: Some(tcount),
        replies: Some(vec!["me".into()]),
        updated_at: RcDate::from_millis(tcount as i64),
        ..Default::default()
    }
}

/// The thread data is written once live, when its revision changed, at
/// most every minute (right away with a full write); only with a producer,
/// and without one its timing is left alone. (The desktop keeps a copy
/// with its own producer.)
#[test]
fn thread_data_is_written_live_and_throttled() {
    let mut ws = Workspace::new();
    ws.set_thread_config(ThreadsMode::UnreadKept, [("a", "k")]);
    let mut c = AccountCache::default();
    let made = Cell::new(0);
    let producer = |_: &Workspace| {
        made.set(made.get() + 1);
        CachedThreads {
            parents: vec![thread_parent("k", 1)],
            ..Default::default()
        }
    };
    let collect = |c: &mut AccountCache, ws: &Workspace, full: bool, at: Instant| {
        let mut batch = Batch::default();
        collect_threads(ws, c, &producer, full, at, &mut batch);
        batch.threads
    };
    let t0 = Instant::now();
    let min = |m: u64| t0 + Duration::from_secs(m * 60);
    assert!(collect(&mut c, &ws, true, t0).is_none(), "not live yet");
    load_initial(&mut ws, &["a"]);
    // Without a producer: nothing, and the timing is untouched.
    assert!(c.collect(&ws, t0, None).threads.is_none());
    assert!(c.threads_rev.is_none() && c.threads_written.is_none());
    assert!(collect(&mut c, &ws, false, t0).is_some(), "first live pass");
    assert!(
        collect(&mut c, &ws, false, min(5)).is_none(),
        "nothing changed"
    );
    ws.apply_thread_parents(vec![thread_parent("k", 1)]);
    let at = min(5);
    assert!(collect(&mut c, &ws, false, at).is_some());
    ws.apply_thread_parents(vec![thread_parent("k", 2)]);
    assert!(collect(&mut c, &ws, false, at).is_none(), "throttled");
    assert!(collect(&mut c, &ws, true, at).is_some(), "a full write");
    // A change marked after this pass took the pending changes (the
    // thread config is applied after the cache pass) is still seen.
    ws.take_changes();
    ws.set_thread_config(ThreadsMode::UnreadKept, [("a", "k"), ("a", "k2")]);
    ws.take_changes();
    assert!(collect(&mut c, &ws, false, min(7)).is_some());
    assert!(collect(&mut c, &ws, false, min(9)).is_none());
    assert_eq!(made.get(), 4, "made only for the writes");
}

// --- The rules at the core's API. ---

/// A pass: nothing while signed out; the first one for an account asks to
/// open (its directory, the room to read with it) and drops everything the
/// state held; nothing while it opens; a failed open is not tried again for
/// that account; another account asks to open again.
#[tokio::test(flavor = "multi_thread")]
async fn a_pass_opens_once_per_account_and_not_again_after_a_failure() {
    let mut fx = Fx::new();
    let mut ws = Workspace::new();
    let mut c = AccountCache::default();
    assert!(matches!(
        c.pass(&fx.base, &fx.sid, None, None, &fx.purged),
        Pass::SignedOut
    ));
    assert!(!c.is_opening());
    let Pass::Open(req) = c.pass(&fx.base, &fx.sid, Some(UID), Some("r1"), &fx.purged) else {
        panic!("asks to open");
    };
    assert_eq!(req.dir, fx.dir);
    assert_eq!(req.user, UID);
    assert_eq!(req.preload, Some(TimelineKey::room("r1")));
    assert!(c.is_opening());
    assert!(matches!(
        c.pass(&fx.base, &fx.sid, Some(UID), None, &fx.purged),
        Pass::Opening
    ));
    let out = c.opened(
        &mut ws,
        UID.into(),
        Some(UID),
        Err("boom".into()),
        Some(&fx.dir),
        &mut fx.purged,
    );
    assert!(matches!(out, OpenOutcome::Failed(ref e) if e == "boom"));
    assert!(c.open_failed() && !c.is_opening() && !c.is_open());
    for _ in 0..2 {
        assert!(matches!(
            c.pass(&fx.base, &fx.sid, Some(UID), None, &fx.purged),
            Pass::Failed
        ));
    }

    // Another account: opened again, nothing of the old state kept.
    assert!(matches!(
        c.pass(&fx.base, &fx.sid, Some("other"), None, &fx.purged),
        Pass::Open(_)
    ));
    assert!(!c.open_failed() && c.is_opening());
    let r = CacheHandle::open(fx.dir.clone(), "other".into(), None)
        .await
        .map_err(|e| e.to_string());
    let out = c.opened(
        &mut ws,
        "other".into(),
        Some("other"),
        r,
        Some(&fx.dir),
        &mut fx.purged,
    );
    assert!(matches!(out, OpenOutcome::Ready(_)));
    assert!(matches!(
        c.pass(&fx.base, &fx.sid, Some("other"), None, &fx.purged),
        Pass::Ready { rewrote: false }
    ));
    c.captured.insert(TimelineKey::room("a"), ((1, 1), 1));
    c.seed_asked.insert((TimelineKey::room("a"), (1, 1)));
    c.later_keys.insert("m1".into(), 1);
    c.threads_rev = Some(1);
    assert!(matches!(
        c.pass(&fx.base, &fx.sid, Some(UID), None, &fx.purged),
        Pass::Open(_)
    ));
    assert!(!c.is_open() && c.saved_at().is_none() && !c.needs_full);
    assert!(c.captured.is_empty() && c.seed_asked.is_empty() && c.later_keys.is_empty());
    assert!(c.threads_rev.is_none());
}

/// After a failed write the next pass says so and the rules write
/// everything again: documents in full and every loaded timeline.
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_write_makes_the_next_pass_write_everything_again() {
    let mut fx = Fx::new();
    let mut ws = live_ws(&["a"]);
    first_page(&mut ws, "a", vec![m("m1", "a", 10_000)]);
    ws.take_changes();
    let mut c = fx.installed(&mut ws).await;
    let pass = |c: &mut AccountCache| c.pass(&fx.base, &fx.sid, Some(UID), None, &fx.purged);
    assert!(matches!(pass(&mut c), Pass::Ready { rewrote: false }));
    let b = c.collect(&ws, Instant::now(), None);
    assert!(b.full.is_some(), "opened after the initial load");
    assert_eq!(keys(&b), [TimelineKey::room("a")]);
    c.write(b);
    assert!(matches!(pass(&mut c), Pass::Ready { rewrote: false }));
    assert!(c.collect(&ws, Instant::now(), None).is_empty());

    c.handle().unwrap().fail_write();
    assert!(matches!(pass(&mut c), Pass::Ready { rewrote: true }));
    let b = c.collect(&ws, Instant::now(), None);
    assert!(b.full.is_some(), "written again in full");
    assert_eq!(keys(&b), [TimelineKey::room("a")]);
    assert!(matches!(pass(&mut c), Pass::Ready { rewrote: false }));
}

/// Nothing is collected before the workspace is live (the full write
/// waits for it); then documents follow the changes the caller has not
/// taken yet.
#[test]
fn documents_are_collected_once_live_from_the_pending_changes() {
    let mut ws = Workspace::new();
    let mut c = AccountCache {
        needs_full: true,
        ..Default::default()
    };
    ws.apply_subscription(Change::Inserted, sub("a", "a", RoomType::Channel));
    ws.apply_room(Change::Inserted, room("a", "a", RoomType::Channel));
    first_page(&mut ws, "a", vec![m("m1", "a", 10_000)]);
    assert!(c.collect(&ws, Instant::now(), None).is_empty(), "not live");
    assert!(c.needs_full, "kept for the first live pass");
    ws.take_changes();
    load_initial(&mut ws, &["a", "b"]);
    ws.take_changes();
    let b = c.collect(&ws, Instant::now(), None);
    assert!(b.full.is_some(), "the full write");
    assert!(!c.needs_full);
    assert!(
        c.collect(&ws, Instant::now(), None).is_empty(),
        "nothing changed"
    );
    let unread = |rid: &str, n: u64| Subscription {
        unread: n,
        ..sub(rid, rid, RoomType::Channel)
    };
    ws.apply_subscription(Change::Updated, unread("b", 5));
    let b = c.collect(&ws, Instant::now(), None);
    assert!(b.full.is_none());
    assert_eq!(
        b.rooms
            .iter()
            .map(|(rid, ..)| rid.as_str())
            .collect::<Vec<_>>(),
        ["b"]
    );
    ws.apply_subscription(Change::Updated, unread("b", 7));
    ws.take_changes();
    assert!(
        c.collect(&ws, Instant::now(), None).is_empty(),
        "a taken change"
    );

    // Shown from the cache, with a sync time (a delta): not live.
    let mut ws = Workspace::new();
    assert!(ws.apply_cached(cached_rooms(&["a"])));
    ws.apply_delta(crate::sync::DeltaData {
        next_since: Some(ts(1)),
        ..Default::default()
    });
    assert!(ws.last_sync().is_some() && ws.from_cache());
    ws.apply_subscription(Change::Updated, unread("a", 9));
    let mut c = AccountCache::default();
    assert!(
        c.collect(&ws, Instant::now(), None).is_empty(),
        "the cache is shown"
    );
}

/// Loaded timelines of joined rooms (and loaded threads, with their parent)
/// are collected when their instance or version changed; pending messages
/// stay out; unloaded and previewed rooms never. A full write takes every
/// loaded room timeline but no thread timeline.
#[test]
fn timelines_are_collected_by_instance_and_version() {
    let mut ws = live_ws(&["a", "b", "c"]);
    let mut c = AccountCache::default();
    let now = Instant::now();
    assert!(c.collect(&ws, now, None).full.is_some());
    ws.take_changes();
    first_page(
        &mut ws,
        "a",
        vec![m("m1", "a", 10_000), parent("t1", "a", 11_000)],
    );
    let pending = ws.new_local_message("a", "pending text", None, false);
    ws.add_pending(pending);
    thread_page(&mut ws, "a", "t1", vec![reply("r1", "a", "t1", 12_000)]);
    ws.open_room("c");
    ws.apply_message(m("c1", "c", 13_000));
    first_page(&mut ws, "p", vec![m("p1", "p", 14_000)]);
    let b = c.collect(&ws, now, None);
    ws.take_changes();
    let mut got = keys(&b);
    got.sort();
    assert_eq!(
        got,
        [TimelineKey::room("a"), TimelineKey::thread("a", "t1")]
    );
    let room_a = b.timelines.iter().find(|t| t.key.tmid.is_none()).unwrap();
    assert_eq!(ids(room_a), ["m1", "t1"], "pending excluded");
    let thread = b.timelines.iter().find(|t| t.key.tmid.is_some()).unwrap();
    assert_eq!(thread.parent.as_ref().map(|p| p.id.as_str()), Some("t1"));

    // Changed, same instance and version: not again.
    ws.open_room("a");
    assert!(ws.pending_changes().timelines.contains("a"));
    assert!(keys(&c.collect(&ws, now, None)).is_empty());
    ws.take_changes();
    // A new message: again.
    ws.apply_message(m("m2", "a", 30_000));
    let b = c.collect(&ws, now, None);
    ws.take_changes();
    assert_eq!(ids(&b.timelines[0]), ["m1", "t1", "m2"]);
    // Another instance at the same version: again.
    first_page(&mut ws, "b", vec![m("b1", "b", 10_000)]);
    assert_eq!(keys(&c.collect(&ws, now, None)), [TimelineKey::room("b")]);
    ws.take_changes();
    let first = ws.timeline("b").map(|t| (t.epoch(), t.version())).unwrap();
    ws.close_room("b");
    first_page(&mut ws, "b", vec![m("b1", "b", 10_000)]);
    let second = ws.timeline("b").map(|t| (t.epoch(), t.version())).unwrap();
    assert!(
        first.0 != second.0 && first.1 == second.1,
        "{first:?} {second:?}"
    );
    assert_eq!(keys(&c.collect(&ws, now, None)), [TimelineKey::room("b")]);
    ws.take_changes();

    // A full write: the room timelines, not the thread's.
    c.rewrite_all();
    let b = c.collect(&ws, now, None);
    assert!(b.full.is_some());
    let mut got = keys(&b);
    got.sort();
    assert_eq!(got, [TimelineKey::room("a"), TimelineKey::room("b")]);
}

/// Later's data is collected once live, when it changed, at most every
/// minute (right away with a full write); after the first write only the
/// messages that changed and the ids gone.
#[test]
fn later_is_collected_when_changed_at_most_every_minute_and_as_a_delta() {
    let later = |ws: &Workspace, c: &mut AccountCache, full: bool, now: Instant| {
        let mut batch = Batch::default();
        collect_later(ws, c, full, now, &mut batch);
        batch.later
    };
    let sorted = |l: &CachedLater| {
        let mut ids: Vec<String> = l.messages.iter().map(|m| m.id.clone()).collect();
        ids.sort();
        ids
    };
    let mut ws = Workspace::new();
    ws.set_later_tracking(true);
    let mut c = AccountCache::default();
    let t0 = Instant::now();
    let at = |secs: u64| t0 + Duration::from_secs(secs);
    assert!(later(&ws, &mut c, true, at(0)).is_none(), "not live");
    load_initial(&mut ws, &["a"]);
    ws.set_message_starred(&m("m1", "a", 1_000), true);
    let l = later(&ws, &mut c, false, at(0)).unwrap();
    assert!(!l.delta);
    assert_eq!(sorted(&l), ["m1"]);
    assert!(later(&ws, &mut c, false, at(120)).is_none(), "unchanged");
    ws.set_message_starred(&m("m2", "a", 2_000), true);
    let l = later(&ws, &mut c, false, at(120)).unwrap();
    assert!(l.delta);
    assert_eq!(sorted(&l), ["m2"]);
    ws.set_message_starred(&m("m3", "a", 3_000), true);
    assert!(
        later(&ws, &mut c, false, at(150)).is_none(),
        "within a minute"
    );
    let l = later(&ws, &mut c, false, at(180)).unwrap();
    assert!(l.delta);
    assert_eq!(sorted(&l), ["m3"]);
    ws.set_message_starred(&m("m1", "a", 1_000), false);
    let l = later(&ws, &mut c, false, at(240)).unwrap();
    assert!(l.delta && l.messages.is_empty());
    assert_eq!(l.removed, ["m1"]);
    let l = later(&ws, &mut c, true, at(241)).unwrap();
    assert!(!l.delta, "a full write");
    assert_eq!(sorted(&l), ["m2", "m3"]);
}

/// While the cache is shown or the server is not connected, a timeline
/// opened without its first page (in the pending changes, not seeded) is
/// wanted once per instance; rows for an older instance seed nothing.
#[test]
fn seeds_are_wanted_once_per_instance_while_offline() {
    let mut ws = Workspace::new();
    assert!(ws.apply_cached(cached_rooms(&["a", "b"])));
    ws.apply_connection(ConnectionState::Connected);
    ws.take_changes();
    let mut c = AccountCache::default();
    let rows = |key: TimelineKey, parent: Option<RcMessage>, id: &str| CachedTimeline {
        messages: vec![match &key.tmid {
            Some(tmid) => reply(id, &key.rid, tmid, 5_000),
            None => m(id, &key.rid, 5_000),
        }],
        key,
        parent,
    };
    ws.open_room("a");
    ws.open_thread("a", "t1");
    let mut asks = c.seeds_wanted(&ws);
    ws.take_changes();
    asks.sort_by(|x, y| x.key.cmp(&y.key));
    assert_eq!(
        asks.iter().map(|a| a.key.clone()).collect::<Vec<_>>(),
        [TimelineKey::room("a"), TimelineKey::thread("a", "t1")]
    );
    assert!(apply_seed(
        &mut ws,
        &asks[0],
        rows(TimelineKey::room("a"), None, "c1")
    ));
    assert!(apply_seed(
        &mut ws,
        &asks[1],
        rows(
            TimelineKey::thread("a", "t1"),
            Some(parent("t1", "a", 4_000)),
            "r1"
        )
    ));
    assert!(ws.timeline("a").unwrap().has_seeded());
    assert!(ws.thread("t1").unwrap().messages().any(|m| m.id == "r1"));
    ws.open_room("a");
    assert!(c.seeds_wanted(&ws).is_empty(), "seeded");
    ws.take_changes();
    ws.open_room("b");
    assert_eq!(c.seeds_wanted(&ws).len(), 1);
    ws.open_room("b");
    assert!(c.seeds_wanted(&ws).is_empty(), "once per instance");
    ws.take_changes();
    ws.close_room("b");
    ws.open_room("b");
    let old = c.seeds_wanted(&ws);
    assert_eq!(old.len(), 1, "a new instance");
    ws.take_changes();
    ws.close_room("b");
    ws.open_room("b");
    assert!(!apply_seed(
        &mut ws,
        &old[0],
        rows(TimelineKey::room("b"), None, "b1")
    ));
    assert!(
        !ws.timeline("b").unwrap().has_seeded(),
        "an older instance's rows"
    );
    let asks = c.seeds_wanted(&ws);
    ws.take_changes();
    assert!(apply_seed(
        &mut ws,
        &asks[0],
        rows(TimelineKey::room("b"), None, "b1")
    ));

    // Live and connected: nothing; disconnected: wanted.
    load_initial(&mut ws, &["a", "b"]);
    assert!(!ws.from_cache());
    ws.take_changes();
    ws.close_room("b");
    ws.open_room("b");
    assert!(c.seeds_wanted(&ws).is_empty(), "connected");
    ws.apply_connection(ConnectionState::Disconnected);
    ws.close_room("b");
    ws.open_room("b");
    assert_eq!(c.seeds_wanted(&ws).len(), 1, "disconnected");
}

/// A host that asks for it wants them while connected too, of rooms the user
/// is a member of; what was asked for a timeline is forgotten with it.
#[test]
fn seeds_are_wanted_while_connected_when_asked_for() {
    let mut ws = Workspace::new();
    ws.apply_connection(ConnectionState::Connected);
    load_initial(&mut ws, &["a", "b"]);
    ws.take_changes();
    let mut c = AccountCache::default();
    ws.open_room("a");
    assert!(c.seeds_wanted(&ws).is_empty(), "off by default");
    c.seed_while_connected(true);
    ws.open_thread("a", "t1");
    ws.open_room("left");
    let mut keys: Vec<_> = c.seeds_wanted(&ws).into_iter().map(|a| a.key).collect();
    keys.sort();
    assert_eq!(
        keys,
        [TimelineKey::room("a"), TimelineKey::thread("a", "t1")]
    );
    assert!(c.seeds_wanted(&ws).is_empty(), "once per instance");
    for _ in 0..50 {
        ws.close_room("a");
        ws.open_room("a");
        assert_eq!(c.seeds_wanted(&ws).len(), 1);
    }
    assert_eq!(c.seed_asked.len(), 2, "closed timelines are forgotten");
    // The option outlives a change of account.
    let base = tempfile::tempdir().unwrap();
    let (sid, purged) = (ServerId("s".into()), PurgedDirs::default());
    let pass = c.pass(base.path(), &sid, Some("other"), None, &purged);
    assert!(matches!(pass, Pass::Open(_)));
    assert!(c.seed_connected && c.seed_asked.is_empty());
}

/// An open is installed only while the state is opening for its account
/// and that account is signed in; installed, it shows the cached workspace
/// and is written in full at the next live pass.
#[tokio::test(flavor = "multi_thread")]
async fn an_open_is_installed_only_for_the_account_still_opening_it() {
    let mut fx = Fx::new();
    let mut ws = Workspace::new();
    let mut c = AccountCache::default();
    let other = fx._tmp.path().join("other");
    CacheDb::open(&other, "other")
        .unwrap()
        .0
        .write(Batch {
            full: Some(Box::new(cached_rooms(&["z"]))),
            ..Default::default()
        })
        .unwrap();
    let mine = fx.open(&mut c).await;
    let r = CacheHandle::open(other, "other".into(), None)
        .await
        .map_err(|e| e.to_string());
    let out = c.opened(
        &mut ws,
        "other".into(),
        Some(UID),
        r,
        Some(&fx.dir),
        &mut fx.purged,
    );
    assert!(matches!(out, OpenOutcome::Stale { destroy: None }));
    assert!(c.is_opening() && !c.is_open(), "still waiting for its own");
    assert!(ws.room("z").is_none() && !ws.from_cache());

    // Signed out meanwhile.
    let out = c.opened(
        &mut ws,
        UID.into(),
        None,
        mine,
        Some(&fx.dir),
        &mut fx.purged,
    );
    assert!(matches!(out, OpenOutcome::Stale { destroy: None }));
    assert!(!c.is_open());
    assert!(fx.dir.exists(), "not purged: kept");

    CacheDb::open(&fx.dir, UID)
        .unwrap()
        .0
        .write(Batch {
            full: Some(Box::new(cached_rooms(&["a"]))),
            ..Default::default()
        })
        .unwrap();
    let r = CacheHandle::open(fx.dir.clone(), UID.into(), None)
        .await
        .map_err(|e| e.to_string());
    let OpenOutcome::Ready(restored) = c.opened(
        &mut ws,
        UID.into(),
        Some(UID),
        r,
        Some(&fx.dir),
        &mut fx.purged,
    ) else {
        panic!("installed");
    };
    assert!(restored.shown && ws.from_cache() && ws.room("a").is_some());
    assert!(c.is_open() && !c.is_opening() && c.needs_full);
    assert!(c.saved_at().is_some());
}

/// A purge deletes the open cache's directory and keeps it busy until the
/// deletion reported; one purged while its open is in flight stays busy
/// until the late open was handed back to be destroyed (once) and that
/// deletion reported too; a purge with nothing opening awaits no late open.
#[tokio::test(flavor = "multi_thread")]
async fn a_cache_purged_while_opening_is_handed_back_for_deletion() {
    let mut fx = Fx::new();
    let mut ws = Workspace::new();
    let c = fx.installed(&mut ws).await;
    assert!(fx.dir.exists());
    let job = c.into_purge(fx.dir.clone(), &mut fx.purged);
    assert!(fx.purged.busy(&fx.dir));
    let (dir, r) = job.run().await;
    r.unwrap();
    assert_eq!(dir, fx.dir);
    assert!(!fx.dir.exists(), "the open cache deleted");
    fx.purged.deleted(&dir);
    assert!(fx.purged.0.is_empty());

    let mut c = AccountCache::default();
    let Pass::Open(req) = c.pass(&fx.base, &fx.sid, Some(UID), None, &fx.purged) else {
        panic!("asks to open");
    };
    let job = std::mem::take(&mut c).into_purge(fx.dir.clone(), &mut fx.purged);
    let (dir, r) = job.run().await;
    r.unwrap();
    fx.purged.deleted(&dir);
    assert!(fx.purged.busy(&fx.dir), "the late open is awaited");
    let late = CacheHandle::open(req.dir, req.user, req.preload)
        .await
        .map_err(|e| e.to_string());
    assert!(fx.dir.exists(), "recreated by the late open");
    let out = c.opened(
        &mut ws,
        UID.into(),
        Some(UID),
        late,
        Some(&fx.dir),
        &mut fx.purged,
    );
    let OpenOutcome::Stale { destroy: Some(job) } = out else {
        panic!("handed back");
    };
    assert!(job.handle.is_some());
    assert!(fx.purged.busy(&fx.dir), "until its deletion reported");
    let (dir, r) = job.run().await;
    r.unwrap();
    assert!(!fx.dir.exists());
    fx.purged.deleted(&dir);
    assert!(fx.purged.0.is_empty());

    let job = AccountCache::default().into_purge(fx.dir.clone(), &mut fx.purged);
    let (dir, r) = job.run().await;
    r.unwrap();
    fx.purged.deleted(&dir);
    assert!(fx.purged.0.is_empty(), "nothing was opening");
}

/// A directory is busy from its purge until every deletion of it reported
/// back: two deletions need two reports; a deletion the caller runs itself
/// counts the same; a report for a directory that is not busy changes
/// nothing; another server's directory is not affected.
#[test]
fn a_directory_is_busy_until_every_deletion_reported() {
    let mut fx = Fx::new();
    let other = server_dir(&fx.base, &ServerId("s2".into()));
    fx.purged.deleted(&fx.dir);
    assert!(fx.purged.0.is_empty(), "unknown: nothing");

    let _job = AccountCache::default().into_purge(fx.dir.clone(), &mut fx.purged);
    assert!(fx.purged.busy(&fx.dir) && !fx.purged.busy(&other));
    fx.purged.deleting(fx.dir.clone());
    fx.purged.deleted(&other);
    fx.purged.deleted(&fx.dir);
    assert!(fx.purged.busy(&fx.dir), "one deletion left");
    fx.purged.deleted(&fx.dir);
    assert!(!fx.purged.busy(&fx.dir));
    assert!(fx.purged.0.is_empty());
    fx.purged.deleted(&fx.dir);
    assert!(fx.purged.0.is_empty(), "no underflow, nothing left");

    fx.purged.deleting(other.clone());
    assert!(fx.purged.busy(&other) && !fx.purged.busy(&fx.dir));
    let mut c = AccountCache::default();
    assert!(matches!(
        c.pass(&fx.base, &fx.sid, Some(UID), None, &fx.purged),
        Pass::Open(_)
    ));
    fx.purged.deleted(&other);
    assert!(fx.purged.0.is_empty());
}

/// While the account's directory is busy, a pass that would open answers
/// `Opening` and leaves the state exactly as it was, also when the state
/// belongs to another account; once the directory is free it opens.
#[tokio::test(flavor = "multi_thread")]
async fn a_busy_directory_is_not_opened_and_the_state_is_kept() {
    let mut fx = Fx::new();
    let mut ws = Workspace::new();
    let state = |c: &AccountCache| format!("{c:?}");

    let mut c = AccountCache::default();
    fx.purged.deleting(fx.dir.clone());
    let before = state(&c);
    for _ in 0..2 {
        assert!(matches!(
            c.pass(&fx.base, &fx.sid, Some(UID), None, &fx.purged),
            Pass::Opening
        ));
        assert_eq!(state(&c), before);
        assert!(!c.is_opening());
    }

    // Another account's open cache (in another directory's base), and
    // another account's open in flight.
    fx.purged.deleted(&fx.dir);
    let other_base = fx._tmp.path().join("other");
    let Pass::Open(req) = c.pass(&other_base, &fx.sid, Some("other"), None, &fx.purged) else {
        panic!("asks to open");
    };
    let r = CacheHandle::open(req.dir, req.user, req.preload)
        .await
        .map_err(|e| e.to_string());
    let out = c.opened(
        &mut ws,
        "other".into(),
        Some("other"),
        r,
        None,
        &mut fx.purged,
    );
    assert!(matches!(out, OpenOutcome::Ready(_)));
    c.captured.insert(TimelineKey::room("a"), ((1, 1), 1));
    c.later_keys.insert("m1".into(), 1);
    fx.purged.deleting(fx.dir.clone());
    let before = state(&c);
    assert!(matches!(
        c.pass(&fx.base, &fx.sid, Some(UID), None, &fx.purged),
        Pass::Opening
    ));
    assert_eq!(state(&c), before);
    assert!(c.is_open() && !c.is_opening());

    let mut c = AccountCache {
        opening: Some("other".into()),
        failed_for: Some("third".into()),
        ..Default::default()
    };
    let before = state(&c);
    assert!(matches!(
        c.pass(&fx.base, &fx.sid, Some(UID), None, &fx.purged),
        Pass::Opening
    ));
    assert_eq!(state(&c), before);

    fx.purged.deleted(&fx.dir);
    let Pass::Open(req) = c.pass(&fx.base, &fx.sid, Some(UID), None, &fx.purged) else {
        panic!("free: asks to open");
    };
    assert_eq!(req.dir, fx.dir);
    assert!(c.is_opening());
}

/// Signed out while the open is in flight and signed in again at once: no
/// second open starts, the late open arrives stale (never installed) and is
/// destroyed with its handle; the directory is busy until that deletion
/// reported, then the pass opens.
#[tokio::test(flavor = "multi_thread")]
async fn a_late_open_is_never_installed_and_keeps_the_directory_busy() {
    let mut fx = Fx::new();
    let mut ws = Workspace::new();
    CacheDb::open(&fx.dir, UID)
        .unwrap()
        .0
        .write(Batch {
            full: Some(Box::new(cached_rooms(&["z"]))),
            ..Default::default()
        })
        .unwrap();
    let mut c = AccountCache::default();
    let late = fx.open(&mut c).await;
    let purge = std::mem::take(&mut c).into_purge(fx.dir.clone(), &mut fx.purged);
    assert!(matches!(
        c.pass(&fx.base, &fx.sid, Some(UID), None, &fx.purged),
        Pass::Opening
    ));
    assert!(!c.is_opening(), "the late open is not current");
    let (dir, r) = purge.run().await;
    // `late` holds the database open: Windows refuses to delete its files
    // (a sharing violation, after `destroy`'s retries), other systems delete
    // them. Either way the late open's own deletion below removes the
    // directory.
    match r {
        Err(e) if cfg!(windows) => assert!(crate::cache::db::held_open(&e), "{e}"),
        r => r.unwrap(),
    }
    fx.purged.deleted(&dir);
    assert!(matches!(
        c.pass(&fx.base, &fx.sid, Some(UID), None, &fx.purged),
        Pass::Opening
    ));

    let out = c.opened(
        &mut ws,
        UID.into(),
        Some(UID),
        late,
        Some(&fx.dir),
        &mut fx.purged,
    );
    let OpenOutcome::Stale { destroy: Some(job) } = out else {
        panic!("handed back");
    };
    assert!(!c.is_open() && !ws.from_cache() && ws.room("z").is_none());
    assert!(job.handle.is_some(), "destroyed with its handle");
    assert!(matches!(
        c.pass(&fx.base, &fx.sid, Some(UID), None, &fx.purged),
        Pass::Opening
    ));
    let (dir, r) = job.run().await;
    r.unwrap();
    assert!(!fx.dir.exists());
    fx.purged.deleted(&dir);
    assert!(fx.purged.0.is_empty());
    assert!(matches!(
        c.pass(&fx.base, &fx.sid, Some(UID), None, &fx.purged),
        Pass::Open(_)
    ));
}

/// A late open that failed is still the one awaited: its directory is
/// deleted again on a blocking thread (the open may have recreated it) and
/// nothing stays behind once that reported; a later stale open of the
/// directory is dropped and deletes nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_late_open_deletes_again_and_leaves_nothing() {
    let mut fx = Fx::new();
    let mut ws = Workspace::new();
    let mut c = AccountCache::default();
    assert!(matches!(
        c.pass(&fx.base, &fx.sid, Some(UID), None, &fx.purged),
        Pass::Open(_)
    ));
    let purge = std::mem::take(&mut c).into_purge(fx.dir.clone(), &mut fx.purged);
    let (dir, r) = purge.run().await;
    r.unwrap();
    fx.purged.deleted(&dir);
    assert!(fx.purged.busy(&fx.dir));

    std::fs::create_dir_all(&fx.dir).unwrap();
    let out = c.opened(
        &mut ws,
        UID.into(),
        Some(UID),
        Err("boom".into()),
        Some(&fx.dir),
        &mut fx.purged,
    );
    let OpenOutcome::Stale { destroy: Some(job) } = out else {
        panic!("deleted again");
    };
    assert!(job.handle.is_none());
    assert!(!c.open_failed(), "not the current account's failure");
    assert!(fx.purged.busy(&fx.dir));
    let (dir, r) = job.run().await;
    r.unwrap();
    assert!(!fx.dir.exists());
    fx.purged.deleted(&dir);
    assert!(fx.purged.0.is_empty(), "nothing stays behind");

    // A stale open of a directory nobody purged.
    let Pass::Open(req) = c.pass(&fx.base, &fx.sid, Some(UID), None, &fx.purged) else {
        panic!("asks to open");
    };
    let r = CacheHandle::open(req.dir, req.user, req.preload)
        .await
        .map_err(|e| e.to_string());
    let out = c.opened(&mut ws, UID.into(), None, r, Some(&fx.dir), &mut fx.purged);
    assert!(matches!(out, OpenOutcome::Stale { destroy: None }));
    assert!(fx.purged.0.is_empty());
    assert!(fx.dir.join("cache.sqlite").exists(), "not deleted");
    let out = c.opened(
        &mut ws,
        "other".into(),
        Some(UID),
        Err("late".into()),
        Some(&fx.dir),
        &mut fx.purged,
    );
    assert!(matches!(out, OpenOutcome::Stale { destroy: None }));
    assert!(fx.purged.0.is_empty());
    assert!(fx.dir.join("cache.sqlite").exists(), "not deleted");
}

/// What a close, a suspension or a quit writes: thread data (with a
/// producer) and Later's, only once live. A close queues it on the open
/// cache.
#[tokio::test(flavor = "multi_thread")]
async fn a_close_writes_threads_and_later_once_live() {
    let producer = |_: &Workspace| CachedThreads {
        parents: vec![thread_parent("k", 1)],
        ..Default::default()
    };
    let mut ws = Workspace::new();
    ws.set_later_tracking(true);
    let b = AccountCache::final_batch(&ws, Some(&producer));
    assert!(b.threads.is_none() && b.later.is_none(), "not live");
    load_initial(&mut ws, &["a"]);
    ws.set_message_starred(&m("m1", "a", 1_000), true);
    let b = AccountCache::final_batch(&ws, Some(&producer));
    assert!(b.threads.is_some() && b.later.is_some());
    assert!(b.interrupted_uploads.is_none());
    let b = AccountCache::final_batch(&ws, None);
    assert!(b.threads.is_none() && b.later.is_some());

    let mut fx = Fx::new();
    let mut shown = Workspace::new();
    let c = fx.installed(&mut shown).await;
    flush(&c);
    c.close(&ws, Some(&producer));
    let dir = fx.dir.clone();
    wait_until("the close's batch is written", || {
        CacheDb::open(&dir, UID)
            .and_then(|(db, _)| db.load_state())
            .is_ok_and(|s| {
                s.later.messages.iter().any(|m| m.id == "m1") && !s.threads.parents.is_empty()
            })
    })
    .await;
    assert!(fx.db().load_state().unwrap().subscriptions.is_empty());
}

/// A late open that arrives before the purge's deletion reported counts a
/// deletion of its own: the directory is free only after both reported, in
/// either order.
#[test]
fn a_late_open_before_the_purge_reported_needs_both_reports() {
    for purge_first in [true, false] {
        let mut fx = Fx::new();
        let mut c = AccountCache::default();
        assert!(matches!(
            c.pass(&fx.base, &fx.sid, Some(UID), None, &fx.purged),
            Pass::Open(_)
        ));
        let purge = std::mem::take(&mut c).into_purge(fx.dir.clone(), &mut fx.purged);
        let late = fx
            .purged
            .stale_open(Some(&fx.dir), Err("late".into()))
            .expect("the late open is deleted");
        let (first, second) = if purge_first {
            (purge.dir.clone(), late.dir.clone())
        } else {
            (late.dir.clone(), purge.dir.clone())
        };
        fx.purged.deleted(&first);
        assert!(fx.purged.busy(&fx.dir), "one deletion left");
        assert!(
            fx.purged
                .stale_open(Some(&fx.dir), Err("again".into()))
                .is_none(),
            "only one late open"
        );
        fx.purged.deleted(&second);
        assert!(fx.purged.0.is_empty());
    }
}

/// A caller that keeps `PurgedDirs` behind a lock: `open_is_current`, then
/// `install` or `PurgedDirs::stale_open`, decides as `opened` does.
#[tokio::test(flavor = "multi_thread")]
async fn install_after_open_is_current_decides_as_opened() {
    fn finish(
        split: bool,
        c: &mut AccountCache,
        ws: &mut Workspace,
        signed_in: Option<&str>,
        r: Result<Opened, String>,
        dir: &Path,
        purged: &mut PurgedDirs,
    ) -> OpenOutcome {
        if !split {
            return c.opened(ws, UID.into(), signed_in, r, Some(dir), purged);
        }
        if c.open_is_current(UID, signed_in) {
            c.install(ws, UID.into(), r)
        } else {
            OpenOutcome::Stale {
                destroy: purged.stale_open(Some(dir), r),
            }
        }
    }
    fn kind(o: &OpenOutcome) -> String {
        match o {
            OpenOutcome::Stale { destroy } => format!("stale {}", destroy.is_some()),
            OpenOutcome::Failed(e) => format!("failed {e}"),
            OpenOutcome::Ready(r) => format!("ready {}", r.shown),
        }
    }

    let mut seen = Vec::new();
    for split in [false, true] {
        let mut out = Vec::new();
        // Current, a success with saved rooms.
        let mut fx = Fx::new();
        CacheDb::open(&fx.dir, UID)
            .unwrap()
            .0
            .write(Batch {
                full: Some(Box::new(cached_rooms(&["a"]))),
                ..Default::default()
            })
            .unwrap();
        let (mut ws, mut c) = (Workspace::new(), AccountCache::default());
        let r = fx.open(&mut c).await;
        let o = finish(
            split,
            &mut c,
            &mut ws,
            Some(UID),
            r,
            &fx.dir,
            &mut fx.purged,
        );
        out.push(format!(
            "{} open={} opening={} shown={}",
            kind(&o),
            c.is_open(),
            c.is_opening(),
            ws.from_cache() && ws.room("a").is_some()
        ));
        // Current, a failure.
        let (mut ws, mut c) = (Workspace::new(), AccountCache::default());
        let Pass::Open(_) = c.pass(&fx.base, &fx.sid, Some(UID), None, &fx.purged) else {
            panic!("asks to open");
        };
        let o = finish(
            split,
            &mut c,
            &mut ws,
            Some(UID),
            Err("disk".into()),
            &fx.dir,
            &mut fx.purged,
        );
        out.push(format!("{} failed={}", kind(&o), c.open_failed()));
        // Stale: signed out meanwhile.
        let (mut ws, mut c) = (Workspace::new(), AccountCache::default());
        let r = fx.open(&mut c).await;
        let o = finish(split, &mut c, &mut ws, None, r, &fx.dir, &mut fx.purged);
        out.push(format!("{} open={}", kind(&o), c.is_open()));
        // Stale: purged while opening (its deletion is handed back). In a
        // directory of its own: the first case's cache is still open above
        // (shadowed, not dropped) and the third's thread may still be
        // closing its database, and Windows refuses to delete a file
        // another handle holds open.
        let mut fx = Fx::new();
        let mut c = AccountCache::default();
        let r = fx.open(&mut c).await;
        let job = std::mem::take(&mut c).into_purge(fx.dir.clone(), &mut fx.purged);
        let o = finish(
            split,
            &mut c,
            &mut ws,
            Some(UID),
            r,
            &fx.dir,
            &mut fx.purged,
        );
        out.push(format!("{} busy={}", kind(&o), fx.purged.busy(&fx.dir)));
        if let OpenOutcome::Stale {
            destroy: Some(late),
        } = o
        {
            let (dir, r) = late.run().await;
            r.unwrap();
            fx.purged.deleted(&dir);
        }
        let (dir, r) = job.run().await;
        r.unwrap();
        fx.purged.deleted(&dir);
        assert!(fx.purged.0.is_empty());
        seen.push(out);
    }
    assert_eq!(seen[0], seen[1]);
    assert_eq!(
        seen[0],
        [
            "ready true open=true opening=false shown=true",
            "failed disk failed=true",
            "stale false open=false",
            "stale true busy=true",
        ]
    );
}

// --- composer drafts -------------------------------------------------------------

fn draft(rid: &str, tmid: Option<&str>, text: &str) -> CachedDraft {
    CachedDraft {
        rid: rid.into(),
        tmid: tmid.map(str::to_owned),
        text: text.into(),
    }
}

/// What the next look writes, sorted; `None`: nothing.
fn drafts_written(c: &mut AccountCache, ws: &Workspace) -> Option<Vec<CachedDraft>> {
    let mut b = Batch::default();
    c.collect_drafts(ws, &mut b);
    let mut list = b.drafts?;
    list.sort_by(|a, b| (&a.rid, &a.tmid).cmp(&(&b.rid, &b.tmid)));
    Some(list)
}

fn set_encrypted(ws: &mut Workspace, rid: &str, on: bool, updated: i64) {
    let mut r = room(rid, rid, RoomType::Channel);
    r.encrypted = Some(on);
    r.updated_at = Some(ts(updated));
    ws.apply_room(Change::Updated, r);
}

/// Drafts are written when they changed, offline too, and not before the
/// stored ones were given back.
#[tokio::test]
async fn drafts_are_written_when_they_changed() {
    let mut fx = Fx::new();
    let mut ws = Workspace::new();
    let mut c = fx.installed(&mut ws).await;
    assert!(ws.apply_cached(cached_rooms(&["a", "b"])));
    assert!(!live(&ws));
    ws.set_draft("a", None, "one");
    assert_eq!(drafts_written(&mut c, &ws), None, "not given back yet");
    c.restore_drafts(&mut ws, Vec::new());
    let one = draft("a", None, "one");
    assert_eq!(drafts_written(&mut c, &ws), Some(vec![one.clone()]));
    assert_eq!(drafts_written(&mut c, &ws), None);
    // Another change of a room writes nothing.
    ws.apply_subscription(Change::Updated, sub("b", "b", RoomType::Channel));
    assert_eq!(drafts_written(&mut c, &ws), None);
    ws.set_draft("a", Some("t"), "two");
    let two = draft("a", Some("t"), "two");
    assert_eq!(
        drafts_written(&mut c, &ws),
        Some(vec![one.clone(), two.clone()])
    );
    ws.take_draft("a", None);
    assert_eq!(drafts_written(&mut c, &ws), Some(vec![two.clone()]));
    // After a dropped write or a Clear.
    c.rewrite_all();
    assert_eq!(drafts_written(&mut c, &ws), Some(vec![two]));
}

/// A stored draft never replaces one that is there.
#[tokio::test]
async fn stored_drafts_are_given_back_where_there_is_none() {
    let mut fx = Fx::new();
    let mut ws = live_ws(&["a", "b"]);
    let mut c = fx.installed(&mut ws).await;
    ws.set_draft("a", None, "typed now");
    c.restore_drafts(
        &mut ws,
        vec![draft("a", None, "older"), draft("b", Some("t"), "kept")],
    );
    assert_eq!(ws.draft("a", None), Some("typed now"));
    assert_eq!(ws.draft("b", Some("t")), Some("kept"));
}

/// The rooms decide at every write: an encrypted room, one with a room key,
/// a preview and a room that is gone have none on the disk; a stored draft
/// stays while the rooms are not known yet.
#[tokio::test]
async fn only_drafts_of_plain_rooms_are_written() {
    let mut fx = Fx::new();
    let mut ws = Workspace::new();
    let mut c = fx.installed(&mut ws).await;
    c.restore_drafts(&mut ws, vec![draft("a", None, "stored")]);
    ws.set_draft("x", None, "of an unknown room");
    let stored = vec![draft("a", None, "stored")];
    assert_eq!(drafts_written(&mut c, &ws), Some(stored));

    load_initial(&mut ws, &["a", "enc", "key"]);
    set_encrypted(&mut ws, "enc", true, 5);
    let mut keyed = sub("key", "key", RoomType::Channel);
    keyed.e2e_key = Some("K".into());
    ws.apply_subscription(Change::Updated, keyed);
    ws.apply_room(Change::Updated, room("preview", "p", RoomType::Channel));
    for rid in ["enc", "key", "preview", "gone"] {
        ws.set_draft(rid, None, "text");
        ws.set_draft(rid, Some("t"), "text");
    }
    ws.set_draft("a", None, "changed");
    let a = draft("a", None, "changed");
    assert_eq!(drafts_written(&mut c, &ws), Some(vec![a]));
    assert_eq!(
        c.kept_drafts(&ws),
        HashSet::from([("a".to_owned(), None)]),
        "what the list says"
    );
}

/// A room that turns encrypted loses its rows with the journal's copies, and
/// a text that was there while it was encrypted stays off the disk when the
/// server switches the encryption off again, until it is sent or cleared.
#[tokio::test]
async fn a_room_that_turns_encrypted_loses_its_stored_draft() {
    let mut fx = Fx::new();
    let mut ws = live_ws(&["a", "b"]);
    let mut c = fx.installed(&mut ws).await;
    c.restore_drafts(&mut ws, Vec::new());
    ws.set_draft("a", None, "TYPEDWHILEPLAIN");
    ws.set_draft("b", None, "other");
    let write = |c: &mut AccountCache, ws: &Workspace| {
        let mut b = Batch::default();
        c.collect_drafts(ws, &mut b);
        let scrub = b.scrub;
        c.write(b);
        flush(c);
        let mut left: Vec<String> = fx
            .db()
            .load_drafts()
            .unwrap()
            .into_iter()
            .map(|d| d.rid)
            .collect();
        left.sort();
        (left, scrub)
    };
    let dir = fx.dir.clone();
    let on_disk = |needle: &str| {
        std::fs::read_dir(&dir).unwrap().any(|e| {
            let bytes = std::fs::read(e.unwrap().path()).unwrap();
            bytes.windows(needle.len()).any(|w| w == needle.as_bytes())
        })
    };
    assert_eq!(write(&mut c, &ws), (vec!["a".into(), "b".into()], false));
    assert!(on_disk("TYPEDWHILEPLAIN"));
    set_encrypted(&mut ws, "a", true, 10);
    assert_eq!(write(&mut c, &ws), (vec!["b".into()], true));
    assert!(!on_disk("TYPEDWHILEPLAIN"), "the journal too");
    ws.set_draft("a", None, "TYPEDWHILEENCRYPTED");
    write(&mut c, &ws);
    set_encrypted(&mut ws, "a", false, 20);
    assert_eq!(write(&mut c, &ws).0, ["b"]);
    ws.set_draft("a", None, "TYPEDWHILEENCRYPTED and on");
    assert_eq!(write(&mut c, &ws).0, ["b"]);
    assert!(!on_disk("TYPEDWHILEENCRYPTED"));
    ws.take_draft("a", None);
    write(&mut c, &ws);
    ws.set_draft("a", None, "a new one");
    assert_eq!(write(&mut c, &ws).0, ["b"]);
    assert!(ws.agree_to_readable("a", crate::e2e::memory::Why::RoomOff));
    assert_eq!(write(&mut c, &ws).0, ["b"], "also after the yes");
}

/// A stored draft stays where its room only may have been encrypted: the
/// memory cannot be read or says that rooms are missing, or a member left a
/// sign. What is typed anew is written after the yes.
#[tokio::test]
async fn a_stored_draft_stays_until_the_answer() {
    use crate::e2e::memory::{Saved, Why};
    let lost = Saved {
        incomplete: true,
        ..Default::default()
    };
    for case in ["not read yet", "incomplete", "a sign"] {
        let mut fx = Fx::new();
        let mut ws = live_ws(&["a"]);
        ws.apply_subscription(Change::Updated, sub("a", "a", RoomType::Private));
        let mut c = fx.installed(&mut ws).await;
        c.restore_drafts(&mut ws, vec![draft("a", None, "typed yesterday")]);
        match case {
            "a sign" => {
                ws.restore_encryption_memory("me", Some(Saved::default()));
                let mut r = room("a", "a", RoomType::Private);
                r.e2e_key_id = Some("x".into());
                ws.apply_room(Change::Updated, r);
            }
            "incomplete" => ws.restore_encryption_memory("me", Some(lost.clone())),
            _ => ws.restore_encryption_memory("me", None),
        }
        ws.set_draft("a", Some("t"), "typed now");
        let write = |c: &mut AccountCache, ws: &Workspace| {
            let mut b = Batch::default();
            c.collect_drafts(ws, &mut b);
            let texts: Vec<_> = b.drafts.unwrap().into_iter().map(|d| d.text).collect();
            (texts, b.scrub)
        };
        let old = vec!["typed yesterday".to_owned()];
        assert_eq!(write(&mut c, &ws), (old, false), "{case}");
        assert!(ws.agree_to_readable("a", Why::RoomOff), "{case}");
        assert_eq!(write(&mut c, &ws).0.len(), 2, "{case}: after the yes");
        // Seen encrypted: it goes.
        set_encrypted(&mut ws, "a", true, 10);
        assert_eq!(write(&mut c, &ws), (Vec::new(), true), "{case}");
    }
}

/// Each draft whole or not at all, the shortest first within the total.
#[tokio::test]
async fn drafts_are_bounded_whole_or_not_at_all() {
    use crate::cache::drafts::{MAX_DRAFT_CHARS, MAX_DRAFTS_BYTES};
    let mut fx = Fx::new();
    let mut ws = live_ws(&["a", "b", "c"]);
    let mut c = fx.installed(&mut ws).await;
    c.restore_drafts(&mut ws, Vec::new());
    let longest = "\u{1F980}".repeat(MAX_DRAFT_CHARS);
    ws.set_draft("a", None, &longest);
    ws.set_draft("b", None, &"x".repeat(MAX_DRAFT_CHARS + 1));
    assert_eq!(
        drafts_written(&mut c, &ws),
        Some(vec![draft("a", None, &longest)])
    );
    for i in 0..20 {
        ws.set_draft("c", Some(&format!("t{i:02}")), &longest);
    }
    ws.set_draft("c", None, "short");
    let kept = drafts_written(&mut c, &ws).unwrap();
    assert_eq!(kept.len(), 1 + MAX_DRAFTS_BYTES / (longest.len() + 4));
    assert!(kept.contains(&draft("c", None, "short")));
    assert!(kept.iter().all(|d| d.text == longest || d.text == "short"));
    assert_eq!(c.kept_drafts(&ws).len(), kept.len());
}

/// What was written comes back in the next run.
#[tokio::test]
async fn a_restart_gives_the_drafts_back() {
    let mut fx = Fx::new();
    let mut ws = live_ws(&["a"]);
    let mut c = fx.installed(&mut ws).await;
    c.restore_drafts(&mut ws, Vec::new());
    ws.set_draft("a", Some("t"), "reply");
    let mut b = c.collect(&ws, Instant::now(), None);
    c.collect_drafts(&ws, &mut b);
    c.write(b);
    flush(&c);
    drop(c);
    let mut ws = Workspace::new();
    let mut c = AccountCache::default();
    let opened = fx.open(&mut c).await;
    let out = c.opened(
        &mut ws,
        UID.into(),
        Some(UID),
        opened,
        Some(&fx.dir),
        &mut fx.purged,
    );
    let OpenOutcome::Ready(r) = out else {
        panic!("installed");
    };
    assert!(r.shown);
    c.restore_drafts(&mut ws, r.drafts);
    assert_eq!(ws.draft("a", Some("t")), Some("reply"));
    assert_eq!(ws.draft("a", None), None);
}
