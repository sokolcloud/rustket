#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::time::Duration;

use rocketchat::Credentials;
use rustket_core::cache::account::Pass;
use rustket_core::cache::{Batch, CacheDb, CachedState, CachedTimeline};

use super::*;
use crate::AppShared;
use crate::account::actor::tests::{app, bare_actor, done_within, next_done};

const WAIT: Duration = Duration::from_secs(10);
/// A window in which nothing must be posted.
const QUIET: Duration = Duration::from_millis(300);

/// An actor of server `name` (not running) with user `u1` signed in.
pub(in crate::account) fn signed_in(app: &Arc<AppShared>, name: &str) -> Actor {
    let (mut actor, _cmd) = bare_actor(app, ServerId(name.to_owned()), "http://127.0.0.1:1");
    actor.credentials = Some(Credentials::new("u1", "token-1"));
    actor
}

/// Writes saved data of `u1` (its own user) into `dir`.
fn save(dir: &Path) {
    let me: rocketchat::models::User =
        serde_json::from_value(serde_json::json!({"_id": "u1", "username": "ann"})).unwrap();
    let (mut db, _) = CacheDb::open(dir, "u1").unwrap();
    db.write(Batch {
        full: Some(Box::new(CachedState {
            me: Some(me),
            ..Default::default()
        })),
        ..Default::default()
    })
    .unwrap();
}

/// The next cache result `actor` gets (at most [`WAIT`]).
pub(in crate::account) fn next_cache(actor: &mut Actor) -> CacheDone {
    match next_done(actor) {
        Done::Cache(d) => d,
        _ => panic!("another result was posted"),
    }
}

fn wait_free(offline: &OfflineShared, dir: &Path) {
    runtime::runtime()
        .unwrap()
        .block_on(async { tokio::time::timeout(WAIT, offline.wait_free(dir)).await })
        .expect("the directory stays busy");
}

#[test]
fn a_busy_directory_defers_the_open() {
    let (_rk, app, _listener) = app();
    let mut actor = signed_in(&app, "busy");
    let dir = app.offline.dir(&actor.sid);
    app.offline.lock().deleting(dir.clone());

    pass(&mut actor);
    assert!(
        !actor.cache.cache.is_opening(),
        "an open of a busy directory"
    );
    assert!(actor.cache.waiting);
    // One waiter only, and nothing posted while the directory is busy.
    pass(&mut actor);
    assert!(done_within(&mut actor, QUIET).is_none());

    app.offline.deleted(&dir);
    let free = next_cache(&mut actor);
    assert!(matches!(free, CacheDone::Free));
    done(&mut actor, free);
    assert!(!actor.cache.waiting);
    pass(&mut actor);
    assert!(actor.cache.cache.is_opening());
    let opened = next_cache(&mut actor);
    assert!(matches!(opened, CacheDone::Opened { .. }));
    done(&mut actor, opened);
    assert!(actor.cache.cache.is_open());
}

/// Asks `actor`'s open (without a task), purges its state while that open
/// is in flight, and once the purge's own deletion removed the directory
/// runs the open here on saved data of `u1`. Returns the open's result.
fn purged_open(
    app: &Arc<AppShared>,
    actor: &mut Actor,
) -> (String, PathBuf, Result<Opened, String>) {
    let dir = app.offline.dir(&actor.sid);
    save(&dir);
    let req = {
        let purged = app.offline.lock();
        match actor
            .cache
            .cache
            .pass(&app.offline.base, &actor.sid, Some("u1"), None, &purged)
        {
            Pass::Open(req) => req,
            _ => panic!("no open asked"),
        }
    };
    assert_eq!(purge(actor), dir);
    let deadline = Instant::now() + WAIT;
    while dir.exists() {
        assert!(Instant::now() < deadline, "the purge deleted nothing");
        std::thread::sleep(Duration::from_millis(5));
    }
    // The open recreates it, with saved data.
    save(&dir);
    let result = runtime::runtime()
        .unwrap()
        .block_on(CacheHandle::open(req.dir.clone(), req.user.clone(), None))
        .map_err(|e| e.to_string());
    assert!(result.is_ok());
    (req.user, req.dir, result)
}

#[test]
fn a_late_open_after_a_sign_out_is_destroyed() {
    let (_rk, app, _listener) = app();
    let mut actor = signed_in(&app, "late");
    let (user, dir, result) = purged_open(&app, &mut actor);
    pass(&mut actor);
    assert!(!actor.cache.cache.is_opening());
    assert!(actor.cache.waiting, "no wait for the purged directory");
    // The directory waits for the late open.
    assert!(done_within(&mut actor, QUIET).is_none());

    let late = CacheDone::Opened {
        user,
        dir: dir.clone(),
        result: Box::new(result),
    };
    done(&mut actor, late);
    assert!(!actor.ws.from_cache(), "a purged open was shown");
    assert!(!actor.cache.cache.is_open());
    assert!(saved_data(&actor).is_none());

    let free = next_cache(&mut actor);
    assert!(matches!(free, CacheDone::Free));
    assert!(!dir.exists(), "the late open's directory was not deleted");
    done(&mut actor, free);
    // The next sign-in opens a fresh cache.
    pass(&mut actor);
    let fresh = next_cache(&mut actor);
    done(&mut actor, fresh);
    assert!(actor.cache.cache.is_open());
    assert!(!actor.ws.from_cache());
}

#[test]
fn an_open_that_outlives_its_actor_is_handled() {
    let (_rk, app, _listener) = app();
    let mut actor = signed_in(&app, "outlived");
    let (user, dir, result) = purged_open(&app, &mut actor);
    // Queued when the actor ends: its drain hands it over.
    assert!(
        actor
            .done_tx
            .send(Done::Cache(CacheDone::Opened {
                user,
                dir: dir.clone(),
                result: Box::new(result),
            }))
            .is_ok()
    );
    drop(actor);
    wait_free(&app.offline, &dir);
    assert!(!dir.exists());
}

#[test]
fn an_open_whose_actor_and_drain_are_gone_is_handled_by_its_task() {
    let (_rk, app, _listener) = app();
    let mut actor = signed_in(&app, "orphan");
    let (user, dir, result) = purged_open(&app, &mut actor);
    let (tx, sid) = (actor.done_tx.clone(), actor.sid.clone());
    drop(actor);
    post_opened(&tx, &app.offline, &sid, user, dir.clone(), result);
    wait_free(&app.offline, &dir);
    assert!(!dir.exists());
}

#[test]
fn a_failed_open_leaves_no_cache_for_the_run() {
    let (_rk, app, _listener) = app();
    // The base is a file: no directory can be made under it.
    std::fs::create_dir_all(app.offline.base.parent().unwrap()).unwrap();
    std::fs::write(&app.offline.base, b"not a directory").unwrap();
    let mut actor = signed_in(&app, "failed");

    pass(&mut actor);
    let failed = next_cache(&mut actor);
    assert!(matches!(&failed, CacheDone::Opened { result, .. } if result.is_err()));
    done(&mut actor, failed);
    assert!(actor.cache.cache.open_failed());
    // Not tried again in this run.
    pass(&mut actor);
    assert!(!actor.cache.cache.is_opening());
    assert!(done_within(&mut actor, QUIET).is_none());
    assert!(saved_data(&actor).is_none());
}

// --- the hold after a failed write ---------------------------------------

const S: Duration = Duration::from_secs(1);

#[test]
fn hold_starts_at_ten_seconds() {
    let t0 = Instant::now();
    let mut h = WriteHold::default();
    assert!(h.may_write(t0));
    h.failed(t0);
    assert!(!h.may_write(t0));
    assert!(!h.may_write(t0 + 10 * S - Duration::from_millis(1)));
    assert!(h.may_write(t0 + 10 * S));
}

#[test]
fn hold_doubles_while_writes_keep_failing_up_to_five_minutes() {
    let mut now = Instant::now();
    let mut h = WriteHold::default();
    let mut steps = Vec::new();
    for _ in 0..8 {
        h.failed(now);
        let until = h.until.unwrap();
        steps.push((until - now).as_secs());
        // The write after the hold fails at once.
        now = until;
        assert!(h.may_write(now));
        h.ok(now);
    }
    assert_eq!(steps, [10, 20, 40, 80, 160, 300, 300, 300]);
}

#[test]
fn hold_is_forgotten_a_full_step_after_it_ended() {
    let t0 = Instant::now();
    let mut h = WriteHold::default();
    h.failed(t0);
    h.failed(t0 + 10 * S);
    // The step is 20 s, the hold ends at 30 s: kept until 50 s.
    h.ok(t0 + 49 * S);
    assert_eq!(h.step, Some(20 * S));
    h.ok(t0 + 50 * S);
    assert_eq!(h.step, None);
    assert!(h.may_write(t0 + 50 * S));
    h.failed(t0 + 60 * S);
    assert_eq!(h.until, Some(t0 + 70 * S), "not started again at 10 s");
}

#[test]
fn a_failed_write_holds_the_writes_of_the_passes_after_it() {
    let t0 = Instant::now();
    let mut h = WriteHold::default();
    assert!(h.after_pass(false, t0));
    assert!(!h.after_pass(true, t0), "written right after a failure");
    assert!(!h.after_pass(false, t0 + 9 * S));
    assert!(h.after_pass(false, t0 + 10 * S));
    // That write failed too: 20 s.
    assert!(!h.after_pass(true, t0 + 11 * S));
    assert!(!h.after_pass(false, t0 + 30 * S));
    assert!(h.after_pass(false, t0 + 31 * S));
    // It did not: forgotten 20 s after the hold ended.
    assert!(h.after_pass(false, t0 + 51 * S));
    assert!(!h.after_pass(true, t0 + 52 * S));
    assert!(
        h.after_pass(false, t0 + 62 * S),
        "the step was not forgotten"
    );
}

/// An account whose actor stopped (it never purged): removing its server
/// deletes its saved data all the same.
#[test]
fn removing_a_stopped_account_deletes_its_saved_data() {
    use rustket_core::config::ServerEntry;
    use rustket_core::login::LoginMeta;

    use crate::account::actor::Cmd;
    use crate::account::restore::StartMode;

    let (rk, app, listener) = app();
    let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let sid = app
        .config
        .edit(|c| c.add_server(ServerEntry::new(url, "Chat")))
        .unwrap();
    let mode = StartMode::SignedOut {
        meta: LoginMeta::default(),
        version: None,
    };
    let account = app.spawn_account(sid.clone(), mode).unwrap();
    account.send(Cmd::Panic).unwrap();
    let deadline = Instant::now() + WAIT;
    while !account.shared.is_stopped() {
        assert!(Instant::now() < deadline, "the account did not stop");
        std::thread::sleep(Duration::from_millis(5));
    }
    let dir = app.offline.dir(&sid);
    save(&dir);
    let removed = runtime::runtime()
        .unwrap()
        .block_on(rk.remove_server(sid.as_str().to_owned()));
    assert_eq!(removed, Ok(()));
    assert!(
        !dir.exists(),
        "the saved data of a stopped account was kept"
    );
}

// --- what the snapshot says, the wake-up, the start ------------------------

#[test]
fn saved_data_only_while_from_cache() {
    use rocketchat::models::User;
    use rustket_core::sync::InitialData;

    let (_rk, app, _listener) = app();
    let mut actor = signed_in(&app, "shown");
    save(&app.offline.dir(&actor.sid));
    assert!(saved_data(&actor).is_none(), "nothing opened yet");
    pass(&mut actor);
    let opened = next_cache(&mut actor);
    done(&mut actor, opened);
    assert!(actor.ws.from_cache());
    let saved = saved_data(&actor).expect("the saved data is shown");
    assert!(saved.at_ms.is_some_and(|t| t > 0), "{saved:?}");
    // The first load replaces it; the cache stays open.
    actor.ws.apply_initial(InitialData {
        me: User {
            id: "u1".into(),
            ..Default::default()
        },
        ..Default::default()
    });
    assert!(actor.cache.cache.is_open());
    assert!(saved_data(&actor).is_none(), "live data said to be saved");

    // A sign-out while the saved data is shown.
    let mut actor = signed_in(&app, "shown-out");
    save(&app.offline.dir(&actor.sid));
    pass(&mut actor);
    let opened = next_cache(&mut actor);
    done(&mut actor, opened);
    assert!(saved_data(&actor).is_some());
    {
        // It fetches the login options in a task.
        let _rt = runtime::runtime().unwrap().enter();
        crate::account::signout::logged_out(&mut actor, "rejected");
    }
    assert!(saved_data(&actor).is_none(), "saved data after a sign-out");
}

#[test]
fn wait_free_misses_no_wakeup() {
    let (_rk, app, _listener) = app();
    let offline = app.offline.clone();
    let dir = offline.base.join("wake");
    let rt = runtime::runtime().unwrap();
    // A waiter of a busy directory waits until its deletion reports.
    offline.lock().deleting(dir.clone());
    let (o, d) = (offline.clone(), dir.clone());
    let waiter = rt.spawn(async move { o.wait_free(&d).await });
    std::thread::sleep(QUIET);
    assert!(!waiter.is_finished(), "a busy directory read as free");
    offline.deleted(&dir);
    rt.block_on(async { tokio::time::timeout(WAIT, waiter).await })
        .expect("the waiter missed the deletion")
        .unwrap();
    // Deletions reported while waiters start: none is missed.
    for _ in 0..300 {
        offline.lock().deleting(dir.clone());
        let waiters: Vec<_> = (0..4)
            .map(|_| {
                let (o, d) = (offline.clone(), dir.clone());
                rt.spawn(async move { o.wait_free(&d).await })
            })
            .collect();
        let (o, d) = (offline.clone(), dir.clone());
        let reporter = std::thread::spawn(move || o.deleted(&d));
        rt.block_on(async {
            for w in waiters {
                tokio::time::timeout(WAIT, w)
                    .await
                    .expect("a waiter missed the deletion")
                    .unwrap();
            }
        });
        reporter.join().unwrap();
    }
}

/// Configures a server (no saved user unless `user`) and returns its id.
fn configure(app: &Arc<AppShared>, user: Option<&str>) -> ServerId {
    use rustket_core::config::ServerEntry;

    let mut entry = ServerEntry::new("http://127.0.0.1:1".to_owned(), "Chat");
    entry.user_id = user.map(str::to_owned);
    app.config.edit(|c| c.add_server(entry)).unwrap()
}

/// A directory with one file in it.
fn filled(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join("cache.sqlite"), b"saved").unwrap();
}

#[test]
fn the_sweep_deletes_only_unconfigured_directories() {
    let (_rk, app, _listener) = app();
    let sid = configure(&app, None);
    let kept = app.offline.dir(&sid);
    let gone = app.offline.base.join("removed-server");
    let busy = app.offline.base.join("being-deleted");
    for dir in [&kept, &gone, &busy] {
        filled(dir);
    }
    // A file beside them is no server's directory: left alone.
    std::fs::write(app.offline.base.join("note"), b"x").unwrap();
    app.offline.lock().deleting(busy.clone());

    let task = sweep(&app).unwrap();
    runtime::runtime()
        .unwrap()
        .block_on(async { tokio::time::timeout(WAIT, task).await })
        .expect("the sweep did not end")
        .unwrap();
    assert!(
        kept.exists(),
        "a configured server's saved data was deleted"
    );
    assert!(!gone.exists(), "a removed server's saved data was kept");
    assert!(busy.exists(), "a directory busy with a deletion was swept");
    assert!(app.offline.base.join("note").exists());
    let purged = app.offline.lock();
    assert!(!purged.busy(&gone), "the sweep's deletion was not reported");
    assert!(purged.busy(&busy), "another deletion's report was taken");
}

#[test]
fn an_account_without_a_saved_user_deletes_its_leftovers() {
    use crate::account::restore::StartMode;

    let (_rk, app, _listener) = app();
    let sid = configure(&app, None);
    let dir = app.offline.dir(&sid);
    save(&dir);
    let _account = app.spawn_account(sid, StartMode::Restore).unwrap();
    let deadline = Instant::now() + WAIT;
    while dir.exists() || app.offline.lock().busy(&dir) {
        assert!(Instant::now() < deadline, "the leftovers were kept");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// A saved user whose token cannot be read (missing, or the store not
/// usable yet) is not signed in: the saved data stays (the same user's
/// sign-in shows it).
#[test]
fn a_saved_user_without_a_token_keeps_the_saved_data() {
    use crate::account::restore::StartMode;
    use crate::dto::account::AccountPhase;

    let (_rk, app, _listener) = app();
    let sid = configure(&app, Some("u1"));
    let dir = app.offline.dir(&sid);
    save(&dir);
    let account = app.spawn_account(sid, StartMode::Restore).unwrap();
    let deadline = Instant::now() + WAIT;
    while account.state().phase == AccountPhase::Restoring {
        assert!(Instant::now() < deadline, "the token read did not end");
        std::thread::sleep(Duration::from_millis(5));
    }
    std::thread::sleep(QUIET);
    assert!(
        dir.join("cache.sqlite").exists(),
        "the saved data was deleted"
    );
    assert!(!app.offline.lock().busy(&dir));
}

/// `logout` answers only once its account's directory is free: another
/// deletion of it still running holds the answer back.
#[test]
fn logout_answers_only_after_the_saved_data_is_deleted() {
    use crate::account::signout::{self, SignOutCmd};

    let (_rk, app, _listener) = app();
    let mut actor = signed_in(&app, "logout-wait");
    let dir = app.offline.dir(&actor.sid);
    app.offline.lock().deleting(dir.clone());
    let (reply, mut answer) = tokio::sync::oneshot::channel();
    {
        let _rt = runtime::runtime().unwrap().enter();
        let _ = signout::handle(
            &mut actor,
            SignOutCmd::Logout {
                everywhere: false,
                reply,
            },
        );
    }
    let rt = runtime::runtime().unwrap();
    assert!(
        rt.block_on(async { tokio::time::timeout(QUIET, &mut answer).await })
            .is_err(),
        "answered while a deletion of the saved data runs"
    );
    app.offline.deleted(&dir);
    let answer = rt
        .block_on(async { tokio::time::timeout(WAIT, answer).await })
        .expect("no answer once the saved data was deleted")
        .unwrap();
    assert_eq!(answer, Ok(()));
}

// --- suspension and shutdown -------------------------------------------------

/// An actor of server `name` with user `u1` signed in, its cache open
/// (nothing saved before) and its workspace live: `u1` with room `r1`.
/// No pass ran since the load.
pub(in crate::account) fn live_actor(app: &Arc<AppShared>, name: &str) -> Actor {
    let mut actor = signed_in(app, name);
    pass(&mut actor);
    let opened = next_cache(&mut actor);
    done(&mut actor, opened);
    assert!(actor.cache.cache.is_open());
    go_live(&mut actor);
    actor
}

/// The first load of `u1` with room `r1` applied to `actor`'s workspace.
pub(in crate::account) fn go_live(actor: &mut Actor) {
    use rocketchat::RcDate;
    use rocketchat::models::{Room, RoomType, Subscription, User};
    use rustket_core::sync::InitialData;

    let mut room: Room =
        serde_json::from_value(serde_json::json!({"_id": "r1", "t": "c", "name": "one"})).unwrap();
    room.t = RoomType::Channel;
    actor.ws.apply_initial(InitialData {
        me: User {
            id: "u1".into(),
            username: Some("ann".into()),
            ..Default::default()
        },
        subscriptions: vec![Subscription {
            id: "s1".into(),
            rid: "r1".into(),
            name: "one".into(),
            t: RoomType::Channel,
            open: true,
            ..Default::default()
        }],
        rooms: vec![room],
        next_since: Some(RcDate::now()),
        ..Default::default()
    });
    assert!(rustket_core::cache::account::live(&actor.ws));
}

/// A message of room `r1`, as the server sends it.
pub(in crate::account) fn message(id: &str) -> rocketchat::models::Message {
    serde_json::from_value(serde_json::json!({
        "_id": id, "rid": "r1", "msg": "text", "ts": {"$date": 1_000},
        "_updatedAt": {"$date": 1_000}, "u": {"_id": "u2", "username": "bob"},
    }))
    .unwrap()
}

/// Whether the saved data of `u1` in `dir` satisfies `cond` now (the
/// database opened and closed at once).
fn saved_now(dir: &Path, cond: impl Fn(&CachedState) -> bool) -> bool {
    CacheDb::open(dir, "u1")
        .ok()
        .and_then(|(db, _)| db.load_state().ok())
        .is_some_and(|s| cond(&s))
}

/// The app suspended, then a `Suspend` handled by `actor`; the reply's
/// receiver.
pub(in crate::account) fn suspend_cmd(
    app: &AppShared,
    actor: &mut Actor,
) -> tokio::sync::oneshot::Receiver<crate::account::lifecycle::SuspendAck> {
    use crate::account::lifecycle::{self, LifeCmd};

    app.net.set_suspended_for_tests(true);
    let (reply, ack) = tokio::sync::oneshot::channel();
    let _rt = runtime::runtime().unwrap().enter();
    assert!(lifecycle::handle(actor, LifeCmd::Suspend { reply }).is_continue());
    ack
}

/// With a cache open the answer waits for the end of
/// the batch and carries the cache, whose last batch of the suspension (the
/// Later data, which no pass collected here) was queued before it.
#[test]
fn suspend_ack_carries_the_open_cache() {
    use crate::account::lifecycle;

    let (_rk, app, _listener) = app();
    let mut actor = live_actor(&app, "suspend-ack");
    let dir = app.offline.dir(&actor.sid);
    actor.ws.set_later_tracking(true);
    actor.ws.set_message_starred(&message("m-later"), true);
    let mut ack = suspend_cmd(&app, &mut actor);
    assert!(
        ack.try_recv().is_err(),
        "answered before the end of the batch"
    );
    lifecycle::answer_suspends(&mut actor);
    let ack = ack.try_recv().expect("no answer at the end of the batch");
    let cache = ack.cache.expect("the open cache was not handed over");
    assert_eq!(cache.dir(), dir.as_path());
    assert!(cache.flush_blocking(WAIT), "the flush did not end");
    assert!(
        saved_now(&dir, |s| s.later.messages.iter().any(|m| m.id == "m-later")),
        "the last batch of the suspension was not queued"
    );
}

/// The answer follows the pass of its batch: what the batch changed is
/// queued before the cache is handed over, so its flush covers it.
#[test]
fn suspend_is_answered_after_the_pass_of_its_batch() {
    let (_rk, app, _listener) = app();
    let mut actor = live_actor(&app, "suspend-pass");
    let dir = app.offline.dir(&actor.sid);
    let mut ack = suspend_cmd(&app, &mut actor);
    assert!(ack.try_recv().is_err(), "answered before the pass");
    {
        let _rt = runtime::runtime().unwrap().enter();
        actor.after_batch();
    }
    let cache = ack
        .try_recv()
        .expect("no answer at the end of the batch")
        .cache
        .expect("the open cache was not handed over");
    assert!(cache.flush_blocking(WAIT), "the flush did not end");
    assert!(
        saved_now(&dir, |s| s.me.as_ref().is_some_and(|m| m.id == "u1")
            && s.subscriptions.iter().any(|x| x.rid == "r1")),
        "the batch's changes were not queued before the answer"
    );
}

/// The end of `actor`'s batch.
pub(in crate::account) fn end_batch(actor: &mut Actor) {
    let _rt = runtime::runtime().unwrap().enter();
    actor.after_batch();
}

/// The app resumed, then a `Resume` handled by `actor` and its batch ended.
pub(in crate::account) fn resume_cmd(app: &AppShared, actor: &mut Actor) {
    use crate::account::lifecycle::{self, LifeCmd};

    app.net.set_suspended_for_tests(false);
    {
        let _rt = runtime::runtime().unwrap().enter();
        assert!(lifecycle::handle(actor, LifeCmd::Resume).is_continue());
    }
    end_batch(actor);
}

/// The next cache result `actor` gets (at most [`WAIT`]); results of other
/// work before it are dropped, the memory of encrypted rooms a cache waits for
/// is taken.
pub(in crate::account) fn skip_to_cache(actor: &mut Actor) -> CacheDone {
    loop {
        match next_done(actor) {
            Done::Cache(d) => return d,
            Done::Kept(d) => {
                crate::account::kept::done(actor, d);
                end_batch(actor);
            }
            _ => {}
        }
    }
}

/// The open `actor` asked for ends and is installed; the batch ends.
pub(in crate::account) fn finish_open(actor: &mut Actor) {
    let opened = skip_to_cache(actor);
    assert!(matches!(opened, CacheDone::Opened { .. }));
    done(actor, opened);
    end_batch(actor);
    assert!(actor.cache.cache.is_open());
}

/// A suspension taken in the batch of the sign-in, before its pass: the
/// answer comes at once, and the pass that follows opens nothing. The resume
/// opens the cache and fills it.
#[test]
fn a_suspension_in_the_batch_of_the_sign_in_opens_no_cache() {
    let (_rk, app, _listener) = app();
    let mut actor = signed_in(&app, "suspend-batch");
    let dir = app.offline.dir(&actor.sid);
    let mut ack = suspend_cmd(&app, &mut actor);
    assert!(ack.try_recv().expect("the answer waited").cache.is_none());
    end_batch(&mut actor);
    assert!(!is_opening(&actor), "opened after the answer");
    assert!(done_within(&mut actor, QUIET).is_none());
    assert!(!dir.exists());

    go_live(&mut actor);
    resume_cmd(&app, &mut actor);
    finish_open(&mut actor);
    let handle = actor.cache.cache.handle().unwrap();
    assert!(handle.flush_blocking(WAIT));
    assert!(saved_now(&dir, |s| s
        .subscriptions
        .iter()
        .any(|x| x.rid == "r1")));
}

/// Signs `uid` in on `actor` as a finished login does.
fn log_in(actor: &mut Actor, uid: &str) {
    let client = rocketchat::RestClient::new(
        actor.url.clone(),
        &rustket_core::session::tls_for(&[]).unwrap(),
    )
    .unwrap();
    let result = rocketchat::rest::LoginResult {
        user_id: uid.into(),
        auth_token: "token-1".into(),
        me: None,
    };
    let _rt = runtime::runtime().unwrap().enter();
    drop(crate::account::login::logged_in(actor, client, result));
}

/// A login that ends while the account is at rest signs in and opens
/// nothing; the resume does.
#[test]
fn a_sign_in_while_suspended_opens_its_cache_at_the_resume() {
    let (_rk, app, _listener) = app();
    let sid = configure(&app, None);
    let (mut actor, _cmd) = bare_actor(&app, sid, "http://127.0.0.1:1");
    let dir = app.offline.dir(&actor.sid);
    let mut ack = suspend_cmd(&app, &mut actor);
    assert!(ack.try_recv().is_ok());
    end_batch(&mut actor);

    log_in(&mut actor, "u1");
    end_batch(&mut actor);
    // The sign-in deletes what another user may have left.
    wait_free(&app.offline, &dir);
    end_batch(&mut actor);
    assert!(actor.is_signed_in());
    assert!(!is_opening(&actor) && !actor.cache.waiting);
    assert!(!dir.exists());

    resume_cmd(&app, &mut actor);
    finish_open(&mut actor);
}

/// The account's directory becomes free after the answer: nothing opens
/// until the resume.
#[test]
fn a_directory_free_while_suspended_is_opened_at_the_resume() {
    let (_rk, app, _listener) = app();
    let mut actor = signed_in(&app, "suspend-free");
    let dir = app.offline.dir(&actor.sid);
    app.offline.lock().deleting(dir.clone());
    end_batch(&mut actor);
    assert!(actor.cache.waiting);
    let mut ack = suspend_cmd(&app, &mut actor);
    assert!(ack.try_recv().is_ok());
    end_batch(&mut actor);

    app.offline.deleted(&dir);
    let free = skip_to_cache(&mut actor);
    assert!(matches!(free, CacheDone::Free));
    done(&mut actor, free);
    end_batch(&mut actor);
    assert!(!is_opening(&actor));
    assert!(!dir.exists());

    resume_cmd(&app, &mut actor);
    finish_open(&mut actor);
}

/// A sign-out while the cache is being opened: the open goes on and may make
/// the directory again, so the answer waits for its end all the same.
#[test]
fn a_suspension_waits_for_an_open_purged_meanwhile() {
    let (_rk, app, _listener) = app();
    let mut actor = signed_in(&app, "suspend-purged");
    let dir = app.offline.dir(&actor.sid);
    pass(&mut actor);
    assert!(is_opening(&actor));
    actor.credentials = None;
    purge(&mut actor);
    let mut ack = suspend_cmd(&app, &mut actor);
    end_batch(&mut actor);
    assert!(ack.try_recv().is_err(), "answered while the open ran");

    let late = skip_to_cache(&mut actor);
    assert!(matches!(late, CacheDone::Opened { .. }));
    done(&mut actor, late);
    end_batch(&mut actor);
    let ack = ack.try_recv().expect("no answer after the late open");
    assert!(ack.cache.is_none());
    wait_free(&app.offline, &dir);
    assert!(!dir.exists());
}

/// The own user's name in the saved data of `dir`, once what `actor` queued
/// is written.
fn saved_name(actor: &Actor, dir: &Path) -> Option<String> {
    if let Some(handle) = actor.cache.cache.handle() {
        assert!(handle.flush_blocking(WAIT));
    }
    let (db, _) = CacheDb::open(dir, "u1").unwrap();
    db.load_state().unwrap().me.and_then(|m| m.name)
}

/// The own user is called `name` from now on.
fn rename(actor: &mut Actor, name: &str) {
    actor.ws.apply_me(rocketchat::models::User {
        id: "u1".into(),
        username: Some("ann".into()),
        name: Some(name.into()),
        ..Default::default()
    });
}

/// `actor` suspended, answered and its batch ended.
pub(in crate::account) fn suspended_actor(app: &Arc<AppShared>, name: &str) -> Actor {
    let mut actor = live_actor(app, name);
    rename(&mut actor, "before");
    let mut ack = suspend_cmd(app, &mut actor);
    end_batch(&mut actor);
    assert!(ack.try_recv().unwrap().cache.is_some());
    actor
}

/// What an open cache would get while the account is at rest, also through a
/// second suspension, is written at the resume and not before.
#[test]
fn changes_while_suspended_are_written_at_the_resume() {
    let (_rk, app, _listener) = app();
    let mut actor = suspended_actor(&app, "suspend-changes");
    let dir = app.offline.dir(&actor.sid);
    assert_eq!(saved_name(&actor, &dir).as_deref(), Some("before"));

    rename(&mut actor, "during");
    actor.ws.set_later_tracking(true);
    actor.ws.set_message_starred(&message("m-later"), true);
    end_batch(&mut actor);
    assert_eq!(saved_name(&actor, &dir).as_deref(), Some("before"));
    let mut again = suspend_cmd(&app, &mut actor);
    end_batch(&mut actor);
    assert!(again.try_recv().unwrap().cache.is_some());
    assert_eq!(saved_name(&actor, &dir).as_deref(), Some("before"));
    assert!(
        !saved_now(&dir, |s| !s.later.messages.is_empty()),
        "the second suspension wrote its last batch"
    );

    resume_cmd(&app, &mut actor);
    assert_eq!(saved_name(&actor, &dir).as_deref(), Some("during"));
    // Later changes go out as ever.
    rename(&mut actor, "after");
    end_batch(&mut actor);
    assert_eq!(saved_name(&actor, &dir).as_deref(), Some("after"));
}

/// A suspension after a resume writes its last batch as the first one did.
#[test]
fn a_second_suspension_writes_its_last_batch() {
    let (_rk, app, _listener) = app();
    let mut actor = suspended_actor(&app, "suspend-twice");
    let dir = app.offline.dir(&actor.sid);
    resume_cmd(&app, &mut actor);
    rename(&mut actor, "second");
    let mut ack = suspend_cmd(&app, &mut actor);
    end_batch(&mut actor);
    assert!(ack.try_recv().unwrap().cache.is_some());
    assert_eq!(saved_name(&actor, &dir).as_deref(), Some("second"));
}

/// What was held for a user who signed out while suspended never reaches
/// the saved data of the next one.
#[test]
fn a_sign_out_while_suspended_drops_what_was_held() {
    let (_rk, app, _listener) = app();
    let mut actor = suspended_actor(&app, "suspend-next-user");
    let dir = app.offline.dir(&actor.sid);
    rename(&mut actor, "the first user");
    actor.ws.open_room("r1");
    end_batch(&mut actor);
    assert!(!actor.cache.held.is_empty());
    assert_eq!(actor.cache.held_asks.len(), 1);

    {
        let _rt = runtime::runtime().unwrap().enter();
        crate::account::signout::logged_out(&mut actor, "");
    }
    end_batch(&mut actor);
    assert!(actor.cache.held_asks.is_empty());
    log_in(&mut actor, "u2");
    end_batch(&mut actor);
    wait_free(&app.offline, &dir);
    resume_cmd(&app, &mut actor);
    finish_open(&mut actor);
    let handle = actor.cache.cache.handle().unwrap();
    assert!(handle.flush_blocking(WAIT));
    let (db, _) = CacheDb::open(&dir, "u2").unwrap();
    let state = db.load_state().unwrap();
    assert!(state.me.is_none(), "the first user's record was saved");
    assert!(state.subscriptions.is_empty() && state.rooms.is_empty());
}

/// The account ends while at rest: its cache closes without a write.
#[test]
fn a_shutdown_while_suspended_writes_nothing() {
    use crate::account::lifecycle::{self, LifeCmd};

    let (_rk, app, _listener) = app();
    let mut actor = suspended_actor(&app, "suspend-shutdown");
    let dir = app.offline.dir(&actor.sid);
    let handle = actor.cache.cache.handle().unwrap().clone();
    rename(&mut actor, "during");
    actor.ws.set_later_tracking(true);
    actor.ws.set_message_starred(&message("m-later"), true);
    {
        let _rt = runtime::runtime().unwrap().enter();
        assert!(lifecycle::handle(&mut actor, LifeCmd::Shutdown).is_break());
    }
    end_batch(&mut actor);
    assert!(!actor.cache.cache.is_open());
    assert!(handle.flush_blocking(WAIT));
    assert_eq!(saved_name(&actor, &dir).as_deref(), Some("before"));
    assert!(!saved_now(&dir, |s| !s.later.messages.is_empty()));
}

/// Reading saved rows stamps them as used, a write: a room opened while the
/// account is at rest gets them at the resume.
#[test]
fn saved_rows_wanted_while_suspended_come_at_the_resume() {
    let (_rk, app, _listener) = app();
    let mut actor = live_actor(&app, "suspend-seeds");
    save_rows(&actor, &["m1"]);
    let mut ack = suspend_cmd(&app, &mut actor);
    end_batch(&mut actor);
    assert!(ack.try_recv().is_ok());

    actor.ws.open_room("r1");
    end_batch(&mut actor);
    assert_eq!(actor.cache.held_asks.len(), 1);
    assert!(seeded(&actor).is_empty());

    resume_cmd(&app, &mut actor);
    let seed = skip_to_cache(&mut actor);
    assert!(matches!(seed, CacheDone::Seed { .. }));
    done(&mut actor, seed);
    assert_eq!(seeded(&actor), ["m1"]);
}

/// `suspend` gave up waiting for the open: its late end installs the cache
/// and writes nothing before the resume.
#[test]
fn an_open_that_outlasts_the_suspension_writes_nothing() {
    let (_rk, app, _listener) = app();
    let mut actor = signed_in(&app, "suspend-given-up");
    let dir = app.offline.dir(&actor.sid);
    go_live(&mut actor);
    pass(&mut actor);
    let ack = suspend_cmd(&app, &mut actor);
    end_batch(&mut actor);
    drop(ack);
    finish_open(&mut actor);
    let handle = actor.cache.cache.handle().unwrap().clone();
    assert!(handle.flush_blocking(WAIT));
    assert!(!saved_now(&dir, |s| s.me.is_some()), "written after it");
    end_batch(&mut actor);

    resume_cmd(&app, &mut actor);
    assert!(handle.flush_blocking(WAIT));
    assert!(saved_now(&dir, |s| s.me.is_some()));
}

/// `suspend` gave up waiting for the open and was called again: the batch
/// that ends the open is written for the second answer.
#[test]
fn an_open_that_a_second_suspension_awaits_is_written() {
    let (_rk, app, _listener) = app();
    let mut actor = signed_in(&app, "suspend-again");
    let dir = app.offline.dir(&actor.sid);
    go_live(&mut actor);
    pass(&mut actor);
    drop(suspend_cmd(&app, &mut actor));
    end_batch(&mut actor);
    let mut ack = suspend_cmd(&app, &mut actor);
    finish_open(&mut actor);
    let cache = ack.try_recv().expect("no answer after the open").cache;
    assert!(cache.unwrap().flush_blocking(WAIT));
    assert!(saved_now(&dir, |s| s.me.is_some()), "not saved");
}

/// A `Resume` that finds the app suspended again suspends the account
/// without an answer: its batches are still written, for the `Suspend` that
/// follows, whose answer covers them.
#[test]
fn a_suspension_without_a_reply_still_writes_until_it_is_answered() {
    use crate::account::lifecycle::{self, LifeCmd};

    let (_rk, app, _listener) = app();
    let mut actor = live_actor(&app, "suspend-no-reply");
    let dir = app.offline.dir(&actor.sid);
    app.net.set_suspended_for_tests(true);
    {
        let _rt = runtime::runtime().unwrap().enter();
        assert!(lifecycle::handle(&mut actor, LifeCmd::Resume).is_continue());
    }
    assert!(lifecycle::is_suspended(&actor));
    rename(&mut actor, "between");
    end_batch(&mut actor);
    let mut ack = suspend_cmd(&app, &mut actor);
    end_batch(&mut actor);
    assert!(ack.try_recv().unwrap().cache.is_some());
    assert_eq!(saved_name(&actor, &dir).as_deref(), Some("between"));
    rename(&mut actor, "during");
    end_batch(&mut actor);
    assert_eq!(saved_name(&actor, &dir).as_deref(), Some("between"));
}

/// An account that starts after a `suspend` reads its token and opens its
/// cache at the resume, also in a process that began suspended; one that
/// only began suspended opens it at once.
#[test]
fn an_account_started_while_suspended_opens_its_cache_at_the_resume() {
    use rustket_core::secrets::{SecretStore as _, secret_key};

    use crate::account::restore::StartMode;
    use crate::dto::account::AccountPhase;

    let rt = runtime::runtime().unwrap();
    let start = |app: &Arc<AppShared>| {
        rt.block_on(app.secrets.status()).unwrap();
        let sid = configure(app, Some("u1"));
        let store = app.secrets.store().unwrap();
        store.set(&secret_key(&sid, "u1"), "token-1").unwrap();
        let account = app.spawn_account(sid.clone(), StartMode::Restore).unwrap();
        (account, app.offline.dir(&sid))
    };
    let wait_opened = |dir: &Path| {
        let deadline = Instant::now() + WAIT;
        while !dir.join("cache.sqlite").exists() {
            assert!(Instant::now() < deadline, "the cache was not opened");
            std::thread::sleep(Duration::from_millis(5));
        }
    };

    for began in [false, true] {
        let (rk, app, _listener) = app();
        if began {
            app.net.begin_for_tests();
        }
        rt.block_on(rk.suspend()).unwrap();
        let (account, dir) = start(&app);
        let deadline = Instant::now() + WAIT;
        while account.state().phase != AccountPhase::Suspended {
            assert!(Instant::now() < deadline, "the token was not read");
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(QUIET);
        assert!(!dir.exists(), "opened while suspended, began: {began}");
        rk.resume();
        wait_opened(&dir);
    }

    let (rk, app, _listener) = app();
    app.net.begin_for_tests();
    let (_account, dir) = start(&app);
    wait_opened(&dir);
    drop(rk);
}

/// Without an open cache the answer comes at once, as before the cache,
/// and carries none.
#[test]
fn a_suspension_without_an_open_cache_answers_at_once() {
    let (_rk, app, _listener) = app();
    let mut actor = signed_in(&app, "suspend-none");
    let mut ack = suspend_cmd(&app, &mut actor);
    let ack = ack.try_recv().expect("the answer waited");
    assert!(ack.cache.is_none());
    assert!(ack.closing.is_none());
}

/// A suspension while the cache is still being opened (right after a
/// sign-in, at a cold start) waits for the open: it is answered at the end
/// of the batch that installs it, with the cache, whose flush then holds
/// what the account showed (that batch's pass writes everything).
#[test]
fn a_suspension_during_the_open_waits_for_it() {
    let (_rk, app, _listener) = app();
    let mut actor = signed_in(&app, "suspend-opening");
    let dir = app.offline.dir(&actor.sid);
    go_live(&mut actor);
    pass(&mut actor);
    assert!(actor.cache.cache.is_opening());
    let mut ack = suspend_cmd(&app, &mut actor);
    {
        let _rt = runtime::runtime().unwrap().enter();
        actor.after_batch();
    }
    assert!(
        ack.try_recv().is_err(),
        "answered while the open was in flight"
    );
    let opened = next_cache(&mut actor);
    {
        let _rt = runtime::runtime().unwrap().enter();
        done(&mut actor, opened);
        actor.after_batch();
    }
    let cache = ack
        .try_recv()
        .expect("no answer at the end of the batch that installed the open")
        .cache
        .expect("the opened cache was not handed over");
    assert!(cache.flush_blocking(WAIT), "the flush did not end");
    assert!(
        saved_now(&dir, |s| s.me.as_ref().is_some_and(|m| m.id == "u1")
            && s.subscriptions.iter().any(|x| x.rid == "r1")),
        "what the account showed was not saved"
    );
}

/// A suspension during an open that fails is answered at the end of that
/// batch, without a cache: nothing is saved and nothing waits.
#[test]
fn a_suspension_during_a_failed_open_answers_without_a_cache() {
    let (_rk, app, _listener) = app();
    let mut actor = signed_in(&app, "suspend-open-fails");
    let dir = app.offline.dir(&actor.sid);
    go_live(&mut actor);
    pass(&mut actor);
    let mut ack = suspend_cmd(&app, &mut actor);
    {
        let _rt = runtime::runtime().unwrap().enter();
        actor.after_batch();
    }
    assert!(ack.try_recv().is_err());
    // The open's real result is replaced by a failure.
    drop(next_cache(&mut actor));
    {
        let _rt = runtime::runtime().unwrap().enter();
        done(
            &mut actor,
            CacheDone::Opened {
                user: "u1".into(),
                dir: dir.clone(),
                result: Box::new(Err("the disk is gone".into())),
            },
        );
        actor.after_batch();
    }
    let answer = ack.try_recv().expect("no answer after the failed open");
    assert!(answer.cache.is_none());
    assert!(!actor.cache.cache.is_open() && !actor.cache.cache.is_opening());
    assert!(
        !saved_now(&dir, |s| s.me.is_some()),
        "saved after a failed open"
    );
}

/// The shutdown queues the batch's changes and closes the cache; no pass
/// opens it again.
#[test]
fn shutdown_closes_the_cache() {
    use crate::account::lifecycle::{self, LifeCmd};

    let (_rk, app, _listener) = app();
    let mut actor = live_actor(&app, "shutdown");
    let dir = app.offline.dir(&actor.sid);
    {
        let _rt = runtime::runtime().unwrap().enter();
        assert!(lifecycle::handle(&mut actor, LifeCmd::Shutdown).is_break());
        actor.after_batch();
    }
    assert!(!actor.cache.cache.is_open(), "the cache stayed open");
    assert!(
        !actor.cache.cache.is_opening(),
        "a pass after the shutdown opened it again"
    );
    assert!(done_within(&mut actor, QUIET).is_none());
    // Its thread writes what was queued, then stops.
    let deadline = Instant::now() + WAIT;
    while !saved_now(&dir, |s| s.me.as_ref().is_some_and(|m| m.id == "u1")) {
        assert!(
            Instant::now() < deadline,
            "the batch's changes were not written"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

// --- saved rows -----------------------------------------------------------

/// Writes rows `ids` of room `r1` ([`message`]) into the open cache of
/// `actor` and waits until they are on disk.
pub(in crate::account) fn save_rows(actor: &Actor, ids: &[&str]) {
    use rustket_core::cache::TimelineKey;

    save_timeline(
        actor,
        CachedTimeline {
            key: TimelineKey::room("r1"),
            parent: None,
            messages: ids.iter().map(|id| message(id)).collect(),
        },
    );
}

/// Writes `timeline` into the open cache of `actor` and waits until it is
/// on disk.
pub(in crate::account) fn save_timeline(actor: &Actor, timeline: CachedTimeline) {
    let handle = actor.cache.cache.handle().expect("the cache is open");
    handle.write(Batch {
        timelines: vec![timeline],
        ..Batch::default()
    });
    assert!(handle.flush_blocking(WAIT), "the rows were not written");
}

/// The ids `r1`'s timeline shows from the saved data.
fn seeded(actor: &Actor) -> Vec<String> {
    actor
        .ws
        .timeline("r1")
        .filter(|t| t.has_seeded())
        .map(|t| t.iter().map(|i| i.message.id.clone()).collect())
        .unwrap_or_default()
}

/// A timeline opened before its first page while the
/// account is not connected (here a live one: not the offline cache) gets
/// its saved rows once, also while the writes are held after a failure; a
/// seed of an earlier instance of the timeline is dropped; nothing is asked
/// while connected or once the cache was closed.
#[test]
fn seeds_are_asked_once_and_stale_ones_dropped() {
    use rustket_core::workspace::ConnectionState;

    let (_rk, app, _listener) = app();
    let mut actor = live_actor(&app, "seeds");
    save_rows(&actor, &["m1", "m2"]);
    actor.ws.apply_connection(ConnectionState::Connected);
    actor.ws.open_room("r1");
    pass(&mut actor);
    assert!(
        done_within(&mut actor, QUIET).is_none(),
        "saved rows asked while connected"
    );

    actor.ws.apply_connection(ConnectionState::Disconnected);
    assert!(!actor.ws.from_cache());
    // A failed write holds the writes, not the reads.
    actor.cache.hold.failed(Instant::now());
    pass(&mut actor);
    let first = next_cache(&mut actor);
    assert!(matches!(first, CacheDone::Seed { rows: Some(_), .. }));
    pass(&mut actor);
    assert!(
        done_within(&mut actor, QUIET).is_none(),
        "the same timeline asked twice"
    );

    // Opened again before the answer: the answer is the old instance's.
    actor.ws.close_room("r1");
    actor.ws.open_room("r1");
    done(&mut actor, first);
    assert!(seeded(&actor).is_empty(), "a stale seed was applied");
    pass(&mut actor);
    let second = next_cache(&mut actor);
    done(&mut actor, second);
    assert_eq!(seeded(&actor), ["m1", "m2"]);

    // A new instance wants its rows; the shutdown's close and the passes
    // after it ask for nothing.
    actor.ws.close_room("r1");
    actor.ws.open_room("r1");
    close(&mut actor);
    pass(&mut actor);
    assert!(
        done_within(&mut actor, QUIET).is_none(),
        "saved rows asked after the shutdown"
    );
}
