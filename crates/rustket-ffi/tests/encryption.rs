//! The account's end-to-end encryption keys (`docs/mobile.md`, "End-to-end
//! encryption"): the manager's life with the session, the passphrase calls,
//! the secrets at sign-out, nothing secret in a snapshot, an error or a log.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use rustket_core::ServerId;
use rustket_core::cache::TimelineKey;
use rustket_core::e2e::{pending_passphrase_secret, private_key_secret};
use rustket_core::secrets::SERVICE;
use rustket_ffi::{
    Account, AccountPhase, AccountSnapshot, EncryptedMark, EncryptedReason, Encryption,
    EncryptionFailure, FfiError, HostDirs, MessageBody, MessageRow, Refusal, Rustket,
    SignedOutReason, TimelineSnapshot, UnencryptedReason,
};
use serde_json::{Value, json};
use support::account::*;
use support::block_on_foreign;
use support::mock_rc::{Gate, MockRc, Reply, UID, fixture};
use support::rooms::{ENC, RoomsMock};
use support::saved::wait_saved_rows;

/// Key generation and PBKDF2 run unoptimised in the test build.
const KEYS_WAIT: Duration = Duration::from_secs(120);

/// The interop vectors: a key pair, its backup and passphrase, a room key
/// wrapped for the public key.
fn interop() -> Value {
    serde_json::from_str(&fixture("e2e/webcrypto_interop.json")).unwrap()
}

fn field(name: &str) -> String {
    interop()[name].as_str().unwrap().to_owned()
}

/// The backup's passphrase.
fn passphrase() -> String {
    field("node_backup_password")
}

/// `e2e.fetchMyKeys` with the interop key pair (`keys`), or none.
fn my_keys(keys: bool) -> Reply {
    if keys {
        Reply::json(
            200,
            json!({
                "public_key": field("public_key"),
                "private_key": field("node_backup"),
                "success": true,
            }),
        )
    } else {
        Reply::json(200, json!({"success": true}))
    }
}

fn ok() -> Reply {
    Reply::json(200, json!({"success": true}))
}

/// The mock with the test rooms, E2E on and the key routes; `keys`: the
/// server holds the interop key pair.
fn mock(keys: bool) -> (MockRc, Arc<RoomsMock>) {
    mock_with(keys, true)
}

/// [`mock`]; `E2E_Enable` published only with `enable`.
fn mock_with(keys: bool, enable: bool) -> (MockRc, Arc<RoomsMock>) {
    let mock = MockRc::start();
    let rooms = RoomsMock::install(&mock);
    if enable {
        mock.set_setting("E2E_Enable", json!(true));
    }
    mock.route("GET", "/api/v1/e2e.fetchMyKeys", my_keys(keys));
    mock.route("POST", "/api/v1/e2e.setUserPublicAndPrivateKeys", ok());
    mock.route("POST", "/api/v1/e2e.requestSubscriptionKeys", ok());
    (mock, rooms)
}

struct Signed {
    rk: Arc<Rustket>,
    account: Arc<Account>,
    rec: Arc<Recorder>,
    sid: String,
    dirs: HostDirs,
}

/// A signed-in account on `mock` with secrets in `store`.
fn signed_in(mock: &MockRc, name: &str, store: &Arc<HostStore>) -> Signed {
    signed_in_with(mock, name, store, |_| {})
}

/// [`signed_in`]; `before` runs once the server is added, before the login.
fn signed_in_with(
    mock: &MockRc,
    name: &str,
    store: &Arc<HostStore>,
    before: impl FnOnce(&str),
) -> Signed {
    let (rk, account, dirs) = account_with_store(mock, name, store);
    let sid = account.server_id();
    before(&sid);
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    Signed {
        rk,
        account,
        rec,
        sid,
        dirs,
    }
}

fn entry(key: String) -> (String, String) {
    (SERVICE.to_owned(), key)
}

fn private_entry(sid: &str) -> (String, String) {
    entry(private_key_secret(&ServerId(sid.to_owned()), UID))
}

fn pending_entry(sid: &str) -> (String, String) {
    entry(pending_passphrase_secret(&ServerId(sid.to_owned()), UID))
}

/// The interop private key cached in `store` for `sid`'s user: the
/// manager loads it without a passphrase when it matches the server's.
fn cache_key(store: &HostStore, sid: &str) {
    store
        .map
        .lock()
        .unwrap()
        .insert(private_entry(sid), field("private_key").into_bytes());
}

fn stored(store: &HostStore, e: &(String, String)) -> Option<String> {
    store
        .entries()
        .get(e)
        .map(|v| String::from_utf8(v.clone()).unwrap())
}

fn wait_encryption(rec: &Recorder, what: &str, e: Encryption) -> AccountSnapshot {
    let deadline = std::time::Instant::now() + KEYS_WAIT;
    loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        let found = {
            let seen = rec.seen.lock().unwrap();
            seen.states.last().filter(|s| s.encryption == e).cloned()
        };
        if let Some(s) = found {
            return s;
        }
        assert!(!left.is_zero(), "timed out waiting for {what}");
        let seen = rec.seen.lock().unwrap();
        let _ = rec
            .changed
            .wait_timeout(seen, left.min(Duration::from_millis(200)))
            .unwrap();
    }
}

fn unlock(account: &Arc<Account>, p: &str) -> Result<(), FfiError> {
    let (a, p) = (account.clone(), p.to_owned());
    block_on_foreign(async move { a.encryption_unlock(p).await })
}

fn generated(account: &Arc<Account>) -> Result<String, FfiError> {
    let a = account.clone();
    block_on_foreign(async move { a.encryption_passphrase().await })
}

fn saved(account: &Arc<Account>) -> Result<(), FfiError> {
    let a = account.clone();
    block_on_foreign(async move { a.encryption_passphrase_saved().await })
}

fn pending(account: &Arc<Account>) -> Result<bool, FfiError> {
    let a = account.clone();
    block_on_foreign(async move { a.encryption_pending_passphrase().await })
}

fn logout(account: &Arc<Account>) -> Result<(), FfiError> {
    let a = account.clone();
    block_on_foreign(async move { a.logout(false).await })
}

fn e2e_requests(mock: &MockRc) -> Vec<String> {
    mock.requests()
        .into_iter()
        .filter(|r| r.path.starts_with("/api/v1/e2e."))
        .map(|r| r.path)
        .collect()
}

fn refused(r: Result<impl std::fmt::Debug, FfiError>) -> Refusal {
    match r {
        Err(FfiError::Refused { refusal }) => refusal,
        other => panic!("not a refusal: {other:?}"),
    }
}

/// A server without encryption (or that does not say): no `e2e.*`
/// request, the state `Off` (`Loading` while the settings are unknown,
/// `Off` once the server answered their fetch without them), and the calls
/// refuse. Seen red (the unknown case): without the fetch's answer counted
/// the state stays `Loading`.
#[test]
fn encryption_off_sends_nothing() {
    for setting in [Some(false), None] {
        let mock = MockRc::start();
        RoomsMock::install(&mock);
        if let Some(on) = setting {
            mock.set_setting("E2E_Enable", json!(on));
        }
        let store = Arc::new(HostStore::default());
        let s = signed_in(&mock, "e2e-off", &store);
        let want = if setting.is_some() {
            Encryption::Off
        } else {
            Encryption::Loading
        };
        wait_encryption(&s.rec, "the state", want);
        assert!(!s.account.state().insecure, "a loopback server");
        assert_eq!(
            refused(unlock(&s.account, "x")),
            Refusal::EncryptionNotWaiting
        );
        assert_eq!(
            refused(generated(&s.account)),
            Refusal::EncryptionNotWaiting
        );
        assert_eq!(pending(&s.account), Ok(false));
        // A fixed wait only bounds the window in which nothing may be asked.
        std::thread::sleep(Duration::from_millis(300));
        assert!(e2e_requests(&mock).is_empty(), "{:?}", e2e_requests(&mock));
        if setting.is_none() {
            // The fetch of the settings (after its 5 s backoff) brings no
            // `E2E_Enable`: the server does not publish it.
            wait_encryption(&s.rec, "off after the fetch", Encryption::Off);
            assert!(!s.account.state().insecure);
            assert_eq!(
                refused(unlock(&s.account, "x")),
                Refusal::EncryptionNotWaiting
            );
            assert!(e2e_requests(&mock).is_empty(), "{:?}", e2e_requests(&mock));
        }
        drop(s);
    }
}

/// A wrong passphrase, then the right one: each answer comes after the
/// state that shows it; the key is cached in the store.
#[test]
fn wrong_then_right_passphrase() {
    let (mock, _rooms) = mock(true);
    let store = Arc::new(HostStore::default());
    let s = signed_in(&mock, "e2e-unlock", &store);
    wait_encryption(
        &s.rec,
        "the passphrase prompt",
        Encryption::PassphraseNeeded { last_wrong: false },
    );
    assert_eq!(
        generated(&s.account).err(),
        Some(FfiError::Refused {
            refusal: Refusal::EncryptionNotWaiting
        })
    );
    assert_eq!(
        refused(unlock(&s.account, "not the passphrase")),
        Refusal::EncryptionPassphraseWrong
    );
    assert_eq!(
        s.account.state().encryption,
        Encryption::PassphraseNeeded { last_wrong: true }
    );
    assert_eq!(stored(&store, &private_entry(&s.sid)), None);
    assert_eq!(unlock(&s.account, &passphrase()), Ok(()));
    assert_eq!(s.account.state().encryption, Encryption::Ready);
    assert_eq!(
        stored(&store, &private_entry(&s.sid)).as_deref(),
        Some(field("private_key").as_str())
    );
    assert_eq!(
        refused(unlock(&s.account, &passphrase())),
        Refusal::EncryptionNotWaiting
    );
    assert_eq!(pending(&s.account), Ok(false));
    // No passphrase in memory and the entry cannot be read: it counts as
    // waiting (seen red with an unreadable entry answering `false`).
    store.fail_e2e_get.store(true, Ordering::SeqCst);
    assert_eq!(pending(&s.account), Ok(true));
    store.fail_e2e_get.store(false, Ordering::SeqCst);
    assert_eq!(pending(&s.account), Ok(false));
}

/// A user without keys: one key upload, the generated passphrase shown
/// through its call, `saved` leads to `Ready` and no pending entry is left.
#[test]
fn a_fresh_user_saves_the_generated_passphrase() {
    let (mock, _rooms) = mock(false);
    let store = Arc::new(HostStore::default());
    let s = signed_in(&mock, "e2e-fresh", &store);
    wait_encryption(&s.rec, "the new keys", Encryption::PassphraseToSave);
    let uploads = mock.requests_to("POST", "/api/v1/e2e.setUserPublicAndPrivateKeys");
    assert_eq!(uploads.len(), 1);
    assert!(
        uploads[0].json()["force"].is_null(),
        "{:?}",
        uploads[0].json()
    );
    let words = generated(&s.account).unwrap();
    assert!(words.split(' ').count() >= 5, "a generated passphrase");
    assert_eq!(
        stored(&store, &pending_entry(&s.sid)).as_deref(),
        Some(words.as_str())
    );
    assert!(stored(&store, &private_entry(&s.sid)).is_some());
    assert_eq!(pending(&s.account), Ok(true));
    assert_eq!(saved(&s.account), Ok(()));
    assert_eq!(s.account.state().encryption, Encryption::Ready);
    assert_eq!(stored(&store, &pending_entry(&s.sid)), None);
    assert_eq!(pending(&s.account), Ok(false));
    assert_eq!(
        refused(generated(&s.account)),
        Refusal::EncryptionNotWaiting
    );
    assert_eq!(refused(saved(&s.account)), Refusal::EncryptionNotWaiting);
    assert_eq!(
        mock.requests_to("POST", "/api/v1/e2e.setUserPublicAndPrivateKeys")
            .len(),
        1
    );
}

/// The caller of `encryption_unlock` leaves at once: the unlock goes on
/// and reaches `Ready`.
#[test]
fn a_cancelled_unlock_still_unlocks() {
    let (mock, _rooms) = mock(true);
    let store = Arc::new(HostStore::default());
    let s = signed_in(&mock, "e2e-cancel", &store);
    wait_encryption(
        &s.rec,
        "the passphrase prompt",
        Encryption::PassphraseNeeded { last_wrong: false },
    );
    let a = s.account.clone();
    let p = passphrase();
    // Nothing holds the answer back: it may be there at the first poll.
    let _left = poll_once_and_drop_or_finish(async move { a.encryption_unlock(p).await });
    wait_encryption(&s.rec, "the keys", Encryption::Ready);
    assert!(stored(&store, &private_entry(&s.sid)).is_some());
}

/// A room key request for a room whose key this device holds hands the key
/// to the members waiting for it.
#[test]
fn a_key_request_provides_the_room_key() {
    let (mock, _rooms) = mock(true);
    let kid = field("room_kid");
    let mut sub = support::rooms::subscription(ENC);
    sub["E2EKey"] = json!(field("node_wrapped"));
    let mut room = support::rooms::rooms()
        .into_iter()
        .find(|r| r["_id"] == ENC)
        .unwrap();
    room["e2eKeyId"] = json!(kid);
    let subs: Vec<Value> = support::rooms::subscriptions_with(sub);
    let rooms: Vec<Value> = support::rooms::rooms()
        .into_iter()
        .map(|r| if r["_id"] == ENC { room.clone() } else { r })
        .collect();
    mock.route(
        "GET",
        "/api/v1/subscriptions.get",
        Reply::json(200, json!({"update": subs, "remove": [], "success": true})),
    );
    mock.route(
        "GET",
        "/api/v1/rooms.get",
        Reply::json(200, json!({"update": rooms, "remove": [], "success": true})),
    );
    mock.route(
        "GET",
        "/api/v1/e2e.fetchUsersWaitingForGroupKey",
        Reply::json(
            200,
            json!({
                "usersWaitingForE2EKeys": {
                    ENC: [{"_id": "u-bob", "e2e": {"public_key": field("public_key")}}],
                },
                "success": true,
            }),
        ),
    );
    mock.route("POST", "/api/v1/e2e.provideUsersSuggestedGroupKeys", ok());
    let store = Arc::new(HostStore::default());
    let s = signed_in_with(&mock, "e2e-key-request", &store, |sid| {
        cache_key(&store, sid)
    });
    // The cached key matches the server's: no passphrase.
    wait_encryption(&s.rec, "the keys", Encryption::Ready);
    // The room's key is unwrapped in the handshake; the request is
    // answered only for a room whose key is loaded.
    let ask = || {
        mock.stream(
            "stream-notify-room",
            &format!("{ENC}/e2e.keyRequest"),
            json!([kid]),
        );
    };
    let deadline = std::time::Instant::now() + support::mock_rc::WAIT;
    loop {
        ask();
        if !mock
            .requests_to("POST", "/api/v1/e2e.provideUsersSuggestedGroupKeys")
            .is_empty()
        {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "no key provided; {:?}",
            e2e_requests(&mock)
        );
        // The manager answers a room's requests at most once in 3 s.
        std::thread::sleep(Duration::from_millis(200));
    }
    let provided = mock.requests_to("POST", "/api/v1/e2e.provideUsersSuggestedGroupKeys");
    let body = provided[0].json();
    let keys = &body["usersSuggestedGroupKeys"][ENC];
    assert_eq!(keys[0]["_id"], "u-bob", "{body}");
    assert!(keys[0]["key"].as_str().unwrap().starts_with(&kid), "{body}");
    drop(s);
}

/// While suspended nothing of the manager runs: a start held at the
/// server and released after the suspension uploads nothing, and no `e2e.*`
/// request nor any method frame follows; the resume makes a new manager
/// that loads the cached key without a passphrase.
#[test]
fn suspension_stops_the_keys_and_resume_loads_them() {
    let (mock, _rooms) = mock(false);
    let gate = Gate::new();
    mock.route("GET", "/api/v1/e2e.fetchMyKeys", my_keys(false).held(&gate));
    let store = Arc::new(HostStore::default());
    let s = signed_in_with(&mock, "e2e-suspend", &store, |sid| cache_key(&store, sid));
    mock.wait_request(|r| r.is("GET", "/api/v1/e2e.fetchMyKeys"));
    let rk = s.rk.clone();
    block_on_foreign(async move { rk.suspend().await }).unwrap();
    assert_eq!(s.account.state().encryption, Encryption::Loading);
    let (requests, frames) = (e2e_requests(&mock).len(), mock.ddp_frames().len());
    gate.open();
    // A fixed wait only bounds the window in which nothing may be sent
    // (the stopped manager would upload the cached key's backup).
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(
        e2e_requests(&mock).len(),
        requests,
        "{:?}",
        e2e_requests(&mock)
    );
    let methods: Vec<Value> = mock.ddp_frames()[frames..]
        .iter()
        .map(|(_, f)| f.clone())
        .filter(|f| f["msg"] == "method")
        .collect();
    assert!(methods.is_empty(), "{methods:?}");
    assert!(
        mock.requests_to("POST", "/api/v1/e2e.setUserPublicAndPrivateKeys")
            .is_empty()
    );
    assert_eq!(stored(&store, &pending_entry(&s.sid)), None);

    // Back: the server holds the key pair now; the cached key matches it.
    mock.route("GET", "/api/v1/e2e.fetchMyKeys", my_keys(true));
    s.rk.resume();
    wait_encryption(&s.rec, "the keys after the resume", Encryption::Ready);
    assert_eq!(
        mock.requests_to("GET", "/api/v1/e2e.fetchMyKeys").len(),
        2,
        "one fetch per manager"
    );
}

/// An explicit sign-out deletes the cached key and the generated
/// passphrase; the sign-out the server ended keeps the passphrase, the only
/// copy of it.
#[test]
fn sign_outs_delete_the_secrets_they_should() {
    for explicit in [true, false] {
        let (mock, _rooms) = mock(false);
        let store = Arc::new(HostStore::default());
        let s = signed_in_with(&mock, "e2e-signout", &store, |sid| cache_key(&store, sid));
        wait_encryption(&s.rec, "the new backup", Encryption::PassphraseToSave);
        let words = stored(&store, &pending_entry(&s.sid)).unwrap();
        if explicit {
            assert_eq!(logout(&s.account), Ok(()));
            wait_until("both secrets deleted", || {
                stored(&store, &private_entry(&s.sid)).is_none()
                    && stored(&store, &pending_entry(&s.sid)).is_none()
            });
        } else {
            mock.accept_token(false);
            mock.kill();
            s.rec
                .wait_state("signed out", signed_out(SignedOutReason::SessionExpired));
            wait_until("the key deleted", || {
                stored(&store, &private_entry(&s.sid)).is_none()
                    && !store.entries().contains_key(&token_entry(&s.sid))
            });
            assert_eq!(
                stored(&store, &pending_entry(&s.sid)).as_deref(),
                Some(words.as_str())
            );
        }
        assert_eq!(s.account.state().encryption, Encryption::Off);
        drop(s);
    }
}

/// A start that holds the key fetch while the account signs out, released
/// afterwards, leaves no key and no passphrase in the store.
#[test]
fn a_key_fetch_released_after_a_sign_out_stores_nothing() {
    let (mock, _rooms) = mock(false);
    let gate = Gate::new();
    mock.route("GET", "/api/v1/e2e.fetchMyKeys", my_keys(false).held(&gate));
    let store = Arc::new(HostStore::default());
    let s = signed_in_with(&mock, "e2e-held", &store, |sid| cache_key(&store, sid));
    mock.wait_request(|r| r.is("GET", "/api/v1/e2e.fetchMyKeys"));
    assert_eq!(logout(&s.account), Ok(()));
    wait_until("the key deleted", || {
        stored(&store, &private_entry(&s.sid)).is_none()
    });
    gate.open();
    // A fixed wait only bounds the window in which nothing may be stored
    // (the start would write the key and a passphrase, then upload).
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(stored(&store, &private_entry(&s.sid)), None);
    assert_eq!(stored(&store, &pending_entry(&s.sid)), None);
    assert!(
        mock.requests_to("POST", "/api/v1/e2e.setUserPublicAndPrivateKeys")
            .is_empty()
    );
}

/// No passphrase (typed, wrong or generated) and no key material in any
/// snapshot's `Debug`, any error's text or the log.
#[test]
fn no_passphrase_or_key_in_snapshots_errors_or_logs() {
    let logs = logs();
    let wrong = "wrong-passphrase-7731";
    let mut outputs = Vec::new();
    let mut secrets = vec![
        passphrase(),
        wrong.to_owned(),
        field("node_backup"),
        field("private_key"),
    ];
    // The private exponent alone, too.
    let jwk: Value = serde_json::from_str(&field("private_key")).unwrap();
    secrets.push(jwk["d"].as_str().unwrap().to_owned());
    {
        let (mock, _rooms) = mock(true);
        let store = Arc::new(HostStore::default());
        let s = signed_in(&mock, "e2e-secrets-unlock", &store);
        wait_encryption(
            &s.rec,
            "the passphrase prompt",
            Encryption::PassphraseNeeded { last_wrong: false },
        );
        let e = unlock(&s.account, wrong).unwrap_err();
        outputs.extend([format!("{e:?}"), e.to_string()]);
        assert_eq!(unlock(&s.account, &passphrase()), Ok(()));
        let e = unlock(&s.account, &passphrase()).unwrap_err();
        outputs.extend([format!("{e:?}"), e.to_string()]);
        let seen = s.rec.seen.lock().unwrap();
        outputs.extend(seen.states.iter().map(|x| format!("{x:?}")));
        outputs.extend(seen.notices.iter().map(|x| format!("{x:?}")));
    }
    {
        let (mock, _rooms) = mock(false);
        let store = Arc::new(HostStore::default());
        let s = signed_in(&mock, "e2e-secrets-fresh", &store);
        wait_encryption(&s.rec, "the new keys", Encryption::PassphraseToSave);
        let words = generated(&s.account).unwrap();
        let key = stored(&store, &private_entry(&s.sid)).unwrap();
        let jwk: Value = serde_json::from_str(&key).unwrap();
        secrets.extend([words, jwk["d"].as_str().unwrap().to_owned()]);
        assert_eq!(logout(&s.account), Ok(()));
        let e = generated(&s.account).unwrap_err();
        outputs.extend([format!("{e:?}"), e.to_string()]);
        let seen = s.rec.seen.lock().unwrap();
        outputs.extend(seen.states.iter().map(|x| format!("{x:?}")));
        outputs.extend(seen.notices.iter().map(|x| format!("{x:?}")));
    }
    let logged = logs.flushed_since_start();
    assert!(
        logged
            .iter()
            .any(|l| l.contains("end-to-end encryption started")),
        "the manager's start was not logged"
    );
    outputs.extend(logged);
    for out in &outputs {
        for secret in &secrets {
            assert!(!out.contains(secret.as_str()), "a secret in {out}");
        }
    }
}

fn retry(account: &Arc<Account>) -> Result<(), FfiError> {
    let a = account.clone();
    block_on_foreign(async move { a.encryption_retry().await })
}

fn failed(s: &AccountSnapshot) -> Option<(EncryptionFailure, bool)> {
    match s.encryption {
        Encryption::Failed { failure, retrying } => Some((failure, retrying)),
        _ => None,
    }
}

/// A server error is retried by itself (`retrying`); a store that cannot
/// be read is not. `encryption_retry` answers once its attempt ended, with
/// the state it reached published.
#[test]
fn failures_and_retry() {
    let (mock, _rooms) = mock(false);
    mock.route(
        "GET",
        "/api/v1/e2e.fetchMyKeys",
        Reply::json(500, json!({"success": false, "error": "broken"})),
    );
    let store = Arc::new(HostStore::default());
    let s = signed_in(&mock, "e2e-retry", &store);
    // The manager's failed state can be published a moment before the
    // start's end arms the retry: wait for the state that says it.
    s.rec.wait_state("a failure that is retried", |x| {
        failed(x) == Some((EncryptionFailure::Server, true))
    });
    assert_eq!(
        refused(unlock(&s.account, "x")),
        Refusal::EncryptionNotWaiting
    );

    // The store cannot be read: no automatic retry.
    store.unavailable.store(true, Ordering::SeqCst);
    mock.route("GET", "/api/v1/e2e.fetchMyKeys", my_keys(false));
    assert_eq!(retry(&s.account), Ok(()));
    assert_eq!(
        failed(&s.account.state()),
        Some((EncryptionFailure::Storage, false))
    );
    assert!(
        mock.requests_to("POST", "/api/v1/e2e.setUserPublicAndPrivateKeys")
            .is_empty()
    );

    store.unavailable.store(false, Ordering::SeqCst);
    assert_eq!(retry(&s.account), Ok(()));
    assert_eq!(s.account.state().encryption, Encryption::PassphraseToSave);
    assert_eq!(refused(retry(&s.account)), Refusal::EncryptionNotWaiting);
}

/// While the account waits for the device's secure storage, whether a
/// passphrase waits cannot be read: it counts as waiting. Signed out by
/// hand, nothing is kept: `false`.
#[test]
fn pending_passphrase_while_the_store_is_locked() {
    let (mock, _rooms) = mock(false);
    let store = Arc::new(HostStore::default());
    let dirs = {
        let s = signed_in(&mock, "e2e-pending-locked", &store);
        wait_encryption(&s.rec, "the new keys", Encryption::PassphraseToSave);
        let sid = s.sid.clone();
        wait_until("the stored token", || {
            store.entries().contains_key(&token_entry(&sid))
        });
        let dirs = s.dirs.clone();
        drop(s);
        dirs
    };
    store.unavailable.store(true, Ordering::SeqCst);
    let rk = start_with_store(&dirs, &store);
    let sid = rk.accounts()[0].server_id.clone();
    let account = rk.account(sid).unwrap();
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    rec.wait_state("waiting", |x| x.phase == AccountPhase::WaitingForSecrets);
    assert_eq!(account.state().encryption, Encryption::Off);
    assert_eq!(pending(&account), Ok(true));
    store.unavailable.store(false, Ordering::SeqCst);
    // Readable again (the account still waits until it looks again): the
    // stored passphrase is found.
    let r = rk.clone();
    block_on_foreign(async move { r.secrets_status().await }).unwrap();
    assert_eq!(pending(&account), Ok(true));
    wait_encryption(&rec, "the keys again", Encryption::PassphraseToSave);
    assert_eq!(logout(&account), Ok(()));
    assert_eq!(pending(&account), Ok(false));
}

// Reading: encrypted messages decrypted on this device (`docs/mobile.md`,
// "Reading encrypted rooms").

/// The interop room key (`room_kid`), which `node_wrapped` wraps for the
/// interop public key.
fn room_key() -> rocketchat::e2e::RoomKey {
    rocketchat::e2e::RoomKey::from_jwk_str(field("room_kid"), &field("room_key")).unwrap()
}

/// The envelope of `text` under `key`.
fn envelope(key: &rocketchat::e2e::RoomKey, text: &str) -> Value {
    key.encrypt_json(&json!({ "msg": text })).unwrap().to_json()
}

/// Bob's encrypted message `id` of `ENC` with `text` under the room key.
fn encrypted(id: &str, ts: i64, text: &str) -> Value {
    encrypted_with(&room_key(), id, ts, text)
}

fn encrypted_with(key: &rocketchat::e2e::RoomKey, id: &str, ts: i64, text: &str) -> Value {
    let mut m = support::rooms::message(ENC, id, ts, (support::rooms::BOB, "bob"), "");
    m["t"] = json!("e2e");
    m["e2e"] = json!("pending");
    m["content"] = envelope(key, text);
    m
}

/// `ENC` keyed: the room names the interop key's id, the subscription holds
/// the key wrapped for the interop public key when `wrapped`; `room_extra`
/// merged into the room (its `lastMessage`).
fn keyed(mock: &MockRc, wrapped: bool, room_extra: Value) {
    let mut sub = support::rooms::subscription(ENC);
    if wrapped {
        sub["E2EKey"] = json!(field("node_wrapped"));
    }
    let subs = support::rooms::subscriptions_with(sub);
    let rooms: Vec<Value> = support::rooms::rooms()
        .into_iter()
        .map(|mut r| {
            if r["_id"] == ENC {
                r["e2eKeyId"] = json!(field("room_kid"));
                for (k, v) in room_extra.as_object().unwrap() {
                    r[k] = v.clone();
                }
            }
            r
        })
        .collect();
    mock.route(
        "GET",
        "/api/v1/subscriptions.get",
        Reply::json(200, json!({"update": subs, "remove": [], "success": true})),
    );
    mock.route(
        "GET",
        "/api/v1/rooms.get",
        Reply::json(200, json!({"update": rooms, "remove": [], "success": true})),
    );
}

/// `ENC`'s history in the store: `messages` with their `ts`.
fn history(rooms: &RoomsMock, messages: Vec<Value>) {
    let h = messages
        .into_iter()
        .map(|m| {
            let ts = rocketchat::RcDate::parse_iso(m["ts"].as_str().unwrap())
                .unwrap()
                .timestamp_millis();
            (ts, m)
        })
        .collect();
    rooms.history.lock().unwrap().insert(ENC.to_owned(), h);
}

fn enc_row<'a>(t: &'a TimelineSnapshot, id: &str) -> Option<&'a MessageRow> {
    support::rooms::row(t, id)
}

/// Row `id` shows `text` as a decrypted message.
fn shows_decrypted(t: &TimelineSnapshot, id: &str, text: &str) -> bool {
    enc_row(t, id).is_some_and(|r| {
        r.encrypted == Some(EncryptedMark::Decrypted)
            && matches!(r.body, MessageBody::Rich { .. })
            && format!("{:?}", r.body).contains(text)
    })
}

fn encrypted_reason(t: &TimelineSnapshot, id: &str) -> Option<EncryptedReason> {
    match enc_row(t, id)?.body {
        MessageBody::Encrypted { reason } => Some(reason),
        _ => None,
    }
}

/// The texts of `t` (a snapshot's `Debug` shows only their lengths).
fn texts(t: &rustket_ffi::LocalizedText) -> String {
    let mut out = t.key.clone();
    for a in &t.args {
        match &a.value {
            rustket_ffi::TextValue::Text { value } => out.push_str(value),
            rustket_ffi::TextValue::Localized { value } => out.push_str(&texts(value)),
            rustket_ffi::TextValue::Count { .. } => {}
        }
        out.push(' ');
    }
    out
}

/// The preview of `rid` in `list` as text (its key and texts).
fn room_preview(list: &rustket_ffi::RoomListSnapshot, rid: &str) -> Option<String> {
    list.sections
        .iter()
        .flat_map(|s| &s.rooms)
        .find(|r| r.rid == rid)
        .map(|r| r.preview.as_ref().map_or(String::new(), |p| texts(&p.text)))
}

/// Every preview text of every list in `lists`.
fn all_previews(lists: &[rustket_ffi::RoomListSnapshot]) -> String {
    lists
        .iter()
        .flat_map(|l| &l.sections)
        .flat_map(|s| &s.rooms)
        .filter_map(|r| r.preview.as_ref())
        .map(|p| texts(&p.text))
        .collect()
}

/// Every row preview text of every thread list in `lists`.
fn all_thread_previews(lists: &[rustket_ffi::ThreadListSnapshot]) -> String {
    lists
        .iter()
        .flat_map(|l| &l.rows)
        .map(|r| texts(&r.preview.text))
        .collect()
}

/// Locked before the passphrase: the rows say so, the header shows the
/// prompt and the composer why it cannot send. A wrong passphrase changes
/// nothing; the right one turns the rows and the room list's preview into
/// text marked decrypted (the call answered after the state that shows the
/// keys). The plaintext never reaches the log. Seen red: with the batch's
/// decryption step removed the rows stay `Locked` (the wait times out).
#[test]
fn encrypted_rows_turn_into_text_after_the_passphrase() {
    use rustket_ffi::{
        EncryptedBody, EncryptionBlock, RoomEncryption, RoomKeyState, SendAvailability,
        SendEncryption,
    };
    use support::rooms::{RoomRec, T0, open};

    let logs = logs();
    let (mock, rooms) = mock(true);
    let last = encrypted("e-2", T0 + 2_000, "the second secret");
    keyed(&mock, true, json!({ "lastMessage": last.clone() }));
    history(
        &rooms,
        vec![encrypted("e-1", T0 + 1_000, "the first secret"), last],
    );
    let store = Arc::new(HostStore::default());
    let s = signed_in(&mock, "e2e-read-unlock", &store);
    wait_encryption(
        &s.rec,
        "the passphrase prompt",
        Encryption::PassphraseNeeded { last_wrong: false },
    );
    let obs = RoomRec::new();
    let room = open(&s.account, ENC, &obs).unwrap();
    let locked = obs.wait_timeline("locked rows", |t| {
        encrypted_reason(t, "e-1") == Some(EncryptedReason::Locked)
            && encrypted_reason(t, "e-2") == Some(EncryptedReason::Locked)
    });
    assert_eq!(
        locked.header.encryption,
        RoomEncryption {
            encrypted: true,
            key: RoomKeyState::Locked,
            body: Some(EncryptedBody::EnterPassphrase),
            sending: SendEncryption::Off,
            can_toggle: false,
            can_reset_key: false,
            files_encrypted: false,
            marked: true,
            search: Some(rustket_ffi::SearchBlock::Encrypted),
        }
    );
    assert_eq!(
        locked.header.send,
        SendAvailability::EncryptionRequired {
            block: EncryptionBlock::Locked
        }
    );
    assert!(enc_row(&locked, "e-1").unwrap().encrypted.is_none());
    let list = s.account.room_list();
    assert!(
        !room_preview(&list, ENC).unwrap().contains("secret"),
        "{list:?}"
    );

    assert_eq!(
        refused(unlock(&s.account, "not the passphrase")),
        Refusal::EncryptionPassphraseWrong
    );
    let t = room.snapshot();
    assert_eq!(encrypted_reason(&t, "e-1"), Some(EncryptedReason::Locked));

    assert_eq!(unlock(&s.account, &passphrase()), Ok(()));
    assert_eq!(s.account.state().encryption, Encryption::Ready);
    let open_rows = obs.wait_timeline("decrypted rows", |t| {
        shows_decrypted(t, "e-1", "the first secret")
            && shows_decrypted(t, "e-2", "the second secret")
    });
    assert_eq!(
        open_rows.header.encryption,
        RoomEncryption {
            encrypted: true,
            key: RoomKeyState::Ready,
            body: None,
            sending: SendEncryption::Encrypted,
            can_toggle: false,
            can_reset_key: false,
            files_encrypted: true,
            marked: true,
            search: Some(rustket_ffi::SearchBlock::Encrypted),
        }
    );
    assert_eq!(open_rows.header.send, SendAvailability::Allowed);
    s.rec.wait_list("the decrypted preview", |l| {
        room_preview(l, ENC).is_some_and(|p| p.contains("the second secret"))
    });

    // The log, flushed up to a marker line.
    tracing::info!("encryption-read-marker");
    let deadline = std::time::Instant::now() + support::mock_rc::WAIT;
    let logged = loop {
        let lines = logs.flushed_since_start();
        if lines.iter().any(|l| l.contains("encryption-read-marker")) {
            break lines;
        }
        assert!(std::time::Instant::now() < deadline, "the marker line");
        std::thread::sleep(Duration::from_millis(10));
    };
    // The two texts, not the bare word: on Windows the keyring's own debug line of a store
    // write says "set secret for entry".
    for l in &logged {
        assert!(
            !l.contains("first secret") && !l.contains("second secret"),
            "plaintext in the log: {l}"
        );
    }
    room.detach();
}

/// A room whose key arrives after the rows: `Waiting` (the account holds
/// its keys), then text once the subscription brings the key. Seen red:
/// with the room's key event not queueing the room again the rows stay
/// `Waiting`.
#[test]
fn a_room_key_arriving_later_turns_waiting_rows_into_text() {
    use rustket_ffi::RoomKeyState;
    use support::rooms::{RoomRec, T0, open};

    let (mock, rooms) = mock(true);
    keyed(&mock, false, json!({}));
    history(&rooms, vec![encrypted("w-1", T0 + 1_000, "late secret")]);
    let store = Arc::new(HostStore::default());
    let s = signed_in_with(&mock, "e2e-read-late", &store, |sid| cache_key(&store, sid));
    wait_encryption(&s.rec, "the keys", Encryption::Ready);
    let obs = RoomRec::new();
    let room = open(&s.account, ENC, &obs).unwrap();
    let waiting = obs.wait_timeline("a waiting row", |t| {
        encrypted_reason(t, "w-1") == Some(EncryptedReason::Waiting)
    });
    assert_ne!(waiting.header.encryption.key, RoomKeyState::Ready);

    let mut sub = support::rooms::sub_event(ENC);
    sub["E2EKey"] = json!(field("node_wrapped"));
    mock.stream(
        "stream-notify-user",
        &format!("{UID}/subscriptions-changed"),
        json!(["updated", sub]),
    );
    let t = obs.wait_timeline("the row decrypted", |t| {
        shows_decrypted(t, "w-1", "late secret")
    });
    assert_eq!(t.header.encryption.key, RoomKeyState::Ready);
    room.detach();
}

/// A new user's passphrase waits to be saved: a room whose key has not
/// arrived says that another member has to share it, as its composer does.
/// The passphrase has its say once the key is there.
#[test]
fn a_room_without_its_key_waits_for_a_member_not_for_the_passphrase() {
    use rustket_ffi::{EncryptedBody, EncryptionBlock, RoomKeyState, SendAvailability};
    use support::rooms::{RoomRec, open};

    let (mock, _rooms) = mock(false);
    keyed(&mock, false, json!({}));
    let store = Arc::new(HostStore::default());
    let s = signed_in(&mock, "e2e-two-waits", &store);
    wait_encryption(&s.rec, "the new keys", Encryption::PassphraseToSave);
    let obs = RoomRec::new();
    let room = open(&s.account, ENC, &obs).unwrap();
    let t = obs.wait_timeline("the room waits for its key", |t| {
        t.header.encryption.key == RoomKeyState::WaitingKeys
    });
    assert_eq!(t.header.encryption.body, Some(EncryptedBody::WaitingKeys));
    assert_eq!(
        t.header.send,
        SendAvailability::EncryptionRequired {
            block: EncryptionBlock::WaitingKeys
        }
    );

    // A member shares the key, wrapped for the key pair made here.
    let uploads = mock.requests_to("POST", "/api/v1/e2e.setUserPublicAndPrivateKeys");
    let public = uploads[0].json()["public_key"].as_str().unwrap().to_owned();
    let mut sub = support::rooms::sub_event(ENC);
    let member = rocketchat::e2e::UserPublicKey::from_jwk_str(&public).unwrap();
    sub["E2EKey"] = json!(room_key().wrap_for(&member).unwrap());
    mock.stream(
        "stream-notify-user",
        &format!("{UID}/subscriptions-changed"),
        json!(["updated", sub]),
    );
    let t = obs.wait_timeline("the room's key", |t| {
        t.header.encryption.key == RoomKeyState::Ready
    });
    assert_eq!(
        t.header.encryption.body,
        Some(EncryptedBody::SavePassphrase)
    );
    room.detach();
}

/// A new user's passphrase waits to be saved and the key made for a room could
/// not be stored: the body says what the composer says, not to save the
/// passphrase.
#[test]
fn a_room_whose_key_failed_waits_as_its_composer_says() {
    use rustket_ffi::{EncryptedBody, EncryptionBlock, RoomKeyState, SendAvailability};
    use support::rooms::{RoomRec, open};

    let (mock, _rooms) = mock(false);
    mock.route("POST", "/api/v1/e2e.setRoomKeyID", ok());
    mock.route(
        "POST",
        "/api/v1/e2e.updateGroupKey",
        Reply::json(500, json!({"success": false})),
    );
    let store = Arc::new(HostStore::default());
    let s = signed_in(&mock, "e2e-key-failed", &store);
    wait_encryption(&s.rec, "the new keys", Encryption::PassphraseToSave);
    let obs = RoomRec::new();
    let room = open(&s.account, ENC, &obs).unwrap();
    let t = obs.wait_timeline("the room's key failed", |t| {
        t.header.encryption.key == RoomKeyState::Failed
    });
    assert_eq!(t.header.encryption.body, Some(EncryptedBody::WaitingKeys));
    assert_eq!(
        t.header.send,
        SendAvailability::EncryptionRequired {
            block: EncryptionBlock::WaitingKeys
        }
    );
    room.detach();
}

/// Messages outside the room's timeline are decrypted before their rows:
/// a thread list's parent, the thread's replies, the pinned and starred
/// pages, and a quote of a message found nowhere (fetched once). Seen red:
/// with the list page not processed the pinned hit has no text; with the
/// quote fetch removed the quote keeps no text.
#[test]
fn thread_lists_pages_and_quotes_decrypt() {
    use rustket_ffi::{MessageListKind, ThreadFilter};
    use support::details::{DetailsRoutes, message_list, page};
    use support::rooms::{ListRec, RoomRec, T0, ThreadRoutes, open, open_thread, thread_list};

    let (mock, rooms) = mock(true);
    keyed(&mock, true, json!({}));
    let threads = ThreadRoutes::install(&mock, &rooms);
    let details = DetailsRoutes::install(&mock);
    let mut parent = encrypted("p-1", T0 + 1_000, "parent secret");
    parent["tcount"] = json!(1);
    parent["tlm"] = json!(support::rooms::iso(T0 + 2_000));
    parent["replies"] = json!([UID]);
    let mut reply = encrypted("p-2", T0 + 2_000, "reply secret");
    reply["tmid"] = json!("p-1");
    let quoting = encrypted(
        "q-1",
        T0 + 3_000,
        &format!("[ ]({}/group/enc?msg=hidden-1) about that", mock.url()),
    );
    history(&rooms, vec![parent, reply, quoting]);
    // The quoted message is in no page of the room.
    rooms.history.lock().unwrap().insert(
        "r-elsewhere".to_owned(),
        vec![(T0, encrypted("hidden-1", T0, "hidden secret"))],
    );
    let store = Arc::new(HostStore::default());
    let s = signed_in_with(&mock, "e2e-read-lists", &store, |sid| {
        cache_key(&store, sid)
    });
    wait_encryption(&s.rec, "the keys", Encryption::Ready);
    let obs = RoomRec::new();
    let room = open(&s.account, ENC, &obs).unwrap();
    obs.wait_timeline("the quote decrypted", |t| {
        shows_decrypted(t, "q-1", "about that")
            && enc_row(t, "q-1")
                .is_some_and(|r| format!("{:?}", r.attachments).contains("hidden secret"))
    });
    assert_eq!(
        mock.requests_to("GET", "/api/v1/chat.getMessage")
            .iter()
            .filter(|r| r.query_param("msgId").as_deref() == Some("hidden-1"))
            .count(),
        1
    );
    drop(threads);

    let lobs = ListRec::new();
    let list = thread_list(&room, ThreadFilter::All, "", &lobs).unwrap();
    lobs.wait_list("the parent decrypted", |l| {
        l.rows
            .iter()
            .any(|r| r.id == "p-1" && texts(&r.preview.text).contains("parent secret"))
    });
    drop(list);

    let tobs = RoomRec::new();
    let thread = open_thread(&s.account, ENC, "p-1", &tobs).unwrap();
    tobs.wait_timeline("the reply decrypted", |t| {
        shows_decrypted(t, "p-2", "reply secret")
    });
    thread.detach();

    let mut pinned = encrypted("pin-1", T0 + 4_000, "pinned secret");
    pinned["pinned"] = json!(true);
    details.pinned.push(page("messages", vec![pinned.clone()]));
    let hits = message_list(&room, MessageListKind::Pinned, 0)
        .unwrap()
        .hits;
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].text, "pinned secret");
    details.starred.push(page("messages", vec![pinned]));
    let hits = message_list(&room, MessageListKind::Starred, 0)
        .unwrap()
        .hits;
    assert_eq!(hits[0].text, "pinned secret");
    room.detach();
}

/// A decrypted text is bounded as a plain one (cut, flagged); an envelope
/// the gate refused is `TooLarge`, never text. Seen red: with `reason`
/// not consulting the gate's flag the second row says `Unsupported`.
#[test]
fn oversized_encrypted_messages_are_bounded() {
    use support::rooms::{RoomRec, T0, open};

    let (mock, rooms) = mock(true);
    keyed(&mock, true, json!({}));
    let long = "y".repeat(400_000);
    let mut huge =
        support::rooms::message(ENC, "big-2", T0 + 2_000, (support::rooms::BOB, "bob"), "");
    huge["t"] = json!("e2e");
    huge["content"] = json!({
        "algorithm": "rc.v2.aes-sha2", "kid": field("room_kid"), "iv": "aXY=",
        "ciphertext": "x".repeat((1 << 20) + 8192),
    });
    history(&rooms, vec![encrypted("big-1", T0 + 1_000, &long), huge]);
    let store = Arc::new(HostStore::default());
    let s = signed_in_with(&mock, "e2e-read-big", &store, |sid| cache_key(&store, sid));
    wait_encryption(&s.rec, "the keys", Encryption::Ready);
    let obs = RoomRec::new();
    let room = open(&s.account, ENC, &obs).unwrap();
    let t = obs.wait_timeline("the long row decrypted", |t| {
        enc_row(t, "big-1").is_some_and(|r| r.encrypted == Some(EncryptedMark::Decrypted))
    });
    match &enc_row(&t, "big-1").unwrap().body {
        MessageBody::Rich { text_cut, .. } => assert!(*text_cut),
        other => panic!("not text: {:?}", std::mem::discriminant(other)),
    }
    assert!(format!("{:?}", enc_row(&t, "big-1").unwrap().body).len() < long.len());
    assert_eq!(
        encrypted_reason(&t, "big-2"),
        Some(EncryptedReason::TooLarge)
    );
    room.detach();
}

/// Every file of the account's offline cache directory, read whole.
fn saved_bytes(dirs: &HostDirs, sid: &str) -> Vec<u8> {
    let dir = rustket_core::cache::server_dir(
        &std::path::Path::new(&dirs.data_dir).join("offline"),
        &ServerId(sid.to_owned()),
    );
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if let Ok(b) = std::fs::read(e.path()) {
            out.extend(b);
        }
    }
    out
}

fn contains(hay: &[u8], needle: &str) -> bool {
    hay.windows(needle.len()).any(|w| w == needle.as_bytes())
}

/// A saved room opens with its rows `Locked` (no keys before the server
/// answers) and they turn into text once the keys load; the saved file
/// holds the envelope, never the plaintext. Seen red: with the decryption
/// step removed the rows stay `Locked`.
#[test]
fn a_saved_room_shows_locked_rows_until_the_keys_load() {
    use support::rooms::{RoomRec, T0, open};

    let (mock, rooms) = mock(true);
    keyed(&mock, true, json!({}));
    history(&rooms, vec![encrypted("s-1", T0 + 1_000, "saved secret")]);
    let store = Arc::new(HostStore::default());
    let s = signed_in_with(&mock, "e2e-read-saved", &store, |sid| {
        cache_key(&store, sid)
    });
    wait_encryption(&s.rec, "the keys", Encryption::Ready);
    let obs = RoomRec::new();
    let room = open(&s.account, ENC, &obs).unwrap();
    obs.wait_timeline("decrypted", |t| shows_decrypted(t, "s-1", "saved secret"));
    let (dirs, sid) = (s.dirs.clone(), s.sid.clone());
    wait_until("the row saved", || {
        contains(&saved_bytes(&dirs, &sid), "s-1")
    });
    drop((room, obs, s));
    let bytes = saved_bytes(&dirs, &sid);
    assert!(contains(&bytes, "s-1"));
    assert!(
        !contains(&bytes, "saved secret"),
        "plaintext in the saved data"
    );

    mock.refuse(true);
    let rk = start_with_store(&dirs, &store);
    let account = rk.account(sid.clone()).unwrap();
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    rec.wait_state("saved data", |x| {
        x.phase == AccountPhase::SignedIn && x.saved_data.is_some()
    });
    let obs = RoomRec::new();
    let room = open(&account, ENC, &obs).unwrap();
    let saved = obs.wait_timeline("the saved row", |t| {
        t.saved_rows && enc_row(t, "s-1").is_some()
    });
    assert_eq!(
        encrypted_reason(&saved, "s-1"),
        Some(EncryptedReason::Locked)
    );
    mock.refuse(false);
    account.reconnect();
    obs.wait_timeline("decrypted again", |t| {
        shows_decrypted(t, "s-1", "saved secret")
    });
    room.detach();
    drop(rk);
}

/// Marker fields a server message carries (any member can send them) are
/// never the decrypted mark: not in the timeline, a thread, the room list,
/// a list page or a quote. Seen red at the list page, with the page not
/// processed and `encryption::readable` trusting a marker by its suffix;
/// elsewhere the account's pass marks every server copy again before its
/// row, and no facade change alone made those parts red.
#[test]
fn server_markers_never_show_as_decrypted() {
    use rustket_ffi::{MessageListKind, ThreadFilter};
    use support::details::{DetailsRoutes, message_list, page};
    use support::rooms::{ListRec, RoomRec, T0, ThreadRoutes, open, open_thread, thread_list};

    const FORGED: &str = "FORGED-TEXT";
    let stranger = rocketchat::e2e::RoomKey::generate().with_kid(field("room_kid"));
    let markers = [
        "rustket:ok".to_owned(),
        "rustket:ok+plain".to_owned(),
        "rustket:0123456789abcdef:ok".to_owned(),
        "rustket:0123456789abcdef.1:ok".to_owned(),
    ];
    let forge = |id: &str, ts: i64, marker: &str, stub: bool| {
        let mut m = encrypted_with(&stranger, id, ts, "x");
        m["e2e"] = json!(marker);
        m["msg"] = json!(format!("{FORGED} {id}"));
        if stub {
            m.as_object_mut().unwrap().remove("content");
        }
        m
    };
    let (mock, rooms) = mock(true);
    let mut last = forge("f-last", T0 + 9_000, &markers[0], false);
    last["tmid"] = Value::Null;
    keyed(&mock, true, json!({ "lastMessage": last.clone() }));
    let threads = ThreadRoutes::install(&mock, &rooms);
    let details = DetailsRoutes::install(&mock);
    let mut msgs: Vec<Value> = Vec::new();
    for (i, marker) in markers.iter().enumerate() {
        msgs.push(forge(
            &format!("f-{i}"),
            T0 + 1_000 + i as i64,
            marker,
            false,
        ));
        msgs.push(forge(
            &format!("f-stub-{i}"),
            T0 + 2_000 + i as i64,
            marker,
            true,
        ));
    }
    let mut parent = forge("f-parent", T0 + 3_000, &markers[0], false);
    parent["tcount"] = json!(1);
    parent["tlm"] = json!(support::rooms::iso(T0 + 3_500));
    let mut reply = forge("f-reply", T0 + 3_500, &markers[1], false);
    reply["tmid"] = json!("f-parent");
    msgs.extend([
        parent,
        reply,
        encrypted(
            "f-quoting",
            T0 + 4_000,
            &format!("[ ]({}/group/enc?msg=f-hidden) real", mock.url()),
        ),
        last,
    ]);
    history(&rooms, msgs);
    rooms.history.lock().unwrap().insert(
        "r-elsewhere".to_owned(),
        vec![(T0, forge("f-hidden", T0, &markers[0], false))],
    );
    let store = Arc::new(HostStore::default());
    let s = signed_in_with(&mock, "e2e-read-forged", &store, |sid| {
        cache_key(&store, sid)
    });
    wait_encryption(&s.rec, "the keys", Encryption::Ready);
    let obs = RoomRec::new();
    let room = open(&s.account, ENC, &obs).unwrap();
    // The real message beside them decrypts, and its quote is asked for.
    obs.wait_timeline("the real message", |t| {
        shows_decrypted(t, "f-quoting", "real")
    });
    mock.wait_request(|r| {
        r.is("GET", "/api/v1/chat.getMessage")
            && r.query_param("msgId").as_deref() == Some("f-hidden")
    });
    // A fixed wait only bounds the window in which the fetched quote is
    // processed and published: no snapshot may show the forged text.
    std::thread::sleep(Duration::from_millis(500));
    let t = room.snapshot();
    for r in &t.rows {
        if r.id.starts_with("f-") && r.id != "f-quoting" {
            assert!(
                matches!(r.body, MessageBody::Encrypted { .. }),
                "{} shown as text",
                r.id
            );
            assert_eq!(r.encrypted, None, "{}", r.id);
        }
    }
    let seen = format!("{:?}", obs.seen.lock().unwrap().timelines);
    assert!(!seen.contains(FORGED), "forged text in the timeline");
    s.rec
        .wait_list("the list", |l| room_preview(l, ENC).is_some());
    let seen = all_previews(&s.rec.seen.lock().unwrap().lists);
    assert!(seen.contains("preview.encrypted"), "{seen}");
    assert!(!seen.contains(FORGED), "forged text in the room list");

    let lobs = ListRec::new();
    let tl = thread_list(&room, ThreadFilter::All, "", &lobs).unwrap();
    lobs.wait_list("the parent listed", |l| {
        l.rows.iter().any(|r| r.id == "f-parent")
    });
    let seen = all_thread_previews(&lobs.seen.lock().unwrap().lists);
    assert!(seen.contains("preview.encrypted"), "{seen}");
    assert!(!seen.contains(FORGED), "forged text in the thread list");
    drop(tl);
    let tobs = RoomRec::new();
    let thread = open_thread(&s.account, ENC, "f-parent", &tobs).unwrap();
    tobs.wait_timeline("the reply", |t| enc_row(t, "f-reply").is_some());
    let seen = format!("{:?}", tobs.seen.lock().unwrap().timelines);
    assert!(!seen.contains(FORGED), "forged text in the thread");
    thread.detach();
    drop(threads);

    details.pinned.push(page(
        "messages",
        vec![forge("f-pin", T0 + 5_000, &markers[0], false)],
    ));
    let p = message_list(&room, MessageListKind::Pinned, 0).unwrap();
    assert_eq!(p.hits.len(), 1);
    assert!(p.hits[0].text.is_empty(), "{:?}", p.hits[0].text);
    assert!(!format!("{p:?}").contains(FORGED));
    room.detach();
}

/// The `Shown` tag of instances made before now (`stored_by` writes
/// `rustket:<nonce>.<tag>:<kind>`): read from a probe's marker.
fn probe_tag() -> (String, u64) {
    use rustket_core::e2e::shown::Shown;
    let ws = rustket_core::Workspace::new();
    let server = rocketchat::ServerUrl::parse("https://probe.example.com").unwrap();
    let mut m: rocketchat::models::Message = serde_json::from_value(json!({
        "_id": "probe", "rid": "r", "t": "e2e", "msg": "",
        "content": envelope(&room_key(), "probe"),
    }))
    .unwrap();
    Shown::new().process_list(
        &ws,
        &server,
        std::slice::from_mut(&mut m),
        Default::default(),
    );
    let marker = m.e2e.expect("a marker");
    let rest = marker.strip_prefix("rustket:").unwrap();
    let (nonce_tag, _) = rest.split_once(':').unwrap();
    let (nonce, tag) = nonce_tag.split_once('.').unwrap();
    (nonce.to_owned(), tag.parse().unwrap())
}

/// Two accounts in one process: a copy that carries the decrypted marker of
/// another account's instance is not decrypted for this one. Seen red with
/// one `Shown` shared by every account of the process (B's copy of A's
/// message is then shown with B's server text).
#[test]
fn two_accounts_never_verify_each_others_messages() {
    use support::rooms::{RoomRec, T0, open};

    // Account A decrypts its room.
    let (mock_a, rooms_a) = mock(true);
    keyed(&mock_a, true, json!({}));
    let a_message = encrypted("x-1", T0 + 1_000, "secret of a");
    history(&rooms_a, vec![a_message.clone()]);
    let store_a = Arc::new(HostStore::default());
    let a = signed_in_with(&mock_a, "e2e-read-two-a", &store_a, |sid| {
        cache_key(&store_a, sid)
    });
    let (nonce, upto) = probe_tag();
    wait_encryption(&a.rec, "a's keys", Encryption::Ready);
    let obs_a = RoomRec::new();
    let room_a = open(&a.account, ENC, &obs_a).unwrap();
    obs_a.wait_timeline("a's row", |t| shows_decrypted(t, "x-1", "secret of a"));

    // Account B's server sends the same version of the same message with
    // the decrypted marker of every instance made before B's (A's among
    // them): in its timeline (distinct ids) and in pinned pages (copies of
    // A's message itself, newest instance first, a page per 25).
    let (mock_b, rooms_b) = mock(true);
    keyed(&mock_b, true, json!({}));
    let details_b = support::details::DetailsRoutes::install(&mock_b);
    let forged = |id: &str, tag: u64| {
        let mut m = a_message.clone();
        m["_id"] = json!(id);
        m["e2e"] = json!(format!("rustket:{nonce}.{tag}:ok"));
        m["msg"] = json!("FORGED-COPY");
        m
    };
    let tags: Vec<u64> = (1..upto).rev().collect();
    history(
        &rooms_b,
        tags.iter().map(|t| forged(&format!("x-{t}"), *t)).collect(),
    );
    let store_b = Arc::new(HostStore::default());
    let b = signed_in(&mock_b, "e2e-read-two-b", &store_b);
    wait_encryption(
        &b.rec,
        "b's prompt",
        Encryption::PassphraseNeeded { last_wrong: false },
    );
    let obs_b = RoomRec::new();
    let room_b = open(&b.account, ENC, &obs_b).unwrap();
    // The newest copy: when other tests of this process have made many instances the first
    // page ends before the oldest tags (the pinned pages below carry every tag).
    assert!(upto > 1);
    let newest = format!("x-{}", upto - 1);
    let t = obs_b.wait_timeline("b's rows", |t| enc_row(t, &newest).is_some());
    for r in &t.rows {
        assert!(matches!(r.body, MessageBody::Encrypted { .. }), "{}", r.id);
        assert_eq!(r.encrypted, None);
    }
    assert!(!format!("{t:?}").contains("FORGED-COPY"));
    for chunk in tags.chunks(25) {
        let page_items = chunk.iter().map(|t| forged("x-1", *t)).collect();
        details_b
            .pinned
            .push(support::details::page("messages", page_items));
        let p = support::details::message_list(&room_b, rustket_ffi::MessageListKind::Pinned, 0)
            .unwrap();
        for h in &p.hits {
            assert!(h.text.is_empty(), "a copy shown decrypted for b");
        }
    }
    // A still shows its own.
    assert!(shows_decrypted(&room_a.snapshot(), "x-1", "secret of a"));
    room_a.detach();
    room_b.detach();
}

// The fix round: what a sign-out keeps, the calls against the snapshot,
// the quote fetches' work and limits.

/// The users whose passphrase the config file of `sid` keeps (the config
/// is saved on a thread of its own: wait for it).
fn kept(dirs: &HostDirs, sid: &str) -> Vec<String> {
    rustket_core::AppConfig::load(std::path::Path::new(&dirs.config_dir))
        .unwrap()
        .server(&ServerId(sid.to_owned()))
        .map(|e| e.e2e_kept_passphrases.clone())
        .unwrap_or_default()
}

/// The store's entries of server `sid`.
fn entries_of(store: &HostStore, sid: &str) -> Vec<String> {
    store
        .entries()
        .into_keys()
        .map(|(_, k)| k)
        .filter(|k| k.contains(sid))
        .collect()
}

fn remove_server(rk: &Arc<Rustket>, sid: &str) {
    let (rk, sid) = (rk.clone(), sid.to_owned());
    block_on_foreign(async move { rk.remove_server(sid).await }).unwrap();
}

/// `fetchMyKeys` answers the key pair the account uploaded.
fn serve_uploaded_keys(mock: &MockRc) {
    let up = mock.requests_to("POST", "/api/v1/e2e.setUserPublicAndPrivateKeys")[0].json();
    mock.route(
        "GET",
        "/api/v1/e2e.fetchMyKeys",
        Reply::json(
            200,
            json!({
                "public_key": up["public_key"],
                "private_key": up["private_key"],
                "success": true,
            }),
        ),
    );
}

/// The server ends the session (the token is refused from now on).
fn server_ends(mock: &MockRc, rec: &Recorder) {
    let states = rec.seen.lock().unwrap().states.len();
    mock.accept_token(false);
    mock.kill();
    rec.wait("signed out", |s| {
        s.states[states..]
            .iter()
            .find(|x| signed_out(SignedOutReason::SessionExpired)(x))
            .cloned()
    });
}

/// A sign-out the server ended keeps the generated passphrase (the person
/// may still save it) and remembers whose it is: signed out, the pending
/// call sees it (also when it cannot be read); the same user's next sign-in
/// unlocks the backup with it and takes it off the list; a second such
/// sign-out lists it once; the removal of the server deletes it with
/// everything else. Seen red: without the list the removal left the
/// passphrase in the store and the call answered `NotSignedIn`.
#[test]
fn a_kept_passphrase_is_seen_and_goes_with_the_server() {
    let (mock, _rooms) = mock(false);
    let store = Arc::new(HostStore::default());
    let s = signed_in(&mock, "e2e-kept", &store);
    wait_encryption(&s.rec, "the new keys", Encryption::PassphraseToSave);
    let words = generated(&s.account).unwrap();
    serve_uploaded_keys(&mock);

    server_ends(&mock, &s.rec);
    wait_until("the key deleted", || {
        stored(&store, &private_entry(&s.sid)).is_none()
    });
    assert_eq!(
        stored(&store, &pending_entry(&s.sid)).as_deref(),
        Some(words.as_str())
    );
    wait_until("the user listed", || kept(&s.dirs, &s.sid) == [UID]);
    assert_eq!(pending(&s.account), Ok(true));
    store.fail_e2e_get.store(true, Ordering::SeqCst);
    assert_eq!(
        pending(&s.account),
        Ok(true),
        "unreadable counts as waiting"
    );
    store.fail_e2e_get.store(false, Ordering::SeqCst);

    // The same user again: the kept passphrase opens the backup.
    mock.accept_token(true);
    sign_in(&s.account, &s.rec);
    wait_encryption(&s.rec, "the kept passphrase", Encryption::PassphraseToSave);
    assert_eq!(generated(&s.account).unwrap(), words);
    wait_until("the list emptied", || kept(&s.dirs, &s.sid).is_empty());
    assert_eq!(
        mock.requests_to("POST", "/api/v1/e2e.setUserPublicAndPrivateKeys")
            .len(),
        1,
        "no second key pair"
    );

    server_ends(&mock, &s.rec);
    wait_until("the key deleted again", || {
        stored(&store, &private_entry(&s.sid)).is_none()
    });
    // Listed once (twice never equals this).
    wait_until("the user listed once", || kept(&s.dirs, &s.sid) == [UID]);

    remove_server(&s.rk, &s.sid);
    wait_until("nothing of the server in the store", || {
        entries_of(&store, &s.sid).is_empty()
    });
}

/// A sign-in as another user over a saved account: the old user's token
/// and private key are deleted, its passphrase waiting to be saved is kept
/// and listed (deleted with the server). Seen red: the old private key
/// stayed in the store. The pending call answers for what a removal would
/// delete: the saved user's passphrase while signed out without a token,
/// the kept one while the new user (with nothing pending) is signed in
/// (both answered `false` before it covered the removal's set).
#[test]
fn a_sign_in_as_another_user_drops_the_old_key() {
    let (mock, _rooms) = mock(false);
    let store = Arc::new(HostStore::default());
    let (dirs, sid, words) = {
        let s = signed_in(&mock, "e2e-other-user", &store);
        wait_encryption(&s.rec, "the new keys", Encryption::PassphraseToSave);
        let words = generated(&s.account).unwrap();
        let sid = s.sid.clone();
        wait_until("the stored token", || {
            store.entries().contains_key(&token_entry(&sid))
        });
        (s.dirs.clone(), sid, words)
    };
    // The saved user's token is gone: the account starts signed out with
    // that user still saved; another user signs in.
    store.map.lock().unwrap().remove(&token_entry(&sid));
    mock.set_user("u-other");
    let rk = start_with_store(&dirs, &store);
    let account = rk.account(sid.clone()).unwrap();
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    rec.wait_state("signed out", |x| {
        matches!(x.phase, AccountPhase::SignedOut { .. })
    });
    assert_eq!(pending(&account), Ok(true), "the saved user's passphrase");
    let a = account.clone();
    block_on_foreign(async move { a.reload_login_options().await }).unwrap();
    sign_in(&account, &rec);
    wait_until("the old key deleted", || {
        stored(&store, &private_entry(&sid)).is_none()
    });
    assert_eq!(
        stored(&store, &pending_entry(&sid)).as_deref(),
        Some(words.as_str())
    );
    wait_until("the old user listed", || kept(&dirs, &sid) == [UID]);
    // The new user's own passphrase saved: only the kept one waits.
    wait_encryption(&rec, "the new user's keys", Encryption::PassphraseToSave);
    assert_eq!(saved(&account), Ok(()));
    wait_encryption(&rec, "saved", Encryption::Ready);
    assert_eq!(pending(&account), Ok(true), "the kept passphrase");

    remove_server(&rk, &sid);
    wait_until("nothing of the server in the store", || {
        entries_of(&store, &sid).is_empty()
    });
}

/// With `E2E_Enable` off and the keys held the account is `ReadOnly`, and
/// the calls agree with it: no unlock, no passphrase shown or confirmed
/// (the desktop's banner says "disabled", not "save"). On again, the
/// passphrase waits to be saved as before. Seen red: the passphrase call
/// answered while the snapshot said `ReadOnly`.
#[test]
fn settings_off_with_keys_held_is_read_only() {
    let setting = |mock: &MockRc, on: bool| {
        mock.stream(
            "stream-notify-all",
            "public-settings-changed",
            json!(["updated", {"_id": "E2E_Enable", "value": on}]),
        );
    };
    {
        let (mock, _rooms) = mock(true);
        mock.set_setting("E2E_Enable", json!(false));
        let store = Arc::new(HostStore::default());
        let s = signed_in_with(&mock, "e2e-read-only", &store, |sid| cache_key(&store, sid));
        wait_encryption(&s.rec, "read-only keys", Encryption::ReadOnly);
        assert_eq!(
            refused(unlock(&s.account, &passphrase())),
            Refusal::EncryptionNotWaiting
        );
        assert_eq!(
            refused(generated(&s.account)),
            Refusal::EncryptionNotWaiting
        );
        assert!(!s.account.state().insecure);
    }
    let (mock, _rooms) = mock(false);
    let store = Arc::new(HostStore::default());
    let s = signed_in(&mock, "e2e-read-only-save", &store);
    wait_encryption(&s.rec, "the new keys", Encryption::PassphraseToSave);
    setting(&mock, false);
    wait_encryption(&s.rec, "read-only", Encryption::ReadOnly);
    assert_eq!(
        refused(generated(&s.account)),
        Refusal::EncryptionNotWaiting
    );
    assert_eq!(refused(saved(&s.account)), Refusal::EncryptionNotWaiting);
    assert_eq!(pending(&s.account), Ok(true));
    setting(&mock, true);
    // The setting back on may also start the keys again (a short
    // `Loading`): wait for the call, not only for the first such state.
    wait_encryption(&s.rec, "to save again", Encryption::PassphraseToSave);
    wait_until("the passphrase offered again", || {
        generated(&s.account).is_ok()
    });
}

/// `[ ](…?msg=id)` links to `ids`.
fn quoting(mock: &MockRc, ids: &[String]) -> String {
    ids.iter()
        .map(|id| format!("[ ]({}/group/enc?msg={id})", mock.url()))
        .collect::<Vec<_>>()
        .join(" ")
        + " about these"
}

/// `chat.getMessage`: ids starting with `k-` are plain messages of another
/// room, the rest unknown (400, as Rocket.Chat answers).
fn quote_route(mock: &MockRc) {
    use support::rooms::{BOB, T0};
    mock.route_fn("GET", "/api/v1/chat.getMessage", |r| {
        let id = r.query_param("msgId").unwrap_or_default();
        if id.starts_with("k-") {
            let m = support::rooms::message("r-elsewhere", &id, T0, (BOB, "bob"), "quoted text");
            Reply::json(200, json!({"message": m, "success": true}))
        } else {
            Reply::json(400, json!({"success": false}))
        }
    });
}

/// How often `ENC`, whose `n` rows each quote five ids of `prefix`, waited
/// for a decrypting pass and got one, from the pass that decrypted the rows
/// until the quotes are settled; each id asked once.
fn revisits_for_quotes(n: usize, prefix: &str) -> u64 {
    use support::rooms::{RoomRec, T0, open};

    let (mock, rooms) = mock(true);
    keyed(&mock, true, json!({}));
    quote_route(&mock);
    let rows: Vec<Value> = (0..n)
        .map(|i| {
            let ids: Vec<String> = (0..5).map(|j| format!("{prefix}-{i}-{j}")).collect();
            encrypted(
                &format!("row-{i}"),
                T0 + 1_000 + i as i64,
                &quoting(&mock, &ids),
            )
        })
        .collect();
    history(&rooms, rows);
    let store = Arc::new(HostStore::default());
    let s = signed_in_with(
        &mock,
        &format!("e2e-quote-work-{prefix}-{n}"),
        &store,
        |sid| cache_key(&store, sid),
    );
    wait_encryption(&s.rec, "the keys", Encryption::Ready);
    let obs = RoomRec::new();
    let room = open(&s.account, ENC, &obs).unwrap();
    obs.wait_timeline("the rows decrypted", |t| {
        (0..n).all(|i| shows_decrypted(t, &format!("row-{i}"), "about these"))
    });
    // From the pass that decrypted the rows (and named the quotes) on.
    let before = s.account.encrypted_room_revisits_for_tests();
    let asked = || mock.requests_to("GET", "/api/v1/chat.getMessage");
    wait_until("every quote asked", || asked().len() >= 5 * n);
    if prefix.starts_with('k') {
        obs.wait_timeline("the quotes shown", |t| {
            (0..n)
                .all(|i| enc_row(t, &format!("row-{i}")).is_some_and(|r| r.attachments.len() == 5))
        });
    } else {
        // A fixed wait only bounds the window in which the failed answers
        // must cause no pass.
        std::thread::sleep(Duration::from_millis(500));
    }
    let mut ids: Vec<String> = asked()
        .iter()
        .filter_map(|r| r.query_param("msgId"))
        .collect();
    assert_eq!(ids.len(), 5 * n, "an id asked twice");
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), 5 * n, "an id asked twice");
    let revisits = s.account.encrypted_room_revisits_for_tests() - before;
    room.detach();
    revisits
}

/// A full page of rows that each quote five messages the server does not
/// have (or does) costs a number of passes that does not follow the answers:
/// failed fetches cause none, fetched ones one more once all have arrived.
/// A pass decrypts at most each message of a room it visits once.
///
/// Counted are only the passes the room waited for
/// (`encrypted_room_revisits_for_tests`), not those of batches that changed
/// it: into how many batches the server's events fall depends on the
/// machine's speed. The keys' own events come through a task of their own,
/// so on a slow machine all of them can fall after the rows show: about one
/// pass each, at least one event per room of the mock (about a dozen in all),
/// whatever the number of rows. The bound lies above them. Seen red with
/// every answer making the room wait again: about one pass per round of six
/// fetches (38 to 50 for the 42 rounds, the fewest on a loaded machine).
#[test]
fn quotes_cost_passes_that_do_not_grow_with_the_room() {
    // The most rows a page holds.
    const ROWS: usize = 50;
    let rounds = (5 * ROWS).div_ceil(6) as u64;
    for prefix in ["u", "k"] {
        let revisits = revisits_for_quotes(ROWS, prefix);
        assert!(
            revisits <= rounds / 2,
            "{prefix}: {revisits} passes for {rounds} rounds of fetches"
        );
    }
}

/// The quote fetches' limits: at most six at once, an id longer than an
/// address may carry never asked, a failed one not again within the
/// minute. Seen red with each limit removed (twelve at once, the long id
/// asked, the failed one asked again).
#[test]
fn quote_fetches_keep_their_limits() {
    use support::rooms::{BOB, RoomRec, T0, open};

    let (mock, rooms) = mock(true);
    keyed(&mock, true, json!({}));
    let gate = Gate::new();
    mock.route(
        "GET",
        "/api/v1/chat.getMessage",
        Reply::json(400, json!({"success": false})).held(&gate),
    );
    let ids: Vec<String> = (0..10).map(|i| format!("l-{i}")).collect();
    let long = "x".repeat(256);
    history(
        &rooms,
        vec![
            encrypted("q-a", T0 + 1_000, &quoting(&mock, &ids[..5])),
            encrypted("q-b", T0 + 2_000, &quoting(&mock, &ids[5..])),
            encrypted(
                "q-c",
                T0 + 3_000,
                &quoting(&mock, std::slice::from_ref(&long)),
            ),
        ],
    );
    let store = Arc::new(HostStore::default());
    let s = signed_in_with(&mock, "e2e-quote-limits", &store, |sid| {
        cache_key(&store, sid)
    });
    wait_encryption(&s.rec, "the keys", Encryption::Ready);
    let obs = RoomRec::new();
    let room = open(&s.account, ENC, &obs).unwrap();
    let asked = |id: &str| {
        mock.requests_to("GET", "/api/v1/chat.getMessage")
            .iter()
            .filter(|r| r.query_param("msgId").as_deref() == Some(id))
            .count()
    };
    let all = || mock.requests_to("GET", "/api/v1/chat.getMessage").len();
    wait_until("six fetches", || all() >= 6);
    // A fixed wait only bounds the window in which no seventh may start.
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(all(), 6);
    gate.open();
    wait_until("every quote asked", || all() >= 10);
    assert_eq!(asked(&long), 0);

    // A new message quotes a failed id and a new one: only the new one is
    // asked.
    let mut later = encrypted(
        "q-d",
        T0 + 4_000,
        &quoting(&mock, &["l-0".to_owned(), "l-new".to_owned()]),
    );
    later["u"] = json!({"_id": BOB, "username": "bob", "name": "bob"});
    mock.stream("stream-room-messages", "__my_messages__", json!([later]));
    obs.wait_timeline("the new row", |t| shows_decrypted(t, "q-d", "about these"));
    wait_until("the new id asked", || asked("l-new") == 1);
    // A fixed wait only bounds the window in which the failed id must not
    // be asked again.
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(asked("l-0"), 1);
    assert_eq!(all(), 11);
    room.detach();
}

/// A thread list whose parent waits for the room's key shows it as
/// encrypted, then as text once the key arrives (the list reads its
/// undecrypted parents again). Seen red with the lists never read again.
#[test]
fn a_thread_list_reads_its_parent_again_when_the_key_arrives() {
    use rustket_ffi::ThreadFilter;
    use support::rooms::{ListRec, RoomRec, T0, ThreadRoutes, open, thread_list};

    let (mock, rooms) = mock(true);
    keyed(&mock, false, json!({}));
    let threads = ThreadRoutes::install(&mock, &rooms);
    let mut parent = encrypted("tp-1", T0 + 1_000, "listed secret");
    parent["tcount"] = json!(1);
    parent["tlm"] = json!(support::rooms::iso(T0 + 2_000));
    let mut reply = encrypted("tp-2", T0 + 2_000, "reply");
    reply["tmid"] = json!("tp-1");
    history(&rooms, vec![parent, reply]);
    let store = Arc::new(HostStore::default());
    let s = signed_in_with(&mock, "e2e-list-reread", &store, |sid| {
        cache_key(&store, sid)
    });
    wait_encryption(&s.rec, "the keys", Encryption::Ready);
    let obs = RoomRec::new();
    let room = open(&s.account, ENC, &obs).unwrap();
    obs.wait_timeline("waiting rows", |t| {
        encrypted_reason(t, "tp-1") == Some(EncryptedReason::Waiting)
    });
    let lobs = ListRec::new();
    let list = thread_list(&room, ThreadFilter::All, "", &lobs).unwrap();
    lobs.wait_list("the parent listed", |l| {
        l.rows
            .iter()
            .any(|r| r.id == "tp-1" && texts(&r.preview.text).contains("preview.encrypted"))
    });
    let mut sub = support::rooms::sub_event(ENC);
    sub["E2EKey"] = json!(field("node_wrapped"));
    mock.stream(
        "stream-notify-user",
        &format!("{UID}/subscriptions-changed"),
        json!(["updated", sub]),
    );
    lobs.wait_list("the parent decrypted", |l| {
        l.rows
            .iter()
            .any(|r| r.id == "tp-1" && texts(&r.preview.text).contains("listed secret"))
    });
    drop((list, threads));
    room.detach();
}

/// An encrypted file of a decrypted message is shown only with its marked
/// address (opened decrypted through this account), never the server's,
/// and nothing of its key is shown. Seen red with the passes' hook off:
/// the row showed a file with the server's address.
#[test]
fn encrypted_files_of_decrypted_messages_have_only_marked_addresses() {
    use rustket_ffi::AttachmentContent;
    use support::rooms::{RoomRec, T0, open};

    let (mock, rooms) = mock(true);
    keyed(&mock, true, json!({}));
    let payload = json!({
        "msg": "see the file",
        "attachments": [{
            "type": "file",
            "title": "secret.pdf",
            "title_link": "/file-upload/f-1/secret.pdf",
            "title_link_download": true,
            "encryption": {"key": {"k": "x", "kty": "oct"}, "iv": "aXY="},
        }, {
            "title": "secret.png",
            "title_link": "/file-upload/f-2/secret.png",
            "image_url": "/file-upload/f-2/secret.png",
            "image_type": "image/png",
            "encryption": {"key": {"k": "x", "kty": "oct"}, "iv": "aXY="},
        }],
    });
    let mut m = encrypted("file-1", T0 + 1_000, "");
    m["content"] = room_key().encrypt_json(&payload).unwrap().to_json();
    history(&rooms, vec![m]);
    let store = Arc::new(HostStore::default());
    let s = signed_in_with(&mock, "e2e-read-files", &store, |sid| {
        cache_key(&store, sid)
    });
    wait_encryption(&s.rec, "the keys", Encryption::Ready);
    let obs = RoomRec::new();
    let room = open(&s.account, ENC, &obs).unwrap();
    let t = obs.wait_timeline("decrypted", |t| {
        shows_decrypted(t, "file-1", "see the file")
    });
    let row = enc_row(&t, "file-1").unwrap();
    assert_eq!(row.attachments.len(), 2);
    for a in &row.attachments {
        let url = match &a.content {
            AttachmentContent::Image { url, full_url, .. } => {
                assert!(full_url.contains("#rustket-e2e-"), "{full_url}");
                url
            }
            AttachmentContent::File { url, .. } => url,
            other => panic!("not a file: {other:?}"),
        };
        assert!(url.contains("#rustket-e2e-"), "{url}");
        assert!(a.encrypted);
        assert!(!format!("{a:?}").contains("aXY="), "the key");
    }
    room.detach();
}

/// The queue of quotes waiting for a fetch holds at most 512 ids: with six
/// fetches held and 550 unknown ids named, 518 are asked in all; the rest
/// are dropped (failed fetches bring no new pass). Seen red with the cap
/// removed (all 550 asked).
#[test]
fn the_quote_queue_is_bounded() {
    use support::rooms::{BOB, RoomRec, T0, open};

    let (mock, rooms) = mock(true);
    keyed(&mock, true, json!({}));
    let gate = Gate::new();
    mock.route(
        "GET",
        "/api/v1/chat.getMessage",
        Reply::json(400, json!({"success": false})).held(&gate),
    );
    let ids = |i: usize| -> Vec<String> { (0..5).map(|j| format!("cap-{i}-{j}")).collect() };
    history(
        &rooms,
        (0..50)
            .map(|i| {
                encrypted(
                    &format!("c-{i}"),
                    T0 + 1_000 + i as i64,
                    &quoting(&mock, &ids(i)),
                )
            })
            .collect(),
    );
    let store = Arc::new(HostStore::default());
    let s = signed_in_with(&mock, "e2e-quote-queue", &store, |sid| {
        cache_key(&store, sid)
    });
    wait_encryption(&s.rec, "the keys", Encryption::Ready);
    let obs = RoomRec::new();
    let room = open(&s.account, ENC, &obs).unwrap();
    obs.wait_timeline("the page decrypted", |t| {
        (0..50).all(|i| shows_decrypted(t, &format!("c-{i}"), "about these"))
    });
    for i in 50..110 {
        let mut m = encrypted(
            &format!("c-{i}"),
            T0 + 1_000 + i as i64,
            &quoting(&mock, &ids(i)),
        );
        m["u"] = json!({"_id": BOB, "username": "bob", "name": "bob"});
        mock.stream("stream-room-messages", "__my_messages__", json!([m]));
    }
    obs.wait_timeline("every row decrypted", |t| {
        (50..110).all(|i| shows_decrypted(t, &format!("c-{i}"), "about these"))
    });
    let all = || mock.requests_to("GET", "/api/v1/chat.getMessage").len();
    wait_until("six fetches", || all() >= 6);
    assert_eq!(all(), 6);
    gate.open();
    support::rooms::Steps::new(518, all).wait_until("the queue drained", || all() >= 518);
    // A fixed wait only bounds the window in which no dropped id may be
    // asked.
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(all(), 518);
    room.detach();
}

// --- writing -----------------------------------------------------------------

/// Alice's own encrypted message `id` of `ENC` with `text` under `key`.
fn own_encrypted_with(key: &rocketchat::e2e::RoomKey, id: &str, ts: i64, text: &str) -> Value {
    let mut m = support::rooms::message(ENC, id, ts, (UID, "alice"), "");
    m["t"] = json!("e2e");
    m["content"] = envelope(key, text);
    m
}

/// `chat.update` answered as the server stores it: an encrypted edit keeps
/// `content` (and an empty `msg`), a plain one `msg`.
fn update_route(mock: &MockRc) {
    use support::rooms::{T0, iso, message};
    mock.route_fn("POST", "/api/v1/chat.update", |req| {
        let b = req.json();
        let now = rocketchat::RcDate::now().timestamp_millis();
        let mut m = message(
            b["roomId"].as_str().unwrap(),
            b["msgId"].as_str().unwrap(),
            T0 + 2_000,
            (UID, "alice"),
            b["text"].as_str().unwrap_or_default(),
        );
        if !b["content"].is_null() {
            m["t"] = json!("e2e");
            m["content"] = b["content"].clone();
        }
        m["_updatedAt"] = json!(iso(now));
        m["editedAt"] = json!(iso(now));
        m["editedBy"] = json!({"_id": UID, "username": "alice"});
        Reply::json(200, json!({"message": m, "success": true}))
    });
}

/// Every request (path, query, body) and every WebSocket frame the mock saw.
fn all_traffic(mock: &MockRc) -> String {
    let mut out = String::new();
    for r in mock.requests() {
        out.push_str(&format!("{} {}?{} {}\n", r.method, r.path, r.query, r.body));
    }
    for (_, f) in mock.ddp_frames() {
        out.push_str(&f.to_string());
        out.push('\n');
    }
    out
}

/// The `message` of each `chat.sendMessage` request.
fn sent_messages(mock: &MockRc) -> Vec<Value> {
    mock.requests_to("POST", "/api/v1/chat.sendMessage")
        .iter()
        .map(|r| r.json()["message"].clone())
        .collect()
}

/// An encrypted `chat.sendMessage` message: `t: 'e2e'` and `content`,
/// neither `msg` nor `md`.
fn assert_encrypted(m: &Value) {
    assert_eq!(m["t"], "e2e", "{m}");
    assert!(m["content"]["ciphertext"].is_string(), "{m}");
    assert!(m.get("msg").is_none() && m.get("md").is_none(), "{m}");
}

/// The log, flushed up to a marker line.
fn flushed_log(logs: &Logs, marker: &str) -> Vec<String> {
    tracing::info!("{marker}");
    let deadline = std::time::Instant::now() + support::mock_rc::WAIT;
    loop {
        let lines = logs.flushed_since_start();
        if lines.iter().any(|l| l.contains(marker)) {
            return lines;
        }
        assert!(std::time::Instant::now() < deadline, "the marker line");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn delivery(t: &TimelineSnapshot, id: &str) -> Option<rustket_ffi::Delivery> {
    enc_row(t, id).map(|r| r.delivery.clone())
}

/// Row `id` is pending (`Sending` or failed) and shows `text` as plain text.
fn pending_with(t: &TimelineSnapshot, id: &str, text: &str) -> bool {
    enc_row(t, id).is_some_and(|r| {
        r.delivery != rustket_ffi::Delivery::Sent
            && r.encrypted.is_none()
            && matches!(r.body, MessageBody::Rich { .. })
            && format!("{:?}", r.body).contains(text)
    })
}

fn failed_row(t: &TimelineSnapshot, id: &str) -> bool {
    matches!(delivery(t, id), Some(rustket_ffi::Delivery::Failed { .. }))
}

fn actions(room: &Arc<rustket_ffi::Room>, id: &str) -> Vec<rustket_ffi::MessageAction> {
    let (r, id) = (room.clone(), id.to_owned());
    support::rooms::call(
        "message_actions",
        async move { r.message_actions(id).await },
    )
    .unwrap()
}

fn edit(room: &Arc<rustket_ffi::Room>, id: &str, text: &str) -> Result<(), FfiError> {
    edit_of(room, id, text, None)
}

/// `edit` with what the edit began with.
fn edit_of(
    room: &Arc<rustket_ffi::Room>,
    id: &str,
    text: &str,
    base: Option<&str>,
) -> Result<(), FfiError> {
    let (r, id, text) = (room.clone(), id.to_owned(), text.to_owned());
    let base = base.map(str::to_owned);
    support::rooms::call("edit", async move { r.edit(id, text, base).await })
}

fn edit_source(room: &Arc<rustket_ffi::Room>, id: &str) -> Result<String, FfiError> {
    let (r, id) = (room.clone(), id.to_owned());
    support::rooms::call("edit_source", async move { r.edit_source(id).await })
}

/// An account with its keys ready in `ENC` (the room key arrives with the
/// subscription), the room open with bob's `e-1`, alice's `o-1` decrypted,
/// alice's `o-bad` under a key nobody has, and plain `p-1` (alice) and
/// `b-1` (bob). `prepare` runs on the mock before the login.
struct Writer {
    mock: MockRc,
    rooms: Arc<RoomsMock>,
    store: Arc<HostStore>,
    s: Signed,
    room: Arc<rustket_ffi::Room>,
    obs: Arc<support::rooms::RoomRec>,
}

fn writer(name: &str, prepare: impl FnOnce(&MockRc)) -> Writer {
    use support::rooms::{BOB, RoomRec, T0, message, open};
    let (mock, rooms) = mock(true);
    keyed(&mock, true, json!({}));
    mock.set_setting("Message_AllowEditing", json!(true));
    update_route(&mock);
    prepare(&mock);
    let lost = rocketchat::e2e::RoomKey::generate();
    history(
        &rooms,
        vec![
            encrypted("e-1", T0 + 1_000, "their secret"),
            own_encrypted_with(&room_key(), "o-1", T0 + 2_000, "my secret"),
            own_encrypted_with(&lost, "o-bad", T0 + 3_000, "lost secret"),
            message(ENC, "p-1", T0 + 4_000, (UID, "alice"), "said in plain"),
            message(ENC, "b-1", T0 + 5_000, (BOB, "bob"), "bob in plain"),
        ],
    );
    let store = Arc::new(HostStore::default());
    let s = signed_in_with(&mock, name, &store, |sid| cache_key(&store, sid));
    wait_encryption(&s.rec, "the keys", Encryption::Ready);
    let obs = RoomRec::new();
    let room = open(&s.account, ENC, &obs).unwrap();
    obs.wait_timeline("the room decrypted and writable", |t| {
        shows_decrypted(t, "e-1", "their secret")
            && shows_decrypted(t, "o-1", "my secret")
            && enc_row(t, "b-1").is_some()
            && t.header.send == rustket_ffi::SendAvailability::Allowed
    });
    Writer {
        mock,
        rooms,
        store,
        s,
        room,
        obs,
    }
}

/// A send into an encrypted room goes out encrypted (`t: 'e2e'`, `content`,
/// no `msg` and no `md`); the call answers after the pending row with the
/// typed text is published; the row turns into the sent, decrypted message
/// without ever showing a placeholder; the typed text is in no request, no
/// frame, no saved file, no error and no log line. Seen red: with
/// `send_how` refusing `Encrypt` as before (`EncryptionRequired`), and with
/// the task sending the plain message for `Encrypt` (the request check and
/// the scan fail). The send is held at the server, so the pending row is
/// looked at without a race.
#[test]
fn a_send_into_an_encrypted_room_is_encrypted() {
    use rustket_ffi::{Delivery, RoomEncryption, RoomKeyState, SendEncryption};
    use support::rooms::send;

    let logs = logs();
    let w = writer("e2e-write-send", |_| {});
    assert_eq!(
        w.room.snapshot().header.encryption,
        RoomEncryption {
            encrypted: true,
            key: RoomKeyState::Ready,
            body: None,
            sending: SendEncryption::Encrypted,
            can_toggle: false,
            can_reset_key: false,
            files_encrypted: true,
            marked: true,
            search: Some(rustket_ffi::SearchBlock::Encrypted),
        }
    );
    let marker = "plumtree-4411";
    // The request is held: the row stays pending while the test looks.
    let gate = Gate::new();
    *w.rooms.send_gate.lock().unwrap() = Some(gate.clone());
    let id = send(&w.room, &format!("hello {marker}")).unwrap();
    // Answered after the state that shows it: no wait.
    let now = w.room.snapshot();
    assert!(pending_with(&now, &id, marker), "{:?}", enc_row(&now, &id));
    w.mock
        .wait_request(|r| r.is("POST", "/api/v1/chat.sendMessage"));
    gate.open();
    w.obs.wait_timeline("sent and decrypted", |t| {
        delivery(t, &id) == Some(Delivery::Sent) && shows_decrypted(t, &id, marker)
    });
    for t in &w.obs.seen.lock().unwrap().timelines {
        if let Some(r) = enc_row(t, &id) {
            assert!(
                !matches!(r.body, MessageBody::Encrypted { .. }),
                "a placeholder in between: {r:?}"
            );
        }
    }
    let sent = sent_messages(&w.mock);
    assert_eq!(sent.len(), 1);
    assert_encrypted(&sent[0]);
    assert_eq!(sent[0]["_id"], id.as_str());
    assert!(!all_traffic(&w.mock).contains(marker), "the text went out");

    let (dirs, sid) = (w.s.dirs.clone(), w.s.sid.clone());
    wait_until("the sent row saved", || {
        contains(&saved_bytes(&dirs, &sid), &id)
    });
    assert!(!contains(&saved_bytes(&dirs, &sid), marker));
    let mut outputs = vec![format!("{:?}", w.s.account.state())];
    outputs.extend(flushed_log(&logs, "encryption-send-marker"));
    for out in &outputs {
        assert!(!out.contains(marker), "the text in {out}");
    }
    w.room.detach();
}

/// A reply in a thread of an encrypted room is encrypted with the thread
/// fields beside it, and a mention goes as the core computes it (the
/// plaintext `e2eMentions`). Seen red with the task's thread fields
/// dropped.
#[test]
fn a_thread_reply_and_a_mention_are_encrypted() {
    use support::rooms::{RoomRec, ThreadRoutes, open_thread, reply};

    let w = writer("e2e-write-thread", |_| {});
    let _threads = ThreadRoutes::install(&w.mock, &w.rooms);
    let tobs = RoomRec::new();
    let thread = open_thread(&w.s.account, ENC, "e-1", &tobs).unwrap();
    tobs.wait_timeline("the thread", |t| {
        t.header.send == rustket_ffi::SendAvailability::Allowed
    });
    let marker = "quincepond-2207";
    let id = reply(&thread, &format!("@bob {marker}"), true).unwrap();
    tobs.wait_timeline("the reply decrypted", |t| shows_decrypted(t, &id, marker));
    let sent = sent_messages(&w.mock);
    assert_eq!(sent.len(), 1);
    assert_encrypted(&sent[0]);
    assert_eq!(sent[0]["tmid"], "e-1");
    assert_eq!(sent[0]["tshow"], true);
    assert_eq!(sent[0]["e2eMentions"]["e2eUserMentions"], json!(["@bob"]));
    assert!(!all_traffic(&w.mock).contains(marker));
    thread.detach();
    w.room.detach();
}

/// A failed encrypted send keeps the typed text in its row (never a
/// placeholder); a retry encrypts it again with the key of that moment (a
/// new envelope); the error says nothing of the text. Seen red with `retry`
/// refusing `Encrypt` as before.
#[test]
fn a_retry_encrypts_again() {
    use support::rooms::{retry, send};

    let w = writer("e2e-write-retry", |_| {});
    w.rooms.send_fail.store(1, Ordering::SeqCst);
    let marker = "figlantern-9031";
    let id = send(&w.room, marker).unwrap();
    let failed = w.obs.wait_timeline("failed", |t| failed_row(t, &id));
    assert!(pending_with(&failed, &id, marker));
    assert!(!format!("{:?}", delivery(&failed, &id)).contains(marker));
    assert_eq!(retry(&w.room, &id), Ok(()));
    w.obs.wait_timeline("sent and decrypted", |t| {
        delivery(t, &id) == Some(rustket_ffi::Delivery::Sent) && shows_decrypted(t, &id, marker)
    });
    let sent = sent_messages(&w.mock);
    assert_eq!(sent.len(), 2);
    sent.iter().for_each(assert_encrypted);
    assert_ne!(sent[0]["content"], sent[1]["content"]);
    assert_eq!(sent[0]["_id"], sent[1]["_id"]);
    assert!(!all_traffic(&w.mock).contains(marker));
    w.room.detach();
}

/// The answer to an encrypted message is lost: its retry finds the stored
/// envelope, sends nothing, and shows it decrypted once.
#[test]
fn a_retry_of_an_encrypted_message_finds_it() {
    use support::rooms::{retry, send};

    let w = writer("e2e-write-lost", |_| {});
    let rooms = w.rooms.clone();
    w.mock
        .route_fn("POST", "/api/v1/chat.sendMessage", move |r| {
            rooms.send_reply(r);
            Reply::raw(403, "text/html", "<p>")
        });
    let marker = "tarnwillow-6184";
    let id = send(&w.room, marker).unwrap();
    let failed = w.obs.wait_timeline("failed", |t| failed_row(t, &id));
    assert!(enc_row(&failed, &id).unwrap().maybe_sent);
    let stored = |id: &str| {
        let history = w.rooms.history.lock().unwrap();
        let found = history[ENC].iter().find(|(_, m)| m["_id"] == id);
        found.unwrap().1.clone()
    };
    let copy = json!({"message": stored(&id), "success": true});
    w.mock
        .route("GET", "/api/v1/chat.getMessage", Reply::json(200, copy));
    assert_eq!(retry(&w.room, &id), Ok(()));
    let t = w.obs.wait_timeline("sent and decrypted", |t| {
        delivery(t, &id) == Some(rustket_ffi::Delivery::Sent) && shows_decrypted(t, &id, marker)
    });
    assert_eq!(t.rows.iter().filter(|r| r.id == id).count(), 1);
    assert_eq!(sent_messages(&w.mock).len(), 1);
    assert!(!all_traffic(&w.mock).contains(marker));
    w.room.detach();
}

/// The keys stop while a send is on its way (a suspension): the row fails,
/// nothing plain goes out, a retry while suspended is refused, and after
/// `resume` a retry sends it encrypted. Seen red with `send_how` falling
/// back to `Plain` for `Blocked`: the retry while suspended went out as
/// plain text.
#[test]
fn a_suspension_during_a_send_never_sends_plain_text() {
    use support::rooms::{retry, send};

    let w = writer("e2e-write-suspend", |_| {});
    let gate = Gate::new();
    *w.rooms.send_gate.lock().unwrap() = Some(gate.clone());
    w.rooms.send_fail.store(1, Ordering::SeqCst);
    let marker = "hazelmoor-5520";
    let id = send(&w.room, marker).unwrap();
    w.mock
        .wait_request(|r| r.is("POST", "/api/v1/chat.sendMessage"));
    let rk = w.s.rk.clone();
    block_on_foreign(async move { rk.suspend().await }).unwrap();
    gate.open();
    w.obs.wait_timeline("failed", |t| failed_row(t, &id));
    assert_eq!(retry(&w.room, &id), Err(FfiError::EncryptionRequired));
    assert_eq!(sent_messages(&w.mock).len(), 1);
    w.s.rk.resume();
    wait_encryption(&w.s.rec, "the keys again", Encryption::Ready);
    w.obs.wait_timeline("writable again", |t| {
        t.header.send == rustket_ffi::SendAvailability::Allowed
    });
    assert_eq!(retry(&w.room, &id), Ok(()));
    w.obs.wait_timeline("sent and decrypted", |t| {
        delivery(t, &id) == Some(rustket_ffi::Delivery::Sent) && shows_decrypted(t, &id, marker)
    });
    let sent = sent_messages(&w.mock);
    assert_eq!(sent.len(), 2);
    sent.iter().for_each(assert_encrypted);
    assert!(!all_traffic(&w.mock).contains(marker));
    w.room.detach();
}

/// A text whose envelope would be larger than a client keeps is refused
/// before anything is sent or shown. Seen red without `fits_encrypted`.
#[test]
fn a_text_too_large_to_encrypt_is_refused() {
    use support::rooms::send;

    let w = writer("e2e-write-large", |m| {
        m.set_setting("Message_MaxAllowedSize", json!(2_000_000));
    });
    let rows = w.room.snapshot().rows.len();
    let long = "a".repeat(800_000);
    assert_eq!(refused(send(&w.room, &long)), Refusal::EncryptedTooLarge);
    assert!(sent_messages(&w.mock).is_empty());
    assert_eq!(w.room.snapshot().rows.len(), rows);
    w.room.detach();
}

/// Without usable keys nothing is sent and the header says why: the room's
/// key has not arrived, the account is locked, the settings are unknown,
/// the room is unknown. Each refused `EncryptionRequired` with no request.
/// Seen red with `send_how` sending `Blocked` as plain text.
#[test]
fn sends_without_usable_keys_are_refused_with_their_reason() {
    use rustket_ffi::{EncryptionBlock, SendAvailability, SendEncryption, UploadAvailability};
    use support::rooms::{RoomRec, open, send};

    let cases: [(&str, EncryptionBlock); 4] = [
        ("waiting", EncryptionBlock::WaitingKeys),
        ("locked", EncryptionBlock::Locked),
        ("settings", EncryptionBlock::SettingsUnknown),
        ("room", EncryptionBlock::RoomUnknown),
    ];
    for (case, block) in cases {
        let (mock, _rooms) = mock_with(true, case != "settings");
        match case {
            "waiting" => keyed(&mock, false, json!({})),
            "room" => {
                let rooms: Vec<Value> = support::rooms::rooms()
                    .into_iter()
                    .filter(|r| r["_id"] != ENC)
                    .collect();
                mock.route(
                    "GET",
                    "/api/v1/rooms.get",
                    Reply::json(200, json!({"update": rooms, "remove": [], "success": true})),
                );
            }
            _ => keyed(&mock, true, json!({})),
        }
        let store = Arc::new(HostStore::default());
        let name = format!("e2e-write-refused-{case}");
        let s = signed_in_with(&mock, &name, &store, |sid| {
            if case != "locked" {
                cache_key(&store, sid);
            }
        });
        let obs = RoomRec::new();
        let room = open(&s.account, ENC, &obs).unwrap();
        let want = SendAvailability::EncryptionRequired { block };
        let t = obs.wait_timeline(case, |t| t.header.send == want);
        assert_eq!(t.header.encryption.sending, SendEncryption::Off, "{case}");
        assert_eq!(t.header.upload, UploadAvailability::Blocked, "{case}");
        assert_eq!(
            send(&room, "nothing-goes-out"),
            Err(FfiError::EncryptionRequired),
            "{case}"
        );
        assert!(sent_messages(&mock).is_empty(), "{case}");
        assert!(!all_traffic(&mock).contains("nothing-goes-out"), "{case}");
        room.detach();
    }
}

/// Where the server allows unencrypted messages and the room's key is not
/// usable, the person is asked; after the yes a text goes out as plain text,
/// as the desktop sends it, and the header says so. Seen red with `send_how` refusing
/// `Unencrypted`.
#[test]
fn unencrypted_messages_where_the_server_allows_them() {
    use rustket_ffi::{SendAvailability, SendEncryption, UploadAvailability};
    use support::rooms::{RoomRec, open, send};

    let (mock, _rooms) = mock(true);
    mock.set_setting("E2E_Allow_Unencrypted_Messages", json!(true));
    keyed(&mock, false, json!({}));
    let store = Arc::new(HostStore::default());
    let s = signed_in_with(&mock, "e2e-write-unencrypted", &store, |sid| {
        cache_key(&store, sid)
    });
    wait_encryption(&s.rec, "the keys", Encryption::Ready);
    let obs = RoomRec::new();
    let room = open(&s.account, ENC, &obs).unwrap();
    obs.wait_timeline("asked", |t| asked(t) == Some(UnencryptedReason::NoKey));
    assert_eq!(send(&room, "too early"), Err(FfiError::EncryptionRequired));
    assert_eq!(agree(&room, UnencryptedReason::NoKey), Ok(()));
    let t = room.snapshot();
    assert_eq!(t.header.encryption.sending, SendEncryption::NotEncrypted);
    assert!(t.header.encryption.encrypted && !t.header.encryption.marked);
    assert_eq!(t.header.send, SendAvailability::Allowed);
    // Files follow the web's rule: as texts, unencrypted where allowed.
    assert_eq!(t.header.upload, UploadAvailability::Allowed);
    assert!(!t.header.encryption.files_encrypted);
    // The room's handshake ended: its key must come from another member.
    assert_eq!(
        t.header.encryption.key,
        rustket_ffi::RoomKeyState::WaitingKeys
    );
    let id = send(&room, "plain on purpose").unwrap();
    obs.wait_timeline("sent", |t| support::rooms::is_sent(t, &id));
    let sent = sent_messages(&mock);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["msg"], "plain on purpose");
    assert!(sent[0].get("content").is_none() && sent[0].get("t").is_none());
    room.detach();
}

/// An encrypted message of one's own shown decrypted is edited encrypted
/// (`chat.update` with `content`, never `text`) and shows the edit
/// decrypted; an unreadable one, and a plaintext one in a room that must
/// stay encrypted, are refused by their kinds before anything goes out.
/// The actions follow: edit only where the edit would go. Seen red with
/// `may_edit` refusing every encrypted message as before, and with the
/// edit sent as `text`.
#[test]
fn edits_in_an_encrypted_room() {
    use rustket_ffi::MessageAction;

    let w = writer("e2e-write-edit", |_| {});
    let marker = "larchwick-6604";
    assert!(actions(&w.room, "o-1").contains(&MessageAction::Edit));
    assert_eq!(edit_source(&w.room, "o-1").unwrap(), "my secret");
    assert_eq!(edit(&w.room, "o-1", &format!("edited {marker}")), Ok(()));
    let now = w.room.snapshot();
    assert!(
        shows_decrypted(&now, "o-1", marker),
        "answered after the state"
    );
    let updates = w.mock.requests_to("POST", "/api/v1/chat.update");
    assert_eq!(updates.len(), 1);
    let body = updates[0].json();
    assert!(body["content"]["ciphertext"].is_string(), "{body}");
    assert!(body.get("text").is_none(), "{body}");
    assert!(!all_traffic(&w.mock).contains(marker));

    assert!(!actions(&w.room, "o-bad").contains(&MessageAction::Edit));
    assert_eq!(
        refused(edit(&w.room, "o-bad", "x")),
        Refusal::EditUnreadable
    );
    assert_eq!(
        refused(edit_source(&w.room, "o-bad")),
        Refusal::EditUnreadable
    );
    assert!(!actions(&w.room, "p-1").contains(&MessageAction::Edit));
    assert_eq!(
        refused(edit(&w.room, "p-1", "x")),
        Refusal::EditPlaintextRefused
    );
    assert_eq!(w.mock.requests_to("POST", "/api/v1/chat.update").len(), 1);
    w.room.detach();
}

/// The base of an encrypted message's edit is its decrypted text: another one
/// by now is not replaced, and neither text leaves the device. Seen red without
/// the comparison in `actions::edit`.
#[test]
fn an_edit_of_an_encrypted_message_names_its_decrypted_text() {
    use support::rooms::{T0, iso, push_message};

    let w = writer("e2e-edit-base", |_| {});
    let base = edit_source(&w.room, "o-1").unwrap();
    let mut m = own_encrypted_with(&room_key(), "o-1", T0 + 2_000, "of elsewhere");
    let now = iso(rocketchat::RcDate::now().timestamp_millis());
    m["_updatedAt"] = json!(now);
    m["editedAt"] = json!(now);
    m["editedBy"] = json!({"_id": UID, "username": "alice"});
    push_message(&w.mock, m);
    w.obs.wait_timeline("the change made elsewhere", |t| {
        shows_decrypted(t, "o-1", "of elsewhere")
    });
    assert_eq!(
        refused(edit_of(&w.room, "o-1", "larch-7741", Some(&base))),
        Refusal::ChangedMeanwhile
    );
    assert_eq!(edit_of(&w.room, "o-1", "of elsewhere", Some(&base)), Ok(()));
    assert!(w.mock.requests_to("POST", "/api/v1/chat.update").is_empty());
    let now = Some("of elsewhere");
    assert_eq!(edit_of(&w.room, "o-1", "larch-7741", now), Ok(()));
    assert!(shows_decrypted(&w.room.snapshot(), "o-1", "larch-7741"));
    // The edit goes on: its own text is there now.
    assert_eq!(edit_of(&w.room, "o-1", "larch-7742", now), Ok(()));
    assert_eq!(w.mock.requests_to("POST", "/api/v1/chat.update").len(), 2);
    let traffic = all_traffic(&w.mock);
    assert!(!traffic.contains("larch-774") && !traffic.contains(&base));
    w.room.detach();
}

/// Forwarding and an encrypted room whose key is here: a message shown
/// decrypted is not offered nor taken, a plain row of the room goes into
/// another room, and nothing is forwarded into this one, where a text can be
/// written. Seen red without the room's rule in `actions::forwarded`, and
/// with `choose_forward` taking any row.
#[test]
fn nothing_is_forwarded_out_of_or_into_encryption() {
    use rustket_ffi::{ForwardedMessage, MessageAction as A, SendOptions, TargetRooms};
    use support::rooms::{QUIET, RoomRec, call, open};

    let w = writer("e2e-write-forward", |_| {});
    assert!(!actions(&w.room, "e-1").contains(&A::Forward));
    assert!(actions(&w.room, "p-1").contains(&A::Forward));
    let choose = |id: &str| {
        let (r, id) = (w.room.clone(), id.to_owned());
        call(
            "forward_message",
            async move { r.forward_message(id).await },
        )
    };
    assert_eq!(refused(choose("e-1")), Refusal::Encrypted);
    choose("p-1").unwrap();
    let forward = |to: &Arc<rustket_ffi::Room>, id: &str| {
        let options = SendOptions {
            forwarding: vec![ForwardedMessage {
                rid: ENC.into(),
                id: id.into(),
            }],
            ..Default::default()
        };
        let r = to.clone();
        call("send", async move { r.send("note".into(), options).await })
    };
    assert_eq!(refused(forward(&w.room, "p-1")), Refusal::ForwardRefused);
    let plain = open(&w.s.account, QUIET, &RoomRec::new()).unwrap();
    assert!(matches!(
        forward(&plain, "e-1"),
        Err(FfiError::InvalidArgument { .. })
    ));
    assert!(sent_messages(&w.mock).is_empty());
    forward(&plain, "p-1").unwrap();
    wait_until("the forwarded message", || {
        sent_messages(&w.mock).len() == 1
    });
    let targets = |rooms| {
        let a = w.s.account.clone();
        let r = call("forward_targets", async move {
            a.forward_targets("enc".into(), rooms).await
        });
        r.unwrap().rooms.iter().any(|r| r.rid == ENC)
    };
    assert!(!targets(TargetRooms::Forward));
    assert!(targets(TargetRooms::Write));
    w.room.detach();
}

/// Quoting a decrypted message works and its link travels inside the
/// ciphertext; quoting one that is not decrypted is refused. The actions:
/// a decrypted row offers quote (never a link), an undecrypted one neither
/// quote nor edit, a plain row of the room quote and its link. Seen red
/// with `listed` offering quote only in plain rooms as before, and with the
/// quote links dropped from encrypted sends (the decrypted content).
#[test]
fn quotes_and_actions_in_an_encrypted_room() {
    use rustket_ffi::MessageAction as A;
    use support::rooms::send_quoting;

    let w = writer("e2e-write-quote", |_| {});
    let decrypted = actions(&w.room, "e-1");
    assert!(decrypted.contains(&A::Quote), "{decrypted:?}");
    assert!(!decrypted.contains(&A::CopyLink), "{decrypted:?}");
    let undecrypted = actions(&w.room, "o-bad");
    assert!(
        !undecrypted.contains(&A::Quote) && !undecrypted.contains(&A::Edit),
        "{undecrypted:?}"
    );
    assert!(!undecrypted.contains(&A::CopyLink), "{undecrypted:?}");
    let plain = actions(&w.room, "b-1");
    assert!(
        plain.contains(&A::Quote) && plain.contains(&A::CopyLink),
        "{plain:?}"
    );

    let marker = "oakhollow-3318";
    let id = send_quoting(&w.room, marker, &["e-1"]).unwrap();
    w.obs
        .wait_timeline("sent and decrypted", |t| shows_decrypted(t, &id, marker));
    let sent = sent_messages(&w.mock);
    assert_eq!(sent.len(), 1);
    assert_encrypted(&sent[0]);
    let body = sent[0].to_string();
    assert!(!body.contains("e-1") && !body.contains("msg="), "{body}");
    // The quote's link is inside the ciphertext.
    let content = rocketchat::e2e::EncryptedContent::from_value(&sent[0]["content"]).unwrap();
    let inner = room_key().decrypt_json(&content).unwrap();
    let text = inner["msg"].as_str().unwrap();
    assert!(text.contains("?msg=e-1") && text.contains(marker), "{text}");
    assert!(matches!(
        send_quoting(&w.room, "about the lost one", &["o-bad"]),
        Err(FfiError::InvalidArgument { .. })
    ));
    assert_eq!(sent_messages(&w.mock).len(), 1);
    assert!(!all_traffic(&w.mock).contains(marker));
    w.room.detach();
}

/// A failed encrypted message is not saved: after a restart it is gone and
/// no file of the account holds its text. Seen red: not made red by a
/// facade change (pending rows are never saved, the core's rule); kept as
/// the guard of that rule for encrypted rooms.
#[test]
fn a_failed_encrypted_message_is_not_restored() {
    use support::rooms::{RoomRec, open, send};

    let w = writer("e2e-write-restart", |_| {});
    w.rooms.send_fail.store(1, Ordering::SeqCst);
    let marker = "wrenfield-7712";
    let id = send(&w.room, marker).unwrap();
    w.obs.wait_timeline("failed", |t| failed_row(t, &id));
    let (dirs, sid, store, mock) = (w.s.dirs.clone(), w.s.sid.clone(), w.store.clone(), w.mock);
    // The room is saved, then the app is suspended, as before it may be
    // killed (a suspension waits only a moment for a cache that is still
    // being opened or written).
    wait_saved_rows(&dirs, &sid, &TimelineKey::room(ENC), "o-1");
    let rk = w.s.rk.clone();
    block_on_foreign(async move { rk.suspend().await }).unwrap();
    drop((w.room, w.obs, w.s));
    assert!(!contains(&saved_bytes(&dirs, &sid), marker));

    mock.refuse(true);
    let rk = start_with_store(&dirs, &store);
    let account = rk.account(sid.clone()).unwrap();
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    rec.wait_state("saved data", |x| {
        x.phase == AccountPhase::SignedIn && x.saved_data.is_some()
    });
    let obs = RoomRec::new();
    let room = open(&account, ENC, &obs).unwrap();
    let saved = obs.wait_timeline("the saved rows", |t| {
        t.saved_rows && enc_row(t, "o-1").is_some()
    });
    assert!(enc_row(&saved, &id).is_none());
    room.detach();
    drop(rk);
}

/// The server allows unencrypted messages, the device has the keys: while
/// the app has put them away (suspended) and after `resume` until they are
/// loaded again (the key fetch held), the room is refused, `KeysLoading`,
/// `sending: Off`; a failed encrypted row's retry and a new send go nowhere.
/// Once the keys are back the retry goes out encrypted. Seen red with
/// `send_mode` passing the core's `Unencrypted` through (the retry while
/// suspended went out as plain text).
#[test]
fn a_device_that_put_its_keys_away_sends_no_plain_text() {
    use rustket_ffi::{EncryptionBlock, SendAvailability, SendEncryption};
    use support::rooms::{retry, send};

    let w = writer("e2e-write-paused", |m| {
        m.set_setting("E2E_Allow_Unencrypted_Messages", json!(true));
    });
    assert_eq!(
        w.room.snapshot().header.encryption.sending,
        SendEncryption::Encrypted
    );
    w.rooms.send_fail.store(1, Ordering::SeqCst);
    let marker = "quillmarsh-8125";
    let id = send(&w.room, marker).unwrap();
    w.obs.wait_timeline("failed", |t| failed_row(t, &id));
    let refused_here = |t: &TimelineSnapshot| {
        t.header.send
            == SendAvailability::EncryptionRequired {
                block: EncryptionBlock::KeysLoading,
            }
            && t.header.encryption.sending == SendEncryption::Off
    };
    let rk = w.s.rk.clone();
    block_on_foreign(async move { rk.suspend().await }).unwrap();
    w.obs.wait_timeline("refused while suspended", refused_here);
    assert_eq!(retry(&w.room, &id), Err(FfiError::EncryptionRequired));
    assert_eq!(
        send(&w.room, "rowanfell-1 suspended"),
        Err(FfiError::EncryptionRequired)
    );
    assert_eq!(sent_messages(&w.mock).len(), 1);

    let gate = Gate::new();
    w.mock
        .route("GET", "/api/v1/e2e.fetchMyKeys", my_keys(true).held(&gate));
    let fetched = w.mock.requests_to("GET", "/api/v1/e2e.fetchMyKeys").len();
    w.s.rk.resume();
    wait_until("the keys asked for again", || {
        w.mock.requests_to("GET", "/api/v1/e2e.fetchMyKeys").len() > fetched
    });
    assert_ne!(w.s.account.state().encryption, Encryption::Ready);
    assert!(refused_here(&w.room.snapshot()));
    assert_eq!(retry(&w.room, &id), Err(FfiError::EncryptionRequired));
    assert_eq!(
        send(&w.room, "rowanfell-2 loading"),
        Err(FfiError::EncryptionRequired)
    );
    assert_eq!(sent_messages(&w.mock).len(), 1);

    gate.open();
    wait_encryption(&w.s.rec, "the keys again", Encryption::Ready);
    w.obs.wait_timeline("encrypted again", |t| {
        t.header.send == SendAvailability::Allowed
            && t.header.encryption.sending == SendEncryption::Encrypted
    });
    assert_eq!(retry(&w.room, &id), Ok(()));
    w.obs.wait_timeline("sent and decrypted", |t| {
        delivery(t, &id) == Some(rustket_ffi::Delivery::Sent) && shows_decrypted(t, &id, marker)
    });
    let sent = sent_messages(&w.mock);
    assert_eq!(sent.len(), 2);
    sent.iter().for_each(assert_encrypted);
    let traffic = all_traffic(&w.mock);
    for word in [marker, "rowanfell-"] {
        assert!(!traffic.contains(word), "{word} went out");
    }
    w.room.detach();
}

/// A row accepted for encryption is only ever sent encrypted: the room's
/// key goes away for real (the room names a key this device does not have)
/// on a server that allows unencrypted messages, so a new text may go plain
/// (the header says `NotEncrypted`), but the failed encrypted row's retry is
/// refused with nothing sent. Seen red without the retry's sealed check.
#[test]
fn a_row_accepted_for_encryption_never_goes_out_plain() {
    use rustket_ffi::{SendAvailability, SendEncryption};
    use support::rooms::{retry, room_event, send};

    let w = writer("e2e-write-sealed", |m| {
        m.set_setting("E2E_Allow_Unencrypted_Messages", json!(true));
    });
    w.rooms.send_fail.store(1, Ordering::SeqCst);
    let marker = "sloeberry-3907";
    let id = send(&w.room, marker).unwrap();
    w.obs.wait_timeline("failed", |t| failed_row(t, &id));
    w.mock.stream(
        "stream-notify-user",
        &format!("{UID}/rooms-changed"),
        json!([
            "updated",
            room_event(
                ENC,
                json!({"encrypted": true, "e2eKeyId": "a-key-nobody-has"})
            )
        ]),
    );
    w.obs.wait_timeline("the key gone", |t| {
        asked(t) == Some(UnencryptedReason::NoKey)
    });
    assert_eq!(retry(&w.room, &id), Err(FfiError::EncryptionRequired));
    assert_eq!(agree(&w.room, UnencryptedReason::NoKey), Ok(()));
    let t = w.room.snapshot();
    assert_eq!(t.header.encryption.sending, SendEncryption::NotEncrypted);
    assert_eq!(t.header.send, SendAvailability::Allowed);
    assert_eq!(retry(&w.room, &id), Err(FfiError::EncryptionRequired));
    assert_eq!(sent_messages(&w.mock).len(), 1);
    let plain = send(&w.room, "plain as the header says").unwrap();
    w.obs
        .wait_timeline("sent", |t| support::rooms::is_sent(t, &plain));
    let sent = sent_messages(&w.mock);
    assert_eq!(sent.len(), 2);
    assert_encrypted(&sent[0]);
    assert_eq!(sent[1]["msg"], "plain as the header says");
    assert!(!all_traffic(&w.mock).contains(marker));
    w.room.detach();
}

/// A slash command is refused in an encrypted room whose key is ready and in
/// one whose server allows unencrypted messages, and a file (with its text
/// and caption) goes out of the keyed room only encrypted: the typed words
/// and the file's bytes in no request. Seen red with the upload's rule
/// replaced by the text rule (`send_how`), and (the file) with the upload
/// sent as it is.
#[test]
fn commands_stay_refused_and_files_go_encrypted_in_encrypted_rooms() {
    use rustket_ffi::{FileOptions, FileToSend, SendEncryption};
    use support::rooms::{RoomRec, call, open};

    let try_all = |mock: &MockRc, room: &Arc<rustket_ffi::Room>, case: &str, file: bool| {
        if file {
            let path = std::env::temp_dir().join(format!("rustket-e2e-{case}-{}.txt", UID));
            std::fs::write(&path, "hedgewick file body").unwrap();
            let f = FileToSend {
                path: path.to_string_lossy().into_owned(),
                name: "notes.txt".into(),
                mime: None,
                width: None,
                height: None,
            };
            let options = FileOptions {
                text: Some(format!("hedgewick-{case} text")),
                description: Some(format!("hedgewick-{case} caption")),
                readable: false,
            };
            let r = room.clone();
            let sent = call("send_file", async move { r.send_file(f, options).await });
            assert!(sent.is_ok(), "{case}: {sent:?}");
            mock.wait_request(|r| r.path.starts_with("/api/v1/rooms.media/"));
            let _ = std::fs::remove_file(&path);
        }
        let r = room.clone();
        let command = format!("/shrug hedgewick-{case}");
        let ran = call("run_command", async move { r.run_command(command).await });
        assert_eq!(ran, Err(FfiError::EncryptionRequired), "{case}");
        let traffic = all_traffic(mock);
        assert!(!traffic.contains("commands.run"), "{case}: a command");
        assert!(!traffic.contains("hedgewick"), "{case}: the typed words");
        assert!(!traffic.contains("notes.txt"), "{case}: the name");
    };

    let w = writer("e2e-write-files", |_| {});
    assert_eq!(
        w.room.snapshot().header.encryption.sending,
        SendEncryption::Encrypted
    );
    try_all(&w.mock, &w.room, "keyed", true);
    w.room.detach();

    let (mock, _rooms) = mock(true);
    mock.set_setting("E2E_Allow_Unencrypted_Messages", json!(true));
    keyed(&mock, false, json!({}));
    let store = Arc::new(HostStore::default());
    let s = signed_in_with(&mock, "e2e-write-files-plain", &store, |sid| {
        cache_key(&store, sid)
    });
    wait_encryption(&s.rec, "the keys", Encryption::Ready);
    let obs = RoomRec::new();
    let room = open(&s.account, ENC, &obs).unwrap();
    obs.wait_timeline("asked", |t| asked(t) == Some(UnencryptedReason::NoKey));
    try_all(&mock, &room, "asked", false);
    assert_eq!(agree(&room, UnencryptedReason::NoKey), Ok(()));
    assert_eq!(
        room.snapshot().header.encryption.sending,
        SendEncryption::NotEncrypted
    );
    try_all(&mock, &room, "unencrypted", false);
    room.detach();
}

/// The account's keys are loaded but the room's own key is still being
/// made (no `e2eKeyId` yet: the device creates it, `e2e.setRoomKeyID` held)
/// on a server that allows unencrypted messages: the header refuses
/// (`sending: Off`), a send is refused and nothing carries the typed word.
/// Released, the send goes out encrypted with the new key. Seen red with
/// `no_key_here` looking only at the account's state (the send went out
/// plain).
#[test]
fn a_room_whose_key_is_being_made_sends_no_plain_text() {
    use rustket_ffi::{EncryptionBlock, SendAvailability, SendEncryption};
    use support::rooms::{RoomRec, open, send};

    let (mock, _rooms) = mock(true);
    mock.set_setting("E2E_Allow_Unencrypted_Messages", json!(true));
    let gate = Gate::new();
    mock.route("POST", "/api/v1/e2e.setRoomKeyID", ok().held(&gate));
    mock.route("POST", "/api/v1/e2e.updateGroupKey", ok());
    let store = Arc::new(HostStore::default());
    let s = signed_in_with(&mock, "e2e-write-making", &store, |sid| {
        cache_key(&store, sid)
    });
    wait_encryption(&s.rec, "the keys", Encryption::Ready);
    mock.wait_request(|r| r.is("POST", "/api/v1/e2e.setRoomKeyID"));
    let obs = RoomRec::new();
    let room = open(&s.account, ENC, &obs).unwrap();
    let t = obs.wait_timeline("the room", |t| t.header.encryption.encrypted);
    assert_eq!(
        t.header.send,
        SendAvailability::EncryptionRequired {
            block: EncryptionBlock::KeysLoading
        }
    );
    assert_eq!(t.header.encryption.sending, SendEncryption::Off);
    let marker = "thornbury-6230";
    assert_eq!(send(&room, marker), Err(FfiError::EncryptionRequired));
    assert!(sent_messages(&mock).is_empty());

    gate.open();
    obs.wait_timeline("the room's key made", |t| {
        t.header.send == SendAvailability::Allowed
            && t.header.encryption.sending == SendEncryption::Encrypted
    });
    let id = send(&room, &format!("{marker} now")).unwrap();
    obs.wait_timeline("sent", |t| support::rooms::is_sent(t, &id));
    let sent = sent_messages(&mock);
    assert_eq!(sent.len(), 1);
    assert_encrypted(&sent[0]);
    assert!(!all_traffic(&mock).contains(marker));
    room.detach();
}

// --- the question before readable text ------------------------------------------

/// The open question of the room.
fn asked(t: &TimelineSnapshot) -> Option<UnencryptedReason> {
    match t.header.send {
        rustket_ffi::SendAvailability::AskUnencrypted { why, .. } => Some(why),
        _ => None,
    }
}

fn agree(room: &Arc<rustket_ffi::Room>, why: UnencryptedReason) -> Result<(), FfiError> {
    let r = room.clone();
    support::rooms::call("write_unencrypted", async move {
        r.write_unencrypted(why).await
    })
}

/// The server says that `ENC` is encrypted, or not, now.
fn room_says(mock: &MockRc, encrypted: bool) {
    use std::sync::atomic::AtomicI64;
    static LATER: AtomicI64 = AtomicI64::new(1);
    let mut r = support::rooms::room_event(
        ENC,
        json!({"encrypted": encrypted, "e2eKeyId": field("room_kid")}),
    );
    let at = r["_updatedAt"]["$date"].as_i64().unwrap() + LATER.fetch_add(1, Ordering::SeqCst);
    r["_updatedAt"] = json!({ "$date": at });
    mock.stream(
        "stream-notify-user",
        &format!("{UID}/rooms-changed"),
        json!(["updated", r]),
    );
}

fn server_says(mock: &MockRc, id: &str, value: bool) {
    mock.set_setting(id, json!(value));
    mock.stream(
        "stream-notify-all",
        "public-settings-changed",
        json!(["updated", {"_id": id, "value": value}]),
    );
}

fn encrypts(t: &TimelineSnapshot) -> bool {
    t.header.encryption.sending == rustket_ffi::SendEncryption::Encrypted
        && t.header.encryption.marked
}

/// What a person can do with a text while the question is open: nothing of it
/// leaves the device.
fn nothing_goes(w: &Writer, word: &str) {
    use support::rooms::{call, send};
    assert_eq!(send(&w.room, word), Err(FfiError::EncryptionRequired));
    assert_eq!(
        edit(&w.room, "p-1", word),
        Err(FfiError::EncryptionRequired)
    );
    assert!(edit(&w.room, "o-1", word).is_err());
    let (r, command) = (w.room.clone(), format!("/shrug {word}"));
    let ran = call("run_command", async move { r.run_command(command).await });
    assert_eq!(ran, Err(FfiError::EncryptionRequired));
    assert!(!all_traffic(&w.mock).contains(word));
}

/// The server says that the room is not encrypted any more: the header stops
/// saying that it is, nothing readable goes out, and a yes to another reason
/// is no yes. After the yes, answered once the header shows it, texts go out
/// as they are, until the encryption is back: the next switch-off asks again.
/// Seen red with the core taking every question as answered (no question came).
#[test]
fn flag_off_asks() {
    use UnencryptedReason::{NoKey, RoomOff, ServerOff};
    use rustket_ffi::{SendAvailability, SendEncryption};
    use support::rooms::{retry, send};

    let w = writer("e2e-ask-room", |_| {});
    // Accepted while the room encrypts, and not sent.
    w.rooms.send_fail.store(1, Ordering::SeqCst);
    let sealed = send(&w.room, "sealed-word").unwrap();
    w.obs.wait_timeline("failed", |t| failed_row(t, &sealed));
    assert!(w.room.snapshot().header.encryption.marked);

    room_says(&w.mock, false);
    let t = w.obs.wait_timeline("asked", |t| asked(t) == Some(RoomOff));
    assert!(!t.header.encryption.encrypted && !t.header.encryption.marked);
    assert_eq!(t.header.encryption.sending, SendEncryption::Off);
    assert_eq!(t.header.upload, rustket_ffi::UploadAvailability::Blocked);
    nothing_goes(&w, "typed-under-lock");
    for other in [NoKey, ServerOff] {
        assert_eq!(refused(agree(&w.room, other)), Refusal::EncryptionChanged);
    }
    nothing_goes(&w, "typed-under-lock");

    assert_eq!(agree(&w.room, RoomOff), Ok(()));
    let t = w.room.snapshot();
    assert_eq!(t.header.send, SendAvailability::Allowed);
    assert_eq!(t.header.encryption.sending, SendEncryption::Agreed);
    assert_eq!(agree(&w.room, RoomOff), Ok(()), "a second tap");
    let id = send(&w.room, "readable-word").unwrap();
    w.obs
        .wait_timeline("sent", |t| support::rooms::is_sent(t, &id));
    // What was accepted encrypted never follows it.
    assert_eq!(retry(&w.room, &sealed), Err(FfiError::EncryptionRequired));

    room_says(&w.mock, true);
    w.obs.wait_timeline("encrypts again", encrypts);
    assert_eq!(refused(agree(&w.room, RoomOff)), Refusal::EncryptionChanged);
    room_says(&w.mock, false);
    w.obs
        .wait_timeline("asked again", |t| asked(t) == Some(RoomOff));
    nothing_goes(&w, "typed-under-lock");
    assert!(!all_traffic(&w.mock).contains("sealed-word"));
    w.room.detach();
}

/// The same for the server's setting; its answer is not the one for the room.
/// Seen red as `flag_off_asks`.
#[test]
fn setting_off_asks() {
    use UnencryptedReason::{RoomOff, ServerOff};
    use rustket_ffi::SendEncryption;
    use support::rooms::send;

    let w = writer("e2e-ask-server", |_| {});
    server_says(&w.mock, "E2E_Enable", false);
    let t = w
        .obs
        .wait_timeline("asked", |t| asked(t) == Some(ServerOff));
    assert!(t.header.encryption.encrypted && !t.header.encryption.marked);
    nothing_goes(&w, "typed-under-lock");
    assert_eq!(refused(agree(&w.room, RoomOff)), Refusal::EncryptionChanged);
    assert_eq!(agree(&w.room, ServerOff), Ok(()));
    let t = w.room.snapshot();
    assert_eq!(t.header.encryption.sending, SendEncryption::Agreed);
    assert!(!t.header.encryption.marked);
    let id = send(&w.room, "readable-word").unwrap();
    w.obs
        .wait_timeline("sent", |t| support::rooms::is_sent(t, &id));
    // The room's own switch-off is another question.
    room_says(&w.mock, false);
    w.obs
        .wait_timeline("asked for the room", |t| asked(t) == Some(RoomOff));
    assert_eq!(
        refused(agree(&w.room, ServerOff)),
        Refusal::EncryptionChanged
    );
    nothing_goes(&w, "typed-under-lock");
    w.room.detach();
}

/// A yes that comes late, after the question changed under the finger, is
/// refused, and nothing is remembered of it. Seen red without the comparison
/// with the open question in `write_unencrypted`, the core's own check taken
/// out too.
#[test]
fn a_yes_to_an_old_reason_is_refused() {
    use UnencryptedReason::{RoomOff, ServerOff};

    let w = writer("e2e-ask-late", |_| {});
    room_says(&w.mock, false);
    w.obs.wait_timeline("asked", |t| asked(t) == Some(RoomOff));
    room_says(&w.mock, true);
    w.obs.wait_timeline("encrypts again", encrypts);
    assert_eq!(refused(agree(&w.room, RoomOff)), Refusal::EncryptionChanged);
    server_says(&w.mock, "E2E_Enable", false);
    w.obs
        .wait_timeline("asked", |t| asked(t) == Some(ServerOff));
    assert_eq!(refused(agree(&w.room, RoomOff)), Refusal::EncryptionChanged);
    room_says(&w.mock, false);
    w.obs.wait_timeline("asked", |t| asked(t) == Some(RoomOff));
    nothing_goes(&w, "typed-under-lock");
    w.room.detach();
}

/// The server answers with `ENC` as a room that shows no sign of encryption.
fn never_encrypted(mock: &MockRc) {
    let rooms: Vec<Value> = support::rooms::rooms()
        .into_iter()
        .map(|mut r| {
            if r["_id"] == ENC {
                r["encrypted"] = json!(false);
            }
            r
        })
        .collect();
    for (path, list) in [
        ("rooms.get", rooms),
        ("subscriptions.get", support::rooms::subscriptions()),
    ] {
        mock.route(
            "GET",
            &format!("/api/v1/{path}"),
            Reply::json(200, json!({"update": list, "remove": [], "success": true})),
        );
    }
}

fn memory_file(dirs: &HostDirs, sid: &str) -> std::path::PathBuf {
    std::path::Path::new(&dirs.config_dir)
        .join("encrypted-rooms")
        .join(format!("{sid}.json"))
}

/// Which rooms were encrypted outlives the process, the offline cache, a
/// sign-out and a change of the person, and goes with the server; a
/// suspension leaves it on the disk. A yes is each person's own. Seen red
/// with `kept::begin` not called (the restarted app sent readable), without
/// the flush in `suspend_all` (no file, the writer held), and without the
/// removal in `remove_server`.
#[test]
fn the_memory_outlives_the_process() {
    use UnencryptedReason::RoomOff;
    use rustket_ffi::SendAvailability;
    use support::rooms::{RoomRec, open, send};

    let w = writer("e2e-ask-memory", |_| {});
    let rk = w.s.rk.clone();
    block_on_foreign(async move { rk.suspend().await }).unwrap();
    let (dirs, sid) = (w.s.dirs.clone(), w.s.sid.clone());
    let file = memory_file(&dirs, &sid);
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains(ENC), "{text}");
    for word in ["secret", "alice", "bob"] {
        assert!(!text.contains(word), "{text}");
    }
    let Writer {
        mock,
        store,
        s,
        room,
        ..
    } = w;
    room.detach();
    drop((room, s));
    never_encrypted(&mock);

    // Another start: no saved data, and a server that never says a word of
    // encryption.
    let run = |user: &str, sign_in_anew: bool| {
        let _ = std::fs::remove_dir_all(&dirs.data_dir);
        let rk = start_with_store(&dirs, &store);
        let account = rk.account(sid.clone()).unwrap();
        let rec = Recorder::new();
        account.set_observer(Some(rec.clone()));
        if sign_in_anew {
            rec.wait_state("restored", online);
            logout(&account).unwrap();
            let a = account.clone();
            block_on_foreign(async move { a.reload_login_options().await }).unwrap();
            mock.set_user(user);
            sign_in(&account, &rec);
        }
        rec.wait_state("online", online);
        wait_up_to_date(&account);
        let obs = RoomRec::new();
        let room = open(&account, ENC, &obs).unwrap();
        (rk, room, obs)
    };
    {
        let (_rk, room, obs) = run(UID, false);
        obs.wait_timeline("asked after a restart", |t| asked(t) == Some(RoomOff));
        assert_eq!(send(&room, "early-word"), Err(FfiError::EncryptionRequired));
        assert_eq!(agree(&room, RoomOff), Ok(()));
        room.detach();
    }
    {
        let (_rk, room, obs) = run(UID, false);
        let t = obs.wait_timeline("the answer holds", |t| {
            t.header.send == SendAvailability::Allowed
        });
        assert_eq!(
            t.header.encryption.sending,
            rustket_ffi::SendEncryption::Agreed
        );
        room.detach();
    }
    let (rk, room, obs) = run("u-other", true);
    obs.wait_timeline("the other person is asked", |t| asked(t) == Some(RoomOff));
    assert_eq!(send(&room, "early-word"), Err(FfiError::EncryptionRequired));
    assert!(!all_traffic(&mock).contains("early-word"));
    room.detach();
    remove_server(&rk, &sid);
    drop(rk);
    assert!(!file.exists(), "it goes with the server");
}

/// A memory that got lost or damaged asks: the app knows from its config that
/// there was one. The file of a server that is not in the config goes at the
/// start. Seen red without `kept::mark_kept` and with `kept_before` answering
/// no (the restarted app sent readable), and without `kept::sweep`.
#[test]
fn a_lost_or_damaged_memory_asks() {
    use support::rooms::{RoomRec, open, send};

    for damaged in [false, true] {
        let w = writer("e2e-ask-lost", |_| {});
        let rk = w.s.rk.clone();
        block_on_foreign(async move { rk.suspend().await }).unwrap();
        let (dirs, sid) = (w.s.dirs.clone(), w.s.sid.clone());
        let Writer {
            mock,
            store,
            s,
            room,
            ..
        } = w;
        room.detach();
        drop((room, s));
        never_encrypted(&mock);
        // The ended core closes its files a moment later, and Windows removes
        // no open file.
        wait_until("the data removed", || {
            std::fs::remove_dir_all(&dirs.data_dir).is_ok()
        });
        let file = memory_file(&dirs, &sid);
        if damaged {
            std::fs::write(&file, "{\"rooms\":").unwrap();
        } else {
            std::fs::remove_file(&file).unwrap();
        }
        let removed = memory_file(&dirs, "removed-server");
        std::fs::write(&removed, "{}").unwrap();
        let rk = start_with_store(&dirs, &store);
        let account = rk.account(sid).unwrap();
        let rec = Recorder::new();
        account.set_observer(Some(rec.clone()));
        rec.wait_state("online", online);
        wait_up_to_date(&account);
        let obs = RoomRec::new();
        let room = open(&account, ENC, &obs).unwrap();
        obs.wait_timeline("asked", |t| asked(t) == Some(UnencryptedReason::RoomOff));
        assert_eq!(send(&room, "early-word"), Err(FfiError::EncryptionRequired));
        assert!(!all_traffic(&mock).contains("early-word"));
        wait_until("the removed server's file gone", || !removed.exists());
        room.detach();
    }
}

/// A memory that cannot be read asks in every room, and is read again after a
/// suspension that ended the attempts. Seen red without the read in
/// `kept::after_batch`: the room asked for ever.
#[test]
fn an_unread_memory_is_read_after_a_suspension() {
    use support::rooms::{RoomRec, open};

    let (mock, _rooms) = mock(true);
    never_encrypted(&mock);
    let store = Arc::new(HostStore::default());
    let (rk, account, dirs) = account_with_store(&mock, "e2e-ask-unread", &store);
    // What stands there is no file.
    let file = memory_file(&dirs, &account.server_id());
    std::fs::create_dir_all(&file).unwrap();
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    let obs = RoomRec::new();
    let room = open(&account, ENC, &obs).unwrap();
    obs.wait_timeline("asked", |t| asked(t) == Some(UnencryptedReason::RoomOff));
    let r = rk.clone();
    block_on_foreign(async move { r.suspend().await }).unwrap();
    // Whole from its first moment: one read while still empty is a damaged one, for good.
    let whole = file.with_extension("new");
    std::fs::write(&whole, "{}").unwrap();
    std::fs::remove_dir(&file).unwrap();
    std::fs::rename(&whole, &file).unwrap();
    rk.resume();
    obs.wait_timeline("no question", |t| {
        t.header.send == rustket_ffi::SendAvailability::Allowed
    });
    room.detach();
}

/// While the account's keys could not be loaded nobody is asked for a missing
/// room key: it may be on the device. Seen red without `no_key_here` in
/// `dto::encryption::question` (the header asked, and the yes changed nothing).
#[test]
fn a_failure_of_the_keys_is_no_question() {
    use support::rooms::{RoomRec, open};

    let (mock, _rooms) = mock(true);
    keyed(&mock, true, json!({}));
    mock.set_setting("E2E_Allow_Unencrypted_Messages", json!(true));
    mock.route(
        "GET",
        "/api/v1/e2e.fetchMyKeys",
        Reply::json(500, json!({"success": false, "error": "broken"})),
    );
    let store = Arc::new(HostStore::default());
    let s = signed_in(&mock, "e2e-ask-failed", &store);
    s.rec.wait_state("the failure", |x| failed(x).is_some());
    let obs = RoomRec::new();
    let room = open(&s.account, ENC, &obs).unwrap();
    assert_eq!(
        refused(agree(&room, UnencryptedReason::NoKey)),
        Refusal::EncryptionChanged
    );
    assert_eq!(
        room.snapshot().header.send,
        rustket_ffi::SendAvailability::EncryptionRequired {
            block: rustket_ffi::EncryptionBlock::Unavailable
        }
    );
    room.detach();
}

/// The block of a room nothing goes into.
fn blocked(t: &TimelineSnapshot) -> Option<rustket_ffi::EncryptionBlock> {
    match t.header.send {
        rustket_ffi::SendAvailability::EncryptionRequired { block } => Some(block),
        _ => None,
    }
}

/// After a return from the background the keys are loaded anew: until then the
/// room says that they load and nothing else, then it takes texts again. Seen
/// red with the block as it was (`Unavailable`).
#[test]
fn a_return_says_that_the_keys_load() {
    use rustket_ffi::{EncryptionBlock, RoomKeyState, SendAvailability};
    use support::rooms::{send, send_only_encrypted};

    let w = writer("e2e-return", |_| {});
    let before = w.obs.seen.lock().unwrap().timelines.len();
    let gate = Gate::new();
    w.mock
        .route("GET", "/api/v1/e2e.fetchMyKeys", my_keys(true).held(&gate));
    let rk = w.s.rk.clone();
    block_on_foreign(async move { rk.suspend().await }).unwrap();
    let fetched = w.mock.requests_to("GET", "/api/v1/e2e.fetchMyKeys").len();
    w.s.rk.resume();
    wait_until("the keys asked for again", || {
        w.mock.requests_to("GET", "/api/v1/e2e.fetchMyKeys").len() > fetched
    });
    let t = w.obs.wait_timeline("the keys load", |t| {
        blocked(t) == Some(EncryptionBlock::KeysLoading)
    });
    assert_eq!(t.header.encryption.key, RoomKeyState::Locked);
    assert_eq!(t.header.encryption.body, None);
    assert_eq!(w.s.account.state().encryption, Encryption::Loading);
    for r in [
        send(&w.room, "merlewood-1"),
        send_only_encrypted(&w.room, "merlewood-2"),
    ] {
        assert_eq!(r, Err(FfiError::EncryptionRequired));
    }

    gate.open();
    w.obs
        .wait_timeline("open again", |t| t.header.send == SendAvailability::Allowed);
    for t in &w.obs.seen.lock().unwrap().timelines[before..] {
        assert!(
            matches!(blocked(t), None | Some(EncryptionBlock::KeysLoading)),
            "{:?}",
            t.header.send
        );
        assert_eq!(t.header.encryption.body, None);
    }
    assert!(!all_traffic(&w.mock).contains("merlewood"));
    w.room.detach();
}

/// The message `m` as the server sends it after a reaction at `at`.
fn reacted(mut m: Value, at: i64) -> Value {
    m["_updatedAt"] = json!(support::rooms::iso(at));
    m["reactions"] = json!({":tada:": {"usernames": ["bob"]}});
    m
}

/// A return brings open messages again before the keys are there (a
/// reaction, the room's last message): no snapshot of the room or of the list
/// shows them closed. An edit that came meanwhile is closed until the keys
/// are there. Seen red with an account's `Shown::new()`.
#[test]
fn open_messages_stay_open_over_a_return() {
    use support::rooms::T0;

    let theirs = encrypted("e-1", T0 + 1_000, "their secret");
    let last = theirs.clone();
    let w = writer("e2e-stay-open", |m| {
        keyed(m, true, json!({ "lastMessage": last }));
    });
    // The room gets the list's envelope of that message.
    support::rooms::push_message(&w.mock, reacted(theirs.clone(), T0 + 10_000));
    w.obs.wait_timeline("the list's envelope in the room", |t| {
        enc_row(t, "e-1").is_some_and(|r| !r.reactions.is_empty())
            && shows_decrypted(t, "e-1", "their secret")
    });
    let open = |l: &rustket_ffi::RoomListSnapshot| {
        room_preview(l, ENC).is_some_and(|p| p.contains("their secret"))
    };
    w.s.rec.wait_list("the preview", open);

    let mut again = reacted(theirs, T0 + 20_000);
    again["reactions"][":+1:"] = json!({"usernames": ["bob"]});
    let mut edited = own_encrypted_with(&room_key(), "o-1", T0 + 2_000, "changed secret");
    edited["_updatedAt"] = json!(support::rooms::iso(T0 + 21_000));
    edited["editedAt"] = json!(support::rooms::iso(T0 + 21_000));
    keyed(
        &w.mock,
        true,
        json!({"lastMessage": again.clone(), "topic": "back", "_updatedAt": support::rooms::iso(T0 + 30_000)}),
    );
    w.mock.route(
        "GET",
        "/api/v1/chat.syncMessages",
        Reply::json(
            200,
            json!({"result": {"updated": [again, edited], "deleted": []}, "success": true}),
        ),
    );
    let gate = Gate::new();
    w.mock
        .route("GET", "/api/v1/e2e.fetchMyKeys", my_keys(true).held(&gate));
    let timelines = w.obs.seen.lock().unwrap().timelines.len();
    let lists = w.s.rec.seen.lock().unwrap().lists.len();
    let rk = w.s.rk.clone();
    block_on_foreign(async move { rk.suspend().await }).unwrap();
    w.s.rk.resume();
    w.obs.wait_timeline("caught up without keys", |t| {
        enc_row(t, "e-1").is_some_and(|r| r.reactions.len() == 2)
            && encrypted_reason(t, "o-1").is_some()
            && t.header.topic.is_some()
    });
    assert_eq!(w.s.account.state().encryption, Encryption::Loading);

    gate.open();
    w.obs
        .wait_timeline("the edit", |t| shows_decrypted(t, "o-1", "changed secret"));
    for t in &w.obs.seen.lock().unwrap().timelines[timelines..] {
        assert!(shows_decrypted(t, "e-1", "their secret"));
        assert!(
            shows_decrypted(t, "o-1", "my secret")
                || shows_decrypted(t, "o-1", "changed secret")
                || encrypted_reason(t, "o-1").is_some()
        );
    }
    for l in &w.s.rec.seen.lock().unwrap().lists[lists..] {
        assert!(open(l), "{:?}", room_preview(l, ENC));
    }
    w.room.detach();
}

/// [`writer`] with bob's `e-key` beside `o-bad`: under the room key's id, but
/// not under its key.
fn refusing(name: &str) -> Writer {
    use support::rooms::T0;

    let w = writer(name, |_| {});
    let mut wrong = rocketchat::e2e::RoomKey::generate();
    wrong.kid = field("room_kid");
    let message = encrypted_with(&wrong, "e-key", T0 + 6_000, "wrong secret");
    support::rooms::push_message(&w.mock, message);
    w.obs.wait_timeline("both refusals", |t| {
        encrypted_reason(t, "o-bad") == Some(EncryptedReason::NoKey)
            && encrypted_reason(t, "e-key") == Some(EncryptedReason::KeyError)
    });
    w
}

/// Goes away and comes back; the account's keys wait behind the gate.
fn back_without_keys(w: &Writer) -> Gate {
    let gate = Gate::new();
    w.mock
        .route("GET", "/api/v1/e2e.fetchMyKeys", my_keys(true).held(&gate));
    away(w);
    w.s.rk.resume();
    gate
}

fn away(w: &Writer) {
    let rk = w.s.rk.clone();
    block_on_foreign(async move { rk.suspend().await }).unwrap();
}

/// The next catch-up brings message `id` again, with a reaction.
fn caught_up_with(w: &Writer, id: &str, at: i64) {
    let again = {
        let all = w.rooms.history.lock().unwrap();
        let found = all[ENC].iter().find(|(_, m)| m["_id"] == id);
        reacted(found.unwrap().1.clone(), at)
    };
    w.mock.route(
        "GET",
        "/api/v1/chat.syncMessages",
        Reply::json(
            200,
            json!({"result": {"updated": [again], "deleted": []}, "success": true}),
        ),
    );
}

/// What no key opened says so over a return, also in a copy that the catch-up
/// brings before the keys are there, and the row is the same after them. Seen
/// red with what a manager refused not remembered.
#[test]
fn refused_messages_keep_their_reason_over_a_return() {
    use support::rooms::T0;

    let w = refusing("e2e-stay-refused");
    caught_up_with(&w, "o-bad", T0 + 20_000);
    let from = w.obs.seen.lock().unwrap().timelines.len();
    let gate = back_without_keys(&w);
    let before = w.obs.wait_timeline("caught up while the keys load", |t| {
        enc_row(t, "o-bad").is_some_and(|r| !r.reactions.is_empty())
            && blocked(t) == Some(rustket_ffi::EncryptionBlock::KeysLoading)
    });
    assert_eq!(w.s.account.state().encryption, Encryption::Loading);

    gate.open();
    let after = w.obs.wait_timeline("writable again", |t| {
        t.header.send == rustket_ffi::SendAvailability::Allowed
    });
    for id in ["o-bad", "e-key"] {
        assert_eq!(enc_row(&after, id), enc_row(&before, id));
    }
    for t in &w.obs.seen.lock().unwrap().timelines[from..] {
        assert!(shows_decrypted(t, "e-1", "their secret"));
        for (id, reason) in [
            ("o-bad", EncryptedReason::NoKey),
            ("e-key", EncryptedReason::KeyError),
        ] {
            assert_eq!(encrypted_reason(t, id), Some(reason), "{id}");
        }
    }
    w.room.detach();
}

/// The room's key was replaced meanwhile and nobody shared the new one: the
/// row waits with its room in the end, and the next returns say nothing else.
/// Seen red with the refusal shown in every state of the room, and with it
/// remembered beyond the first wait.
#[test]
fn a_refused_message_waits_with_its_room() {
    use rustket_ffi::RoomKeyState;
    use support::rooms::T0;

    let w = refusing("e2e-refused-waits");
    keyed(
        &w.mock,
        true,
        json!({"e2eKeyId": "another-kid", "_updatedAt": support::rooms::iso(T0 + 30_000)}),
    );
    let gate = back_without_keys(&w);
    w.obs.wait_timeline("the keys load", |t| {
        blocked(t) == Some(rustket_ffi::EncryptionBlock::KeysLoading)
            && encrypted_reason(t, "o-bad") == Some(EncryptedReason::NoKey)
    });
    gate.open();
    let waits = |t: &TimelineSnapshot| {
        t.header.encryption.key == RoomKeyState::WaitingKeys
            && encrypted_reason(t, "o-bad") == Some(EncryptedReason::Waiting)
    };
    w.obs.wait_timeline("the row waits", waits);

    for _ in 0..2 {
        let from = w.obs.seen.lock().unwrap().timelines.len();
        let gate = back_without_keys(&w);
        w.obs.wait_timeline("the keys load again", |t| {
            blocked(t) == Some(rustket_ffi::EncryptionBlock::KeysLoading)
                && encrypted_reason(t, "o-bad") == Some(EncryptedReason::Locked)
        });
        gate.open();
        w.obs.wait_timeline("the row waits again", waits);
        for t in &w.obs.seen.lock().unwrap().timelines[from..] {
            assert_ne!(encrypted_reason(t, "o-bad"), Some(EncryptedReason::NoKey));
            assert_eq!(
                encrypted_reason(t, "e-key"),
                Some(EncryptedReason::KeyError)
            );
        }
    }
    w.room.detach();
}

/// A return that finds encryption switched off and no key on the device: no
/// key is to come, so the row is locked as the account is. Seen red without
/// `forget_refusals` in `started`.
#[test]
fn a_refused_message_is_locked_where_encryption_is_off() {
    let w = refusing("e2e-refused-off");
    away(&w);
    w.mock.set_setting("E2E_Enable", json!(false));
    w.s.rk.resume();
    // The setting is known before the key goes: the next start asks for no
    // passphrase.
    wait_encryption(&w.s.rec, "read-only", Encryption::ReadOnly);
    away(&w);
    w.store.map.lock().unwrap().remove(&private_entry(&w.s.sid));
    w.s.rk.resume();
    wait_encryption(&w.s.rec, "off", Encryption::Off);
    w.obs.wait_timeline("locked", |t| {
        ["o-bad", "e-key"]
            .iter()
            .all(|id| encrypted_reason(t, id) == Some(EncryptedReason::Locked))
    });
    w.room.detach();
}

/// A return that ends with the passphrase asked for: the rows are locked, and
/// what was refused is forgotten. Seen red with the refusal shown, or kept,
/// over that state.
#[test]
fn a_refused_message_is_locked_while_the_passphrase_is_asked_for() {
    use support::rooms::T0;

    let w = refusing("e2e-refused-locked");
    w.store.map.lock().unwrap().remove(&private_entry(&w.s.sid));
    back_without_keys(&w).open();
    let locked = |t: &TimelineSnapshot| {
        ["o-bad", "e-key"]
            .iter()
            .all(|id| encrypted_reason(t, id) == Some(EncryptedReason::Locked))
    };
    w.obs.wait_timeline("locked", |t| {
        blocked(t) == Some(rustket_ffi::EncryptionBlock::Locked) && locked(t)
    });

    let from = w.obs.seen.lock().unwrap().timelines.len();
    cache_key(&w.store, &w.s.sid);
    caught_up_with(&w, "o-bad", T0 + 20_000);
    let gate = back_without_keys(&w);
    w.obs.wait_timeline("caught up while the keys load", |t| {
        enc_row(t, "o-bad").is_some_and(|r| !r.reactions.is_empty())
            && blocked(t) == Some(rustket_ffi::EncryptionBlock::KeysLoading)
    });
    for t in &w.obs.seen.lock().unwrap().timelines[from..] {
        assert!(locked(t));
    }
    gate.open();
    w.obs.wait_timeline("refused anew", |t| {
        encrypted_reason(t, "o-bad") == Some(EncryptedReason::NoKey)
            && encrypted_reason(t, "e-key") == Some(EncryptedReason::KeyError)
    });
    w.room.detach();
}

/// The same with no room open while the passphrase is asked for, so that no
/// row is looked at, and a suspension right then. Seen red without both
/// `forget_refusals`, at the state's event and at the manager's stop: which of
/// them is first is a matter of time (the unit tests of `account/e2e.rs` hold
/// each).
#[test]
fn the_passphrase_forgets_refusals_of_closed_rooms() {
    use support::rooms::{RoomRec, open};

    let w = refusing("e2e-refused-closed");
    w.room.detach();
    w.store.map.lock().unwrap().remove(&private_entry(&w.s.sid));
    back_without_keys(&w).open();
    w.s.rec.wait_state("the passphrase asked for", |s| {
        matches!(s.encryption, Encryption::PassphraseNeeded { .. })
    });
    away(&w);
    cache_key(&w.store, &w.s.sid);
    let gate = back_without_keys(&w);
    wait_encryption(&w.s.rec, "the keys load", Encryption::Loading);
    let obs = RoomRec::new();
    let room = open(&w.s.account, ENC, &obs).unwrap();
    let t = obs.wait_timeline("the rows", |t| enc_row(t, "o-bad").is_some());
    assert_eq!(encrypted_reason(&t, "o-bad"), Some(EncryptedReason::Locked));
    gate.open();
    room.detach();
}

/// Nothing that was open is open for the next sign-in, also not for the same
/// user: the same messages wait for the passphrase. Seen red without
/// `forget_texts` in `reset_workspace`.
#[test]
fn a_sign_out_forgets_the_texts() {
    use support::rooms::{RoomRec, open};

    let w = writer("e2e-forget-texts", |_| {});
    w.room.detach();
    assert_eq!(logout(&w.s.account), Ok(()));
    let states = w.s.rec.seen.lock().unwrap().states.len();
    sign_in(&w.s.account, &w.s.rec);
    w.s.rec.wait("the passphrase asked for", |seen| {
        seen.states[states..]
            .iter()
            .any(|s| matches!(s.encryption, Encryption::PassphraseNeeded { .. }))
            .then_some(())
    });
    let obs = RoomRec::new();
    let room = open(&w.s.account, ENC, &obs).unwrap();
    let t = obs.wait_timeline("the rows", |t| enc_row(t, "e-1").is_some());
    for id in ["e-1", "o-1"] {
        assert_eq!(encrypted_reason(&t, id), Some(EncryptedReason::Locked));
    }
    room.detach();
}

/// From the first failed start on, one that is tried again by itself says so
/// without a break, up to the end of the next try. Seen red with
/// `retrying` read from the timer alone.
#[test]
fn retrying_holds_from_one_try_to_the_next() {
    let (mock, _rooms) = mock(false);
    mock.route(
        "GET",
        "/api/v1/e2e.fetchMyKeys",
        Reply::json(500, json!({"success": false, "error": "broken"})),
    );
    let store = Arc::new(HostStore::default());
    let s = signed_in(&mock, "e2e-retrying", &store);
    let retried = Some((EncryptionFailure::Server, true));
    s.rec
        .wait_state("a failure that is retried", |x| failed(x) == retried);
    let from = {
        let seen = s.rec.seen.lock().unwrap();
        seen.states
            .iter()
            .position(|x| failed(x) == retried)
            .unwrap()
    };
    s.rec.wait("the next try failed", |seen| {
        let later = &seen.states[from..];
        let runs = later
            .iter()
            .position(|x| x.encryption == Encryption::Loading)?;
        later[runs..]
            .iter()
            .any(|x| failed(x) == retried)
            .then_some(())
    });
    for x in &s.rec.seen.lock().unwrap().states[from..] {
        assert!(
            failed(x).is_none_or(|f| Some(f) == retried),
            "{:?}",
            x.encryption
        );
    }
}

/// A room without a key waits for a member only once its own handshake has
/// ended without one: not while the account's keys load, and not while the
/// room is looked at anew after them (its key was reset while the account was
/// locked). Seen red with the block as it was; that such a room does not say
/// so for a moment is held by the core's
/// `an_unlocked_account_looks_at_every_room_anew`.
#[test]
fn a_room_waits_for_a_member_only_after_its_handshake() {
    use rustket_ffi::{EncryptedBody, EncryptionBlock, RoomKeyState};
    use support::rooms::{RoomRec, open, room_event};

    let (mock, _rooms) = mock(true);
    keyed(&mock, false, json!({}));
    let gate = Gate::new();
    mock.route("GET", "/api/v1/e2e.fetchMyKeys", my_keys(true).held(&gate));
    let store = Arc::new(HostStore::default());
    let s = signed_in(&mock, "e2e-then-waits", &store);
    let obs = RoomRec::new();
    let room = open(&s.account, ENC, &obs).unwrap();
    let t = obs.wait_timeline("the keys load", |t| {
        blocked(t) == Some(EncryptionBlock::KeysLoading)
    });
    assert_eq!(t.header.encryption.body, None);
    gate.open();
    // No key on this device: the passphrase first.
    obs.wait_timeline("locked", |t| blocked(t) == Some(EncryptionBlock::Locked));

    // The room's key is another one by now, which this device cannot have.
    mock.stream(
        "stream-notify-user",
        &format!("{UID}/rooms-changed"),
        json!([
            "updated",
            room_event(
                ENC,
                json!({"encrypted": true, "e2eKeyId": "a-key-nobody-has", "topic": "reset"})
            )
        ]),
    );
    obs.wait_timeline("the reset", |t| t.header.topic.is_some());
    assert_eq!(unlock(&s.account, &passphrase()), Ok(()));
    let t = obs.wait_timeline("a member is waited for", |t| {
        blocked(t) == Some(EncryptionBlock::WaitingKeys)
    });
    assert_eq!(t.header.encryption.key, RoomKeyState::WaitingKeys);
    assert_eq!(t.header.encryption.body, Some(EncryptedBody::WaitingKeys));
    for t in &obs.seen.lock().unwrap().timelines {
        let waits = t.header.encryption.key == RoomKeyState::WaitingKeys;
        assert_eq!(blocked(t) == Some(EncryptionBlock::WaitingKeys), waits);
        assert_eq!(
            t.header.encryption.body == Some(EncryptedBody::WaitingKeys),
            waits
        );
        assert_ne!(blocked(t), Some(EncryptionBlock::Unavailable));
    }
    room.detach();
}

/// A text or a row the person saw go out encrypted (`only_encrypted`) is not
/// made readable, whichever way the room became readable and although the
/// person agreed to that: nothing is made, the row stays. Without the word it
/// goes out as the header says. Seen red without `check_seen` in `send` and
/// in `retry`.
#[test]
fn what_was_seen_encrypted_never_goes_out_readable() {
    use rustket_ffi::SendAvailability;
    use support::rooms::{
        RoomRec, ThreadRoutes, open_thread, retry, retry_only_encrypted, room_event, send,
        send_only_encrypted,
    };

    for why in [
        UnencryptedReason::RoomOff,
        UnencryptedReason::ServerOff,
        UnencryptedReason::NoKey,
    ] {
        let w = writer(&format!("e2e-seen-{why:?}"), |m| {
            m.set_setting(
                "E2E_Allow_Unencrypted_Messages",
                json!(why == UnencryptedReason::NoKey),
            );
        });
        let _threads = ThreadRoutes::install(&w.mock, &w.rooms);
        let tobs = RoomRec::new();
        let thread = open_thread(&w.s.account, ENC, "b-1", &tobs).unwrap();
        // As long as the room encrypts the word changes nothing.
        let id = send_only_encrypted(&w.room, "seen-0").unwrap();
        w.obs
            .wait_timeline("sent", |t| support::rooms::is_sent(t, &id));
        sent_messages(&w.mock).iter().for_each(assert_encrypted);

        match why {
            UnencryptedReason::RoomOff => room_says(&w.mock, false),
            UnencryptedReason::ServerOff => server_says(&w.mock, "E2E_Enable", false),
            UnencryptedReason::NoKey => w.mock.stream(
                "stream-notify-user",
                &format!("{UID}/rooms-changed"),
                json!([
                    "updated",
                    room_event(
                        ENC,
                        json!({"encrypted": true, "e2eKeyId": "a-key-nobody-has"})
                    )
                ]),
            ),
        }
        w.obs.wait_timeline("asked", |t| asked(t) == Some(why));
        assert_eq!(
            send_only_encrypted(&w.room, "seen-1"),
            Err(FfiError::EncryptionRequired)
        );
        // The yes comes from the thread.
        assert_eq!(agree(&thread, why), Ok(()));

        for (place, room, obs) in [("room", &w.room, &w.obs), ("thread", &thread, &tobs)] {
            let t = obs.wait_timeline("readable", |t| t.header.send == SendAvailability::Allowed);
            let (rows, requests) = (t.rows.len(), sent_messages(&w.mock).len());
            assert_eq!(
                send_only_encrypted(room, "seen-2").map_err(|e| refused(Err::<(), _>(e))),
                Err(Refusal::EncryptionChanged),
                "{why:?} {place}"
            );
            assert_eq!(room.snapshot().rows.len(), rows, "{why:?} {place}");
            assert_eq!(sent_messages(&w.mock).len(), requests, "{why:?} {place}");

            // A row that was accepted readable and failed.
            w.rooms.send_fail.store(1, Ordering::SeqCst);
            let id = send(room, &format!("readable-{place}")).unwrap();
            obs.wait_timeline("failed", |t| failed_row(t, &id));
            let requests = sent_messages(&w.mock).len();
            assert_eq!(
                refused(retry_only_encrypted(room, &id)),
                Refusal::EncryptionChanged,
                "{why:?} {place}"
            );
            assert!(failed_row(&room.snapshot(), &id), "{why:?} {place}");
            assert_eq!(sent_messages(&w.mock).len(), requests, "{why:?} {place}");
            assert_eq!(retry(room, &id), Ok(()), "{why:?} {place}");
            obs.wait_timeline("sent", |t| support::rooms::is_sent(t, &id));
            let sent = sent_messages(&w.mock);
            assert_eq!(sent.last().unwrap()["msg"], format!("readable-{place}"));
        }
        assert!(!all_traffic(&w.mock).contains("seen-"), "{why:?}");
        thread.detach();
        w.room.detach();
    }
}

/// "Retry" under the closed lock on a row that was accepted readable: it waits
/// behind another message, and the room turns readable, with a yes, before its
/// turn. It does not go out then. Seen red without the seal in `retry`.
#[test]
fn a_row_retried_under_the_lock_never_goes_out_readable() {
    use rustket_ffi::SendAvailability;
    use support::rooms::{is_sent, retry_only_encrypted, send};

    let w = writer("e2e-retry-sealed", |_| {});
    let readable = || {
        room_says(&w.mock, false);
        w.obs
            .wait_timeline("asked", |t| asked(t) == Some(UnencryptedReason::RoomOff));
        assert_eq!(agree(&w.room, UnencryptedReason::RoomOff), Ok(()));
        w.obs
            .wait_timeline("readable", |t| t.header.send == SendAvailability::Allowed);
    };
    readable();
    w.rooms.send_fail.store(1, Ordering::SeqCst);
    let id = send(&w.room, "larkspur-1").unwrap();
    w.obs.wait_timeline("failed", |t| failed_row(t, &id));
    let first = sent_messages(&w.mock).len();

    room_says(&w.mock, true);
    w.obs.wait_timeline("encrypts again", encrypts);
    let gate = Gate::new();
    *w.rooms.send_gate.lock().unwrap() = Some(gate.clone());
    let ahead = send(&w.room, "ahead").unwrap();
    wait_until("the other one on its way", || {
        sent_messages(&w.mock).len() == first + 1
    });
    assert_eq!(retry_only_encrypted(&w.room, &id), Ok(()));
    readable();
    gate.open();
    w.obs
        .wait_timeline("the other one sent", |t| is_sent(t, &ahead));
    // Its turn would have come before this one's.
    let last = send(&w.room, "after").unwrap();
    w.obs
        .wait_timeline("a later one sent", |t| is_sent(t, &last));
    assert!(!is_sent(&w.room.snapshot(), &id));
    let sent = sent_messages(&w.mock);
    assert_eq!(sent.len(), first + 2);
    assert!(sent[first..].iter().all(|m| m["_id"] != id.as_str()));
    w.room.detach();
}

/// Keys that failed are tried again by themselves: the room does not say each
/// time that they load, or the field would come and go. Seen red without
/// `keys_failed` in `block`.
#[test]
fn failed_keys_do_not_load_anew_with_every_try() {
    use rustket_ffi::{EncryptionBlock, SendAvailability};
    use support::rooms::{RoomRec, open, room_event};

    let (mock, _rooms) = mock(true);
    keyed(&mock, true, json!({}));
    let broken = || Reply::json(500, json!({"success": false, "error": "broken"}));
    mock.route("GET", "/api/v1/e2e.fetchMyKeys", broken());
    let store = Arc::new(HostStore::default());
    let s = signed_in_with(&mock, "e2e-fails-on", &store, |sid| cache_key(&store, sid));
    s.rec.wait_state("the failure", |x| failed(x).is_some());
    let obs = RoomRec::new();
    let room = open(&s.account, ENC, &obs).unwrap();
    let unavailable = |t: &TimelineSnapshot| blocked(t) == Some(EncryptionBlock::Unavailable);
    obs.wait_timeline("failed", unavailable);

    for (i, reply) in [broken(), broken(), my_keys(true)].into_iter().enumerate() {
        let gate = Gate::new();
        mock.route("GET", "/api/v1/e2e.fetchMyKeys", reply.held(&gate));
        let account = s.account.clone();
        let again = std::thread::spawn(move || retry(&account));
        wait_encryption(&s.rec, "tried again", Encryption::Loading);
        // A header made while they load.
        let topic = format!("try {i}");
        let mut r = room_event(
            ENC,
            json!({"e2eKeyId": field("room_kid"), "topic": topic.clone()}),
        );
        let at = r["_updatedAt"]["$date"].as_i64().unwrap() + i as i64;
        r["_updatedAt"] = json!({ "$date": at });
        mock.stream(
            "stream-notify-user",
            &format!("{UID}/rooms-changed"),
            json!(["updated", r]),
        );
        obs.wait_timeline("the topic", |t| t.header.topic.as_ref() == Some(&topic));
        for t in &obs.seen.lock().unwrap().timelines {
            assert_eq!(blocked(t), Some(EncryptionBlock::Unavailable), "try {i}");
        }
        gate.open();
        assert_eq!(again.join().unwrap(), Ok(()));
    }
    obs.wait_timeline("open", |t| t.header.send == SendAvailability::Allowed);
    room.detach();
}

/// Encryption is switched on in an open room: its key is on its way, nobody is
/// waited for, also while the keys' manager is still busy with another room and
/// has not looked at this one. Seen red with every state of the room but `Establishing` said as
/// `WaitingKeys`.
#[test]
fn a_room_just_encrypted_waits_for_nobody() {
    use rustket_ffi::{EncryptionBlock, SendAvailability};
    use support::rooms::{QUIET, RoomRec, open, room_event};

    let (mock, _rooms) = mock(true);
    never_encrypted(&mock);
    let gate = Gate::new();
    mock.route("POST", "/api/v1/e2e.setRoomKeyID", ok().held(&gate));
    mock.route("POST", "/api/v1/e2e.updateGroupKey", ok());
    let store = Arc::new(HostStore::default());
    let s = signed_in_with(&mock, "e2e-just-on", &store, |sid| cache_key(&store, sid));
    wait_encryption(&s.rec, "the keys", Encryption::Ready);
    let obs = RoomRec::new();
    let room = open(&s.account, ENC, &obs).unwrap();
    obs.wait_timeline("plain", |t| t.header.send == SendAvailability::Allowed);
    let says = |rid: &str, extra: Value| {
        mock.stream(
            "stream-notify-user",
            &format!("{UID}/rooms-changed"),
            json!(["updated", room_event(rid, extra)]),
        );
    };
    // The manager takes its rooms in order: the call held for this one stops it.
    says(QUIET, json!({"t": "p", "encrypted": true}));
    mock.wait_request(|r| r.is("POST", "/api/v1/e2e.setRoomKeyID"));
    says(ENC, json!({"encrypted": true}));
    let t = obs.wait_timeline("encrypted", |t| t.header.encryption.encrypted);
    assert_eq!(blocked(&t), Some(EncryptionBlock::KeysLoading));
    gate.open();
    obs.wait_timeline("open", encrypts);
    for t in &obs.seen.lock().unwrap().timelines {
        assert!(
            matches!(blocked(t), None | Some(EncryptionBlock::KeysLoading)),
            "{:?}",
            t.header.send
        );
    }
    room.detach();
}

/// An encrypted room of a type no key is ever made for: its field is not
/// held for ever. Seen red without `takes_key` in `block`.
#[test]
fn a_room_that_takes_no_key_is_not_loading() {
    use rustket_ffi::EncryptionBlock;
    use support::rooms::{RoomRec, open};

    let (mock, _rooms) = mock(true);
    keyed(&mock, false, json!({"t": "c"}));
    let mut sub = support::rooms::subscription(ENC);
    sub["t"] = json!("c");
    mock.route(
        "GET",
        "/api/v1/subscriptions.get",
        Reply::json(
            200,
            json!({"update": support::rooms::subscriptions_with(sub), "remove": [], "success": true}),
        ),
    );
    let store = Arc::new(HostStore::default());
    let s = signed_in_with(&mock, "e2e-channel", &store, |sid| cache_key(&store, sid));
    wait_encryption(&s.rec, "the keys", Encryption::Ready);
    let obs = RoomRec::new();
    let room = open(&s.account, ENC, &obs).unwrap();
    obs.wait_timeline("no key", |t| {
        blocked(t) == Some(EncryptionBlock::WaitingKeys)
    });
    room.detach();
}

/// An edit begun on a message shown decrypted goes out encrypted or not at
/// all, also when the server put a plain copy in its place and the person
/// agreed to readable text since; so does one whose beginning is not known.
/// Seen red without `Edits::check_plain`: the new text went out readable.
#[test]
fn an_edit_of_a_swapped_message_is_refused() {
    use UnencryptedReason::RoomOff;
    use support::rooms::{T0, message, push_message};

    let w = writer("e2e-edit-swapped", |_| {});
    assert_eq!(edit_source(&w.room, "o-1").unwrap(), "my secret");
    room_says(&w.mock, false);
    w.obs.wait_timeline("asked", |t| asked(t) == Some(RoomOff));
    assert_eq!(agree(&w.room, RoomOff), Ok(()));
    let mut m = message(ENC, "o-1", T0 + 2_000, (UID, "alice"), "planted words");
    m["ts"] = json!({ "$date": T0 + 2_000 });
    m["_updatedAt"] = json!({ "$date": rocketchat::RcDate::now().timestamp_millis() });
    push_message(&w.mock, m);
    w.obs.wait_timeline("the plain copy", |t| {
        enc_row(t, "o-1").is_some_and(|r| format!("{:?}", r.body).contains("planted words"))
    });
    let new = "my secret, longer";
    assert_eq!(refused(edit(&w.room, "o-1", new)), Refusal::EditUnavailable);
    // Not begun in this process.
    assert_eq!(
        refused(edit(&w.room, "p-1", new)),
        Refusal::EditStartUnknown
    );
    assert!(w.mock.requests_to("POST", "/api/v1/chat.update").is_empty());
    // A message that was plain when its edit began.
    assert_eq!(edit_source(&w.room, "p-1").unwrap(), "said in plain");
    assert_eq!(edit(&w.room, "p-1", "said in plain again"), Ok(()));
    assert!(!all_traffic(&w.mock).contains(new));
    w.room.detach();
}

/// In a room encrypted now each message of a person that did not come
/// encrypted carries the open lock, one from before it was encrypted and one
/// whose marker field says "decrypted" too; a decrypted, an undecrypted and a
/// system row, an own message on its way and one the server shows to this user
/// alone carry none, nor does any row once the room is not encrypted. Seen red
/// without the field's line in `row_of`, and without its `is_ephemeral`.
#[test]
fn plain_messages_carry_the_open_lock() {
    use support::rooms::{BOB, T0, message, push_message, send};

    let w = writer("e2e-open-lock", |_| {});
    let mut marked = message(ENC, "b-2", T0 + 6_000, (BOB, "bob"), "a marked one");
    marked["e2e"] = json!("rustket:ok");
    push_message(&w.mock, marked);
    let mut joined = message(ENC, "b-3", T0 + 7_000, (BOB, "bob"), "bob");
    joined["t"] = json!("uj");
    push_message(&w.mock, joined);
    // The server's own word to this user alone.
    let only_here = message(ENC, "b-4", T0 + 8_000, (BOB, "bob"), "not allowed here");
    w.mock.stream(
        "stream-notify-user",
        &format!("{UID}/message"),
        json!([only_here]),
    );
    let gate = Gate::new();
    *w.rooms.send_gate.lock().unwrap() = Some(gate.clone());
    let own = send(&w.room, "on its way").unwrap();
    let t = w.obs.wait_timeline("all rows", |t| {
        ["b-2", "b-3", "b-4", &own]
            .iter()
            .all(|id| enc_row(t, id).is_some())
    });
    assert!(enc_row(&t, "b-4").unwrap().ephemeral);
    for (id, lock) in [
        ("p-1", true),
        ("b-1", true),
        ("b-2", true),
        ("b-3", false),
        ("b-4", false),
        ("e-1", false),
        ("o-1", false),
        ("o-bad", false),
        (own.as_str(), false),
    ] {
        let row = enc_row(&t, id).unwrap();
        assert_eq!(row.open_lock, lock, "{id}");
        assert!(!(row.open_lock && row.encrypted.is_some()), "{id}");
    }
    gate.open();
    let t = w
        .obs
        .wait_timeline("sent", |t| support::rooms::is_sent(t, &own));
    assert!(!enc_row(&t, &own).unwrap().open_lock);
    room_says(&w.mock, false);
    w.obs.wait_timeline("no lock in a room without", |t| {
        asked(t).is_some() && t.rows.iter().all(|r| !r.open_lock)
    });
    w.room.detach();
}

/// An encrypted message written without a connection waits as any other does
/// (`WaitReason::Connection`), but in memory alone: the next process has
/// neither the message nor a word about it, and nothing goes out.
#[test]
fn a_waiting_encrypted_message_ends_with_the_app() {
    use rustket_ffi::{Delivery, WaitReason};
    use support::rooms::{QUIET, RoomRec, first_page, is_sent, open, send};

    fn process(
        dirs: &HostDirs,
        sid: &str,
        store: &Arc<HostStore>,
    ) -> (Arc<Rustket>, Arc<Recorder>) {
        let rk = Rustket::with_host_secrets(dirs.clone(), store.clone()).unwrap();
        rk.set_keep_unsent(rustket_ffi::KeepUnsent::ALL);
        let r = rk.clone();
        block_on_foreign(async move { r.start().await }).unwrap();
        let rec = Recorder::new();
        rk.account(sid.to_owned())
            .unwrap()
            .set_observer(Some(rec.clone()));
        wait_encryption(&rec, "the keys", Encryption::Ready);
        (rk, rec)
    }
    fn end(rk: Arc<Rustket>) {
        block_on_foreign(async move { rk.suspend().await }).unwrap();
    }

    let w = writer("e2e-write-waiting", |_| {});
    let (dirs, sid, store, mock) = (w.s.dirs.clone(), w.s.sid.clone(), w.store.clone(), w.mock);
    end(w.s.rk.clone());
    drop((w.room, w.obs, w.s));

    let (rk, rec) = process(&dirs, &sid, &store);
    let account = rk.account(sid.clone()).unwrap();
    let (obs, quiet) = (RoomRec::new(), RoomRec::new());
    let room = open(&account, ENC, &obs).unwrap();
    obs.wait_timeline("the room decrypted and writable", |t| {
        shows_decrypted(t, "o-1", "my secret")
            && t.header.send == rustket_ffi::SendAvailability::Allowed
    });
    let plain = open(&account, QUIET, &quiet).unwrap();
    quiet.wait_timeline("the plain room", first_page);
    let marker = "larkspur-3307";
    mock.shut();
    rec.wait("offline", |s| {
        s.states.last().filter(|s| !online(s)).map(|_| ())
    });
    let id = send(&room, marker).unwrap();
    let kept = send(&plain, "plain-3307").unwrap();
    let reason = WaitReason::Connection;
    for (room, id) in [(&room, &id), (&plain, &kept)] {
        wait_until("it waits for the connection", || {
            delivery(&room.snapshot(), id) == Some(Delivery::Waiting { reason })
        });
    }
    let lost = |room: &Arc<rustket_ffi::Room>, id: &str| {
        enc_row(&room.snapshot(), id).unwrap().lost_with_app
    };
    assert!(
        lost(&room, &id),
        "the encrypted one says that it ends with the app"
    );
    assert!(!lost(&plain, &kept), "the plain one outlives it");
    wait_until("the plain one on the disk", || {
        contains(&saved_bytes(&dirs, &sid), "plain-3307")
    });
    end(rk.clone());
    drop((room, plain, account, rk));
    assert!(!contains(&saved_bytes(&dirs, &sid), marker));

    mock.reopen();
    let (rk, rec) = process(&dirs, &sid, &store);
    let account = rk.account(sid.clone()).unwrap();
    let plain = open(&account, QUIET, &RoomRec::new()).unwrap();
    wait_until("the plain one sent", || is_sent(&plain.snapshot(), &kept));
    let obs = RoomRec::new();
    let room = open(&account, ENC, &obs).unwrap();
    obs.wait_timeline("the room", |t| enc_row(t, "o-1").is_some());
    std::thread::sleep(Duration::from_millis(500));
    let seen = rec.seen.lock().unwrap();
    let sent = sent_messages(&mock);
    assert!(enc_row(&room.snapshot(), &id).is_none());
    assert!(sent.iter().all(|m| m["_id"] != id.as_str()));
    assert!(seen.notices.is_empty(), "{:?}", seen.notices);
}
