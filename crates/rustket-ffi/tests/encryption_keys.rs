//! What a person does with the encryption keys themselves (`docs/mobile.md`,
//! "Changing the keys"): the passphrase's rules and change, the reset of the
//! own keys, a room's switch and the reset of its key, new encrypted rooms.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::sync::Arc;
use std::time::Duration;

use rocketchat::e2e::PrivateKeyEnvelope;
use rustket_core::ServerId;
use rustket_core::e2e::passphrase::passphrase_acceptable;
use rustket_core::e2e::{pending_passphrase_secret, private_key_secret};
use rustket_core::secrets::SERVICE;
use rustket_ffi::{
    Account, AccountSnapshot, AuthRejection, CredentialFactor, Encryption, FfiError, HostDirs,
    NewRoom, PassphraseRuleKind, Refusal, Room, RoomEncryption, Rustket, SignedOutReason,
};
use serde_json::{Value, json};
use support::account::*;
use support::mock_rc::{Gate, MockRc, Reply, UID, fixture};
use support::rooms::{ENC, MAIN, RoomRec, RoomsMock, open};
use support::{block_on_foreign, proxied};

/// Key generation and PBKDF2 run unoptimised in the test build.
const KEYS_WAIT: Duration = Duration::from_secs(120);

/// A passphrase that meets every rule (a test value, not a secret).
const NEW: &str = "Quillmore-Harbour-7731-Lantern-Fig";

fn interop() -> Value {
    serde_json::from_str(&fixture("e2e/webcrypto_interop.json")).unwrap()
}

fn field(name: &str) -> String {
    interop()[name].as_str().unwrap().to_owned()
}

/// The interop backup's passphrase.
fn passphrase() -> String {
    field("node_backup_password")
}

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

/// The permissions this file needs, granted to `user` unless `except`
/// names them.
fn permissions(mock: &MockRc, except: &[&str]) {
    let list: Vec<Value> = [
        "create-c",
        "create-p",
        "create-d",
        "edit-room",
        "toggle-room-e2e-encryption",
    ]
    .into_iter()
    .map(|id| {
        let roles = if except.contains(&id) {
            json!(["admin"])
        } else {
            json!(["admin", "user"])
        };
        json!({"_id": id, "roles": roles, "_updatedAt": "2026-01-01T00:00:00.000Z"})
    })
    .collect();
    mock.route(
        "GET",
        "/api/v1/permissions.listAll",
        Reply::json(200, json!({"update": list, "remove": [], "success": true})),
    );
}

/// The mock with the test rooms, E2E on, the key routes and the
/// permissions; `keys`: the server holds the interop key pair.
fn mock(keys: bool) -> (MockRc, Arc<RoomsMock>) {
    let mock = MockRc::start();
    let rooms = RoomsMock::install(&mock);
    mock.set_setting("E2E_Enable", json!(true));
    mock.route("GET", "/api/v1/e2e.fetchMyKeys", my_keys(keys));
    mock.route("POST", "/api/v1/e2e.setUserPublicAndPrivateKeys", ok());
    mock.route("POST", "/api/v1/e2e.requestSubscriptionKeys", ok());
    mock.route("POST", "/api/v1/e2e.setRoomKeyID", ok());
    mock.route("POST", "/api/v1/e2e.updateGroupKey", ok());
    mock.route("POST", "/api/v1/e2e.resetRoomKey", ok());
    mock.route("POST", "/api/v1/rooms.saveRoomSettings", ok());
    permissions(&mock, &[]);
    (mock, rooms)
}

struct Signed {
    _rk: Arc<Rustket>,
    account: Arc<Account>,
    rec: Arc<Recorder>,
    sid: String,
    dirs: HostDirs,
}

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
        _rk: rk,
        account,
        rec,
        sid,
        dirs,
    }
}

/// Signed in with the interop key cached: `Ready` without a passphrase.
fn ready(mock: &MockRc, name: &str, store: &Arc<HostStore>) -> Signed {
    let s = signed_in_with(mock, name, store, |sid| cache_key(store, sid));
    wait_encryption(&s.rec, "the keys", Encryption::Ready);
    s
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

fn kept(dirs: &HostDirs, sid: &str) -> Vec<String> {
    rustket_core::AppConfig::load(std::path::Path::new(&dirs.config_dir))
        .unwrap()
        .server(&ServerId(sid.to_owned()))
        .map(|e| e.e2e_kept_passphrases.clone())
        .unwrap_or_default()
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

/// Waits until the latest state meets `pred`.
fn last_state(rec: &Recorder, what: &str, pred: impl Fn(&AccountSnapshot) -> bool) {
    rec.wait(what, |x| x.states.last().filter(|st| pred(st)).cloned());
}

fn refused(r: Result<impl std::fmt::Debug, FfiError>) -> Refusal {
    match r {
        Err(FfiError::Refused { refusal }) => refusal,
        other => panic!("not a refusal: {other:?}"),
    }
}

fn change(account: &Arc<Account>, p: &str) -> Result<(), FfiError> {
    let (a, p) = (account.clone(), p.to_owned());
    block_on_foreign(async move { a.encryption_change_passphrase(p).await })
}

fn reset(
    account: &Arc<Account>,
    factor: CredentialFactor,
    proof: Option<&str>,
) -> Result<(), FfiError> {
    let (a, proof) = (account.clone(), proof.map(str::to_owned));
    block_on_foreign(async move { a.encryption_reset_keys(factor, proof).await })
}

fn unlock(account: &Arc<Account>, p: &str) -> Result<(), FfiError> {
    let (a, p) = (account.clone(), p.to_owned());
    block_on_foreign(async move { a.encryption_unlock(p).await })
}

fn uploads(mock: &MockRc) -> Vec<Value> {
    mock.requests_to("POST", "/api/v1/e2e.setUserPublicAndPrivateKeys")
        .iter()
        .map(|r| r.json())
        .collect()
}

fn resets(mock: &MockRc) -> usize {
    mock.requests_to("POST", "/api/v1/users.resetE2EKey").len()
}

fn all_traffic(mock: &MockRc) -> String {
    let mut out = String::new();
    for r in mock.requests() {
        out.push_str(&format!("{} {}?{} {}\n", r.method, r.path, r.query, r.body));
        for (k, v) in &r.headers {
            out.push_str(&format!("{k}: {v}\n"));
        }
    }
    for (_, f) in mock.ddp_frames() {
        out.push_str(&f.to_string());
        out.push('\n');
    }
    out
}

/// Every file under `dir`, read whole.
fn files_under(dir: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let mut todo = vec![std::path::PathBuf::from(dir)];
    while let Some(d) = todo.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                todo.push(p);
            } else if let Ok(b) = std::fs::read(&p) {
                out.extend(b);
            }
        }
    }
    out
}

fn contains(hay: &[u8], needle: &str) -> bool {
    hay.windows(needle.len()).any(|w| w == needle.as_bytes())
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

fn totp_required(method: &str) -> Reply {
    Reply::json(
        400,
        json!({"success": false, "error": "TOTP Required [totp-required]", "errorType": "totp-required",
               "details": {"method": method, "codeGenerated": false, "availableMethods": []}}),
    )
}

fn totp_invalid(method: &str) -> Reply {
    Reply::json(
        400,
        json!({"success": false, "error": "TOTP Invalid [totp-invalid]", "errorType": "totp-invalid",
               "details": {"method": method, "codeGenerated": false, "availableMethods": []}}),
    )
}

fn totp_max(method: &str) -> Reply {
    Reply::json(
        400,
        json!({"success": false, "error": "TOTP Maximun Failed Attempts Reached [totp-max-attempts]",
               "errorType": "totp-max-attempts", "details": {"method": method}}),
    )
}

fn sha256_hex(s: &str) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(s.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

// --- the rules ------------------------------------------------------------------

/// The rules the facade lists are the core's, one per kind, in the order to
/// show them, and `all_met` is exactly what the change accepts.
#[test]
fn the_rules_are_the_cores() {
    if proxied() {
        return;
    }
    let (mock, _rooms) = mock(true);
    let (_rk, account, _dirs) = account_on(&mock, "keys-rules");
    let kinds: Vec<PassphraseRuleKind> = account
        .encryption_passphrase_rules(String::new())
        .rules
        .iter()
        .map(|r| r.rule)
        .collect();
    assert_eq!(
        kinds,
        [
            PassphraseRuleKind::Length,
            PassphraseRuleKind::Lowercase,
            PassphraseRuleKind::Uppercase,
            PassphraseRuleKind::Digit,
            PassphraseRuleKind::Special,
            PassphraseRuleKind::Ascii,
        ]
    );
    let met = |p: &str| -> Vec<bool> {
        account
            .encryption_passphrase_rules(p.to_owned())
            .rules
            .iter()
            .map(|r| r.met)
            .collect()
    };
    let long = "x".repeat(30);
    assert_eq!(met(&long), [true, true, false, false, false, true]);
    assert_eq!(met("A"), [false, false, true, false, false, true]);
    assert_eq!(met("7"), [false, false, false, true, false, true]);
    assert_eq!(met("#"), [false, false, false, false, true, true]);
    // Only ASCII letters count as letters.
    assert_eq!(met("é"), [false, false, false, false, true, false]);
    for p in [
        NEW,
        "",
        "Short-1a",
        "no-upper-case-letters-at-all-here-1",
        "Ключ-очень-длинный-ABC-123-abcdef-ghijk",
        "With Space But Fine 123 abc def ghij!",
    ] {
        let r = account.encryption_passphrase_rules(p.to_owned());
        assert_eq!(r.all_met, passphrase_acceptable(p), "{p}");
        assert_eq!(r.all_met, r.rules.iter().all(|x| x.met), "{p}");
    }
}

// --- the change of the passphrase ---------------------------------------------

/// From `Ready`: a weak passphrase is refused with nothing sent; a good one
/// uploads the key pair again with `force` and a backup that the new
/// passphrase opens and the old one does not; the call returns with `Ready`
/// published. A second device then unlocks with the new passphrase and not
/// with the old. The new passphrase is in no request, frame, file, error,
/// state or log line. Seen red with the facade's rules check removed (the
/// weak passphrase was not refused as `EncryptionPassphraseWeak`).
#[test]
fn a_changed_passphrase_opens_the_new_backup_only() {
    if proxied() {
        return;
    }
    let logs = logs();
    let (mock, _rooms) = mock(true);
    let store = Arc::new(HostStore::default());
    let s = ready(&mock, "keys-change", &store);

    let weak = "Weak-but-short-1";
    assert_eq!(
        refused(change(&s.account, weak)),
        Refusal::EncryptionPassphraseWeak
    );
    assert!(uploads(&mock).is_empty());

    assert_eq!(change(&s.account, NEW), Ok(()));
    assert_eq!(s.account.state().encryption, Encryption::Ready);
    let up = uploads(&mock);
    assert_eq!(up.len(), 1);
    assert_eq!(up[0]["force"], json!(true));
    assert_eq!(up[0]["public_key"], json!(field("public_key")));
    let envelope = PrivateKeyEnvelope::parse(up[0]["private_key"].as_str().unwrap(), UID).unwrap();
    let jwk = envelope.decrypt(NEW).unwrap();
    let opened: Value = serde_json::from_str(&jwk).unwrap();
    let cached: Value = serde_json::from_str(&field("private_key")).unwrap();
    assert_eq!(opened["d"], cached["d"]);
    assert!(envelope.decrypt(&passphrase()).is_err());

    // Another device of the user: the server serves the new backup.
    let up_now = up[0].clone();
    mock.route(
        "GET",
        "/api/v1/e2e.fetchMyKeys",
        Reply::json(
            200,
            json!({
                "public_key": up_now["public_key"],
                "private_key": up_now["private_key"],
                "success": true,
            }),
        ),
    );
    let store2 = Arc::new(HostStore::default());
    let other = signed_in_with(&mock, "keys-change-2", &store2, |_| {});
    wait_encryption(
        &other.rec,
        "the passphrase prompt",
        Encryption::PassphraseNeeded { last_wrong: false },
    );
    assert_eq!(
        refused(unlock(&other.account, &passphrase())),
        Refusal::EncryptionPassphraseWrong
    );
    assert_eq!(unlock(&other.account, NEW), Ok(()));
    assert_eq!(other.account.state().encryption, Encryption::Ready);

    let mut outputs = vec![all_traffic(&mock)];
    for x in [&s, &other] {
        let seen = x.rec.seen.lock().unwrap();
        outputs.extend(seen.states.iter().map(|st| format!("{st:?}")));
        outputs.extend(seen.notices.iter().map(|n| format!("{n:?}")));
    }
    let e = change(&s.account, weak).unwrap_err();
    outputs.extend([format!("{e:?}"), e.to_string()]);
    outputs.extend(flushed_log(&logs, "keys-change-marker"));
    for out in &outputs {
        assert!(!out.contains(NEW), "the passphrase in {out}");
        assert!(!out.contains(weak), "the passphrase in {out}");
    }
    for d in [&s.dirs, &other.dirs] {
        let files = files_under(&d.config_dir);
        assert!(!contains(&files, NEW));
        let files = files_under(&d.cache_dir);
        assert!(!contains(&files, NEW));
    }
}

/// The change is offered only with the keys loaded: from the passphrase
/// prompt it is refused `EncryptionNotWaiting` with nothing sent.
#[test]
fn a_change_without_loaded_keys_is_refused() {
    if proxied() {
        return;
    }
    let (mock, _rooms) = mock(true);
    let store = Arc::new(HostStore::default());
    let s = signed_in_with(&mock, "keys-change-locked", &store, |_| {});
    wait_encryption(
        &s.rec,
        "the passphrase prompt",
        Encryption::PassphraseNeeded { last_wrong: false },
    );
    assert_eq!(
        refused(change(&s.account, NEW)),
        Refusal::EncryptionNotWaiting
    );
    assert!(uploads(&mock).is_empty());
}

/// From `PassphraseToSave`: the change ends the wait (the generated
/// passphrase no longer opens the backup), deletes the generated passphrase
/// and the state is `Ready`.
#[test]
fn a_change_forgets_the_generated_passphrase() {
    if proxied() {
        return;
    }
    let (mock, _rooms) = mock(false);
    let store = Arc::new(HostStore::default());
    let s = signed_in_with(&mock, "keys-change-fresh", &store, |_| {});
    wait_encryption(&s.rec, "the new keys", Encryption::PassphraseToSave);
    assert!(stored(&store, &pending_entry(&s.sid)).is_some());
    let before = uploads(&mock).len();
    assert_eq!(change(&s.account, NEW), Ok(()));
    assert_eq!(s.account.state().encryption, Encryption::Ready);
    assert_eq!(uploads(&mock).len(), before + 1);
    wait_until("the generated passphrase deleted", || {
        stored(&store, &pending_entry(&s.sid)).is_none()
    });
    let a = s.account.clone();
    assert_eq!(
        block_on_foreign(async move { a.encryption_pending_passphrase().await }),
        Ok(false)
    );
}

/// A suspension while the upload is at the server: the call answers
/// `NotConnected`; after the resume the keys load again (`Ready`).
#[test]
fn a_suspension_during_a_change() {
    if proxied() {
        return;
    }
    let (mock, _rooms) = mock(true);
    let gate = Gate::new();
    mock.route(
        "POST",
        "/api/v1/e2e.setUserPublicAndPrivateKeys",
        ok().held(&gate),
    );
    let store = Arc::new(HostStore::default());
    let s = ready(&mock, "keys-change-suspend", &store);
    let a = s.account.clone();
    let call = begun(async move { a.encryption_change_passphrase(NEW.to_owned()).await });
    mock.wait_request(|r| r.is("POST", "/api/v1/e2e.setUserPublicAndPrivateKeys"));
    let rk = s._rk.clone();
    block_on_foreign(async move { rk.suspend().await }).unwrap();
    gate.open();
    assert_eq!(join_within(call), Err(FfiError::NotConnected));
    s._rk.resume();
    wait_encryption(&s.rec, "the keys after the resume", Encryption::Ready);
}

// --- the reset of the own keys -------------------------------------------------

/// From the passphrase prompt (a forgotten passphrase): the server asks for
/// a factor (`SecondFactorRequired`), a wrong one (`TwoFactorInvalid`),
/// too many (`TwoFactorAttemptsExceeded`), each with the session, the token
/// and the state untouched; the right password goes as its SHA-256 and the
/// account is signed out with its token and the cached key deleted, without
/// a request on the dead token. Seen red: with `keys_reset` answering
/// without the sign-out (still signed in), and with `token_dead` ignored
/// (a `logout` request went out).
#[test]
fn a_reset_takes_its_factor_and_signs_out() {
    if proxied() {
        return;
    }
    let logs = logs();
    let (mock, _rooms) = mock(true);
    let script = support::find::Scripted::install(&mock, "POST", "/api/v1/users.resetE2EKey", ok());
    let store = Arc::new(HostStore::default());
    let s = signed_in_with(&mock, "keys-reset", &store, |_| {});
    wait_encryption(
        &s.rec,
        "the passphrase prompt",
        Encryption::PassphraseNeeded { last_wrong: false },
    );
    let password = "hollow-pine-4417";

    script.push(totp_required("password"));
    assert_eq!(
        refused(reset(&s.account, CredentialFactor::None, None)),
        Refusal::SecondFactorRequired
    );
    script.push(totp_invalid("password"));
    assert_eq!(
        reset(&s.account, CredentialFactor::Password, Some("not-it")),
        Err(FfiError::TwoFactorInvalid)
    );
    script.push(totp_max("password"));
    assert_eq!(
        reset(&s.account, CredentialFactor::Password, Some("not-it")),
        Err(FfiError::Unauthorized {
            rejection: AuthRejection::TwoFactorAttemptsExceeded
        })
    );
    assert_eq!(resets(&mock), 3);
    assert!(store.entries().contains_key(&token_entry(&s.sid)));
    assert_eq!(
        s.account.state().encryption,
        Encryption::PassphraseNeeded { last_wrong: false }
    );
    assert!(online(&s.account.state()));

    let logouts = mock.requests_to("POST", "/api/v1/logout").len();
    assert_eq!(
        reset(&s.account, CredentialFactor::Password, Some(password)),
        Ok(())
    );
    assert!(signed_out_plainly(&s.account.state()));
    let sent = mock.requests_to("POST", "/api/v1/users.resetE2EKey");
    let last = sent.last().unwrap();
    assert_eq!(last.header("x-2fa-method"), Some("password"));
    assert_eq!(
        last.header("x-2fa-code").map(str::to_owned),
        Some(sha256_hex(password))
    );
    wait_until("the token and the key deleted", || {
        !store.entries().contains_key(&token_entry(&s.sid))
            && stored(&store, &private_entry(&s.sid)).is_none()
            && stored(&store, &pending_entry(&s.sid)).is_none()
    });
    assert_eq!(mock.requests_to("POST", "/api/v1/logout").len(), logouts);
    assert!(kept(&s.dirs, &s.sid).is_empty());

    let traffic = all_traffic(&mock);
    let log = flushed_log(&logs, "keys-reset-marker").join("\n");
    let states = format!("{:?}", s.rec.seen.lock().unwrap().states);
    for out in [&log, &states] {
        assert!(!out.contains(password) && !out.contains(&sha256_hex(password)));
    }
    assert!(!traffic.contains(password));
}

fn signed_out_plainly(s: &AccountSnapshot) -> bool {
    s.phase == rustket_ffi::AccountPhase::SignedOut { reason: None }
}

/// From `PassphraseToSave` with no factor asked: the generated passphrase
/// goes with the token and the key, and nothing lists it as kept.
#[test]
fn a_reset_deletes_the_generated_passphrase() {
    if proxied() {
        return;
    }
    let (mock, _rooms) = mock(false);
    mock.route("POST", "/api/v1/users.resetE2EKey", ok());
    let store = Arc::new(HostStore::default());
    let s = signed_in_with(&mock, "keys-reset-fresh", &store, |_| {});
    wait_encryption(&s.rec, "the new keys", Encryption::PassphraseToSave);
    assert!(stored(&store, &pending_entry(&s.sid)).is_some());
    assert_eq!(reset(&s.account, CredentialFactor::None, None), Ok(()));
    assert!(signed_out_plainly(&s.account.state()));
    wait_until("the three secrets deleted", || {
        !store.entries().contains_key(&token_entry(&s.sid))
            && stored(&store, &private_entry(&s.sid)).is_none()
            && stored(&store, &pending_entry(&s.sid)).is_none()
    });
    assert!(kept(&s.dirs, &s.sid).is_empty());
}

/// The server ends the session before the reset's answer comes (it closes
/// the user's connections with the reset): the sign-out the server ended
/// keeps the generated passphrase and lists it; the reset's answer then
/// deletes it and takes it off the list. Seen red: with the signed-out
/// branch of `keys_reset` answering only (the passphrase stayed).
#[test]
fn a_reset_the_server_ended_first_still_deletes_the_passphrase() {
    if proxied() {
        return;
    }
    let (mock, _rooms) = mock(false);
    let gate = Gate::new();
    mock.route("POST", "/api/v1/users.resetE2EKey", ok().held(&gate));
    let store = Arc::new(HostStore::default());
    let s = signed_in_with(&mock, "keys-reset-race", &store, |_| {});
    wait_encryption(&s.rec, "the new keys", Encryption::PassphraseToSave);
    let a = s.account.clone();
    let call = begun(async move { a.encryption_reset_keys(CredentialFactor::None, None).await });
    mock.wait_request(|r| r.is("POST", "/api/v1/users.resetE2EKey"));
    mock.accept_token(false);
    mock.kill();
    s.rec
        .wait_state("signed out", signed_out(SignedOutReason::SessionExpired));
    wait_until("listed as kept", || {
        kept(&s.dirs, &s.sid) == vec![UID.to_owned()]
    });
    assert!(stored(&store, &pending_entry(&s.sid)).is_some());
    gate.open();
    assert_eq!(join_within(call), Ok(()));
    wait_until("the passphrase deleted", || {
        stored(&store, &pending_entry(&s.sid)).is_none()
    });
    wait_until("no longer kept", || kept(&s.dirs, &s.sid).is_empty());
}

/// A caller that stops waiting does not stop the reset: the account signs
/// out all the same.
#[test]
fn a_cancelled_reset_still_signs_out() {
    if proxied() {
        return;
    }
    let (mock, _rooms) = mock(true);
    let gate = Gate::new();
    mock.route("POST", "/api/v1/users.resetE2EKey", ok().held(&gate));
    let store = Arc::new(HostStore::default());
    let s = ready(&mock, "keys-reset-cancel", &store);
    let a = s.account.clone();
    poll_once_and_drop(async move { a.encryption_reset_keys(CredentialFactor::None, None).await });
    mock.wait_request(|r| r.is("POST", "/api/v1/users.resetE2EKey"));
    gate.open();
    last_state(&s.rec, "signed out", signed_out_plainly);
    wait_until("the key deleted", || {
        stored(&store, &private_entry(&s.sid)).is_none()
    });
}

/// Refused with nothing sent: a missing, empty or too long proof; a server
/// without encryption.
#[test]
fn refused_resets_send_nothing() {
    if proxied() {
        return;
    }
    let (mock, _rooms) = mock(true);
    mock.route("POST", "/api/v1/users.resetE2EKey", ok());
    let store = Arc::new(HostStore::default());
    let s = ready(&mock, "keys-reset-refused", &store);
    let long = "x".repeat(1025);
    for (f, p) in [
        (CredentialFactor::Password, None),
        (CredentialFactor::Password, Some("")),
        (CredentialFactor::Totp, Some("  ")),
        (CredentialFactor::Email, Some(long.as_str())),
    ] {
        assert!(
            matches!(
                reset(&s.account, f, p),
                Err(FfiError::InvalidArgument { .. })
            ),
            "{f:?}"
        );
    }
    assert_eq!(resets(&mock), 0);
    assert_eq!(s.account.state().encryption, Encryption::Ready);

    let off = MockRc::start();
    let _r = RoomsMock::install(&off);
    off.route("POST", "/api/v1/users.resetE2EKey", ok());
    let store = Arc::new(HostStore::default());
    let s = signed_in_with(&off, "keys-reset-off", &store, |_| {});
    s.rec.wait("the settings", |x| {
        x.states
            .last()
            .filter(|st| online(st) && st.encryption == Encryption::Off)
            .cloned()
    });
    assert_eq!(
        refused(reset(&s.account, CredentialFactor::None, None)),
        Refusal::EncryptionNotWaiting
    );
    assert_eq!(resets(&off), 0);
}

// --- a room's switch and key ----------------------------------------------------

/// `ENC` as an unencrypted private group (no key id).
fn plain_group(mock: &MockRc) {
    let rooms: Vec<Value> = support::rooms::rooms()
        .into_iter()
        .map(|mut r| {
            if r["_id"] == ENC {
                r["encrypted"] = json!(false);
            }
            r
        })
        .collect();
    mock.route(
        "GET",
        "/api/v1/rooms.get",
        Reply::json(200, json!({"update": rooms, "remove": [], "success": true})),
    );
}

fn header(obs: &RoomRec, what: &str, f: impl Fn(&RoomEncryption) -> bool) -> RoomEncryption {
    obs.wait_timeline(what, |t| f(&t.header.encryption))
        .header
        .encryption
}

fn set_encrypted(room: &Arc<Room>, on: bool) -> Result<(), FfiError> {
    let r = room.clone();
    block_on_foreign(async move { r.set_encrypted(on).await })
}

fn reset_key(room: &Arc<Room>) -> Result<(), FfiError> {
    let r = room.clone();
    block_on_foreign(async move { r.reset_encryption_key().await })
}

fn saves(mock: &MockRc) -> Vec<Value> {
    mock.requests_to("POST", "/api/v1/rooms.saveRoomSettings")
        .iter()
        .map(|r| r.json())
        .collect()
}

/// A private group switched on and off: the header offers it
/// (`can_toggle`), the request carries the room and the value, the call
/// returns with the header showing it, and switched on the device makes the
/// room's first key. Without the permission, and in a public channel, the
/// switch is not offered and refused with nothing sent. Seen red: with
/// `can_toggle` left false in the header record, and with the queue's step
/// not checking `toggle_refusal` (the channel's request went out), and without
/// `switched_room_off` (the person was asked about their own switch-off).
#[test]
fn a_room_switched_on_and_off() {
    if proxied() {
        return;
    }
    let (mock, _rooms) = mock(true);
    plain_group(&mock);
    let store = Arc::new(HostStore::default());
    let s = ready(&mock, "keys-switch", &store);
    s.account
        .set_room_action_wait_for_tests(Duration::from_millis(100));
    let obs = RoomRec::new();
    let room = open(&s.account, ENC, &obs).unwrap();
    let h = header(&obs, "offered", |e| e.can_toggle);
    assert!(!h.encrypted && !h.can_reset_key);

    assert_eq!(set_encrypted(&room, true), Ok(()));
    assert_eq!(
        saves(&mock).last().unwrap(),
        &json!({"rid": ENC, "encrypted": true})
    );
    assert!(room.snapshot().header.encryption.encrypted);
    mock.wait_request(|r| r.is("POST", "/api/v1/e2e.setRoomKeyID") && r.body.contains(ENC));
    // Asked again for what it is: nothing sent.
    assert_eq!(set_encrypted(&room, true), Ok(()));
    assert_eq!(saves(&mock).len(), 1);

    assert_eq!(set_encrypted(&room, false), Ok(()));
    assert_eq!(
        saves(&mock).last().unwrap(),
        &json!({"rid": ENC, "encrypted": false})
    );
    // The person was told what follows as they confirmed it.
    let h = room.snapshot().header;
    assert!(!h.encryption.encrypted);
    assert_eq!(h.send, rustket_ffi::SendAvailability::Allowed);

    support::find::permission_changed(&mock, "toggle-room-e2e-encryption", &["admin"]);
    header(&obs, "no longer offered", |e| !e.can_toggle);
    assert_eq!(refused(set_encrypted(&room, true)), Refusal::NotAllowed);
    let obs2 = RoomRec::new();
    let channel = open(&s.account, MAIN, &obs2).unwrap();
    assert!(!header(&obs2, "the channel", |_| true).can_toggle);
    assert_eq!(refused(set_encrypted(&channel, true)), Refusal::NotAllowed);
    assert_eq!(saves(&mock).len(), 2);
    room.detach();
    channel.detach();
}

fn asks_room_off(t: &rustket_ffi::TimelineSnapshot) -> bool {
    matches!(
        t.header.send,
        rustket_ffi::SendAvailability::AskUnencrypted {
            why: rustket_ffi::UnencryptedReason::RoomOff,
            ..
        }
    )
}

/// Once the server accepted that the room is encrypted nothing readable goes
/// into it, also before the room itself says so. Seen red without
/// `switched_room_on` in `room_actions.rs` (the room took readable text).
#[test]
fn a_room_being_switched_on_takes_nothing_readable() {
    if proxied() {
        return;
    }
    let (mock, _rooms) = mock(true);
    plain_group(&mock);
    let store = Arc::new(HostStore::default());
    let s = ready(&mock, "keys-switching", &store);
    s.account
        .set_room_action_wait_for_tests(Duration::from_secs(600));
    let obs = RoomRec::new();
    let room = open(&s.account, ENC, &obs).unwrap();
    header(&obs, "offered", |e| e.can_toggle);
    let switching = {
        let room = room.clone();
        std::thread::spawn(move || set_encrypted(&room, true))
    };
    let t = obs.wait_timeline("asked", asks_room_off);
    assert!(!t.header.encryption.encrypted);
    let mut says = support::rooms::room_event(ENC, json!({"encrypted": true}));
    let at = says["_updatedAt"]["$date"].as_i64().unwrap() + 1;
    says["_updatedAt"] = json!({ "$date": at });
    mock.stream(
        "stream-notify-user",
        &format!("{UID}/rooms-changed"),
        json!(["updated", says]),
    );
    assert_eq!(switching.join().unwrap(), Ok(()));
    header(&obs, "encrypted", |e| e.encrypted);
    room.detach();
}

/// The reset of a room's key: offered for an encrypted room with a key id
/// whose key this device lacks (`can_reset_key`, the core's `can_reset`), sends `e2e.resetRoomKey` with a new key id wrapped for
/// the own key, and returns with the room's key `Ready`. Refused with
/// nothing sent where the room has no key yet (`EncryptionRoomNoKey`) and in
/// a channel (`NotAllowed`).
#[test]
fn a_room_key_reset() {
    if proxied() {
        return;
    }
    let (mock, _rooms) = mock(true);
    keyed(&mock);
    let store = Arc::new(HostStore::default());
    let s = ready(&mock, "keys-room-reset", &store);
    let obs = RoomRec::new();
    let room = open(&s.account, ENC, &obs).unwrap();
    header(&obs, "offered", |e| e.can_reset_key && e.can_toggle);
    assert_eq!(reset_key(&room), Ok(()));
    let sent = mock.requests_to("POST", "/api/v1/e2e.resetRoomKey");
    assert_eq!(sent.len(), 1);
    let body = sent[0].json();
    assert_eq!(body["rid"], json!(ENC));
    assert!(body["e2eKey"].as_str().is_some_and(|k| !k.is_empty()));
    let kid = body["e2eKeyId"].as_str().unwrap();
    assert_ne!(kid, field("room_kid"));
    assert_eq!(
        room.snapshot().header.encryption.key,
        rustket_ffi::RoomKeyState::Ready
    );

    let obs2 = RoomRec::new();
    let channel = open(&s.account, MAIN, &obs2).unwrap();
    assert!(!header(&obs2, "the channel", |_| true).can_reset_key);
    assert_eq!(refused(reset_key(&channel)), Refusal::NotAllowed);
    assert_eq!(
        mock.requests_to("POST", "/api/v1/e2e.resetRoomKey").len(),
        1
    );
    room.detach();
    channel.detach();
}

/// An encrypted room without a key id while the key cannot be made here
/// (its creation is held): the reset is refused `EncryptionRoomNoKey`.
#[test]
fn a_room_without_a_key_has_nothing_to_reset() {
    if proxied() {
        return;
    }
    let (mock, _rooms) = mock(true);
    let gate = Gate::new();
    mock.route("POST", "/api/v1/e2e.setRoomKeyID", ok().held(&gate));
    let store = Arc::new(HostStore::default());
    let s = ready(&mock, "keys-room-nokey", &store);
    mock.wait_request(|r| r.is("POST", "/api/v1/e2e.setRoomKeyID"));
    let obs = RoomRec::new();
    let room = open(&s.account, ENC, &obs).unwrap();
    let h = header(&obs, "the room", |e| e.encrypted);
    assert!(!h.can_reset_key);
    assert_eq!(refused(reset_key(&room)), Refusal::EncryptionRoomNoKey);
    assert!(
        mock.requests_to("POST", "/api/v1/e2e.resetRoomKey")
            .is_empty()
    );
    gate.open();
    room.detach();
}

/// `ENC` with a key id but no key for this user: the room waits for its
/// key (`WaitingKeys`), where a reset is offered.
fn keyed(mock: &MockRc) {
    let subs = support::rooms::subscriptions();
    let rooms: Vec<Value> = support::rooms::rooms()
        .into_iter()
        .map(|mut r| {
            if r["_id"] == ENC {
                r["e2eKeyId"] = json!(field("room_kid"));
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

// --- new rooms --------------------------------------------------------------------

fn create(account: &Arc<Account>, room: NewRoom) -> Result<String, FfiError> {
    let a = account.clone();
    block_on_foreign(async move { a.create_room(room).await })
}

fn group(name: &str, encrypted: bool) -> NewRoom {
    NewRoom {
        private: true,
        encrypted,
        ..support::find::new_room(name)
    }
}

/// A new private group follows the server: the abilities offer the switch
/// with the server's default, the request says `encrypted` as asked; a
/// public channel or a server without encryption refuses an encrypted room
/// with nothing sent, and a server that forces encryption refuses a plain
/// group. A room made encrypted that the server gives back without that takes
/// nothing readable unasked. Seen red: with `create_request` still sending
/// `encrypted: false`, and without `switched_room_on` in `targets.rs`.
#[test]
fn new_groups_follow_the_servers_encryption() {
    if proxied() {
        return;
    }
    let s = support::rooms::setup_with("keys-new-rooms", |mock| {
        support::find::permissions(mock, &[]);
        let (subs, all) = support::find::extra_rooms();
        support::find::serve_rooms(mock, subs, all);
        mock.set_setting("E2E_Enable", json!(true));
        mock.set_setting("E2E_Enabled_Default_PrivateRooms", json!(true));
        mock.route("GET", "/api/v1/e2e.fetchMyKeys", my_keys(true));
    });
    let _writes = support::find::install_writes(&s.mock);
    s.rec.wait_list("the first load", |l| l.loaded);
    let ab = s
        .rec
        .wait_state("offered", |x| x.abilities.create_encrypted)
        .abilities;
    assert!(ab.create_encrypted_default && !ab.create_encrypted_forced);

    let mock = &s.mock;
    let created = || -> Vec<Value> {
        mock.requests_to("POST", "/api/v1/groups.create")
            .iter()
            .map(|r| r.json())
            .collect()
    };
    let rid = create(&s.account, group("f7-grp-189498526", true)).unwrap();
    assert_eq!(
        created().last().unwrap()["extraData"],
        json!({"encrypted": true})
    );
    // The server's room does not say that it is encrypted.
    let obs = RoomRec::new();
    let room = open(&s.account, &rid, &obs).unwrap();
    obs.wait_timeline("asked", asks_room_off);
    room.detach();
    create(&s.account, group("f7-grp-189498526", false)).unwrap();
    assert_eq!(
        created().last().unwrap()["extraData"],
        json!({"encrypted": false})
    );
    let channel = NewRoom {
        encrypted: true,
        ..support::find::new_room("f7-new")
    };
    assert!(matches!(
        create(&s.account, channel),
        Err(FfiError::InvalidArgument { .. })
    ));
    assert!(
        mock.requests_to("POST", "/api/v1/channels.create")
            .is_empty()
    );

    let setting = |id: &str, on: bool| {
        mock.set_setting(id, json!(on));
        mock.stream(
            "stream-notify-all",
            "public-settings-changed",
            json!(["updated", {"_id": id, "value": on}]),
        );
    };
    setting("E2E_Force_Encryption_For_Private_Rooms", true);
    last_state(&s.rec, "forced", |x| x.abilities.create_encrypted_forced);
    let n = created().len();
    assert_eq!(
        refused(create(&s.account, group("f7-grp-189498526", false))),
        Refusal::NotAllowed
    );
    assert_eq!(created().len(), n);

    setting("E2E_Enable", false);
    last_state(&s.rec, "encryption off", |x| !x.abilities.create_encrypted);
    assert!(matches!(
        create(&s.account, group("f7-grp-189498526", true)),
        Err(FfiError::InvalidArgument { .. })
    ));
    assert_eq!(created().len(), n);
}

// --- the review's fix round -------------------------------------------------------

/// A federated private group: the switch is not offered (the desktop shows
/// it disabled, the web says it is unavailable) and refused with nothing
/// sent. Seen red: with the facade on `can_toggle` alone (the request went
/// out and the room was encrypted).
#[test]
fn a_federated_room_is_not_switched() {
    if proxied() {
        return;
    }
    let (mock, _rooms) = mock(true);
    let rooms: Vec<Value> = support::rooms::rooms()
        .into_iter()
        .map(|mut r| {
            if r["_id"] == ENC {
                r["encrypted"] = json!(false);
                r["federated"] = json!(true);
            }
            r
        })
        .collect();
    mock.route(
        "GET",
        "/api/v1/rooms.get",
        Reply::json(200, json!({"update": rooms, "remove": [], "success": true})),
    );
    let store = Arc::new(HostStore::default());
    let s = ready(&mock, "keys-federated", &store);
    s.account
        .set_room_action_wait_for_tests(Duration::from_millis(100));
    let obs = RoomRec::new();
    let room = open(&s.account, ENC, &obs).unwrap();
    let h = header(&obs, "the room", |e| !e.encrypted);
    assert!(!h.can_toggle);
    assert_eq!(refused(set_encrypted(&room, true)), Refusal::NotAllowed);
    assert!(saves(&mock).is_empty());
    assert!(!room.snapshot().header.encryption.encrypted);
    room.detach();
}

/// A direct message `open_target` makes on a server that encrypts new
/// direct messages (`im.create` answers a room with `encrypted: true`):
/// this device makes the room's first key, and a text sent into it goes out
/// encrypted (`t: e2e`, no `msg`), the text in no request.
#[test]
fn a_default_encrypted_direct_message_is_written_encrypted() {
    if proxied() {
        return;
    }
    let (mock, _rooms) = mock(true);
    let w = support::find::install_writes(&mock);
    for r in w.rooms.lock().unwrap().iter_mut() {
        if r["_id"] == support::find::DM_BOB {
            r["encrypted"] = json!(true);
        }
    }
    let store = Arc::new(HostStore::default());
    let s = ready(&mock, "keys-dm", &store);
    let obs = RoomRec::new();
    let room = support::find::open_target(
        &s.account,
        rustket_ffi::RoomTarget::User {
            username: "bob".into(),
        },
        &obs,
    )
    .unwrap();
    assert_eq!(room.rid(), support::find::DM_BOB);
    assert_eq!(mock.requests_to("POST", "/api/v1/im.create").len(), 1);
    let made = mock.wait_request(|r| {
        r.is("POST", "/api/v1/e2e.setRoomKeyID") && r.body.contains(support::find::DM_BOB)
    });
    assert!(made.json()["keyID"].as_str().is_some_and(|k| !k.is_empty()));
    header(&obs, "the room's key", |e| {
        e.encrypted && e.key == rustket_ffi::RoomKeyState::Ready
    });
    let text = "Plaintext-marker-dm-5521";
    support::rooms::send(&room, text).unwrap();
    mock.wait_request(|r| r.is("POST", "/api/v1/chat.sendMessage"));
    let sent: Vec<Value> = mock
        .requests_to("POST", "/api/v1/chat.sendMessage")
        .iter()
        .map(|r| r.json()["message"].clone())
        .collect();
    assert_eq!(sent.len(), 1);
    let m = &sent[0];
    assert_eq!(m["rid"], json!(support::find::DM_BOB));
    assert_eq!(m["t"], "e2e", "{m}");
    assert!(m["content"]["ciphertext"].is_string(), "{m}");
    assert!(m.get("msg").is_none() && m.get("md").is_none(), "{m}");
    assert!(!all_traffic(&mock).contains(text));
    room.detach();
}

/// The server's encryption settings unknown (their read fails, the session
/// is up and the manager runs: `Loading`): a reset is refused
/// `EncryptionNotWaiting` with nothing sent (`users.resetE2EKey` does not
/// check `E2E_Enable`). Seen red: with the settings gate of the reset
/// removed (the request went out).
#[test]
fn a_reset_with_the_settings_unknown_is_refused() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let _rooms = RoomsMock::install(&mock);
    mock.route("POST", "/api/v1/users.resetE2EKey", ok());
    mock.route("GET", "/api/v1/e2e.fetchMyKeys", my_keys(true));
    let defaults = [
        ("Site_Name", json!("Mock Chat")),
        ("Accounts_ShowFormLogin", json!(true)),
        ("LDAP_Enable", json!(false)),
        ("UI_Use_Real_Name", json!(false)),
    ];
    mock.route_fn("GET", "/api/v1/settings.public", move |r| {
        let wanted: Vec<String> = r
            .query_param("_id")
            .map(|ids| ids.split(',').map(str::to_owned).collect())
            .unwrap_or_default();
        if wanted.iter().any(|w| w == "E2E_Enable") {
            return Reply::json(500, json!({"success": false}));
        }
        let settings: Vec<Value> = defaults
            .iter()
            .filter(|(id, _)| wanted.is_empty() || wanted.iter().any(|w| w == id))
            .map(|(id, v)| json!({"_id": id, "value": v}))
            .collect();
        let n = settings.len();
        Reply::json(
            200,
            json!({"settings": settings, "count": n, "offset": 0, "total": n, "success": true}),
        )
    });
    let store = Arc::new(HostStore::default());
    let s = signed_in_with(&mock, "keys-reset-unknown", &store, |_| {});
    assert_eq!(s.account.state().encryption, Encryption::Loading);
    // The manager starts after the first sync: until then `NotConnected`.
    let deadline = std::time::Instant::now() + support::mock_rc::WAIT;
    let r = loop {
        match reset(&s.account, CredentialFactor::None, None) {
            Err(FfiError::NotConnected) if std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20));
            }
            other => break other,
        }
    };
    assert_eq!(refused(r), Refusal::EncryptionNotWaiting);
    assert_eq!(resets(&mock), 0);
    assert_eq!(s.account.state().encryption, Encryption::Loading);
}

/// A reset's answer that comes after the person signed out and in again as
/// the same user: the new session stays signed in with its token, and the
/// key and the generated passphrase its manager made stay in the store.
/// Seen red: with `keys_reset` signing out whenever the user is signed in
/// (the new session was signed out), and with `GuardedStore::delete`
/// deleting after a sign-out (the new key and passphrase were gone).
#[test]
fn a_reset_answered_after_a_new_sign_in_touches_nothing() {
    if proxied() {
        return;
    }
    let (mock, _rooms) = mock(false);
    let gate = Gate::new();
    mock.route("POST", "/api/v1/users.resetE2EKey", ok().held(&gate));
    let store = Arc::new(HostStore::default());
    let s = signed_in_with(&mock, "keys-reset-again", &store, |_| {});
    wait_encryption(&s.rec, "the new keys", Encryption::PassphraseToSave);
    let a = s.account.clone();
    let call = begun(async move { a.encryption_reset_keys(CredentialFactor::None, None).await });
    mock.wait_request(|r| r.is("POST", "/api/v1/users.resetE2EKey"));

    let a = s.account.clone();
    assert_eq!(
        block_on_foreign(async move { a.logout(false).await }),
        Ok(())
    );
    wait_until("the old secrets deleted", || {
        !store.entries().contains_key(&token_entry(&s.sid))
            && stored(&store, &private_entry(&s.sid)).is_none()
            && stored(&store, &pending_entry(&s.sid)).is_none()
    });
    assert_eq!(
        login(&s.account, "alice", "pw"),
        Ok(rustket_ffi::LoginOutcome::SignedIn)
    );
    wait_encryption(
        &s.rec,
        "the new session's keys",
        Encryption::PassphraseToSave,
    );
    wait_until("the new secrets stored", || {
        store.entries().contains_key(&token_entry(&s.sid))
            && stored(&store, &private_entry(&s.sid)).is_some()
            && stored(&store, &pending_entry(&s.sid)).is_some()
    });
    let (key, pending) = (
        stored(&store, &private_entry(&s.sid)),
        stored(&store, &pending_entry(&s.sid)),
    );

    gate.open();
    assert_eq!(join_within(call), Ok(()));
    let st = s.account.state();
    assert_eq!(st.phase, rustket_ffi::AccountPhase::SignedIn);
    assert_eq!(st.encryption, Encryption::PassphraseToSave);
    assert!(store.entries().contains_key(&token_entry(&s.sid)));
    // Compared without printing: they are key material.
    assert!(stored(&store, &private_entry(&s.sid)) == key, "the new key");
    assert!(
        stored(&store, &pending_entry(&s.sid)) == pending,
        "the new passphrase"
    );
}

/// Two resets of a room's key in a row: the second, asked while the first
/// runs, is refused `EncryptionNotWaiting`; one `e2e.resetRoomKey` goes
/// out. Seen red: without the per-room guard (the second call waited for
/// the first and sent a second key).
#[test]
fn a_room_key_is_reset_once_at_a_time() {
    if proxied() {
        return;
    }
    let (mock, _rooms) = mock(true);
    keyed(&mock);
    let gate = Gate::new();
    mock.route("POST", "/api/v1/e2e.resetRoomKey", ok().held(&gate));
    let store = Arc::new(HostStore::default());
    let s = ready(&mock, "keys-room-reset-twice", &store);
    let obs = RoomRec::new();
    let room = open(&s.account, ENC, &obs).unwrap();
    header(&obs, "offered", |e| e.can_reset_key);
    let r = room.clone();
    let first = begun(async move { r.reset_encryption_key().await });
    mock.wait_request(|r| r.is("POST", "/api/v1/e2e.resetRoomKey"));
    let r = room.clone();
    let second = begun(async move { r.reset_encryption_key().await });
    let a = s.account.clone();
    // Commands are taken in order: the second was handled before this.
    let _ = block_on_foreign(async move { a.encryption_pending_passphrase().await });
    gate.open();
    assert_eq!(join_within(first), Ok(()));
    assert_eq!(refused(join_within(second)), Refusal::EncryptionNotWaiting);
    assert_eq!(
        mock.requests_to("POST", "/api/v1/e2e.resetRoomKey").len(),
        1
    );
    room.detach();
}

/// Serves the key pair of the first upload from now on (the server holds
/// the generated keys).
fn serve_first_upload(mock: &MockRc) {
    let up = uploads(mock)[0].clone();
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

/// A session restart while a change from `PassphraseToSave` is at the
/// server: the new session's manager reads the generated passphrase before
/// the change deletes it. When the change ends (`NotConnected`) that manager
/// starts again and no longer offers it: `Ready`, nothing pending. Seen red:
/// without the start again (still `PassphraseToSave` with a passphrase that
/// no longer opens the server's backup).
#[test]
fn a_session_restarted_during_a_change_offers_no_stale_passphrase() {
    if proxied() {
        return;
    }
    let (mock, _rooms) = mock(false);
    let store = Arc::new(HostStore::default());
    let s = signed_in_with(&mock, "keys-change-restart", &store, |_| {});
    wait_encryption(&s.rec, "the new keys", Encryption::PassphraseToSave);
    serve_first_upload(&mock);
    let gate = Gate::new();
    mock.route(
        "POST",
        "/api/v1/e2e.setUserPublicAndPrivateKeys",
        ok().held(&gate),
    );
    let before = uploads(&mock).len();
    let a = s.account.clone();
    let call = begun(async move { a.encryption_change_passphrase(NEW.to_owned()).await });
    mock.wait_request(|r| {
        r.is("POST", "/api/v1/e2e.setUserPublicAndPrivateKeys") && r.body.contains("\"force\":true")
    });
    assert_eq!(uploads(&mock).len(), before + 1);
    let rk = s._rk.clone();
    block_on_foreign(async move { rk.suspend().await }).unwrap();
    last_state(&s.rec, "suspended", |x| {
        x.encryption != Encryption::PassphraseToSave
    });
    s._rk.resume();
    wait_encryption(
        &s.rec,
        "the new manager offering the old passphrase",
        Encryption::PassphraseToSave,
    );
    gate.open();
    assert_eq!(join_within(call), Err(FfiError::NotConnected));
    wait_encryption(
        &s.rec,
        "the keys without a passphrase to save",
        Encryption::Ready,
    );
    assert!(stored(&store, &pending_entry(&s.sid)).is_none());
    let a = s.account.clone();
    assert_eq!(
        block_on_foreign(async move { a.encryption_pending_passphrase().await }),
        Ok(false)
    );
}

/// A change whose delete of the generated passphrase fails: the entry is
/// marked for deletion, and the next purge (here: the store reported
/// usable) deletes it. Seen red: without the mark (the passphrase stayed,
/// and a later session would offer it).
#[test]
fn a_failed_delete_of_the_old_passphrase_is_retried() {
    if proxied() {
        return;
    }
    let (mock, _rooms) = mock(false);
    let store = Arc::new(HostStore::default());
    let s = signed_in_with(&mock, "keys-change-faildel", &store, |_| {});
    wait_encryption(&s.rec, "the new keys", Encryption::PassphraseToSave);
    store
        .fail_delete
        .store(true, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(change(&s.account, NEW), Ok(()));
    assert_eq!(s.account.state().encryption, Encryption::Ready);
    assert!(stored(&store, &pending_entry(&s.sid)).is_some());
    store
        .fail_delete
        .store(false, std::sync::atomic::Ordering::SeqCst);
    let rk = s._rk.clone();
    block_on_foreign(async move { rk.secrets_status().await }).unwrap();
    wait_until("the old passphrase deleted", || {
        stored(&store, &pending_entry(&s.sid)).is_none()
    });
    assert!(store.entries().contains_key(&token_entry(&s.sid)));
    assert!(stored(&store, &private_entry(&s.sid)).is_some());
}

/// The server's key backup as the uploads leave it: `e2e.fetchMyKeys` serves
/// the last upload it took. A forced upload (a change) is taken with its
/// answer lost (the connection closes) when `taken`, refused with a 400
/// otherwise.
fn backup_kept_by_server(mock: &MockRc, taken: bool) {
    let held: Arc<std::sync::Mutex<Option<Value>>> = Arc::default();
    let h = held.clone();
    mock.route_fn("GET", "/api/v1/e2e.fetchMyKeys", move |_| {
        match &*h.lock().unwrap() {
            Some(up) => Reply::json(
                200,
                json!({
                    "public_key": up["public_key"],
                    "private_key": up["private_key"],
                    "success": true,
                }),
            ),
            None => Reply::json(200, json!({"success": true})),
        }
    });
    mock.route_fn(
        "POST",
        "/api/v1/e2e.setUserPublicAndPrivateKeys",
        move |r| {
            let up = r.json();
            if up["force"] != json!(true) {
                *held.lock().unwrap() = Some(up);
                return ok();
            }
            if taken {
                *held.lock().unwrap() = Some(up);
                Reply::cut()
            } else {
                Reply::json(400, json!({"success": false, "error": "refused"}))
            }
        },
    );
}

/// Waits until a state after the first `from` was `Loading` (the keys
/// started again) and the latest is `e`.
fn started_again(rec: &Recorder, from: usize, what: &str, e: Encryption) {
    let deadline = std::time::Instant::now() + KEYS_WAIT;
    loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        let seen = rec.seen.lock().unwrap();
        let after = seen.states.get(from..).unwrap_or_default();
        if after.iter().any(|s| s.encryption == Encryption::Loading)
            && after.last().is_some_and(|s| s.encryption == e)
        {
            return;
        }
        assert!(!left.is_zero(), "timed out waiting for {what}");
        let _ = rec
            .changed
            .wait_timeout(seen, left.min(Duration::from_millis(200)))
            .unwrap();
    }
}

/// A change from `PassphraseToSave` whose upload the server takes but whose
/// answer is lost: the caller gets `Network`, then the keys start again and
/// no longer offer the generated passphrase (it does not open the backup
/// the server holds now): `Ready`, nothing pending. Seen red: without the
/// facade's start after the change, and without the core's check of the
/// pending passphrase (each: timed out at `PassphraseToSave`).
#[test]
fn a_change_whose_answer_was_lost_offers_no_stale_passphrase() {
    if proxied() {
        return;
    }
    let (mock, _rooms) = mock(false);
    backup_kept_by_server(&mock, true);
    let store = Arc::new(HostStore::default());
    let s = signed_in_with(&mock, "keys-change-lost", &store, |_| {});
    wait_encryption(&s.rec, "the new keys", Encryption::PassphraseToSave);
    let r = change(&s.account, NEW);
    assert!(matches!(r, Err(FfiError::Network { .. })), "{r:?}");
    wait_encryption(
        &s.rec,
        "the keys without a passphrase to save",
        Encryption::Ready,
    );
    assert!(stored(&store, &pending_entry(&s.sid)).is_none());
    let a = s.account.clone();
    assert_eq!(
        block_on_foreign(async move { a.encryption_pending_passphrase().await }),
        Ok(false)
    );
}

/// The same change with the upload refused: the caller gets `Server`, the
/// keys start again and still offer the generated passphrase (it still
/// opens the server's backup), the same one, kept in the store. Seen red
/// with the core deleting every pending passphrase on a start with the
/// cached key (`Ready`, nothing pending).
#[test]
fn a_refused_change_keeps_offering_the_generated_passphrase() {
    if proxied() {
        return;
    }
    let (mock, _rooms) = mock(false);
    backup_kept_by_server(&mock, false);
    let store = Arc::new(HostStore::default());
    let s = signed_in_with(&mock, "keys-change-refused", &store, |_| {});
    wait_encryption(&s.rec, "the new keys", Encryption::PassphraseToSave);
    let a = s.account.clone();
    let before = block_on_foreign(async move { a.encryption_passphrase().await }).unwrap();
    let from = s.rec.seen.lock().unwrap().states.len();
    let r = change(&s.account, NEW);
    assert!(matches!(r, Err(FfiError::Server { .. })), "{r:?}");
    started_again(
        &s.rec,
        from,
        "the keys started again with the passphrase to save",
        Encryption::PassphraseToSave,
    );
    assert_eq!(
        stored(&store, &pending_entry(&s.sid)).as_ref(),
        Some(&before)
    );
    let a = s.account.clone();
    let after = block_on_foreign(async move { a.encryption_passphrase().await }).unwrap();
    assert_eq!(after, before);
}
