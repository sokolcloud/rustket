//! The deletion of the own account (`Account.delete_own_account`,
//! `OwnProfile.deletion`) against the mock server of `support/mock_rc.rs`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use rocketchat::auth::sha256_hex;
use rustket_core::ServerId;
use rustket_core::accounts::account_secret_keys;
use rustket_core::cache::{FILE_NAME, server_dir};
use rustket_core::e2e::{pending_passphrase_secret, private_key_secret};
use rustket_core::secrets::SERVICE;
use rustket_ffi::{
    Account, AccountDeletion, AccountNotice, AccountPhase, CredentialFactor, DeletionConfirm,
    DeletionOutcome, FfiError, FieldState, HostDirs, PresenceStatus, Refusal, Rustket,
    SignedOutReason, StatusClear, SyncStatus,
};
use serde_json::{Value, json};
use support::account::*;
use support::block_on_foreign;
use support::find::Scripted;
use support::mock_rc::{Gate, MockRc, Reply, Request, UID, fixture};

const DELETE: &str = "/api/v1/users.deleteOwnAccount";
const SET_STATUS: &str = "/api/v1/users.setStatus";
const SUBSCRIPTIONS: &str = "/api/v1/subscriptions.get";
const SETTING: &str = "Accounts_AllowDeleteOwnAccount";
const PASSWORD: &str = " Current-pw-7#k ";

/// Bounds a window in which something must not happen.
const QUIET_WINDOW: Duration = Duration::from_millis(300);

struct Setup {
    mock: MockRc,
    rk: Arc<Rustket>,
    account: Arc<Account>,
    rec: Arc<Recorder>,
    store: Arc<HostStore>,
    dirs: HostDirs,
    sid: String,
    /// The answers of `users.deleteOwnAccount`: success once the queue is
    /// empty.
    answers: Arc<Scripted>,
}

fn ok() -> Reply {
    Reply::json(200, json!({"success": true}))
}

fn api_error(code: &str) -> Reply {
    Reply::json(
        400,
        json!({"success": false, "error": format!("{code} [{code}]"), "errorType": code}),
    )
}

fn last_owner(new_owner: Value, removed: Value) -> Reply {
    Reply::json(
        400,
        json!({"success": false, "error": "[user-last-owner]", "errorType": "user-last-owner",
               "details": {"shouldBeRemoved": removed, "shouldChangeOwner": new_owner}}),
    )
}

/// alice signed in on a server that lets users delete their account, her
/// own record with `services`; `prepare` runs before the sign-in. `None`
/// when a proxy hides the mock.
fn setup(name: &str, services: Option<Value>, prepare: impl FnOnce(&MockRc)) -> Option<Setup> {
    let mock = MockRc::start();
    let mut me: Value = serde_json::from_str(&fixture("me.json")).unwrap();
    match services {
        Some(s) => me["services"] = s,
        None => {
            me.as_object_mut().unwrap().remove("services");
        }
    }
    mock.route("GET", "/api/v1/me", Reply::json(200, me));
    mock.set_setting(SETTING, json!(true));
    let answers = Scripted::install(&mock, "POST", DELETE, ok());
    prepare(&mock);
    let store = Arc::new(HostStore::default());
    let (rk, account, dirs) = account_with_store(&mock, name, &store);
    let sid = account.server_id();
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    Some(Setup {
        mock,
        rk,
        account,
        rec,
        store,
        dirs,
        sid,
        answers,
    })
}

/// [`setup`] of a user with a password.
fn with_password(name: &str) -> Option<Setup> {
    setup(name, Some(json!({"password": {"exists": true}})), |_| {})
}

impl Setup {
    fn delete(&self, secret: &str, relinquish: bool) -> Result<DeletionOutcome, FfiError> {
        delete(&self.account, secret, relinquish)
    }

    /// A deletion begun on a thread of its own, its request on the server
    /// held until `gate` opens.
    fn delete_held(
        &self,
        gate: &Gate,
    ) -> std::thread::JoinHandle<Result<DeletionOutcome, FfiError>> {
        self.answers.push(ok().held(gate));
        let before = self.sent().len();
        let a = self.account.clone();
        let call = begun(async move { a.delete_own_account(PASSWORD.into(), false).await });
        wait_until("the deletion's request", || self.sent().len() > before);
        call
    }

    fn deletion(&self) -> AccountDeletion {
        profile(&self.account).deletion
    }

    fn sent(&self) -> Vec<Request> {
        self.mock.requests_to("POST", DELETE)
    }

    /// Syncs asked so far.
    fn syncs(&self) -> usize {
        self.mock.requests_to("GET", SUBSCRIPTIONS).len()
    }

    /// The sync after a call is over; `before`: the syncs asked until then.
    fn wait_synced(&self, before: usize) {
        wait_until("the sync after the call", || {
            self.syncs() > before && self.account.state().sync == SyncStatus::Idle
        });
    }

    fn logouts(&self) -> usize {
        self.mock.requests_to("POST", "/api/v1/logout").len()
    }

    fn logout(&self) {
        let a = self.account.clone();
        block_on_foreign(async move { a.logout(false).await }).unwrap();
    }

    fn has_token(&self) -> bool {
        self.store.entries().contains_key(&token_entry(&self.sid))
    }

    /// Stores a key and a generated passphrase of alice (test values);
    /// encryption is off, so that nothing else touches them.
    fn store_keys(&self) {
        let mut map = self.store.map.lock().unwrap();
        for key in self.keys() {
            map.insert(key, b"stored".to_vec());
        }
    }

    fn keys(&self) -> [(String, String); 2] {
        let sid = ServerId(self.sid.clone());
        [
            (SERVICE.to_owned(), private_key_secret(&sid, UID)),
            (SERVICE.to_owned(), pending_passphrase_secret(&sid, UID)),
        ]
    }

    fn saved_dir(&self) -> PathBuf {
        server_dir(
            &Path::new(&self.dirs.data_dir).join("offline"),
            &ServerId(self.sid.clone()),
        )
    }

    /// Once the purge is through, the saved config does not name the user
    /// (no passphrase is stored for them).
    fn no_trace_of_the_user(&self) {
        let dir = Path::new(&self.dirs.config_dir);
        let sid = ServerId(self.sid.clone());
        let load = || rustket_core::AppConfig::load(dir).ok();
        wait_until("the purge recorded", || {
            load().is_some_and(|c| {
                c.pending_secret_deletions.is_empty()
                    && c.server(&sid).is_some_and(|e| e.user_id.is_none())
            })
        });
        let kept = load()
            .unwrap()
            .server(&sid)
            .unwrap()
            .e2e_kept_passphrases
            .clone();
        assert!(kept.is_empty(), "{kept:?}");
    }

    /// Still signed in, the token kept.
    fn untouched(&self) -> bool {
        self.account.state().phase == AccountPhase::SignedIn && self.has_token()
    }
}

fn delete(
    account: &Arc<Account>,
    secret: &str,
    relinquish: bool,
) -> Result<DeletionOutcome, FfiError> {
    let (a, secret) = (account.clone(), secret.to_owned());
    block_on_foreign(async move { a.delete_own_account(secret, relinquish).await })
}

fn profile(account: &Arc<Account>) -> rustket_ffi::OwnProfile {
    let a = account.clone();
    block_on_foreign(async move { a.profile().await }).unwrap()
}

fn refused(refusal: Refusal) -> Result<DeletionOutcome, FfiError> {
    Err(FfiError::Refused { refusal })
}

/// The server failed in the middle of a deletion: the outcome is open.
fn failed_midway() -> Result<DeletionOutcome, FfiError> {
    Err(FfiError::Server {
        reason: "the server failed during the deletion".into(),
    })
}

fn plainly_signed_out(a: &Account) -> bool {
    a.state().phase == AccountPhase::SignedOut { reason: None }
}

/// What the host reads: allowed by the server's setting (off when the
/// server does not send it), confirmed by the password unless the record
/// says there is none; a user without one cannot change it either.
#[test]
fn the_right_follows_the_setting_and_the_record() {
    let cases = [
        ("none-known", None, DeletionConfirm::Password),
        (
            "exists",
            Some(json!({"password": {"exists": true}})),
            DeletionConfirm::Password,
        ),
        (
            "exists-not",
            Some(json!({"password": {"exists": false}})),
            DeletionConfirm::Username,
        ),
        (
            "no-password",
            Some(json!({"totp": {"enabled": true}})),
            DeletionConfirm::Username,
        ),
    ];
    for (name, services, confirm) in cases {
        let editable = name == "exists";
        let Some(s) = setup(&format!("del-right-{name}"), services, |_| {}) else {
            return;
        };
        let p = profile(&s.account);
        let allowed = true;
        assert_eq!(p.deletion, AccountDeletion { allowed, confirm }, "{name}");
        assert_eq!(
            p.credentials.password == FieldState::Editable,
            editable,
            "{name}"
        );
    }
    let has = json!({"password": {"exists": true}});
    let Some(s) = setup("del-right-off", Some(has), |m| {
        m.set_setting(SETTING, json!(false));
    }) else {
        return;
    };
    assert!(!s.deletion().allowed);
    assert_eq!(s.delete(PASSWORD, false), refused(Refusal::NotAllowed));
    std::thread::sleep(QUIET_WINDOW);
    assert!(s.sent().is_empty() && s.untouched());
}

/// Refused with nothing sent: nothing typed, too much typed, a suspended
/// app, a signed-out account. The longest text goes out.
#[test]
fn every_check_refuses_with_nothing_sent() {
    let Some(s) = with_password("del-checks") else {
        return;
    };
    let invalid =
        |r: Result<DeletionOutcome, FfiError>| matches!(r, Err(FfiError::InvalidArgument { .. }));
    assert!(invalid(s.delete("", false)));
    assert!(invalid(s.delete(&"p".repeat(1025), false)));
    let rk = s.rk.clone();
    block_on_foreign(async move { rk.suspend().await }).unwrap();
    assert_eq!(s.delete(PASSWORD, false), Err(FfiError::NotConnected));
    s.rk.resume();
    wait_until("can_send again", || profile(&s.account).can_send);
    std::thread::sleep(QUIET_WINDOW);
    assert!(s.sent().is_empty());

    s.answers.push(api_error("error-invalid-password"));
    let longest = "p".repeat(1024);
    assert_eq!(s.delete(&longest, false), Err(FfiError::TwoFactorInvalid));
    assert_eq!(s.sent()[0].json()["password"], sha256_hex(&longest));
    s.logout();
    assert_eq!(s.delete(PASSWORD, false), Err(FfiError::NotSignedIn));

    let none = json!({"password": {"exists": false}});
    let Some(t) = setup("del-checks-name", Some(none), |_| {}) else {
        return;
    };
    assert!(invalid(t.delete("  \n ", false)));
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!((s.sent().len(), t.sent().len()), (1, 0));
}

/// A cleartext server the host no longer allows gets nothing. (Unix: see
/// `cleartext.rs` for the address.)
#[cfg(unix)]
#[test]
fn a_cleartext_server_gets_nothing() {
    let mock = MockRc::start();
    mock.set_setting(SETTING, json!(true));
    mock.route("POST", DELETE, ok());
    let rk = start(&support::dirs("del-cleartext"));
    rk.set_allow_cleartext(true);
    let candidate = probe(&rk, format!("http://0.0.0.0:{}", mock.port())).unwrap();
    let account = rk.add_server(candidate).unwrap();
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    rk.set_allow_cleartext(false);
    assert!(matches!(
        delete(&account, PASSWORD, false),
        Err(FfiError::CleartextNotAllowed { .. })
    ));
    std::thread::sleep(QUIET_WINDOW);
    assert!(mock.requests_to("POST", DELETE).is_empty());
}

/// The request's body, whole: the password hashed as typed, the user name
/// hashed trimmed, `confirmRelinquish` only when asked for.
#[test]
fn the_body_carries_the_hash_of_what_was_typed() {
    let Some(s) = with_password("del-body") else {
        return;
    };
    for _ in 0..2 {
        s.answers.push(api_error("error-invalid-password"));
    }
    let _ = s.delete(PASSWORD, false);
    let _ = s.delete(PASSWORD, true);
    let hash = sha256_hex(PASSWORD);
    let sent: Vec<Value> = s.sent().iter().map(Request::json).collect();
    assert_eq!(
        sent,
        [
            json!({"password": hash}),
            json!({"password": hash, "confirmRelinquish": true})
        ]
    );
    let none = json!({"password": {"exists": false}});
    let Some(t) = setup("del-body-name", Some(none), |_| {}) else {
        return;
    };
    assert_eq!(t.delete(" alice\n", false), Ok(DeletionOutcome::Deleted));
    assert_eq!(t.sent()[0].json(), json!({"password": sha256_hex("alice")}));
}

/// What the server refuses changes nothing here. Only the codes it gives
/// before it touches anything say so: any other failure of its handler, with
/// a code or without, also one that does not parse, leaves the outcome open.
/// Its own words reach no error; a gateway's page is a refusal of the
/// request. Only an open outcome costs a sync.
#[test]
fn a_refusal_changes_nothing() {
    let Some(s) = with_password("del-refused") else {
        return;
    };
    wait_until("the first sync over", || {
        s.account.state().sync == SyncStatus::Idle
    });
    std::thread::sleep(QUIET_WINDOW);
    let before = s.syncs();
    let cases = [
        ("error-invalid-password", Err(FfiError::TwoFactorInvalid)),
        ("error-invalid-username", Err(FfiError::TwoFactorInvalid)),
        ("error-not-allowed", refused(Refusal::NotAllowed)),
    ];
    for (code, want) in cases {
        s.answers.push(api_error(code));
        assert_eq!(s.delete(PASSWORD, false), want, "{code}");
        assert!(s.untouched(), "{code}");
    }
    s.answers
        .push(Reply::raw(413, "text/html", "<html>too large</html>"));
    assert_eq!(s.delete(PASSWORD, false), refused(Refusal::Other));
    // A gateway's own 401: no word about the token.
    s.answers
        .push(Reply::raw(401, "text/html", "<html>sign in</html>"));
    assert!(matches!(
        s.delete(PASSWORD, false),
        Err(FfiError::Unauthorized { .. })
    ));
    s.answers.push(Reply::rate_limited(10_000));
    assert!(matches!(
        s.delete(PASSWORD, false),
        Err(FfiError::RateLimited {
            retry_after_ms: Some(_)
        })
    ));
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(s.syncs(), before, "a refusal costs a sync");

    let raw = |body: String| Reply::raw(400, "application/json", body);
    // Longer than an error answer is read, and one with an odd field.
    let cut = format!(r#"{{"success":false,"error":"{}"}}"#, "z".repeat(1 << 20));
    let odd = r#"{"success":false,"error":"words","errorType":7}"#.to_owned();
    let open = [
        api_error("words of a member"),
        api_error("error-essential-app-disabled"),
        Reply::json(
            400,
            json!({"success": false, "error": "ENOENT: words of a store"}),
        ),
        raw(cut),
        raw(odd),
    ];
    for (i, reply) in open.into_iter().enumerate() {
        let before = s.syncs();
        s.answers.push(reply);
        assert_eq!(s.delete(PASSWORD, false), failed_midway(), "{i}");
        s.wait_synced(before);
        assert!(s.untouched(), "{i}");
    }
    assert_eq!(s.sent().len(), 11);
}

/// Answers that do not say what happened, with a token that still works:
/// nothing is signed out, the request is not repeated, one sync asks the
/// server whether the session still lives.
#[test]
fn an_unknown_outcome_signs_nothing_out() {
    let Some(s) = with_password("del-unknown") else {
        return;
    };
    let unknown = |reply: Reply| {
        let before = s.syncs();
        s.answers.push(reply);
        let r = s.delete(PASSWORD, false);
        s.wait_synced(before);
        r
    };
    let r = unknown(Reply::cut());
    assert!(matches!(r, Err(FfiError::Network { .. })), "{r:?}");
    let r = unknown(Reply::json(502, json!({"success": false})));
    assert!(matches!(r, Err(FfiError::Server { .. })), "{r:?}");
    // A 200 that is not the server's success.
    let r = unknown(Reply::json(200, json!({"portal": "login"})));
    assert!(matches!(r, Err(FfiError::Internal { .. })), "{r:?}");
    std::thread::sleep(QUIET_WINDOW);
    assert!(s.untouched());
    assert_eq!(s.sent().len(), 3);
}

/// With no connection to be made nothing was sent, and the call says so.
#[test]
fn no_connection_is_not_an_unknown_outcome() {
    let Some(s) = with_password("del-offline") else {
        return;
    };
    s.mock.close();
    assert_eq!(s.delete(PASSWORD, false), Err(FfiError::NotConnected));
    assert!(s.untouched());
}

/// The answer was lost and the server deletes the user later: its `userData`
/// event, the only sign it gives (the socket stays open), ends the session,
/// though the token still worked right after the call.
#[test]
fn a_deletion_after_a_lost_answer_ends_the_session() {
    let Some(s) = with_password("del-late") else {
        return;
    };
    let before = s.syncs();
    s.answers.push(Reply::cut());
    let r = s.delete(PASSWORD, false);
    assert!(matches!(r, Err(FfiError::Network { .. })), "{r:?}");
    // The sync after the call: over, so that only the event can end it.
    s.wait_synced(before);
    std::thread::sleep(QUIET_WINDOW);
    assert!(s.untouched());
    s.mock.accept_token(false);
    s.mock.stream(
        "stream-notify-user",
        &format!("{UID}/userData"),
        json!([{"id": UID, "type": "removed"}]),
    );
    s.rec
        .wait_state("signed out", signed_out(SignedOutReason::Rejected));
    wait_until("the token deleted", || !s.has_token());
    assert_eq!(s.mock.ddp_connections(), 1, "the socket was not lost");
    s.no_trace_of_the_user();
}

/// The account is gone already and no event says so: the call's own 401
/// ends the session through one sync.
#[test]
fn an_account_already_gone_is_signed_out_without_an_event() {
    let Some(s) = with_password("del-gone") else {
        return;
    };
    s.mock.accept_token(false);
    let r = s.delete(PASSWORD, false);
    assert!(matches!(r, Err(FfiError::Unauthorized { .. })), "{r:?}");
    s.rec
        .wait_state("signed out", signed_out(SignedOutReason::Rejected));
    wait_until("the token deleted", || !s.has_token());
    assert_eq!(s.mock.ddp_connections(), 1, "the socket was not lost");
    s.no_trace_of_the_user();
}

/// The deletion's 401 of a session signed out meanwhile asks nothing of the
/// next one.
#[test]
fn a_late_error_starts_no_sync_of_another_session() {
    let Some(s) = with_password("del-late-error") else {
        return;
    };
    let gate = Gate::new();
    s.answers
        .push(Reply::fixture(401, "error_not_logged_in.json").held(&gate));
    let a = s.account.clone();
    let call = begun(async move { a.delete_own_account(PASSWORD.into(), false).await });
    wait_until("the deletion's request", || s.sent().len() == 1);
    s.logout();
    sign_in(&s.account, &s.rec);
    wait_until("the new session's sync", || {
        s.account.state().sync == SyncStatus::Idle
    });
    let before = s.syncs();
    gate.open();
    assert!(matches!(
        join_within(call),
        Err(FfiError::Unauthorized { .. })
    ));
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(s.syncs(), before);
    assert!(s.untouched());
}

/// A last owner: the rooms bounded, nothing signed out, also when the list
/// is longer than what is read of an error answer; agreed to, deleted.
#[test]
fn a_last_owner_is_asked_first() {
    let Some(s) = with_password("del-owner") else {
        return;
    };
    let rooms: Vec<String> = (0..300).map(|i| format!("room-{i}")).collect();
    s.answers
        .push(last_owner(json!(["x".repeat(40_000)]), json!(rooms)));
    let r = s.delete(PASSWORD, false).unwrap();
    let DeletionOutcome::LastOwner {
        new_owner,
        more_new_owner,
        removed,
        more_removed,
    } = r
    else {
        panic!("{r:?}")
    };
    assert_eq!(new_owner.len(), 1);
    assert_eq!(new_owner[0].chars().count(), 300);
    assert_eq!((removed.as_slice(), more_removed), (&rooms[..20], 280));
    assert_eq!(more_new_owner, 0);
    assert!(s.untouched());

    // Written as the server writes it: the code first.
    let long = format!(
        r#"{{"success":false,"error":"[user-last-owner]","errorType":"user-last-owner","details":{{"shouldBeRemoved":[],"shouldChangeOwner":["{}"]}}}}"#,
        "y".repeat(1 << 20)
    );
    s.answers.push(Reply::raw(400, "application/json", long));
    assert_eq!(
        s.delete(PASSWORD, false),
        Ok(DeletionOutcome::LastOwner {
            new_owner: Vec::new(),
            more_new_owner: 0,
            removed: Vec::new(),
            more_removed: 0,
        })
    );
    assert!(s.untouched());

    assert_eq!(s.delete(PASSWORD, true), Ok(DeletionOutcome::Deleted));
    assert_eq!(s.sent()[2].json()["confirmRelinquish"], true);
    assert!(plainly_signed_out(&s.account));
}

/// Deleted: when the call returns the state shows the login screen without
/// a reason and the saved data is gone; the token, the key and the
/// generated passphrase are deleted; nothing is asked with the dead token
/// and no notice is raised; a status write on its way did not hold the
/// deletion up and answers `NotSignedIn`; the server stays in the list.
#[test]
fn deleted_signs_out_with_everything() {
    let gate = Gate::new();
    let held = ok().held(&gate);
    let has = json!({"password": {"exists": true}});
    let Some(s) = setup("del-done", Some(has), |m| {
        m.route("POST", SET_STATUS, held);
    }) else {
        return;
    };
    s.store_keys();
    let file = s.saved_dir().join(FILE_NAME);
    wait_until("saved data", || file.exists());
    let a = s.account.clone();
    let status = begun(async move { a.set_status(PresenceStatus::Away, StatusClear::Never).await });
    s.mock.wait_request(|r| r.is("POST", SET_STATUS));

    assert_eq!(s.delete(PASSWORD, false), Ok(DeletionOutcome::Deleted));
    assert!(plainly_signed_out(&s.account));
    assert!(s.account.state().login.is_some());
    assert!(!s.saved_dir().exists());
    assert_eq!(join_within(status), Err(FfiError::NotSignedIn));
    gate.open();
    wait_until("the secrets deleted", || {
        let e = s.store.entries();
        !s.has_token() && s.keys().iter().all(|k| !e.contains_key(k))
    });
    s.rec.wait("the login options again", |x| {
        x.states
            .last()
            .and_then(|st| st.login.as_ref())
            .filter(|l| l.options.is_some())
            .map(|_| ())
    });
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!((s.sent().len(), s.logouts()), (1, 0));
    let notices = s.rec.seen.lock().unwrap().notices.clone();
    assert!(
        !notices
            .iter()
            .any(|n| matches!(n, AccountNotice::SignedOut { .. })),
        "{notices:?}"
    );
    assert_eq!(s.rk.accounts().len(), 1);
}

/// One deletion at a time: a second call while one runs is refused with
/// nothing sent, and the first still ends.
#[test]
fn a_second_deletion_is_refused_while_one_runs() {
    let Some(s) = with_password("del-twice") else {
        return;
    };
    let gate = Gate::new();
    let first = s.delete_held(&gate);
    assert_eq!(s.delete(PASSWORD, false), refused(Refusal::Other));
    assert_eq!(s.sent().len(), 1);
    gate.open();
    assert_eq!(join_within(first), Ok(DeletionOutcome::Deleted));

    // A failed one leaves the way free.
    let Some(t) = with_password("del-again") else {
        return;
    };
    t.answers.push(api_error("error-invalid-password"));
    assert_eq!(t.delete("no", false), Err(FfiError::TwoFactorInvalid));
    assert_eq!(t.delete(PASSWORD, false), Ok(DeletionOutcome::Deleted));
}

/// Signed out and in again as the same user while the request is on its way:
/// a new deletion may be asked, and the old one's success signs the new
/// session out too, with its keys: the user is gone.
#[test]
fn a_new_session_of_the_deleted_user_ends_too() {
    let Some(s) = with_password("del-relogin") else {
        return;
    };
    let gate = Gate::new();
    let first = s.delete_held(&gate);
    s.logout();
    wait_until("the old token deleted", || !s.has_token());
    sign_in(&s.account, &s.rec);
    wait_until("the new token stored", || s.has_token());
    s.store_keys();
    // The old session's request is still held: this one goes out.
    s.answers.push(api_error("error-invalid-password"));
    assert_eq!(s.delete("no", false), Err(FfiError::TwoFactorInvalid));
    gate.open();
    assert_eq!(join_within(first), Ok(DeletionOutcome::Deleted));
    assert!(plainly_signed_out(&s.account));
    wait_until("the secrets deleted", || {
        let e = s.store.entries();
        !s.has_token() && s.keys().iter().all(|k| !e.contains_key(k))
    });
}

/// Another user signed in while the request is on its way: that session is
/// not touched.
#[test]
fn another_users_session_is_not_touched() {
    const OTHER: &str = "otherUserId000001";
    let Some(s) = with_password("del-other-user") else {
        return;
    };
    let gate = Gate::new();
    let first = s.delete_held(&gate);
    s.logout();
    wait_until("the old token deleted", || !s.has_token());
    s.mock.set_user(OTHER);
    s.mock.route("GET", "/api/v1/me", {
        let mut me: Value = serde_json::from_str(&fixture("me.json")).unwrap();
        me["_id"] = json!(OTHER);
        Reply::json(200, me)
    });
    sign_in(&s.account, &s.rec);
    let sid = ServerId(s.sid.clone());
    let [token, key] = account_secret_keys(&sid, OTHER).map(|k| (SERVICE.to_owned(), k));
    wait_until("the new token stored", || {
        s.store.entries().contains_key(&token)
    });
    let stored = b"stored".to_vec();
    s.store.map.lock().unwrap().insert(key.clone(), stored);
    gate.open();
    assert_eq!(join_within(first), Ok(DeletionOutcome::Deleted));
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(s.account.state().phase, AccountPhase::SignedIn);
    let e = s.store.entries();
    assert!(e.contains_key(&token) && e.contains_key(&key));
}

/// A sign-out while the request is on its way: the answer arrives, the
/// account stays signed out.
#[test]
fn a_sign_out_meanwhile_still_gets_the_answer() {
    let Some(s) = with_password("del-signout") else {
        return;
    };
    let gate = Gate::new();
    let call = s.delete_held(&gate);
    s.logout();
    gate.open();
    assert_eq!(join_within(call), Ok(DeletionOutcome::Deleted));
    assert!(plainly_signed_out(&s.account));
}

/// The server ends the session before the deletion's answer comes: signed
/// out with the reason, which keeps the generated passphrase; the answer
/// then deletes that one too.
#[test]
fn the_servers_end_first_still_deletes_the_passphrase() {
    let Some(s) = with_password("del-ended") else {
        return;
    };
    s.store_keys();
    let [key, pending] = s.keys();
    let gate = Gate::new();
    let call = s.delete_held(&gate);
    s.mock.accept_token(false);
    s.mock.kill();
    s.rec
        .wait_state("signed out", signed_out(SignedOutReason::SessionExpired));
    wait_until("the key deleted", || !s.store.entries().contains_key(&key));
    assert!(s.store.entries().contains_key(&pending));
    gate.open();
    assert_eq!(join_within(call), Ok(DeletionOutcome::Deleted));
    wait_until("the passphrase deleted", || {
        !s.store.entries().contains_key(&pending)
    });
}

/// A caller that stops waiting does not stop the deletion: the account is
/// signed out all the same.
#[test]
fn a_cancelled_caller_does_not_stop_it() {
    let Some(s) = with_password("del-cancel") else {
        return;
    };
    let gate = Gate::new();
    s.answers.push(ok().held(&gate));
    let a = s.account.clone();
    poll_once_and_drop(async move { a.delete_own_account(PASSWORD.into(), false).await });
    s.mock.wait_request(|r| r.is("POST", DELETE));
    gate.open();
    wait_until("signed out", || plainly_signed_out(&s.account));
    wait_until("the token deleted", || !s.has_token());
}

/// Through refused, failing and successful calls, at trace level: neither
/// the typed text nor its hash reaches a log line, an error text, a
/// `Debug` output, a state, a notice or a request but the deletion's own
/// (there only hashed), also when the server's answers echo them; nor do
/// the rooms' names reach a log line or a `Debug` output.
#[test]
fn no_secret_in_logs_errors_or_states() {
    const SECRET: &str = "deletemark5c1e";
    const ROOM: &str = "roommark77d0";
    let hash = sha256_hex(SECRET);
    let logs = logs();
    let Some(s) = with_password("del-secrets") else {
        return;
    };
    let echo = |status: u16| {
        let text = format!("{SECRET} {hash}");
        Reply::json(
            status,
            json!({"success": false, "error": text, "errorType": text, "message": text,
                   "details": {"field": text}}),
        )
    };
    let mut texts = Vec::new();
    let mut note = |r: Result<DeletionOutcome, FfiError>| {
        if let Err(e) = &r {
            texts.push(format!("{e} {:?}", rustket_ffi::ErrorInfo::from(e)));
        }
        texts.push(format!("{r:?}"));
    };
    note(s.delete(&format!("{SECRET}{}", "x".repeat(1100)), false));
    for reply in [
        echo(400),
        echo(500),
        Reply::json(200, json!({"portal": SECRET})),
        Reply::cut(),
        api_error("error-invalid-password"),
        last_owner(json!([ROOM]), json!([ROOM])),
    ] {
        s.answers.push(reply);
        note(s.delete(SECRET, false));
    }
    note(s.delete(SECRET, true));
    assert!(plainly_signed_out(&s.account));
    wait_log(&logs, &s.sid, "the deletion of the user's account failed");
    wait_log(&logs, &s.sid, "the user's account was deleted");
    {
        let seen = s.rec.seen.lock().unwrap();
        texts.push(format!("{:?} {:?}", seen.states, seen.notices));
    }
    let lines = logs.flushed_since_start();
    assert!(lines.iter().any(|l| l.starts_with("Trace ")));
    for text in texts.iter().chain(&lines) {
        for secret in [SECRET, hash.as_str(), ROOM] {
            assert!(!text.contains(secret), "{secret} in {text}");
        }
    }
    for r in s.mock.requests() {
        let all = format!("{} {} {} {:?}", r.path, r.query, r.body, r.headers);
        assert!(!all.contains(SECRET), "the text itself in {}", r.path);
        assert!(r.is("POST", DELETE) || !all.contains(&hash), "{}", r.path);
    }
}

/// The right to change the password follows the same rule as the
/// confirmation: a user without one is refused with nothing sent.
#[test]
fn no_password_no_password_change() {
    let none = json!({"password": {"exists": false}});
    let Some(s) = setup("del-no-change", Some(none), |_| {}) else {
        return;
    };
    let a = s.account.clone();
    let r = block_on_foreign(async move {
        let new = "N3w-Pass-word#x".to_owned();
        a.change_password(new, CredentialFactor::Password, Some("p".into()))
            .await
    });
    assert_eq!(
        r.err(),
        Some(FfiError::Refused {
            refusal: Refusal::NotAllowed
        })
    );
}
