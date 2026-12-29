//! The device's push token (`Rustket.set_push_token`, `clear_push_token`),
//! its registration by a signed-in account (`AccountSnapshot.push`) and an
//! incoming push (`Rustket.push_note`), against the mock server of
//! `support/mock_rc.rs`. The reading of a push's data over a table of
//! hostile maps is a unit test (`src/push.rs`).

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rustket_ffi::{
    Account, AccountPhase, FfiError, LoginOutcome, PushNoteKind, PushStatus, PushTokenKind, Rustket,
};
use serde_json::{Value, json};
use support::account::*;
use support::mock_rc::{Gate, MockRc, Reply, UID};
use support::{block_on_foreign, dirs};

const TOKEN_PATH: &str = "/api/v1/push.token";
const INFO_PATH: &str = "/api/v1/push.info";
const APP: &str = "rustket-test";

/// Bounds a window in which something must not happen.
const QUIET_WINDOW: Duration = Duration::from_millis(400);

/// The answers `POST push.token` gets in turn; a success after them.
type Answers = Arc<Mutex<VecDeque<Reply>>>;

fn registered_reply(value: &str) -> Reply {
    Reply::json(
        200,
        json!({"result": {"_id": "r1", "token": {"gcm": value}, "appName": APP,
                          "userId": UID, "enabled": true}, "success": true}),
    )
}

/// Routes `push.token` (POST: the scripted answers, then a success that
/// echoes the token; DELETE: a success) and `push.info` (a gateway that is
/// not Rocket.Chat's own; [`official_gateway`] changes it).
fn push_routes(mock: &MockRc) -> Answers {
    let answers: Answers = Arc::default();
    let a = answers.clone();
    mock.route_fn("POST", TOKEN_PATH, move |r| {
        let next = a.lock().unwrap().pop_front();
        next.unwrap_or_else(|| registered_reply(r.json()["value"].as_str().unwrap_or("")))
    });
    mock.route(
        "DELETE",
        TOKEN_PATH,
        Reply::json(200, json!({"success": true})),
    );
    mock.route("GET", INFO_PATH, info_reply(false));
    answers
}

/// The answer of `push.info`; `official`: the server sends through
/// Rocket.Chat's own gateway.
fn info_reply(official: bool) -> Reply {
    Reply::json(
        200,
        json!({"pushGatewayEnabled": true, "defaultPushGateway": official, "success": true}),
    )
}

/// From now on the server sends through Rocket.Chat's own gateway.
fn official_gateway(mock: &MockRc) {
    mock.route("GET", INFO_PATH, info_reply(true));
}

/// `set_push_token` as a host calls it (awaited on a foreign executor).
fn set_token(
    rk: &Arc<Rustket>,
    kind: PushTokenKind,
    value: String,
    app: String,
) -> Result<(), FfiError> {
    let rk = rk.clone();
    block_on_foreign(async move { rk.set_push_token(kind, value, app).await })
}

fn clear_token(rk: &Arc<Rustket>) {
    let rk = rk.clone();
    block_on_foreign(async move { rk.clear_push_token().await });
}

struct Setup {
    mock: MockRc,
    rk: Arc<Rustket>,
    account: Arc<Account>,
    rec: Arc<Recorder>,
    answers: Answers,
}

/// A started `Rustket` on a mock with the push routes; `prepare` runs
/// before the sign-in (skipped when `sign_in` is false). `None` when a
/// proxy hides the mock.
fn setup(name: &str, signed_in: bool, prepare: impl FnOnce(&MockRc)) -> Option<Setup> {
    let mock = MockRc::start();
    let answers = push_routes(&mock);
    prepare(&mock);
    let (rk, account, _dirs) = account_on(&mock, name);
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    if signed_in {
        sign_in(&account, &rec);
    }
    Some(Setup {
        mock,
        rk,
        account,
        rec,
        answers,
    })
}

impl Setup {
    fn set(&self, value: &str) {
        set_token(
            &self.rk,
            PushTokenKind::Fcm,
            value.to_owned(),
            APP.to_owned(),
        )
        .unwrap();
    }

    fn clear(&self) {
        clear_token(&self.rk);
    }

    fn status(&self) -> PushStatus {
        self.account.state().push.status
    }

    /// Waits until the account's latest state has `status`.
    fn wait_status(&self, status: PushStatus) {
        wait_until(&format!("push status {status:?}"), || {
            self.status() == status
        });
    }

    /// The values the `POST push.token` requests carried, in order.
    fn posted(&self) -> Vec<String> {
        self.mock
            .requests_to("POST", TOKEN_PATH)
            .iter()
            .map(|r| r.json()["value"].as_str().unwrap_or_default().to_owned())
            .collect()
    }

    fn deleted(&self) -> Vec<Value> {
        self.mock
            .requests_to("DELETE", TOKEN_PATH)
            .iter()
            .map(support::mock_rc::Request::json)
            .collect()
    }

    /// How often `push.info` was asked.
    fn asked(&self) -> usize {
        self.mock.requests_to("GET", INFO_PATH).len()
    }

    fn wait_asked(&self, n: usize) {
        wait_until(&format!("{n} questions"), || self.asked() >= n);
    }

    /// `push.info` answers `reply` from now on.
    fn info(&self, reply: Reply) {
        self.mock.route("GET", INFO_PATH, reply);
    }

    fn wait_posts(&self, n: usize) {
        wait_until(&format!("{n} registrations"), || self.posted().len() >= n);
    }

    fn answer_next(&self, reply: Reply) {
        self.answers.lock().unwrap().push_back(reply);
    }

    fn suspend(&self) {
        let rk = self.rk.clone();
        block_on_foreign(async move { rk.suspend().await }).unwrap();
    }

    /// Resumes and waits until the resumed session is online and synced.
    fn resume(&self) {
        let from = self.rec.seen.lock().unwrap().states.len();
        self.rk.resume();
        self.rec.wait("online after the resume", |s| {
            s.states[from..].iter().find(|x| online(x)).cloned()
        });
    }

    fn logout(&self) {
        let a = self.account.clone();
        block_on_foreign(async move { a.logout(false).await }).unwrap();
        wait_until("signed out", || {
            matches!(self.account.state().phase, AccountPhase::SignedOut { .. })
        });
    }
}

fn quiet() {
    std::thread::sleep(QUIET_WINDOW);
}

fn server_error(body: Value) -> Reply {
    Reply::json(500, body)
}

/// A token set while signed in is registered at once, with its kind, value
/// and app name in the body; which gateway the server uses is asked once,
/// before it. Seen red with `drive` not called from `token_changed`.
#[test]
fn a_token_is_registered_at_once_with_a_session() {
    let Some(s) = setup("push-at-once", true, |_| {}) else {
        return;
    };
    assert_eq!(s.status(), PushStatus::NoToken);
    s.set("tok-a");
    s.wait_status(PushStatus::Registered);
    let post = &s.mock.requests_to("POST", TOKEN_PATH)[0];
    assert_eq!(
        post.json(),
        json!({"type": "gcm", "value": "tok-a", "appName": APP})
    );
    assert!(!post.query.contains("tok-a") && !post.path.contains("tok-a"));
    assert_eq!(s.account.state().push.official_gateway, Some(false));
    let info = &s.mock.requests_to("GET", INFO_PATH)[0];
    assert!(info.at <= post.at, "asked after the registration");
    // The same token again changes nothing.
    s.set("tok-a");
    quiet();
    assert_eq!(s.posted(), ["tok-a"]);
    assert_eq!(s.asked(), 1);
}

/// A token set while signed out waits (`Waiting`) and is registered at the
/// session start that follows the sign-in. Seen red with `session_synced`
/// not called from `session::sync_done`.
#[test]
fn a_token_set_before_the_sign_in_is_registered_at_the_session_start() {
    let Some(s) = setup("push-before", false, |_| {}) else {
        return;
    };
    s.set("tok-a");
    s.wait_status(PushStatus::Waiting);
    quiet();
    assert!(s.posted().is_empty());
    sign_in(&s.account, &s.rec);
    s.wait_status(PushStatus::Registered);
    assert_eq!(s.posted(), ["tok-a"]);
}

/// A session start registers the token again, except within an hour of
/// this login's registration of the same token (the injected clock). Seen
/// red with `fresh` always false (a second POST at the first resume).
#[test]
fn a_session_start_registers_again_after_an_hour() {
    let Some(s) = setup("push-hour", true, |_| {}) else {
        return;
    };
    s.set("tok-a");
    s.wait_status(PushStatus::Registered);
    s.suspend();
    s.resume();
    quiet();
    assert_eq!(s.posted().len(), 1, "registered again within the hour");
    assert_eq!(s.status(), PushStatus::Registered);
    s.account
        .advance_push_clock_for_tests(Duration::from_secs(3600));
    s.suspend();
    s.resume();
    s.wait_posts(2);
    s.wait_status(PushStatus::Registered);
    assert_eq!(s.posted(), ["tok-a", "tok-a"]);
}

/// A token that changes while a registration is in flight is registered
/// after it, once; the state ends `Registered` for the new token, and the
/// replaced one, which the answer put on the server, is removed. Seen red
/// with `drive` not called after a registration's answer, (the removal)
/// with the stale token left out of `drive`, and (the new token's
/// registration waiting for the removal's answer) with no `return` after the
/// stale removal in `drive`.
#[test]
fn a_token_changed_in_flight_is_registered_after_it() {
    let gate = Gate::new();
    let removal = Gate::new();
    let Some(s) = setup("push-in-flight", true, |_| {}) else {
        return;
    };
    s.mock.route(
        "DELETE",
        TOKEN_PATH,
        Reply::json(200, json!({"success": true})).held(&removal),
    );
    s.answer_next(registered_reply("tok-a").held(&gate));
    s.set("tok-a");
    s.wait_posts(1);
    s.set("tok-b");
    quiet();
    assert_eq!(s.posted().len(), 1, "two registrations in flight");
    gate.open();
    wait_until("the removal", || !s.deleted().is_empty());
    quiet();
    assert_eq!(s.posted().len(), 1, "a registration beside the removal");
    removal.open();
    s.wait_posts(2);
    s.wait_status(PushStatus::Registered);
    quiet();
    assert_eq!(s.posted(), ["tok-a", "tok-b"]);
    assert_eq!(s.deleted(), [json!({"token": "tok-a"})]);
}

/// A token cleared while its registration is in flight, which then
/// succeeds, is removed from the server. Seen red with the stale token left
/// out of `drive`.
#[test]
fn a_token_cleared_in_flight_is_removed_after_its_registration() {
    let gate = Gate::new();
    let Some(s) = setup("push-clear-in-flight", true, |_| {}) else {
        return;
    };
    s.answer_next(registered_reply("tok-a").held(&gate));
    s.set("tok-a");
    s.wait_posts(1);
    s.clear();
    assert_eq!(s.status(), PushStatus::NoToken);
    gate.open();
    wait_until("the removal", || !s.deleted().is_empty());
    quiet();
    assert_eq!(s.deleted(), [json!({"token": "tok-a"})]);
    assert_eq!(s.posted(), ["tok-a"]);
    assert_eq!(s.status(), PushStatus::NoToken);
}

/// A replaced token's failed registration does not hold the new one, which
/// is registered after it. Seen red with the failure counted for whichever
/// token is current.
#[test]
fn a_failure_of_a_replaced_token_does_not_hold_the_new_one() {
    let gate = Gate::new();
    let Some(s) = setup("push-replaced-failure", true, |_| {}) else {
        return;
    };
    s.answer_next(server_error(json!({"success": false, "error": "boom"})).held(&gate));
    s.set("tok-a");
    s.wait_posts(1);
    s.set("tok-b");
    gate.open();
    s.wait_posts(2);
    s.wait_status(PushStatus::Registered);
    assert_eq!(s.posted(), ["tok-a", "tok-b"]);
}

/// The answer of a registration sent before a sign-out changes nothing:
/// signed out, the account waits; signed in as another user, whose own
/// registration has not been answered, the state is not `Registered`.
/// Seen red with the epoch check of `finish` removed.
#[test]
fn a_late_answer_of_an_earlier_login_changes_nothing() {
    let gate = Gate::new();
    let Some(s) = setup("push-late", true, |_| {}) else {
        return;
    };
    s.answer_next(registered_reply("tok-a").held(&gate));
    s.set("tok-a");
    s.wait_posts(1);
    s.logout();
    s.mock.set_user("OtherUser1234567");
    s.answer_next(Reply::hang());
    assert_eq!(login(&s.account, "bob", "pw"), Ok(LoginOutcome::SignedIn));
    s.wait_posts(2);
    gate.open();
    quiet();
    assert_eq!(s.status(), PushStatus::Waiting);
    assert_eq!(s.posted().len(), 2);
}

/// Signed out after a registration, the account waits; the next login
/// registers again (the server removed the record with the login: no
/// `DELETE` is sent). Seen red with `workspace_replaced` keeping the mark.
#[test]
fn a_new_login_registers_again_and_a_sign_out_sends_nothing() {
    let Some(s) = setup("push-relogin", true, |_| {}) else {
        return;
    };
    s.set("tok-a");
    s.wait_status(PushStatus::Registered);
    s.logout();
    s.wait_status(PushStatus::Waiting);
    sign_in(&s.account, &s.rec);
    s.wait_posts(2);
    s.wait_status(PushStatus::Registered);
    assert!(s.deleted().is_empty());
}

/// A failed registration is tried once more after the retry delay while
/// the session lives; a second failure waits for the next session start.
/// Seen red with no retry timer armed in `failed`.
#[test]
fn a_failure_is_retried_once_in_the_session() {
    let Some(s) = setup("push-retry", true, |_| {}) else {
        return;
    };
    s.account
        .set_push_retry_delay_for_tests(Duration::from_millis(50));
    s.answer_next(server_error(json!({"success": false, "error": "boom"})));
    s.answer_next(server_error(json!({"success": false, "error": "boom"})));
    s.set("tok-a");
    s.wait_posts(2);
    s.wait_status(PushStatus::Failed);
    quiet();
    assert_eq!(s.posted().len(), 2, "retried more than once");
    // The next session start tries again.
    s.suspend();
    s.resume();
    s.wait_posts(3);
    s.wait_status(PushStatus::Registered);
}

/// A failure whose retry would come after the session ended is not
/// retried; the next session start registers. Not seen red by one
/// mutation: the retry's timer goes with the suspension (`actor.timers`),
/// its generation and number checks guard it besides, and `sendable` finds
/// no session; this test needs all of them removed.
#[test]
fn no_retry_after_the_session_ended() {
    let Some(s) = setup("push-retry-ended", true, |_| {}) else {
        return;
    };
    s.account
        .set_push_retry_delay_for_tests(Duration::from_millis(300));
    s.answer_next(server_error(json!({"success": false, "error": "boom"})));
    s.set("tok-a");
    s.wait_status(PushStatus::Failed);
    s.suspend();
    std::thread::sleep(Duration::from_millis(300));
    quiet();
    assert_eq!(s.posted().len(), 1, "retried while suspended");
    s.resume();
    s.wait_posts(2);
    s.wait_status(PushStatus::Registered);
}

/// A 401 or a 403 is not retried in the session.
/// Seen red with `refused` always false.
#[test]
fn a_refusal_is_not_retried() {
    for (status, body) in [
        (
            401,
            json!({"status": "error", "message": "You must be logged in to do this."}),
        ),
        (403, json!({"success": false, "error": "forbidden"})),
    ] {
        let Some(s) = setup("push-refused", true, |_| {}) else {
            return;
        };
        s.account
            .set_push_retry_delay_for_tests(Duration::from_millis(20));
        s.answer_next(Reply::json(status, body));
        s.set("tok-a");
        s.wait_status(PushStatus::Failed);
        quiet();
        assert_eq!(s.posted().len(), 1, "a {status} was retried");
    }
}

/// A gateway's 401 page is no refusal of the server: asked once more, the
/// question and the registration.
#[test]
fn a_gateways_page_is_tried_again() {
    let page = || Reply::raw(401, "text/html", "<html>sign in</html>");
    let Some(s) = setup("push-gateway-page", true, |_| {}) else {
        return;
    };
    s.account
        .set_push_retry_delay_for_tests(Duration::from_millis(20));
    s.answer_next(page());
    s.set("tok-a");
    s.wait_status(PushStatus::Registered);
    assert_eq!(s.posted(), ["tok-a", "tok-a"]);

    let Some(s) = setup("push-gateway-question", true, |m| {
        m.route("GET", INFO_PATH, page());
    }) else {
        return;
    };
    s.account
        .set_push_retry_delay_for_tests(Duration::from_millis(300));
    s.set("tok-a");
    s.wait_status(PushStatus::Failed);
    s.info(info_reply(false));
    s.wait_status(PushStatus::Registered);
}

/// While suspended nothing is sent; the resume's session start registers.
/// Seen red with the suspension and session checks of `sendable` removed
/// (either alone suffices: the suspension ends the session).
#[test]
fn nothing_is_sent_while_suspended() {
    let Some(s) = setup("push-suspended", true, |_| {}) else {
        return;
    };
    s.suspend();
    s.set("tok-a");
    s.wait_status(PushStatus::Waiting);
    quiet();
    assert!(s.posted().is_empty());
    assert_eq!(s.asked(), 0);
    s.resume();
    s.wait_status(PushStatus::Registered);
    assert_eq!(s.posted(), ["tok-a"]);
}

/// With `Push_enable` off nothing is registered: `ServerOff`.
/// A clear removes the token all the same: an earlier process may have
/// registered it, and the setting can come back. Seen red with `server_off`
/// false, and (the clear) with `unsure` false at first.
#[test]
fn a_server_without_push_registers_nothing() {
    let Some(s) = setup("push-off", true, |m| {
        m.set_setting("Push_enable", json!(false))
    }) else {
        return;
    };
    s.set("tok-a");
    s.wait_status(PushStatus::ServerOff);
    quiet();
    assert!(s.posted().is_empty());
    assert_eq!(s.asked(), 0);
    s.clear();
    wait_until("the removal", || !s.deleted().is_empty());
    quiet();
    assert_eq!(s.deleted(), [json!({"token": "tok-a"})]);
    assert!(s.posted().is_empty());
}

/// A clear with a session removes the token from the server once; while
/// suspended nothing is sent, and the resume removes it. Both end `NoToken`.
/// Seen red with the removal left out of `drive`, and (the second part) with
/// what has to go dropped by `drive` without a session.
#[test]
fn a_clear_removes_the_token_once_there_is_a_session() {
    let Some(s) = setup("push-clear", true, |_| {}) else {
        return;
    };
    s.set("tok-a");
    s.wait_status(PushStatus::Registered);
    s.clear();
    s.wait_status(PushStatus::NoToken);
    wait_until("the removal", || s.deleted().len() == 1);
    assert_eq!(s.deleted()[0], json!({"token": "tok-a"}));

    s.set("tok-b");
    s.wait_status(PushStatus::Registered);
    s.suspend();
    s.clear();
    s.wait_status(PushStatus::NoToken);
    quiet();
    assert_eq!(s.deleted().len(), 1, "a removal while suspended");
    s.resume();
    wait_until("the second removal", || s.deleted().len() == 2);
    quiet();
    assert_eq!(s.deleted().len(), 2);
    assert_eq!(s.deleted()[1], json!({"token": "tok-b"}));
    assert_eq!(s.posted(), ["tok-a", "tok-b"]);
    assert_eq!(s.status(), PushStatus::NoToken);
}

/// The server's record of this login: one, which a registration replaces and
/// a removal of its token deletes (404 when it is not there). `push.token`
/// answers from it, a removal only after the answers in the returned queue.
fn keep_record(mock: &MockRc) -> (Arc<Mutex<Option<String>>>, Answers) {
    let record: Arc<Mutex<Option<String>>> = Arc::default();
    let failures: Answers = Arc::default();
    let r = record.clone();
    mock.route_fn("POST", TOKEN_PATH, move |req| {
        let value = req.json()["value"].as_str().unwrap_or("").to_owned();
        let reply = registered_reply(&value);
        *r.lock().unwrap() = Some(value);
        reply
    });
    let (r, f) = (record.clone(), failures.clone());
    mock.route_fn("DELETE", TOKEN_PATH, move |req| {
        if let Some(failure) = f.lock().unwrap().pop_front() {
            return failure;
        }
        let mut record = r.lock().unwrap();
        if record.as_deref() == req.json()["token"].as_str() {
            *record = None;
            Reply::json(200, json!({"success": true}))
        } else {
            Reply::json(
                404,
                json!({"success": false, "error": "Resource not found"}),
            )
        }
    });
    (record, failures)
}

/// Notifications forbidden in the phone's settings while the app was in the
/// background: the return clears the token before the resumed session is
/// ready. One removal goes out with it, and no record is left. Seen red with
/// what has to go dropped by `drive` without a session.
#[test]
fn a_token_cleared_at_the_return_is_removed() {
    let Some(s) = setup("push-clear-return", true, |_| {}) else {
        return;
    };
    let (record, _) = keep_record(&s.mock);
    s.set("tok-a");
    s.wait_status(PushStatus::Registered);
    s.suspend();
    s.rk.resume();
    s.clear();
    assert_eq!(s.status(), PushStatus::NoToken);
    wait_until("the removal", || record.lock().unwrap().is_none());
    quiet();
    assert_eq!(s.deleted(), [json!({"token": "tok-a"})]);
    assert_eq!(s.posted(), ["tok-a"]);
    // Nor does a later session send another one.
    s.suspend();
    s.resume();
    quiet();
    assert_eq!(s.deleted().len(), 1);
}

/// A token cleared while the server cannot be reached is removed when the
/// connection is back, also within the same session. Seen red with a removal
/// tried without a connection, and with `session_synced` not calling `drive`
/// after the session's first sync.
#[test]
fn a_token_cleared_without_a_connection_is_removed_when_it_is_back() {
    let Some(s) = setup("push-clear-offline", true, |_| {}) else {
        return;
    };
    let (record, _) = keep_record(&s.mock);
    s.set("tok-a");
    s.wait_status(PushStatus::Registered);
    s.mock.shut();
    wait_until("the loss", || !online(&s.account.state()));
    s.clear();
    assert_eq!(s.status(), PushStatus::NoToken);
    // Long enough for a try that would fail.
    quiet();
    s.mock.reopen();
    wait_until("the removal", || record.lock().unwrap().is_none());
    quiet();
    assert_eq!(s.deleted(), [json!({"token": "tok-a"})]);
}

/// A removal that was sent before the loss of the connection was noticed got
/// no answer: it goes out again when the connection is back, in the same
/// session, and not before. One that the server answered with an error waits
/// for the next session. Seen red with `Tried::unheard` always `None`, and
/// with it given to every failure.
#[test]
fn a_removal_without_an_answer_goes_out_again_when_the_connection_is_back() {
    let error = server_error(json!({"success": false, "error": "boom"}));
    for (reply, sent) in [(Reply::cut(), 2), (error, 1)] {
        let Some(s) = setup("push-removal-lost", true, |_| {}) else {
            return;
        };
        let (record, failures) = keep_record(&s.mock);
        failures.lock().unwrap().push_back(reply);
        s.set("tok-a");
        s.wait_status(PushStatus::Registered);
        s.clear();
        wait_until("a removal", || s.deleted().len() == 1);
        quiet();
        assert_eq!(s.deleted().len(), 1, "over the same connection");
        s.mock.shut();
        wait_until("the loss", || !online(&s.account.state()));
        s.mock.reopen();
        wait_until("the return", || online(&s.account.state()));
        if sent == 2 {
            wait_until("the second removal", || record.lock().unwrap().is_none());
        }
        quiet();
        assert_eq!(s.deleted(), vec![json!({"token": "tok-a"}); sent]);
        assert_eq!(s.status(), PushStatus::NoToken);
    }
}

/// A removal that fails (an error of the server, a refusal, a cut
/// connection) goes out again in the next session, once per session until it
/// is answered. It holds no registration of another token back. Seen red with
/// a failed removal not kept, with `tried` not looked at, and with a refused
/// removal counted as a refusal of the session.
#[test]
fn a_failed_removal_is_due_again_in_the_next_session() {
    let removal = || json!({"token": "tok-a"});
    let forbidden = json!({"success": false, "error": "forbidden"});
    let signed_out = json!({"status": "error", "message": "You must be logged in to do this."});
    for reply in [
        server_error(json!({"success": false, "error": "boom"})),
        Reply::json(403, forbidden),
        Reply::json(401, signed_out),
        Reply::cut(),
    ] {
        let Some(s) = setup("push-removal-fails", true, |_| {}) else {
            return;
        };
        let (record, failures) = keep_record(&s.mock);
        failures.lock().unwrap().extend([reply.clone(), reply]);
        s.set("tok-a");
        s.wait_status(PushStatus::Registered);
        s.clear();
        for n in 1..=3 {
            wait_until("a removal", || s.deleted().len() >= n);
            quiet();
            assert_eq!(s.deleted(), vec![removal(); n]);
            assert_eq!(s.status(), PushStatus::NoToken);
            s.suspend();
            s.resume();
        }
        assert_eq!(*record.lock().unwrap(), None);
        quiet();
        assert_eq!(s.deleted().len(), 3, "removed again after an answer");

        s.set("tok-a");
        s.wait_status(PushStatus::Registered);
        failures
            .lock()
            .unwrap()
            .push_back(Reply::json(403, json!({"success": false})));
        s.clear();
        wait_until("the fourth removal", || s.deleted().len() == 4);
        s.set("tok-b");
        s.wait_status(PushStatus::Registered);
        assert_eq!(record.lock().unwrap().as_deref(), Some("tok-b"));
    }
}

/// The same token set again before its removal went out is registered and
/// not removed. Seen red with the token that is set not looked for among
/// those that go.
#[test]
fn a_token_set_again_before_its_removal_is_not_removed() {
    let Some(s) = setup("push-again-before", true, |_| {}) else {
        return;
    };
    let (record, _) = keep_record(&s.mock);
    s.set("tok-a");
    s.wait_status(PushStatus::Registered);
    s.suspend();
    s.clear();
    s.set("tok-a");
    assert_eq!(s.status(), PushStatus::Waiting);
    s.resume();
    s.wait_status(PushStatus::Registered);
    s.suspend();
    s.resume();
    quiet();
    assert!(s.deleted().is_empty());
    assert_eq!(s.posted(), ["tok-a", "tok-a"]);
    assert_eq!(record.lock().unwrap().as_deref(), Some("tok-a"));
}

/// The same token set again while its removal is in flight is registered
/// after the answer, whatever that is, and no later session removes it. After
/// a removal that failed the next session registers once more. Seen red with
/// the mark kept by a clear, with a failed removal of the current token kept,
/// and with `late` not set by `keep`.
#[test]
fn a_token_set_again_while_its_removal_is_in_flight_ends_registered() {
    let answers = [
        (Reply::json(200, json!({"success": true})), 2),
        (server_error(json!({"success": false, "error": "boom"})), 3),
    ];
    for (reply, posts) in answers {
        let Some(s) = setup("push-again-during", true, |_| {}) else {
            return;
        };
        let (record, removals) = keep_record(&s.mock);
        let gate = Gate::new();
        s.set("tok-a");
        s.wait_status(PushStatus::Registered);
        removals.lock().unwrap().push_back(reply.held(&gate));
        s.clear();
        wait_until("the removal", || !s.deleted().is_empty());
        s.set("tok-a");
        assert_eq!(s.status(), PushStatus::Waiting);
        quiet();
        assert_eq!(s.posted().len(), 1, "a registration beside the removal");
        gate.open();
        s.wait_posts(2);
        s.wait_status(PushStatus::Registered);
        for _ in 0..2 {
            s.suspend();
            s.resume();
            s.wait_posts(posts);
            quiet();
        }
        assert_eq!(s.deleted().len(), 1);
        assert_eq!(s.posted(), vec!["tok-a"; posts]);
        assert_eq!(record.lock().unwrap().as_deref(), Some("tok-a"));
    }
}

/// A removal without an answer reaches the server only after the same token
/// was registered again: the next session start registers it once more, within
/// the hour too, and the one after that does not. Seen red with `late` not
/// set by `token_changed`.
#[test]
fn a_removal_that_arrives_late_is_followed_by_a_registration() {
    let Some(s) = setup("push-late-removal", true, |_| {}) else {
        return;
    };
    let (record, failures) = keep_record(&s.mock);
    s.set("tok-a");
    s.wait_status(PushStatus::Registered);
    failures.lock().unwrap().push_back(Reply::cut());
    s.clear();
    wait_until("the removal", || !s.deleted().is_empty());
    quiet();
    s.set("tok-a");
    s.wait_posts(2);
    s.wait_status(PushStatus::Registered);
    // The removal arrives now.
    assert_eq!(record.lock().unwrap().take().as_deref(), Some("tok-a"));
    for _ in 0..2 {
        s.suspend();
        s.resume();
        s.wait_posts(3);
        quiet();
    }
    s.wait_status(PushStatus::Registered);
    assert_eq!(s.posted(), ["tok-a"; 3]);
    assert_eq!(s.deleted().len(), 1);
    assert_eq!(record.lock().unwrap().as_deref(), Some("tok-a"));
}

/// A sign-out after the clear sends no removal, and neither does the next
/// login: the record went with the login. Cleared while suspended, and after
/// a removal that failed. Seen red with `workspace_replaced` keeping what has
/// to go.
#[test]
fn a_sign_out_ends_what_waits_for_its_removal() {
    for suspended in [true, false] {
        let Some(s) = setup("push-clear-sign-out", true, |_| {}) else {
            return;
        };
        let (_, failures) = keep_record(&s.mock);
        s.set("tok-a");
        s.wait_status(PushStatus::Registered);
        let sent = if suspended {
            s.suspend();
            s.clear();
            0
        } else {
            let failure = server_error(json!({"success": false, "error": "boom"}));
            failures.lock().unwrap().push_back(failure);
            s.clear();
            wait_until("the removal", || !s.deleted().is_empty());
            quiet();
            1
        };
        s.logout();
        if suspended {
            s.rk.resume();
        }
        sign_in(&s.account, &s.rec);
        quiet();
        assert_eq!(s.deleted().len(), sent);
        assert_eq!(s.posted(), ["tok-a"]);
        assert_eq!(s.status(), PushStatus::NoToken);
    }
}

/// The registered token set again while another one's registration is in
/// flight, whose answer is then an error: the server may have replaced the
/// record all the same, so the other one is removed and the first registered
/// again. Seen red with the first one's mark left as it was.
#[test]
fn a_failed_registration_may_have_replaced_the_record() {
    let gate = Gate::new();
    let Some(s) = setup("push-replaced-unsure", true, |_| {}) else {
        return;
    };
    s.set("tok-a");
    s.wait_status(PushStatus::Registered);
    s.answer_next(server_error(json!({"success": false, "error": "boom"})).held(&gate));
    s.set("tok-b");
    s.wait_posts(2);
    s.set("tok-a");
    gate.open();
    s.wait_posts(3);
    s.wait_status(PushStatus::Registered);
    assert_eq!(s.posted(), ["tok-a", "tok-b", "tok-a"]);
    assert_eq!(s.deleted(), [json!({"token": "tok-b"})]);
}

/// A registered token replaced while suspended is not removed: the new one's
/// registration takes its place on the server. While that fails both may be
/// there, so a clear removes both. Seen red with the mark kept for a removal
/// by a replacement (one too many), and with a token whose registration
/// failed not kept.
#[test]
fn a_replaced_token_goes_with_the_new_ones_registration() {
    let Some(s) = setup("push-replaced-suspended", true, |_| {}) else {
        return;
    };
    s.set("tok-a");
    s.wait_status(PushStatus::Registered);
    s.suspend();
    s.set("tok-b");
    s.resume();
    s.wait_status(PushStatus::Registered);
    quiet();
    assert!(s.deleted().is_empty());

    s.answer_next(server_error(json!({"success": false, "error": "boom"})));
    s.suspend();
    s.set("tok-c");
    s.resume();
    s.wait_status(PushStatus::Failed);
    s.clear();
    wait_until("the removals", || s.deleted().len() >= 2);
    quiet();
    assert_eq!(
        s.deleted(),
        [json!({"token": "tok-b"}), json!({"token": "tok-c"})]
    );
    assert_eq!(s.posted(), ["tok-a", "tok-b", "tok-c"]);
}

/// Bad arguments are refused and change nothing. Seen red with the length
/// check of `check_arg` removed.
#[test]
fn bad_arguments_change_nothing() {
    let Some(s) = setup("push-args", true, |_| {}) else {
        return;
    };
    let set = |value: String, app: String| set_token(&s.rk, PushTokenKind::Apns, value, app);
    for (value, app) in [
        (String::new(), APP.to_owned()),
        ("t".to_owned(), String::new()),
        ("t".repeat(4097), APP.to_owned()),
        ("t".to_owned(), "a".repeat(257)),
    ] {
        assert!(matches!(
            set(value, app),
            Err(FfiError::InvalidArgument { .. })
        ));
    }
    quiet();
    assert_eq!(s.status(), PushStatus::NoToken);
    assert!(s.posted().is_empty());
    set("t".repeat(4096), "a".repeat(256)).unwrap();
    s.wait_status(PushStatus::Registered);
    assert_eq!(
        s.mock.requests_to("POST", TOKEN_PATH)[0].json()["type"],
        "apn"
    );
}

/// The token never reaches a log line, a state, an error text or a
/// `Debug` output: a registration that succeeds, one whose error answer
/// echoes it, a `push.info` whose error does, a removal (also from a server
/// on Rocket.Chat's own gateway), and refused arguments that carry it. Seen
/// red with the token's value added to the success's log line, and with the
/// error's own text added to the line of a failed `push.info`.
#[test]
fn the_token_never_reaches_a_log_a_state_or_an_error() {
    const MARKER: &str = "push-marker-Zq81Xv";
    let logs = logs();
    let Some(s) = setup("push-secret", true, |_| {}) else {
        return;
    };
    s.answer_next(Reply::json(
        400,
        json!({"success": false, "error": format!("bad token {MARKER}"),
               "message": format!("bad token {MARKER}")}),
    ));
    s.set(MARKER);
    s.wait_status(PushStatus::Failed);
    let other = format!("{MARKER}-2");
    s.set(&other);
    s.wait_status(PushStatus::Registered);
    s.clear();
    // The one whose registration failed, then this one.
    wait_until("the removals", || s.deleted().len() == 2);
    let echo = json!({"success": false, "error": format!("bad token {MARKER}")});
    s.info(Reply::json(500, echo));
    s.suspend();
    s.resume();
    s.set(MARKER);
    s.wait_status(PushStatus::Failed);
    official_gateway(&s.mock);
    s.suspend();
    s.resume();
    s.wait_status(PushStatus::OfficialGateway);
    wait_until("the official gateway's removal", || s.deleted().len() == 3);
    let errors: Vec<String> = [
        set_token(
            &s.rk,
            PushTokenKind::Fcm,
            MARKER.repeat(1000),
            APP.to_owned(),
        ),
        set_token(
            &s.rk,
            PushTokenKind::Fcm,
            MARKER.to_owned(),
            MARKER.repeat(100),
        ),
    ]
    .into_iter()
    .map(|r| {
        let e = r.unwrap_err();
        format!("{e} {e:?}")
    })
    .collect();
    for e in &errors {
        assert!(!e.contains(MARKER), "{e}");
    }
    let states = format!("{:?}", s.rec.seen.lock().unwrap().states);
    assert!(!states.contains(MARKER));
    assert!(!format!("{:?}", s.account.state()).contains(MARKER));
    assert!(!format!("{:?}", s.rk.accounts()).contains(MARKER));
    let lines = logs.flushed_since_start();
    assert!(
        lines
            .iter()
            .any(|l| l.contains("push token registration failed")),
        "the failure was not logged at all"
    );
    assert!(lines.iter().any(|l| l.contains("push info not read")));
    for l in &lines {
        assert!(!l.contains(MARKER), "{l}");
    }
}

/// Nothing a notification of Apple's push service carries reaches a log
/// line: a push that is read, one for nobody here, and broken ones. Seen red
/// with a line in `push_note_apple` that names the parser's error and the
/// text.
#[test]
fn no_word_of_an_apple_push_in_a_log() {
    const MARKER: &str = "apple-marker-Kd72Rw";
    let logs = logs();
    let Some(s) = setup("push-apple-secret", true, |_| {}) else {
        return;
    };
    let info = |host: &str| {
        let ejson = json!({"host": host, "rid": MARKER, "name": MARKER, "messageId": MARKER,
                           "notificationType": "message", "senderName": MARKER});
        json!({"aps": {"alert": {"title": MARKER, "body": MARKER}}, "userId": UID,
               "ejson": ejson.to_string()})
        .to_string()
    };
    let whole = info(s.mock.url().as_str());
    let note = s.rk.push_note_apple(whole.clone()).unwrap();
    assert_eq!(note.title.as_deref(), Some(MARKER));
    for bad in [
        info(&format!("https://{MARKER}.example.com")),
        whole[..whole.len() - 1].to_owned(),
        format!(r#"{{"aps":{{"alert":"x"}},"ejson":"{MARKER}"}}"#),
        MARKER.to_owned(),
        MARKER.repeat(1000),
    ] {
        assert!(s.rk.push_note_apple(bad).is_none());
    }
    for l in &logs.flushed_since_start() {
        assert!(!l.contains(MARKER), "a word of the push is in the log");
    }
}

/// A signed-out account gets no notification of Apple's push service either,
/// with or without the user's id. Seen red with `push_accounts` keeping an
/// entry without a user.
#[test]
fn an_apple_note_of_a_signed_out_account_is_none() {
    let Some(s) = setup("push-apple-signed-out", true, |_| {}) else {
        return;
    };
    let ejson = json!({"host": s.mock.url(), "rid": "r1", "messageId": "m1"}).to_string();
    let to = json!({"aps": {"alert": "hello"}, "ejson": ejson, "userId": UID}).to_string();
    let to_nobody = json!({"aps": {"alert": "hello"}, "ejson": ejson}).to_string();
    let read = |info: &str| s.rk.push_note_apple(info.to_owned());
    let sid = s.account.server_id();
    for info in [&to, &to_nobody] {
        assert_eq!(
            read(info).unwrap().account_id.as_deref(),
            Some(sid.as_str())
        );
    }
    s.logout();
    for info in [&to, &to_nobody] {
        assert!(read(info).is_none());
    }
}

/// The token of Apple's service goes out as `apn`, with the name the app
/// gave (the sandbox's one, which the gateway routes by). Seen red with the
/// kinds swapped in `dto::push`.
#[test]
fn an_apns_token_registers_with_its_name() {
    let Some(s) = setup("push-apns", true, |_| {}) else {
        return;
    };
    let (value, name) = ("0a1b2c3d".repeat(8), "io.example.app.sandbox");
    set_token(&s.rk, PushTokenKind::Apns, value.clone(), name.to_owned()).unwrap();
    s.wait_status(PushStatus::Registered);
    let post = &s.mock.requests_to("POST", TOKEN_PATH)[0];
    assert_eq!(
        post.json(),
        json!({"type": "apn", "value": value, "appName": name})
    );
}

/// An account of a test with several: signed in with a token of its own.
struct Signed {
    account: Arc<Account>,
    rec: Arc<Recorder>,
    /// Its auth token, which names it in the mock's requests.
    auth: String,
}

impl Signed {
    fn new(rk: &Arc<Rustket>, mock: &MockRc, url: String) -> Self {
        let account = rk.add_server(probe(rk, url).unwrap()).unwrap();
        let rec = Recorder::new();
        account.set_observer(Some(rec.clone()));
        let auth = mock.new_token();
        let mut reply: Value =
            serde_json::from_str(&support::mock_rc::fixture("login_success.json")).unwrap();
        reply["data"]["authToken"] = json!(auth);
        mock.push_login(Reply::json(200, reply));
        sign_in(&account, &rec);
        Self { account, rec, auth }
    }

    /// How often it registered.
    fn posts(&self, mock: &MockRc) -> usize {
        let all = mock.requests_to("POST", TOKEN_PATH);
        let own = |r: &&support::mock_rc::Request| r.header("x-auth-token") == Some(&self.auth);
        all.iter().filter(own).count()
    }

    fn wait_posts(&self, mock: &MockRc, n: usize) {
        wait_until(&format!("{n} registrations"), || self.posts(mock) >= n);
    }

    fn wait_registered(&self) {
        wait_until("registered", || {
            self.account.state().push.status == PushStatus::Registered
        });
    }

    fn logout(&self) {
        let a = self.account.clone();
        block_on_foreign(async move { a.logout(false).await }).unwrap();
    }
}

/// A mock with the push routes that names itself `id`.
fn named_server(id: &str) -> (MockRc, Answers) {
    let mock = MockRc::start();
    let answers = push_routes(&mock);
    mock.set_setting("uniqueID", json!(id));
    (mock, answers)
}

/// The server keeps one record per token and app name, for the login that
/// registered last: when one account's login ends (a sign-out, the server's
/// end of its session, its removal) the other account on that server, found
/// by the server's own id under another address, registers again at once,
/// within the hour; an account elsewhere sends nothing. Seen red with
/// `push::login_ended` left out of `logout` (sign-out and removal), out of
/// `logged_out` (the forced end), and (the account elsewhere) with every
/// server taken for the same.
#[test]
fn another_account_on_the_server_registers_again() {
    for ending in ["sign-out", "forced", "removal"] {
        let (mock, _answers) = named_server("server-1");
        let (other, _others) = named_server("server-2");
        let rk = start(&dirs(&format!("push-two-{ending}")));
        let ends = Signed::new(&rk, &mock, mock.url());
        let stays = Signed::new(&rk, &mock, mock.url_localhost());
        let elsewhere = Signed::new(&rk, &other, other.url());
        set_token(&rk, PushTokenKind::Apns, "tok-a".into(), APP.into()).unwrap();
        for a in [&ends, &stays, &elsewhere] {
            a.wait_registered();
        }
        assert_eq!(stays.posts(&mock), 1);
        match ending {
            "sign-out" => ends.logout(),
            "removal" => {
                let (r, sid) = (rk.clone(), ends.account.server_id());
                block_on_foreign(async move { r.remove_server(sid).await }).unwrap();
            }
            _ => {
                mock.drop_token(&ends.auth);
                mock.kill();
                ends.rec.wait_state("signed out by the server", |s| {
                    matches!(s.phase, AccountPhase::SignedOut { reason: Some(_) })
                });
            }
        }
        stays.wait_posts(&mock, 2);
        stays.wait_registered();
        quiet();
        assert_eq!(stays.posts(&mock), 2, "{ending}");
        assert_eq!(ends.posts(&mock), 1, "{ending}");
        assert_eq!(elsewhere.posts(&other), 1, "{ending}");
    }
}

/// An account whose login ends while the app is suspended sends the other
/// one's registration at its next session start, the hour notwithstanding.
/// Seen red with the mark's time kept by `PushCmd::LoginEnded`.
#[test]
fn a_record_lost_while_suspended_is_registered_at_the_next_start() {
    let (mock, _answers) = named_server("server-1");
    let rk = start(&dirs("push-two-suspended"));
    let ends = Signed::new(&rk, &mock, mock.url());
    let stays = Signed::new(&rk, &mock, mock.url_localhost());
    set_token(&rk, PushTokenKind::Apns, "tok-a".into(), APP.into()).unwrap();
    ends.wait_registered();
    stays.wait_registered();
    let r = rk.clone();
    block_on_foreign(async move { r.suspend().await }).unwrap();
    ends.logout();
    quiet();
    assert_eq!(stays.posts(&mock), 1, "sent while suspended");
    rk.resume();
    stays.wait_posts(&mock, 2);
    stays.wait_registered();
    quiet();
    assert_eq!(stays.posts(&mock), 2);
}

/// Registrations in flight when a login ends: the other account's own is
/// followed by another (it may have come before the ended login's), and the
/// ended login's, which can take the record over once more, makes the other
/// register again when it is answered. Seen red with the time given to a
/// mark that is due again and `due` cleared by the answer (the first), and
/// with `tell_accounts` left out of `register` (the second).
#[test]
fn a_registration_in_flight_when_a_login_ends_is_followed_by_another() {
    let (mock, answers) = named_server("server-1");
    let rk = start(&dirs("push-two-in-flight"));
    set_token(&rk, PushTokenKind::Apns, "tok-a".into(), APP.into()).unwrap();
    let (first, second) = (Gate::new(), Gate::new());
    let mut held = answers.lock().unwrap();
    held.push_back(registered_reply("tok-a").held(&first));
    held.push_back(registered_reply("tok-a").held(&second));
    drop(held);
    let ends = Signed::new(&rk, &mock, mock.url());
    ends.wait_posts(&mock, 1);
    let stays = Signed::new(&rk, &mock, mock.url_localhost());
    stays.wait_posts(&mock, 1);
    ends.logout();
    quiet();
    assert_eq!(stays.posts(&mock), 1, "two registrations in flight");
    second.open();
    stays.wait_posts(&mock, 2);
    stays.wait_registered();
    quiet();
    assert_eq!(stays.posts(&mock), 2);
    first.open();
    stays.wait_posts(&mock, 3);
    stays.wait_registered();
    quiet();
    assert_eq!(stays.posts(&mock), 3);
}

/// The registration after another account's end has a retry of its own,
/// also when the session's was used: the server answers it with this 400
/// when the revoke deletes the record in the middle of it
/// (`registerPushToken`). Seen red with `retried` kept by
/// `PushCmd::LoginEnded`.
#[test]
fn a_registration_after_anothers_end_is_retried() {
    let (mock, answers) = named_server("server-1");
    let rk = start(&dirs("push-two-retry"));
    set_token(&rk, PushTokenKind::Apns, "tok-a".into(), APP.into()).unwrap();
    let ends = Signed::new(&rk, &mock, mock.url());
    ends.wait_registered();
    let gate = Gate::new();
    let boom = server_error(json!({"success": false, "error": "boom"}));
    answers.lock().unwrap().push_back(boom.held(&gate));
    let stays = Signed::new(&rk, &mock, mock.url_localhost());
    stays.wait_posts(&mock, 1);
    let delay = Duration::from_millis(50);
    stays.account.set_push_retry_delay_for_tests(delay);
    gate.open();
    stays.wait_posts(&mock, 2);
    stays.wait_registered();
    let gone = json!({"success": false, "error": "could-not-find-token-document"});
    answers.lock().unwrap().push_back(Reply::json(400, gone));
    ends.logout();
    stays.wait_posts(&mock, 4);
    stays.wait_registered();
    quiet();
    assert_eq!(stays.posts(&mock), 4);
}

/// An account on hold after its questions failed asks and registers when
/// another one's login on its server ends. Seen red with `held` kept by
/// `PushCmd::LoginEnded`.
#[test]
fn an_account_on_hold_registers_after_anothers_end() {
    let (mock, _answers) = named_server("server-1");
    let rk = start(&dirs("push-two-hold"));
    set_token(&rk, PushTokenKind::Apns, "tok-a".into(), APP.into()).unwrap();
    let ends = Signed::new(&rk, &mock, mock.url());
    let stays = Signed::new(&rk, &mock, mock.url_localhost());
    ends.wait_registered();
    stays.wait_registered();
    let delay = Duration::from_millis(50);
    stays.account.set_push_retry_delay_for_tests(delay);
    let boom = json!({"success": false, "error": "boom"});
    mock.route("GET", INFO_PATH, server_error(boom));
    let r = rk.clone();
    block_on_foreign(async move { r.suspend().await }).unwrap();
    rk.resume();
    let asked = || {
        let all = mock.requests_to("GET", INFO_PATH);
        let own = |r: &&support::mock_rc::Request| r.header("x-auth-token") == Some(&stays.auth);
        all.iter().filter(own).count()
    };
    wait_until("the retried question", || asked() == 3);
    quiet();
    assert_eq!((asked(), stays.posts(&mock)), (3, 1));
    mock.route("GET", INFO_PATH, info_reply(false));
    ends.logout();
    stays.wait_posts(&mock, 2);
    stays.wait_registered();
}

/// A registration of an earlier login answered only after the account's next
/// login registered may have taken the record: the account registers once
/// more. Seen red with the account itself left out in `register`.
#[test]
fn a_late_registration_of_an_earlier_login_is_followed_by_another() {
    let gate = Gate::new();
    let Some(s) = setup("push-late-own", true, |_| {}) else {
        return;
    };
    s.answer_next(registered_reply("tok-a").held(&gate));
    s.set("tok-a");
    s.wait_posts(1);
    s.logout();
    assert_eq!(login(&s.account, "bob", "pw"), Ok(LoginOutcome::SignedIn));
    s.wait_posts(2);
    s.wait_status(PushStatus::Registered);
    gate.open();
    s.wait_posts(3);
    s.wait_status(PushStatus::Registered);
    quiet();
    assert_eq!(s.posted().len(), 3);
}

/// `push_note` through the `Rustket`: a message for the configured account
/// (found by the server address and its user), while suspended and right
/// after a restart, before `start` and before the account is restored;
/// nobody's for another server or another scheme. Seen red with the
/// config's servers not matched, with the address filter of `push_note`
/// accepting every server, and without the early read.
#[test]
fn a_push_names_the_configured_account() {
    let Some(s) = setup("push-note", true, |_| {}) else {
        return;
    };
    let sid = s.account.server_id();
    let data = |user: Option<&str>| {
        let mut m = HashMap::from([
            (
                "ejson".to_owned(),
                json!({"host": format!("{}/", s.mock.url()), "rid": "r1", "type": "d",
                       "messageId": "m1", "notificationType": "message",
                       "sender": {"_id": "u2", "username": "bob", "name": "Bob"}})
                .to_string(),
            ),
            ("title".to_owned(), "Bob".to_owned()),
            ("message".to_owned(), "hello".to_owned()),
            ("notId".to_owned(), "-42".to_owned()),
        ]);
        if let Some(u) = user {
            m.insert("userId".to_owned(), u.to_owned());
        }
        m
    };
    let note = s.rk.push_note(data(Some(UID))).unwrap();
    assert_eq!(note.account_id.as_deref(), Some(sid.as_str()));
    assert_eq!(note.kind, PushNoteKind::Message);
    assert_eq!(note.text.as_deref(), Some("hello"));
    assert_eq!(note.group, -42);
    assert!(s.rk.push_note(data(Some("SomeoneElse12345"))).is_none());
    // Another server, and the same host over another scheme: nobody's.
    let other = |host: String| {
        HashMap::from([(
            "ejson".to_owned(),
            json!({"host": host, "rid": "r1", "messageId": "m1"}).to_string(),
        )])
    };
    assert!(
        s.rk.push_note(other("https://chat.example.com".to_owned()))
            .is_none()
    );
    let https = s.mock.url().replacen("http://", "https://", 1);
    assert!(s.rk.push_note(other(https)).is_none());
    s.suspend();
    assert_eq!(
        s.rk.push_note(data(None)).unwrap().account_id.as_deref(),
        Some(sid.as_str())
    );
    let dirs = s.rk.dirs();
    drop(s.account);
    drop(s.rk);
    let rk = Rustket::with_memory_secrets(dirs).unwrap();
    // Before `start`: the same answers from the early read of the config.
    let early = rk.push_note(data(Some(UID))).unwrap();
    assert_eq!(early, note);
    assert!(early.account_name.is_some());
    assert!(rk.push_note(data(None)).is_some());
    assert!(rk.push_note(data(Some("SomeoneElse12345"))).is_none());
    assert!(
        rk.push_note(other("https://chat.example.com".to_owned()))
            .is_none()
    );
    let r = rk.clone();
    block_on_foreign(async move { r.start().await }).unwrap();
    assert_eq!(rk.push_note(data(Some(UID))).unwrap(), note);
}

/// The account a push from `host` for `user` is for.
fn found(rk: &Rustket, host: &str, user: Option<&str>) -> Option<String> {
    let e = json!({"host": host, "rid": "r1", "messageId": "m1"}).to_string();
    let mut data = HashMap::from([("ejson".to_owned(), e)]);
    if let Some(u) = user {
        data.insert("userId".to_owned(), u.to_owned());
    }
    rk.push_note(data).and_then(|n| n.account_id)
}

/// An account added under another address than the server's own: its pushes
/// are found by the address the server names in its settings, kept with the
/// config from each sync, for a process that has not started its core too.
/// Seen red without `keep_site_url`, with it called in the first session only
/// and with it called at the first sync of each session only.
#[test]
fn an_account_under_another_address_gets_its_pushes() {
    let Some(s) = setup("push-site-url", true, |m| {
        m.set_setting("Site_Url", json!(format!("{}/", m.url_localhost())));
    }) else {
        return;
    };
    let sid = s.account.server_id();
    let own = format!("{}/", s.mock.url_localhost());
    // Written at the end of the first sync, which the state may show earlier.
    wait_until("found by the server's own address", || {
        found(&s.rk, &own, Some(UID)).is_some()
    });
    assert_eq!(found(&s.rk, &own, Some(UID)).as_ref(), Some(&sid));
    assert_eq!(found(&s.rk, &own, None).as_ref(), Some(&sid));
    assert_eq!(found(&s.rk, &s.mock.url(), Some(UID)).as_ref(), Some(&sid));
    assert_eq!(found(&s.rk, &own, Some("SomeoneElse12345")), None);
    // The administrator changes it: known with the next sync of the session.
    let later = "https://later.example.com/";
    s.mock
        .set_setting("Site_Url", json!("https://later.example.com"));
    s.mock.kill();
    wait_until("found by the address of a later sync", || {
        found(&s.rk, later, Some(UID)).is_some()
    });
    assert_eq!(found(&s.rk, &own, Some(UID)), None);
    // And with the next session.
    let new = "https://chat.example.com/";
    s.mock
        .set_setting("Site_Url", json!("http://chat.example.com"));
    s.mock.set_setting("Force_SSL", json!(true));
    s.suspend();
    assert_eq!(found(&s.rk, new, Some(UID)), None);
    assert_eq!(found(&s.rk, later, Some(UID)).as_ref(), Some(&sid));
    s.rk.resume();
    wait_until("found by the new address", || {
        found(&s.rk, new, Some(UID)).is_some()
    });
    assert_eq!(found(&s.rk, later, Some(UID)), None);
    s.suspend();
    let dirs = s.rk.dirs();
    drop(s.account);
    drop(s.rk);
    let rk = Rustket::with_memory_secrets(dirs).unwrap();
    assert_eq!(found(&rk, new, Some(UID)).as_ref(), Some(&sid));
    assert_eq!(found(&rk, new, None).as_ref(), Some(&sid));
}

/// The administrator changes the server's address while the app is connected:
/// pushes under the new one are found also when the app is suspended before
/// another sync. Seen red without `push::after_changes`.
#[test]
fn an_address_changed_over_the_live_connection_is_kept() {
    let Some(s) = setup("push-site-url-live", true, |_| {}) else {
        return;
    };
    let sid = s.account.server_id();
    let connections = s.mock.ddp_connections();
    let change = |id: &str, value: Value| {
        s.mock.stream(
            "stream-notify-all",
            "public-settings-changed",
            json!(["updated", {"_id": id, "value": value}]),
        );
    };
    change("Site_Url", json!("http://moved.example.com"));
    wait_until("the new address", || {
        found(&s.rk, "http://moved.example.com/", Some(UID)).is_some()
    });
    change("Force_SSL", json!(true));
    let new = "https://moved.example.com/";
    wait_until("with its scheme", || found(&s.rk, new, Some(UID)).is_some());
    assert_eq!(s.mock.ddp_connections(), connections, "no other sync");
    s.suspend();
    let dirs = s.rk.dirs();
    drop(s.account);
    drop(s.rk);
    let rk = Rustket::with_memory_secrets(dirs).unwrap();
    assert_eq!(found(&rk, new, Some(UID)), Some(sid));
}

/// Settings that the session's first sync did not bring and that come alone
/// later: the server's own address is known from then on. Seen red without
/// `keep_site_url` after `apply_owed`.
#[test]
fn a_servers_own_address_that_comes_late_is_kept() {
    let mock = MockRc::start();
    let _answers = push_routes(&mock);
    let own = format!("{}/", mock.url_localhost());
    let settings = |site: &str| {
        let all = json!([
            {"_id": "Site_Url", "value": site},
            {"_id": "Accounts_ShowFormLogin", "value": true},
            {"_id": "E2E_Enable", "value": false},
            {"_id": "Push_enable", "value": true},
        ]);
        json!({"settings": all, "count": 4, "offset": 0, "total": 4, "success": true})
    };
    let served = settings(&own);
    let late = Arc::new(AtomicBool::new(true));
    let fails = late.clone();
    mock.route_fn("GET", "/api/v1/settings.public", move |r| {
        // The few asked by their ids are answered, all of them are not.
        match r.query_param("_id") {
            None if fails.load(Ordering::SeqCst) => Reply::json(502, json!({})),
            None => Reply::json(200, served.clone()),
            Some(ids) => {
                let mut some = served.clone();
                let all = some["settings"].as_array_mut().unwrap();
                all.retain(|s| ids.split(',').any(|id| s["_id"] == id));
                let n = all.len();
                some["count"] = json!(n);
                some["total"] = json!(n);
                Reply::json(200, some)
            }
        }
    });
    let (rk, account, _dirs) = account_on(&mock, "push-site-url-late");
    account.set_sync_retry_delay_for_tests(Duration::from_millis(50));
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    set_token(&rk, PushTokenKind::Fcm, "tok".to_owned(), APP.to_owned()).unwrap();
    wait_until("registered", || {
        account.state().push.status == PushStatus::Registered
    });
    assert_eq!(found(&rk, &own, Some(UID)), None);
    let connections = mock.ddp_connections();
    late.store(false, Ordering::SeqCst);
    wait_until("found by the server's own address", || {
        found(&rk, &own, Some(UID)).is_some()
    });
    // By the settings asked alone, not by another sync.
    assert_eq!(mock.ddp_connections(), connections);
}

/// The retry after a failed registration of the token this login already
/// registered (a session start after the hour) registers it again. Seen red
/// with `due` not set by `registered`.
#[test]
fn a_failed_repeat_registration_is_retried() {
    let Some(s) = setup("push-repeat-retry", true, |_| {}) else {
        return;
    };
    s.account
        .set_push_retry_delay_for_tests(Duration::from_millis(50));
    s.set("tok-a");
    s.wait_status(PushStatus::Registered);
    s.account
        .advance_push_clock_for_tests(Duration::from_secs(3600));
    s.answer_next(server_error(json!({"success": false, "error": "boom"})));
    s.suspend();
    s.resume();
    s.wait_posts(3);
    s.wait_status(PushStatus::Registered);
    assert_eq!(s.posted(), ["tok-a", "tok-a", "tok-a"]);
}

/// A registration's failure that arrives after the session it was sent in
/// ended changes nothing: the new session's start registers, and the state
/// ends `Registered`. Seen red with the generation check of `failed` after
/// the marks.
#[test]
fn a_failure_of_an_earlier_session_changes_nothing() {
    let gate = Gate::new();
    let Some(s) = setup("push-old-failure", true, |_| {}) else {
        return;
    };
    s.answer_next(server_error(json!({"success": false, "error": "boom"})).held(&gate));
    s.set("tok-a");
    s.wait_posts(1);
    s.suspend();
    s.resume();
    gate.open();
    s.wait_posts(2);
    s.wait_status(PushStatus::Registered);
    assert_eq!(s.posted(), ["tok-a", "tok-a"]);
}

/// A 401 or 403 holds the token for its session only: the next session
/// start registers again. Seen red with `refused` kept at a session start.
#[test]
fn a_refusal_holds_only_its_session() {
    let Some(s) = setup("push-refused-next", true, |_| {}) else {
        return;
    };
    s.answer_next(Reply::json(
        403,
        json!({"success": false, "error": "forbidden"}),
    ));
    s.set("tok-a");
    s.wait_status(PushStatus::Failed);
    s.suspend();
    s.resume();
    s.wait_posts(2);
    s.wait_status(PushStatus::Registered);
}

/// The gateway hint goes with the login: after a sign-out it is unknown.
/// Seen red with the hint kept by `workspace_replaced`.
#[test]
fn the_gateway_hint_goes_with_the_login() {
    let Some(s) = setup("push-hint-login", true, official_gateway) else {
        return;
    };
    s.set("tok-a");
    s.wait_status(PushStatus::OfficialGateway);
    assert_eq!(s.account.state().push.official_gateway, Some(true));
    s.logout();
    s.wait_status(PushStatus::Waiting);
    assert_eq!(s.account.state().push.official_gateway, None);
}

/// A token set before the account exists is registered by its new actor.
/// Seen red with the actor starting without the app's token.
#[test]
fn a_new_account_registers_the_token_set_before_it() {
    let mock = MockRc::start();
    let _answers = push_routes(&mock);
    let rk = start(&dirs("push-new-account"));
    set_token(&rk, PushTokenKind::Fcm, "tok-a".to_owned(), APP.to_owned()).unwrap();
    let account = rk.add_server(probe(&rk, mock.url()).unwrap()).unwrap();
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    wait_until("registered", || {
        account.state().push.status == PushStatus::Registered
    });
    assert_eq!(mock.requests_to("POST", TOKEN_PATH).len(), 1);
}

/// With cleartext switched off during a session to a server that is not
/// this device, nothing is registered over `http://` (the session itself
/// runs on). Seen red with the cleartext check left out of `sendable`.
#[cfg(unix)]
#[test]
fn no_registration_over_cleartext_the_host_switched_off() {
    let mock = MockRc::start();
    let _answers = push_routes(&mock);
    let rk = start(&dirs("push-cleartext"));
    rk.set_allow_cleartext(true);
    let elsewhere = format!("http://0.0.0.0:{}", mock.port());
    let account = rk.add_server(probe(&rk, elsewhere).unwrap()).unwrap();
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    rk.set_allow_cleartext(false);
    set_token(&rk, PushTokenKind::Fcm, "tok-a".to_owned(), APP.to_owned()).unwrap();
    quiet();
    assert!(mock.requests_to("POST", TOKEN_PATH).is_empty());
    assert!(mock.requests_to("GET", INFO_PATH).is_empty());
    assert_eq!(account.state().push.status, PushStatus::Waiting);
}

/// Commands queued before a token call: an actor busy with them answers the
/// call only after all of them, so a call that does not wait for it returns
/// before its state changed.
const BACKLOG: usize = 20_000;

/// Once `set_push_token` or `clear_push_token` returns, every account's
/// `state()` shows it, also when an actor has a backlog to work through
/// first (so a call that does not wait fails every time). Two accounts,
/// one signed in, one signed out. Seen red with `published` waiting for
/// nothing, with only `set` or only `clear` not waiting, and with only the
/// first account's reply awaited. The order inside the actor (published,
/// then the reply) is the unit test
/// `account::push::tests::the_reply_follows_the_published_state`.
#[test]
fn the_state_shows_a_returned_token_call() {
    let Some(s) = setup("push-state-call", true, |_| {}) else {
        return;
    };
    let mock2 = MockRc::start();
    let _answers = push_routes(&mock2);
    let second = s.rk.add_server(probe(&s.rk, mock2.url()).unwrap()).unwrap();
    let accounts = [s.account.clone(), second];
    // One account at a time is held back: a call that waits only for some
    // accounts is caught whichever it skips.
    let backlog = |busy: usize| {
        for _ in 0..BACKLOG {
            accounts[busy].advance_push_clock_for_tests(Duration::ZERO);
        }
    };
    let statuses = || {
        accounts
            .iter()
            .map(|a| a.state().push.status)
            .collect::<Vec<_>>()
    };
    for busy in 0..accounts.len() {
        s.answer_next(Reply::hang());
        backlog(busy);
        s.set(&format!("tok-{busy}"));
        assert_eq!(statuses(), [PushStatus::Waiting, PushStatus::Waiting]);
        backlog(busy);
        s.clear();
        assert_eq!(statuses(), [PushStatus::NoToken, PushStatus::NoToken]);
    }
}

/// Dropping the `Rustket` right after a token call sends nothing to remove
/// the token. Seen red with a gone app read as "no token".
#[test]
fn a_dropped_app_removes_no_token() {
    let Some(s) = setup("push-dropped", true, |_| {}) else {
        return;
    };
    s.set("tok-a");
    s.wait_status(PushStatus::Registered);
    let Setup {
        mock, rk, account, ..
    } = s;
    {
        let call = rk.set_push_token(PushTokenKind::Fcm, "tok-b".to_owned(), APP.to_owned());
        let mut call = std::pin::pin!(call);
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        // The first poll stores the token and tells the account.
        let _ = std::future::Future::poll(call.as_mut(), &mut cx);
    }
    drop(rk);
    quiet();
    assert!(mock.requests_to("DELETE", TOKEN_PATH).is_empty());
    drop(account);
}

/// A signed-out account gets no push: its config entry has no user.
#[test]
fn a_signed_out_account_gets_no_push() {
    let Some(s) = setup("push-note-signed-out", true, |_| {}) else {
        return;
    };
    let data = HashMap::from([(
        "ejson".to_owned(),
        json!({"host": s.mock.url(), "rid": "r1", "messageId": "m1"}).to_string(),
    )]);
    assert!(s.rk.push_note(data.clone()).is_some());
    assert!(s.rk.push_expected());
    s.logout();
    assert!(s.rk.push_note(data.clone()).is_none());
    assert!(!s.rk.push_expected());
    // Nor in the next process, before its `start`.
    s.suspend();
    let dirs = s.rk.dirs();
    drop(s.account);
    drop(s.rk);
    let rk = Rustket::with_memory_secrets(dirs).unwrap();
    assert!(rk.push_note(data).is_none());
    assert!(!rk.push_expected());
}

/// Before `start`: a removed account gets no push, and neither does anybody
/// when the config's file is missing or broken.
#[test]
fn before_the_start_a_push_needs_a_configured_account() {
    const ENTRY: &str = "[[servers]]\nid = \"s1\"\nurl = \"https://chat.example.com\"\n\
                         display_name = \"Work\"\nuser_id = \"u1\"\n";
    let data = HashMap::from([
        (
            "ejson".to_owned(),
            json!({"host": "https://chat.example.com/", "rid": "r1", "messageId": "m1"})
                .to_string(),
        ),
        ("userId".to_owned(), "u1".to_owned()),
    ]);
    let read = |config: Option<&str>| {
        let dirs = dirs("push-note-early");
        if let Some(text) = config {
            let file = std::path::Path::new(&dirs.config_dir).join("config.toml");
            std::fs::write(file, text).unwrap();
        }
        let rk = Rustket::with_memory_secrets(dirs).unwrap();
        let note = rk.push_note(data.clone());
        assert_eq!(rk.push_expected(), note.is_some());
        note
    };
    let note = read(Some(ENTRY)).unwrap();
    assert_eq!(note.account_id.as_deref(), Some("s1"));
    assert_eq!(note.account_name.as_deref(), Some("Work"));
    assert_eq!(read(Some("version = 1\n")), None, "removed");
    assert_eq!(read(Some(&format!("{ENTRY}["))), None, "broken");
    assert_eq!(read(None), None, "missing");
}

/// A registration of the already registered token is in flight when the
/// host sets another token; its success leaves that token stale and its
/// removal is in flight when the host sets the first token again: the
/// first token is then not counted as registered (the server is deleting
/// it) and is registered again after the removal. Seen red with the mark
/// kept on a success for a token that changed meanwhile.
#[test]
fn a_token_set_again_during_its_removal_is_registered_again() {
    let gate = Gate::new();
    let removal = Gate::new();
    let Some(s) = setup("push-set-again", true, |_| {}) else {
        return;
    };
    s.set("tok-a");
    s.wait_status(PushStatus::Registered);
    s.account
        .advance_push_clock_for_tests(Duration::from_secs(3600));
    s.answer_next(registered_reply("tok-a").held(&gate));
    s.suspend();
    s.resume();
    s.wait_posts(2);
    s.mock.route(
        "DELETE",
        TOKEN_PATH,
        Reply::json(200, json!({"success": true})).held(&removal),
    );
    s.set("tok-b");
    gate.open();
    wait_until("the removal", || !s.deleted().is_empty());
    s.set("tok-a");
    assert_eq!(s.status(), PushStatus::Waiting);
    removal.open();
    s.wait_posts(3);
    s.wait_status(PushStatus::Registered);
    assert_eq!(s.posted(), ["tok-a", "tok-a", "tok-a"]);
    assert_eq!(s.deleted(), [json!({"token": "tok-a"})]);
}

/// A stale token (cleared while its registration was in flight) whose
/// registration answers while the app is suspended is removed in the next
/// session. Seen red with what has to go dropped by `drive` without a
/// session.
#[test]
fn a_stale_token_without_a_session_is_removed_in_the_next() {
    let gate = Gate::new();
    let logs = logs();
    let Some(s) = setup("push-stale-suspended", true, |_| {}) else {
        return;
    };
    s.answer_next(registered_reply("tok-a").held(&gate));
    s.set("tok-a");
    s.wait_posts(1);
    s.clear();
    s.suspend();
    gate.open();
    wait_until("the registration's answer", || {
        logs.flushed_since_start()
            .iter()
            .any(|l| l.contains("push token registered"))
    });
    assert!(s.deleted().is_empty());
    s.resume();
    wait_until("the removal", || !s.deleted().is_empty());
    quiet();
    assert_eq!(s.deleted(), [json!({"token": "tok-a"})]);
    assert_eq!(s.status(), PushStatus::NoToken);
}

/// A server on Rocket.Chat's own gateway gets no registration, and one
/// removal of the current token per login: an earlier process may have
/// registered it. Not repeated in the session or for another token; one that
/// failed is due again in the next session once another token replaced it;
/// the next login sends its own. Seen red with an official gateway taken for
/// another one (a registration), with `swept` never set (a removal after each
/// answer), with `tried` not kept for the current token (a removal at once
/// after `tok-b`), and, while the next session's question has no answer, with
/// `official` cleared by `session_synced` (the state).
#[test]
fn an_official_gateway_gets_no_registration_and_one_removal() {
    let Some(s) = setup("push-official", true, official_gateway) else {
        return;
    };
    s.mock.route(
        "DELETE",
        TOKEN_PATH,
        server_error(json!({"success": false, "error": "boom"})),
    );
    s.set("tok-a");
    s.wait_status(PushStatus::OfficialGateway);
    assert_eq!(s.account.state().push.official_gateway, Some(true));
    wait_until("the removal", || !s.deleted().is_empty());
    quiet();
    s.set("tok-b");
    quiet();
    assert_eq!(s.asked(), 1, "asked again within the session");
    assert_eq!(s.deleted().len(), 1, "removed again within the session");
    let gate = Gate::new();
    s.info(info_reply(true).held(&gate));
    s.suspend();
    assert_eq!(s.status(), PushStatus::OfficialGateway);
    s.resume();
    s.wait_asked(2);
    quiet();
    assert_eq!(s.status(), PushStatus::OfficialGateway);
    assert_eq!(s.account.state().push.official_gateway, Some(true));
    s.set("tok-c");
    gate.open();
    quiet();
    let twice = [json!({"token": "tok-a"}), json!({"token": "tok-a"})];
    assert_eq!(s.deleted(), twice);
    assert_eq!(s.status(), PushStatus::OfficialGateway);

    s.logout();
    s.wait_status(PushStatus::Waiting);
    sign_in(&s.account, &s.rec);
    s.wait_status(PushStatus::OfficialGateway);
    wait_until("the next login's removal", || s.deleted().len() == 3);
    quiet();
    assert_eq!(s.deleted()[2], json!({"token": "tok-c"}));
    assert_eq!(s.deleted().len(), 3);
    assert!(s.posted().is_empty());
}

/// The server moved to Rocket.Chat's own gateway: the next session's start,
/// also within the hour, removes the token this login registered, once; when
/// it moves back, the one after registers it again, also when it can no
/// longer say (the hint is then unknown). Seen red with the registered mark
/// left alone under an official gateway, with the answer kept from session to
/// session, and with `official` kept when the answer does not say.
#[test]
fn a_registered_token_is_removed_when_the_gateway_turns_official() {
    let Some(s) = setup("push-turned", true, |_| {}) else {
        return;
    };
    s.set("tok-a");
    s.wait_status(PushStatus::Registered);
    official_gateway(&s.mock);
    s.suspend();
    s.resume();
    s.wait_status(PushStatus::OfficialGateway);
    wait_until("the removal", || !s.deleted().is_empty());
    quiet();
    assert_eq!(s.deleted(), [json!({"token": "tok-a"})]);
    assert_eq!(s.posted().len(), 1);
    s.info(info_reply(false));
    s.suspend();
    s.resume();
    s.wait_status(PushStatus::Registered);
    assert_eq!(s.posted(), ["tok-a", "tok-a"]);
    assert_eq!(s.deleted().len(), 1);

    official_gateway(&s.mock);
    s.suspend();
    s.resume();
    s.wait_status(PushStatus::OfficialGateway);
    s.info(Reply::json(
        404,
        json!({"success": false, "error": "API endpoint not found"}),
    ));
    s.suspend();
    s.resume();
    s.wait_posts(3);
    s.wait_status(PushStatus::Registered);
    assert_eq!(s.account.state().push.official_gateway, None);
}

/// A registration whose answer was a failure may still have reached the
/// server: when the gateway is official afterwards, the token is removed
/// although this login's one removal was used before. Seen red with `swept`
/// kept by `register`.
#[test]
fn a_failed_registration_is_swept_again() {
    let Some(s) = setup("push-swept-again", true, official_gateway) else {
        return;
    };
    s.set("tok-a");
    wait_until("the removal", || s.deleted().len() == 1);
    s.info(info_reply(false));
    s.answer_next(server_error(json!({"success": false, "error": "boom"})));
    s.suspend();
    s.resume();
    s.wait_status(PushStatus::Failed);
    official_gateway(&s.mock);
    s.suspend();
    s.resume();
    s.wait_status(PushStatus::OfficialGateway);
    wait_until("the second removal", || s.deleted().len() == 2);
    quiet();
    assert_eq!(s.deleted().len(), 2);
    assert_eq!(s.posted().len(), 1);
}

/// An answer that does not say, and a server without the endpoint: not
/// known, so the token is registered. Seen red with an absent field taken
/// for an official gateway, and with a 404 taken for a failure.
#[test]
fn an_unknown_gateway_is_registered_with() {
    for reply in [
        Reply::json(200, json!({"pushGatewayEnabled": true, "success": true})),
        Reply::json(
            404,
            json!({"success": false, "error": "API endpoint not found"}),
        ),
        Reply::raw(404, "text/html", "<html>not found</html>"),
    ] {
        let Some(s) = setup("push-unknown", true, |m| {
            m.route("GET", INFO_PATH, reply.clone());
        }) else {
            return;
        };
        s.set("tok-a");
        s.wait_status(PushStatus::Registered);
        assert_eq!(s.account.state().push.official_gateway, None);
        assert_eq!(s.posted(), ["tok-a"]);
        assert_eq!(s.asked(), 1);
    }
}

/// A `push.info` that fails (an error status, a cut connection) registers
/// nothing: `Failed`, asked once more after the retry delay, then at the
/// next session start. Seen red with a failure taken for another gateway (a
/// registration), and with `failed` not called for it (no retry).
#[test]
fn a_failed_question_registers_nothing_and_is_retried_once() {
    for reply in [
        server_error(json!({"success": false, "error": "boom"})),
        Reply::cut(),
    ] {
        let Some(s) = setup("push-info-failure", true, |m| {
            m.route("GET", INFO_PATH, reply.clone());
        }) else {
            return;
        };
        s.account
            .set_push_retry_delay_for_tests(Duration::from_millis(50));
        s.set("tok-a");
        s.wait_asked(2);
        s.wait_status(PushStatus::Failed);
        quiet();
        assert_eq!(s.asked(), 2, "asked more than twice");
        s.wait_status(PushStatus::Failed);
        assert!(s.posted().is_empty() && s.deleted().is_empty());
        s.info(info_reply(false));
        s.suspend();
        s.resume();
        s.wait_status(PushStatus::Registered);
        assert_eq!(s.asked(), 3);
        assert_eq!(s.posted(), ["tok-a"]);
    }
}

/// The retry of a failed `push.info` goes on to the registration when it is
/// answered; that one's failure has no retry of its own (one in all) and
/// waits for the next session start. Seen red with `retried` cleared by the
/// answer (a second registration), and with the retry's timer not armed.
#[test]
fn the_question_and_the_registration_share_one_retry() {
    let Some(s) = setup("push-one-retry", true, |_| {}) else {
        return;
    };
    s.account
        .set_push_retry_delay_for_tests(Duration::from_millis(50));
    fail_once(&s.mock);
    s.answer_next(server_error(json!({"success": false, "error": "boom"})));
    s.set("tok-a");
    s.wait_posts(1);
    s.wait_status(PushStatus::Failed);
    quiet();
    assert_eq!(s.asked(), 2);
    assert_eq!(s.posted(), ["tok-a"], "a second retry");
    assert_eq!(s.status(), PushStatus::Failed);
    s.suspend();
    s.resume();
    s.wait_status(PushStatus::Registered);
    assert_eq!(s.posted(), ["tok-a", "tok-a"]);
}

/// `push.info` fails once, then names another gateway.
fn fail_once(mock: &MockRc) {
    let failed = Mutex::new(false);
    mock.route_fn("GET", INFO_PATH, move |_| {
        if std::mem::replace(&mut *failed.lock().unwrap(), true) {
            info_reply(false)
        } else {
            server_error(json!({"success": false, "error": "boom"}))
        }
    });
}

/// A question that fails says nothing against what is known: the token this
/// login registered within the hour stays `Registered`, an official gateway
/// `OfficialGateway`; with a registration due it is `Failed`. Seen red with
/// `Failed` tested first in `state`, and (the last part) with `due` left out
/// of it.
#[test]
fn a_failed_question_keeps_what_is_known() {
    let failure = || server_error(json!({"success": false, "error": "boom"}));
    for official in [false, true] {
        let logs = logs();
        let Some(s) = setup("push-info-known", true, |m| {
            m.route("GET", INFO_PATH, info_reply(official));
        }) else {
            return;
        };
        let known = if official {
            PushStatus::OfficialGateway
        } else {
            PushStatus::Registered
        };
        s.set("tok-a");
        s.wait_status(known);
        s.info(failure());
        s.suspend();
        s.resume();
        wait_log(&logs, &s.account.server_id(), "push info not read");
        quiet();
        assert_eq!(s.status(), known);
        assert_eq!(s.account.state().push.official_gateway, Some(official));
        if !official {
            s.account
                .advance_push_clock_for_tests(Duration::from_secs(3600));
            s.suspend();
            s.resume();
            s.wait_status(PushStatus::Failed);
            assert_eq!(s.posted().len(), 1);
        }
    }
}

/// The retry of a failed `push.info` for a token this login registered
/// within the hour registers nothing again. Seen red with `due` set by every
/// failure.
#[test]
fn a_retried_question_keeps_the_hour() {
    let Some(s) = setup("push-info-hour", true, |_| {}) else {
        return;
    };
    s.set("tok-a");
    s.wait_status(PushStatus::Registered);
    s.account
        .set_push_retry_delay_for_tests(Duration::from_millis(50));
    fail_once(&s.mock);
    s.suspend();
    s.resume();
    s.wait_asked(3);
    quiet();
    assert_eq!(s.posted().len(), 1, "registered again within the hour");
    s.wait_status(PushStatus::Registered);
}

/// A 401 or a 403 of `push.info` holds the session: nothing is asked or
/// registered in it, also for another token (which is `Failed` too); the
/// next session asks again. Seen red with `refused` always false, and with
/// `failed` cleared by another token.
#[test]
fn a_refused_question_holds_the_session() {
    for (status, body) in [
        (
            401,
            json!({"status": "error", "message": "You must be logged in to do this."}),
        ),
        (403, json!({"success": false, "error": "forbidden"})),
    ] {
        let Some(s) = setup("push-info-refused", true, |m| {
            m.route("GET", INFO_PATH, Reply::json(status, body.clone()));
        }) else {
            return;
        };
        s.account
            .set_push_retry_delay_for_tests(Duration::from_millis(20));
        s.set("tok-a");
        s.wait_status(PushStatus::Failed);
        quiet();
        s.set("tok-b");
        assert_eq!(s.status(), PushStatus::Failed);
        quiet();
        assert_eq!(s.asked(), 1, "asked again after a {status}");
        assert!(s.posted().is_empty());
        s.info(info_reply(false));
        s.suspend();
        s.resume();
        s.wait_status(PushStatus::Registered);
        assert_eq!(s.posted(), ["tok-b"]);
    }
}

/// A refusal that arrives once the token was cleared holds the session too.
/// Seen red with a refusal without a token ignored as other failures are.
#[test]
fn a_refused_question_without_a_token_holds_the_session() {
    let gate = Gate::new();
    let logs = logs();
    let Some(s) = setup("push-info-refused-cleared", true, |m| {
        let body = json!({"status": "error", "message": "You must be logged in to do this."});
        m.route("GET", INFO_PATH, Reply::json(401, body).held(&gate));
    }) else {
        return;
    };
    s.set("tok-a");
    s.wait_asked(1);
    s.clear();
    gate.open();
    wait_log(&logs, &s.account.server_id(), "push info not read");
    s.set("tok-b");
    s.wait_status(PushStatus::Failed);
    quiet();
    assert_eq!(s.asked(), 1, "asked again after a 401");
    assert!(s.posted().is_empty());
}

/// The answer to a question of an earlier session changes nothing: the
/// current session asks itself, after it. Seen red with the generation check
/// left out of `done`.
#[test]
fn a_gateway_answer_of_an_earlier_session_changes_nothing() {
    let gate = Gate::new();
    let Some(s) = setup("push-info-old-session", true, |m| {
        m.route("GET", INFO_PATH, info_reply(true).held(&gate));
    }) else {
        return;
    };
    s.set("tok-a");
    s.wait_asked(1);
    s.suspend();
    s.resume();
    quiet();
    assert_eq!(s.asked(), 1, "two requests in flight");
    s.info(info_reply(false));
    gate.open();
    s.wait_status(PushStatus::Registered);
    assert_eq!(s.asked(), 2);
    assert_eq!(s.posted(), ["tok-a"]);
    assert!(s.deleted().is_empty());
}

/// Nor does the answer to a question of an earlier login, while the next
/// login's own is not answered. Seen red only with the epoch and number
/// checks of `finish` and the generation check of `done` removed together.
#[test]
fn a_gateway_answer_of_an_earlier_login_changes_nothing() {
    let gate = Gate::new();
    let Some(s) = setup("push-info-old-login", true, |m| {
        m.route("GET", INFO_PATH, info_reply(true).held(&gate));
    }) else {
        return;
    };
    s.set("tok-a");
    s.wait_asked(1);
    s.logout();
    s.mock.set_user("OtherUser1234567");
    s.info(Reply::hang());
    assert_eq!(login(&s.account, "bob", "pw"), Ok(LoginOutcome::SignedIn));
    s.wait_asked(2);
    gate.open();
    quiet();
    assert_eq!(s.status(), PushStatus::Waiting);
    assert_eq!(s.account.state().push.official_gateway, None);
    assert!(s.posted().is_empty() && s.deleted().is_empty());
}

/// A token cleared while `push.info` is in flight is not registered, but
/// removed once: an earlier process may have registered it. One set then is
/// registered without a second question. Seen red with a clear ignored while
/// a request is in flight, and with the token that goes not kept by
/// `token_changed`.
#[test]
fn a_token_cleared_during_the_question_is_not_registered() {
    let gate = Gate::new();
    let Some(s) = setup("push-info-cleared", true, |m| {
        m.route("GET", INFO_PATH, info_reply(false).held(&gate));
    }) else {
        return;
    };
    s.set("tok-a");
    s.wait_asked(1);
    assert_eq!(s.status(), PushStatus::Waiting);
    s.clear();
    gate.open();
    wait_until("the answer", || {
        s.account.state().push.official_gateway == Some(false)
    });
    wait_until("the removal", || !s.deleted().is_empty());
    quiet();
    assert_eq!(s.status(), PushStatus::NoToken);
    assert!(s.posted().is_empty());
    assert_eq!(s.deleted(), [json!({"token": "tok-a"})]);
    s.set("tok-b");
    s.wait_status(PushStatus::Registered);
    assert_eq!(s.posted(), ["tok-b"]);
    assert_eq!(s.asked(), 1);
    assert_eq!(s.deleted().len(), 1);
}

/// A registered token cleared while the next session's `push.info` is in
/// flight is removed once. Seen red with the token that goes kept although
/// the mark names it.
#[test]
fn a_registered_token_cleared_during_the_question_is_removed_once() {
    let gate = Gate::new();
    let Some(s) = setup("push-info-marked-clear", true, |_| {}) else {
        return;
    };
    s.set("tok-a");
    s.wait_status(PushStatus::Registered);
    s.info(info_reply(false).held(&gate));
    s.suspend();
    s.resume();
    s.wait_asked(2);
    s.clear();
    gate.open();
    wait_until("the removal", || !s.deleted().is_empty());
    quiet();
    assert_eq!(s.deleted(), [json!({"token": "tok-a"})]);
}

/// Of the tokens replaced while `push.info` is in flight the first, which an
/// earlier process may have registered, is removed whatever the gateway is; a
/// token set again meanwhile is the current one and is not removed before its
/// registration. Seen red with the token that goes not kept, with the last
/// one kept instead of the first, and with one set again still removed.
#[test]
fn a_token_replaced_during_the_question_is_removed() {
    let removed = |v: &str| json!({"token": v});
    for (official, tokens, posted, deleted) in [
        (
            false,
            &["tok-a", "tok-b", "tok-c"][..],
            &["tok-c"][..],
            &["tok-a"][..],
        ),
        (true, &["tok-a", "tok-b", "tok-c"], &[], &["tok-a", "tok-c"]),
        (false, &["tok-a", "tok-b", "tok-a"], &["tok-a"], &[]),
    ] {
        let gate = Gate::new();
        let Some(s) = setup("push-info-replaced", true, |m| {
            m.route("GET", INFO_PATH, info_reply(official).held(&gate));
        }) else {
            return;
        };
        s.set(tokens[0]);
        s.wait_asked(1);
        for t in &tokens[1..] {
            s.set(t);
        }
        gate.open();
        s.wait_status(if official {
            PushStatus::OfficialGateway
        } else {
            PushStatus::Registered
        });
        wait_until("the removals", || s.deleted().len() >= deleted.len());
        quiet();
        assert_eq!(s.posted(), posted);
        let deleted: Vec<Value> = deleted.iter().map(|v| removed(v)).collect();
        assert_eq!(s.deleted(), deleted);
    }
}

/// A token cleared after `push.info` failed, while the retry is awaited, is
/// removed at once; after a 401 nothing more is sent in the session, and the
/// next one removes it. Seen red with the token that goes not kept, and with
/// `refused` not asked for it.
#[test]
fn a_token_cleared_after_a_failed_question_is_removed() {
    for (status, removals) in [(500, 1), (401, 0)] {
        let Some(s) = setup("push-info-failed-clear", true, |m| {
            let body = json!({"success": false, "error": "boom"});
            m.route("GET", INFO_PATH, Reply::json(status, body));
        }) else {
            return;
        };
        s.set("tok-a");
        s.wait_status(PushStatus::Failed);
        s.clear();
        wait_until("the removal", || s.deleted().len() >= removals);
        quiet();
        assert_eq!(s.deleted(), vec![json!({"token": "tok-a"}); removals]);
        assert_eq!(s.status(), PushStatus::NoToken);
        assert!(s.posted().is_empty());
        assert_eq!(s.asked(), 1);
        s.suspend();
        s.resume();
        wait_until("the removal", || !s.deleted().is_empty());
        quiet();
        assert_eq!(s.deleted(), [json!({"token": "tok-a"})]);
    }
}

/// A `push.info` that fails after the token was cleared uses up nothing: a
/// token set later in the session is asked for at once and has its retry.
/// Seen red with `failed` called without a token.
#[test]
fn a_failed_question_without_a_token_holds_nothing_back() {
    let gate = Gate::new();
    let logs = logs();
    let failure = || server_error(json!({"success": false, "error": "boom"}));
    let Some(s) = setup("push-info-failed-cleared", true, |m| {
        m.route("GET", INFO_PATH, failure().held(&gate));
    }) else {
        return;
    };
    s.account
        .set_push_retry_delay_for_tests(Duration::from_millis(50));
    s.set("tok-a");
    s.wait_asked(1);
    s.clear();
    s.info(failure());
    gate.open();
    wait_log(&logs, &s.account.server_id(), "push info not read");
    s.set("tok-b");
    s.wait_asked(3);
    s.wait_status(PushStatus::Failed);
    assert!(s.posted().is_empty());
}
