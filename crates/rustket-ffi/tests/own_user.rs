//! The own user: no `/me` of before a change replaces what was told since,
//! neither that of a sync, at a start (the full load) and after a reconnect
//! (the delta), nor one the session reads again.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rustket_ffi::{Account, LoginOutcome, PresenceStatus, Rustket, StatusClear, SyncStatus};
use serde_json::{Value, json};
use support::account::*;
use support::block_on_foreign;
use support::mock_rc::{Gate, MockRc, Reply, Take, UID};

/// The user as the server has them, and how often `/me` was asked and
/// answered.
struct User {
    name: Mutex<&'static str>,
    status: Mutex<&'static str>,
    maker: AtomicBool,
    asked: AtomicUsize,
    answered: AtomicUsize,
    /// What is asked meanwhile is answered once it opens, with the user as
    /// they were when asked.
    held: Mutex<Option<Gate>>,
    /// Later requests are refused for asking too often.
    limited: AtomicBool,
}

impl User {
    /// The answer to one `/me`, as the user is now.
    fn reply(self: &Arc<Self>) -> Reply {
        if self.limited.load(Ordering::SeqCst) {
            return Reply::rate_limited(60_000);
        }
        let status = *self.status.lock().unwrap();
        let roles = if self.maker.load(Ordering::SeqCst) {
            json!(["user", "maker"])
        } else {
            json!(["user"])
        };
        let me = json!({"_id": UID, "username": "alice", "name": *self.name.lock().unwrap(),
                        "roles": roles, "status": status, "statusDefault": status,
                        "active": true, "success": true});
        let counted = self.clone();
        let reply = Reply::json(200, me).then(move || {
            counted.answered.fetch_add(1, Ordering::SeqCst);
        });
        match &*self.held.lock().unwrap() {
            Some(gate) => reply.held(gate),
            None => reply,
        }
    }
}

/// The mock with its user, a role "maker" that may create channels, and
/// `rooms.get` in the hand of the test.
struct Scene {
    mock: MockRc,
    user: Arc<User>,
    /// Each later `rooms.get` waits for it.
    rooms: Arc<Mutex<Option<Gate>>>,
    /// The next `rooms.get` fails.
    fail: Arc<AtomicBool>,
    rk: Arc<Rustket>,
    account: Arc<Account>,
    rec: Arc<Recorder>,
}

impl Scene {
    fn new(name: &str) -> Self {
        let mock = MockRc::start();
        let user = Arc::new(User {
            name: Mutex::new("Old"),
            status: Mutex::new("online"),
            maker: AtomicBool::new(false),
            asked: AtomicUsize::new(0),
            answered: AtomicUsize::new(0),
            held: Mutex::new(None),
            limited: AtomicBool::new(false),
        });
        let u = user.clone();
        mock.route_fn("GET", "/api/v1/me", move |_| {
            let reply = u.reply();
            // Last: a test that sees the count changes the user, and lets
            // later requests go, which must not reach this one.
            u.asked.fetch_add(1, Ordering::SeqCst);
            reply
        });
        let may = json!([{"_id": "create-c", "roles": ["maker"],
                          "_updatedAt": "2024-01-01T00:00:00.000Z"}]);
        let may = json!({"update": may, "remove": [], "success": true});
        mock.route("GET", "/api/v1/permissions.listAll", Reply::json(200, may));
        let rooms: Arc<Mutex<Option<Gate>>> = Arc::default();
        let fail = Arc::new(AtomicBool::new(false));
        let (held, failing) = (rooms.clone(), fail.clone());
        mock.intercept(move |r| {
            if !r.is("GET", "/api/v1/rooms.get") {
                return Take::Route;
            }
            if failing.swap(false, Ordering::SeqCst) {
                return Take::Instead(Reply::json(500, json!({"success": false})));
            }
            match &*held.lock().unwrap() {
                Some(gate) => Take::Hold(gate.clone()),
                None => Take::Route,
            }
        });
        let (rk, account, _dirs) = account_on(&mock, name);
        let rec = Recorder::new();
        account.set_observer(Some(rec.clone()));
        Self {
            mock,
            user,
            rooms,
            fail,
            rk,
            account,
            rec,
        }
    }

    /// Signs in without waiting for the load, or, for a `reconnect`, waits
    /// for it and connects anew after `before`. Then `during` runs, and the
    /// sync is waited for.
    fn sync(&self, reconnect: bool, before: impl FnOnce(), during: impl FnOnce()) {
        let login = || {
            let account = self.account.clone();
            std::thread::spawn(move || login(&account, "alice", "pw"))
        };
        let signed_in = if reconnect {
            sign_in(&self.account, &self.rec);
            before();
            self.rk.network_changed(true);
            None
        } else {
            before();
            Some(login())
        };
        during();
        if let Some(login) = signed_in {
            assert_eq!(login.join().unwrap(), Ok(LoginOutcome::SignedIn));
        }
    }

    /// Waits until the sync has its answer to `/me`, which came after
    /// `earlier` others.
    fn me_answered(&self, earlier: usize) {
        wait_until("/me answered", || {
            self.user.answered.load(Ordering::SeqCst) > earlier
        });
    }

    fn user_data(&self) {
        let args = json!([{"type": "updated", "diff": {}, "unset": {}}]);
        self.mock
            .stream("stream-notify-user", &format!("{UID}/userData"), args);
    }

    fn give_role(&self) {
        self.user.maker.store(true, Ordering::SeqCst);
        let given: Value =
            json!([{"type": "added", "_id": "maker", "u": {"_id": UID, "username": "alice"}}]);
        self.mock
            .stream("stream-notify-logged", "roles-change", given);
    }

    fn name(&self) -> Option<String> {
        self.account.state().me.and_then(|m| m.name)
    }

    /// The status changes, on the server and with its event.
    fn set_status(&self, status: &'static str, code: i64) {
        *self.user.status.lock().unwrap() = status;
        self.user_data();
        let told = json!([[UID, "alice", code, ""]]);
        self.mock
            .stream("stream-notify-logged", "user-status", told);
    }

    fn status(&self) -> PresenceStatus {
        self.account.state().me.unwrap().status
    }

    fn asked(&self) -> usize {
        self.user.asked.load(Ordering::SeqCst)
    }

    /// What is asked of `/me` from now on waits for the gate.
    fn hold_me(&self) -> Gate {
        let gate = Gate::new();
        *self.user.held.lock().unwrap() = Some(gate.clone());
        gate
    }

    /// Lets the held answers go, `n` of them: `holds` is true and stays so.
    /// Later requests are answered at once.
    fn answers(&self, gate: &Gate, n: usize, what: &str, holds: impl Fn(&Self) -> bool) {
        let before = self.user.answered.load(Ordering::SeqCst);
        *self.user.held.lock().unwrap() = None;
        gate.open();
        self.me_answered(before + n - 1);
        let until = std::time::Instant::now() + Duration::from_millis(500);
        while std::time::Instant::now() < until {
            assert!(holds(self), "{what} after an older answer");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn may_create(&self) -> bool {
        self.account.state().abilities.create_channel
    }

    /// Lets the held rooms go and waits until the sync is applied: `holds`
    /// is true then, and stays so.
    fn finish(&self, gate: &Gate, what: &str, holds: impl Fn(&Self) -> bool) {
        gate.open();
        wait_until("the sync", || online(&self.account.state()));
        let until = std::time::Instant::now() + Duration::from_millis(300);
        while std::time::Instant::now() < until {
            assert!(holds(self), "{what} after the sync");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

/// How many `/me` come before the last one of a sync: that beside the connect
/// at a start; then the full load's, and one of the reconnect's two.
fn earlier(reconnect: bool) -> usize {
    if reconnect { 3 } else { 1 }
}

/// Changed after the start asked for the user, or while nothing was
/// connected: no event tells it.
#[test]
fn a_change_before_the_streams_is_shown() {
    for reconnect in [false, true] {
        let s = Scene::new(&format!("own-before-{reconnect}"));
        let sub = Gate::new();
        s.sync(
            reconnect,
            || {
                let user_data = |v: &Value| {
                    v["params"][0]
                        .as_str()
                        .is_some_and(|e| e.ends_with("/userData"))
                };
                s.mock.hold_ready(user_data, &sub);
            },
            || {
                if !reconnect {
                    s.me_answered(0);
                }
                *s.user.name.lock().unwrap() = "New";
                sub.open();
            },
        );
        wait_until("the new name", || s.name().as_deref() == Some("New"));
        wait_until("the sync", || online(&s.account.state()));
        assert_eq!(s.name().as_deref(), Some("New"));
    }
}

/// Changed, with its event, after the sync asked for the user and before the
/// sync is done.
#[test]
fn a_change_told_during_a_sync_stays() {
    for reconnect in [false, true] {
        let s = Scene::new(&format!("own-during-{reconnect}"));
        let gate = Gate::new();
        s.sync(
            reconnect,
            || *s.rooms.lock().unwrap() = Some(gate.clone()),
            || {
                s.me_answered(earlier(reconnect));
                *s.user.name.lock().unwrap() = "New";
                s.user_data();
                wait_until("the change", || s.name().as_deref() == Some("New"));
                s.finish(&gate, "the new name", |s| {
                    s.name().as_deref() == Some("New")
                });
            },
        );
    }
}

/// A role given after the sync asked for the user, which no `userData` tells.
#[test]
fn a_role_given_during_a_sync_stays() {
    for reconnect in [false, true] {
        let s = Scene::new(&format!("own-role-{reconnect}"));
        let gate = Gate::new();
        s.sync(
            reconnect,
            || *s.rooms.lock().unwrap() = Some(gate.clone()),
            || {
                s.me_answered(earlier(reconnect));
                s.give_role();
                if reconnect {
                    wait_until("the role", || s.may_create());
                } else {
                    // The permissions are not known before the load is in.
                    s.me_answered(earlier(false) + 1);
                }
                s.finish(&gate, "the role", Scene::may_create);
            },
        );
    }
}

/// The first try of the sync fails, and a role is given before the second.
#[test]
fn a_role_given_before_the_second_try_stays() {
    for reconnect in [false, true] {
        let s = Scene::new(&format!("own-retry-{reconnect}"));
        s.sync(
            reconnect,
            || s.fail.store(true, Ordering::SeqCst),
            || {
                wait_until("the failed try", || {
                    matches!(s.account.state().sync, SyncStatus::Retrying { .. })
                });
                s.give_role();
            },
        );
        wait_until("the role", || s.may_create());
        wait_until("the second try", || online(&s.account.state()));
        assert!(s.may_create());
    }
}

/// After a reconnect the sync and the session have asked for the user when a
/// change is told and shown; their answers come later, and nothing newer
/// follows (the next request is refused for asking too often).
fn told_before_the_answers(
    name: &str,
    what: &str,
    change: impl Fn(&Scene),
    shown: impl Fn(&Scene) -> bool,
) {
    let s = Scene::new(name);
    sign_in(&s.account, &s.rec);
    let asked = s.asked();
    let gate = s.hold_me();
    s.rk.network_changed(true);
    wait_until("both /me", || s.asked() == asked + 2);
    s.user.limited.store(true, Ordering::SeqCst);
    change(&s);
    wait_until(what, || shown(&s));
    s.answers(&gate, 2, what, shown);
}

#[test]
fn a_status_told_while_the_user_is_read_again_stays() {
    let busy = |s: &Scene| s.status() == PresenceStatus::Busy;
    let change = |s: &Scene| s.set_status("busy", 3);
    told_before_the_answers("own-again-status", "the status", change, busy);
}

/// The same for the user's own choice, of which this server tells nothing.
#[test]
fn a_status_chosen_while_the_user_is_read_again_stays() {
    let busy = |s: &Scene| s.status() == PresenceStatus::Busy;
    let choose = |s: &Scene| {
        let done = Reply::json(200, json!({"success": true}));
        s.mock.route("POST", "/api/v1/users.setStatus", done);
        let account = s.account.clone();
        let set = async move {
            let busy = PresenceStatus::Busy;
            account.set_status(busy, StatusClear::Never).await
        };
        assert!(block_on_foreign(set).is_ok());
    };
    told_before_the_answers("own-again-choice", "the choice", choose, busy);
}

#[test]
fn a_role_given_while_the_user_is_read_again_stays() {
    let given = Scene::give_role;
    told_before_the_answers("own-again-role", "the role", given, Scene::may_create);
}

/// Two requests of the session, the first answered last.
#[test]
fn the_user_asked_for_last_stays() {
    let s = Scene::new("own-slow");
    sign_in(&s.account, &s.rec);
    let asked = s.asked();
    let gate = s.hold_me();
    s.user_data();
    wait_until("the slow one", || s.asked() == asked + 1);
    *s.user.held.lock().unwrap() = None;
    *s.user.name.lock().unwrap() = "New";
    s.user_data();
    let renamed = |s: &Scene| s.name().as_deref() == Some("New");
    wait_until("the new name", || renamed(&s));
    s.answers(&gate, 1, "the new name", renamed);
}
