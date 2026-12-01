//! Cleartext servers only when the host allows them (`Rustket.set_allow_cleartext`):
//! with the switch off nothing goes over `http://` to a server that is not
//! this device. The address used for "elsewhere" is `http://0.0.0.0:<port>`
//! of a mock server on 127.0.0.1: not loopback by the facade's rule, so a
//! refusal shows that nothing was sent (the mock records every request and
//! socket), while on Linux and macOS a connection to it reaches the mock, so
//! the same address shows what the switch allows. Windows refuses to
//! connect to it at once; those parts run on Unix only. They also skip when
//! a proxy variable is set (`any_proxy`), which would carry the requests
//! away from the mock: the checks of `signout::rest_with`, of the client
//! made by `session::start` and of the client dropped by a refused start
//! or a suspension are then not exercised, so run this file once without them.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::path::Path;
use std::sync::Arc;

use rustket_core::config::{ServerEntry, TokenKind};
use rustket_ffi::{
    Account, AccountPhase, AccountSnapshot, Connection, ErrorKind, FfiError, HostDirs,
    LoginOptions, Rustket,
};
use support::account::*;
use support::mock_rc::{MockRc, Reply, TOKEN, UID};
use support::rooms::call;
use support::{block_on_foreign, dirs, proxied};

/// The mock's port under an address that is not loopback.
fn elsewhere(mock: &MockRc) -> String {
    format!("http://0.0.0.0:{}", mock.port())
}

/// A proxy from the environment would carry requests to `0.0.0.0` (no
/// `NO_PROXY` names it): the parts that expect them to reach the mock skip.
fn any_proxy() -> bool {
    [
        "HTTP_PROXY",
        "http_proxy",
        "ALL_PROXY",
        "all_proxy",
        "HTTPS_PROXY",
        "https_proxy",
    ]
    .iter()
    .any(|v| std::env::var(v).is_ok_and(|v| !v.trim().is_empty()))
}

/// Waits for a state among those `rec` saw from the `from`th on.
fn wait_from(rec: &Recorder, from: usize, what: &str, pred: impl Fn(&AccountSnapshot) -> bool) {
    rec.wait(what, |s| {
        s.states[from..].iter().find(|x| pred(x)).map(|_| ())
    });
}

fn refused<T>(r: &Result<T, FfiError>) -> bool {
    matches!(r, Err(FfiError::CleartextNotAllowed { .. }))
}

fn server_info(rk: &Arc<Rustket>, url: String) -> Result<rustket_ffi::ServerInfo, FfiError> {
    let rk = rk.clone();
    block_on_foreign(async move { rk.server_info(url).await })
}

fn fetch(account: &Arc<Account>, url: String) -> Result<rustket_ffi::Asset, FfiError> {
    let a = account.clone();
    call("fetch_asset", async move { a.fetch_asset(url).await })
}

fn reload_options(account: &Arc<Account>) -> Result<LoginOptions, FfiError> {
    let a = account.clone();
    block_on_foreign(async move { a.reload_login_options().await })
}

/// Nothing reached the mock: no request, no WebSocket.
fn untouched(mock: &MockRc) -> bool {
    mock.requests().is_empty() && mock.ddp_connections() == 0
}

/// A config on `dirs` with one server at `url`, saved as `user` when given.
fn configure(dirs: &HostDirs, url: &str, user: Option<&str>) -> String {
    let mut c = rustket_core::AppConfig::default();
    let sid = c.add_server(ServerEntry::new(url, "Chat"));
    if let Some(user) = user {
        let e = c.server_mut(&sid).unwrap();
        e.user_id = Some(user.to_owned());
        e.token_kind = Some(TokenKind::Login);
    }
    c.save(Path::new(&dirs.config_dir)).unwrap();
    sid.as_str().to_owned()
}

fn options_refused(s: &AccountSnapshot) -> bool {
    s.login
        .as_ref()
        .and_then(|l| l.options_error.as_ref())
        .is_some_and(|e| e.kind == ErrorKind::CleartextNotAllowed)
}

fn connection_refused(s: &AccountSnapshot) -> bool {
    s.phase == AccountPhase::SignedIn
        && matches!(&s.connection, Connection::Failed { error }
            if error.kind == ErrorKind::CleartextNotAllowed)
}

/// `server_info` and the probe: refused for `http://` elsewhere before any
/// request, allowed for loopback and `https://` always, allowed elsewhere
/// with the switch on. Seen to catch: the check removed from
/// `server::fetch` or `server::probe`.
#[test]
fn server_info_and_probe_refuse_cleartext_elsewhere() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let rk = start(&dirs("ct-probe"));
    assert!(!rk.allows_cleartext());
    for url in [elsewhere(&mock), format!("{}/chat/", elsewhere(&mock))] {
        let info = server_info(&rk, url.clone());
        assert!(refused(&info), "{url}: {info:?}");
        let probed = probe(&rk, url.clone());
        assert!(
            refused(&probed),
            "{url}: {:?}",
            probed.err().map(|e| e.to_string())
        );
    }
    assert!(untouched(&mock));
    // The reason names no address.
    let Err(e) = server_info(&rk, format!("http://chat.example.com:{}", mock.port())) else {
        panic!("not refused");
    };
    assert!(!e.to_string().contains("example"), "{e}");
    // Loopback is never affected.
    assert!(server_info(&rk, mock.url()).is_ok());
    assert!(probe(&rk, mock.url_localhost()).is_ok());

    rk.set_allow_cleartext(true);
    assert!(rk.allows_cleartext());
    if any_proxy() {
        return;
    }
    let before = mock.requests().len();
    let info = server_info(&rk, elsewhere(&mock));
    assert!(!refused(&info), "{info:?}");
    if cfg!(unix) {
        assert!(info.is_ok(), "{info:?}");
        assert!(mock.requests().len() > before);
        assert!(probe(&rk, elsewhere(&mock)).is_ok());
    }
}

/// A signed-out account configured (by a debug build) with an address
/// elsewhere: listed, its login screen says why it cannot load its options,
/// no login starts, nothing is sent; with the switch on, `reconnect()`
/// loads the options. Seen to catch: the check removed from
/// `account::session::client` (the options fetch went out), the one in
/// `browser::begin` (the browser login started) and the one in
/// `login::password_login` (the password login answered `NotConnected`).
#[test]
fn configured_signed_out_account_is_refused_until_allowed() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let dirs = dirs("ct-signed-out");
    let sid = configure(&dirs, &elsewhere(&mock), None);
    let rk = start(&dirs);
    assert_eq!(rk.accounts().len(), 1);
    let account = rk.account(sid).unwrap();
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    wait_from(&rec, 0, "the options refused", options_refused);
    assert!(refused(&reload_options(&account)));
    let password = login(&account, "alice", "pw");
    assert!(refused(&password), "{password:?}");
    let a = account.clone();
    let browser = block_on_foreign(async move { a.begin_browser_login(None).await });
    assert!(refused(&browser), "{:?}", browser.err());
    let state = account.state();
    assert_eq!(state.phase, AccountPhase::SignedOut { reason: None });
    assert!(state.login.is_some_and(|l| l.browser.is_none()));
    assert!(untouched(&mock));

    rk.set_allow_cleartext(true);
    if any_proxy() {
        return;
    }
    let from = rec.seen.lock().unwrap().states.len();
    account.reconnect();
    wait_from(&rec, from, "the options fetched again", |s| {
        let l = s.login.as_ref();
        if cfg!(unix) {
            l.is_some_and(|l| l.options.is_some())
        } else {
            !options_refused(s) && l.is_some_and(|l| l.options_error.is_some())
        }
    });
    if cfg!(unix) {
        assert!(!mock.requests().is_empty());
    }
}

/// A saved account restored with its stored token, at an address
/// elsewhere.
fn restored_elsewhere(name: &str) -> (MockRc, Arc<Rustket>, Arc<Account>, Arc<Recorder>) {
    let mock = MockRc::start();
    let dirs = dirs(name);
    let sid = configure(&dirs, &elsewhere(&mock), Some(UID));
    let store = Arc::new(HostStore::default());
    store
        .map
        .lock()
        .unwrap()
        .insert(token_entry(&sid), TOKEN.as_bytes().to_vec());
    let rk = start_with_store(&dirs, &store);
    let account = rk.account(sid).unwrap();
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    wait_from(
        &rec,
        0,
        "signed in, the session refused",
        connection_refused,
    );
    (mock, rk, account, rec)
}

/// A restored account elsewhere: signed in, its connection `Failed` with
/// the refusal; no session, no asset, a `reconnect()` starts nothing; once
/// allowed, `reconnect()` connects. Seen to catch: the check removed from
/// `account::session::start` (the session connected) and the one of
/// `fetch_asset` (`RoomCmd::Rest`; with the client made anyway, the
/// download went out).
#[test]
fn restored_account_is_refused_until_allowed() {
    if proxied() {
        return;
    }
    let (mock, rk, account, rec) = restored_elsewhere("ct-restored");
    let avatar = format!("{}/avatar/bob", elsewhere(&mock));
    assert!(refused(&fetch(&account, avatar.clone())));
    account.reconnect();
    // Commands are handled in order: the reconnect ran before this answer.
    assert!(refused(&fetch(&account, avatar)));
    assert!(connection_refused(&account.state()));
    assert!(untouched(&mock));

    rk.set_allow_cleartext(true);
    if any_proxy() {
        return;
    }
    let from = rec.seen.lock().unwrap().states.len();
    account.reconnect();
    if cfg!(unix) {
        wait_from(&rec, from, "online", online);
        mock.route("GET", "/avatar/bob", Reply::raw(200, "image/png", "PNG"));
        let asset = fetch(&account, format!("{}/avatar/bob", elsewhere(&mock))).unwrap();
        assert_eq!(asset.bytes, b"PNG");
    } else {
        wait_from(&rec, from, "another failure", |s| !connection_refused(s));
    }
}

/// A restored account elsewhere is signed out and removed while refused:
/// both work locally and send nothing.
#[test]
fn refused_account_signs_out_and_is_removed() {
    if proxied() {
        return;
    }
    let (mock, rk, account, _rec) = restored_elsewhere("ct-remove");
    let a = account.clone();
    let out = block_on_foreign(async move { a.logout(false).await });
    // The token could not be revoked: nothing was sent.
    assert!(refused(&out), "{out:?}");
    assert_eq!(
        account.state().phase,
        AccountPhase::SignedOut { reason: None }
    );
    let (r, sid) = (rk.clone(), account.server_id());
    block_on_foreign(async move { r.remove_server(sid).await }).unwrap();
    assert!(rk.accounts().is_empty());
    assert!(untouched(&mock));
}

/// The switch turned off while a session elsewhere runs: the session goes
/// on, nothing new starts (an asset, the session after a suspension, the
/// revoke of a sign-out). Seen to catch: the check of `fetch_asset` removed
/// (the asset was fetched), the one of `session::start` (the resume
/// connected) and the one of `signout::rest_with` (the account's client
/// revoked the token).
#[cfg(unix)]
#[test]
fn switch_turned_off_keeps_the_running_session_only() {
    if proxied() || any_proxy() {
        return;
    }
    let mock = MockRc::start();
    let rk = start(&dirs("ct-running"));
    rk.set_allow_cleartext(true);
    let account = rk
        .add_server(probe(&rk, elsewhere(&mock)).unwrap())
        .unwrap();
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    mock.route("GET", "/avatar/bob", Reply::raw(200, "image/png", "PNG"));
    let avatar = format!("{}/avatar/bob", elsewhere(&mock));
    assert!(fetch(&account, avatar.clone()).is_ok());

    rk.set_allow_cleartext(false);
    assert!(online(&account.state()));
    let downloads = mock.requests_to("GET", "/avatar/bob").len();
    assert!(refused(&fetch(&account, avatar)));
    assert_eq!(mock.requests_to("GET", "/avatar/bob").len(), downloads);
    let r = rk.clone();
    call("suspend", async move { r.suspend().await }).unwrap();
    let sockets = mock.ddp_connections();
    let from = rec.seen.lock().unwrap().states.len();
    rk.resume();
    wait_from(&rec, from, "the new session refused", connection_refused);
    assert_eq!(mock.ddp_connections(), sockets);
    // Signing out now needs a new request to revoke the token: refused,
    // the local sign-out happens all the same.
    let a = account.clone();
    let out = block_on_foreign(async move { a.logout(false).await });
    assert!(refused(&out), "{out:?}");
    assert_eq!(
        account.state().phase,
        AccountPhase::SignedOut { reason: None }
    );
    assert!(mock.requests_to("POST", "/api/v1/logout").is_empty());
}

/// The switch turned off during a suspension (which kept the REST client:
/// cleartext was still allowed), then the resume: the new session is
/// refused and the client made while cleartext was allowed goes with it,
/// so no read mark, message or history page goes over `http://` elsewhere
/// without a session. Seen to catch: `session::start` keeping
/// `actor.rest` on the refusal (all three requests reached the mock).
#[cfg(unix)]
#[test]
fn refused_session_start_drops_the_rest_client() {
    if proxied() || any_proxy() {
        return;
    }
    use support::rooms as r;
    let mock = MockRc::start();
    r::RoomsMock::install(&mock);
    let rk = start(&dirs("ct-rest-dropped"));
    rk.set_allow_cleartext(true);
    let account = rk
        .add_server(probe(&rk, elsewhere(&mock)).unwrap())
        .unwrap();
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    let obs = r::RoomRec::new();
    let room = r::open(&account, r::MAIN, &obs).unwrap();
    obs.wait_timeline("the first page", r::first_page);
    let rr = rk.clone();
    call("suspend", async move { rr.suspend().await }).unwrap();
    rk.set_allow_cleartext(false);
    let from = rec.seen.lock().unwrap().states.len();
    rk.resume();
    wait_from(&rec, from, "the new session refused", connection_refused);
    let count = |m: &str, p: &str| mock.requests_to(m, p).len();
    let counts = || {
        (
            count("POST", "/api/v1/subscriptions.read"),
            count("POST", "/api/v1/chat.sendMessage"),
            count("GET", "/api/v1/rooms.history"),
        )
    };
    let before = counts();
    assert_eq!(r::mark_read(&room, false), Err(FfiError::NotConnected));
    assert_eq!(
        r::send(&room, "after the refusal"),
        Err(FfiError::NotConnected)
    );
    let _ = r::older(&room);
    // A window in which no request may arrive.
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert_eq!(
        counts(),
        before,
        "REST requests went over http:// elsewhere"
    );
}

/// The switch turned off while a session runs, then a suspension and no
/// resume: the session has ended and the REST client made while cleartext
/// was allowed goes with it, so no read mark, message or history page goes
/// over `http://` elsewhere while suspended. Seen to catch: `suspend`
/// keeping `actor.rest` (all three requests reached the mock).
#[cfg(unix)]
#[test]
fn suspension_drops_the_rest_client_of_a_refused_server() {
    if proxied() || any_proxy() {
        return;
    }
    use support::rooms as r;
    let mock = MockRc::start();
    r::RoomsMock::install(&mock);
    let rk = start(&dirs("ct-suspended"));
    rk.set_allow_cleartext(true);
    let account = rk
        .add_server(probe(&rk, elsewhere(&mock)).unwrap())
        .unwrap();
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    let obs = r::RoomRec::new();
    let room = r::open(&account, r::MAIN, &obs).unwrap();
    obs.wait_timeline("the first page", r::first_page);
    rk.set_allow_cleartext(false);
    let rr = rk.clone();
    call("suspend", async move { rr.suspend().await }).unwrap();
    let count = |m: &str, p: &str| mock.requests_to(m, p).len();
    let counts = || {
        (
            count("POST", "/api/v1/subscriptions.read"),
            count("POST", "/api/v1/chat.sendMessage"),
            count("GET", "/api/v1/rooms.history"),
        )
    };
    let before = counts();
    assert_eq!(r::mark_read(&room, false), Err(FfiError::NotConnected));
    assert_eq!(
        r::send(&room, "while suspended"),
        Err(FfiError::NotConnected)
    );
    let _ = r::older(&room);
    // A window in which no request may arrive.
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert_eq!(
        counts(),
        before,
        "REST requests went over http:// elsewhere while suspended"
    );
}

/// The switch turned off while a session runs, then a sign-out: the
/// revoke goes through the running session (it belongs to that session,
/// which the switch does not cut), as `docs/mobile.md` says. Pins the
/// documented behaviour.
#[cfg(unix)]
#[test]
fn sign_out_during_the_running_session_revokes_through_it() {
    if proxied() || any_proxy() {
        return;
    }
    let mock = MockRc::start();
    let rk = start(&dirs("ct-logout-running"));
    rk.set_allow_cleartext(true);
    let account = rk
        .add_server(probe(&rk, elsewhere(&mock)).unwrap())
        .unwrap();
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    rk.set_allow_cleartext(false);
    assert!(online(&account.state()));
    let a = account.clone();
    let out = block_on_foreign(async move { a.logout(false).await });
    assert_eq!(out, Ok(()));
    assert_eq!(mock.requests_to("POST", "/api/v1/logout").len(), 1);
}

/// The switch turned off during a suspension (the account keeps the REST
/// client made while cleartext was allowed, and has no session), then a
/// sign-out: the revoke is refused, nothing is sent, the local sign-out
/// happens all the same. Seen to catch: `signout::rest_with` without its
/// check (the kept client revoked the token).
#[cfg(unix)]
#[test]
fn sign_out_while_suspended_after_switch_off_is_refused() {
    if proxied() || any_proxy() {
        return;
    }
    let mock = MockRc::start();
    let rk = start(&dirs("ct-logout-suspended"));
    rk.set_allow_cleartext(true);
    let account = rk
        .add_server(probe(&rk, elsewhere(&mock)).unwrap())
        .unwrap();
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    let r = rk.clone();
    call("suspend", async move { r.suspend().await }).unwrap();
    rk.set_allow_cleartext(false);
    let a = account.clone();
    let out = block_on_foreign(async move { a.logout(false).await });
    assert!(refused(&out), "{out:?}");
    assert_eq!(
        account.state().phase,
        AccountPhase::SignedOut { reason: None }
    );
    // A window in which no request may arrive.
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert!(mock.requests_to("POST", "/api/v1/logout").is_empty());
}

/// A download from a loopback `http://` server follows no redirect to
/// another host while cleartext is not allowed; with it allowed, it does.
/// Seen to catch: `cleartext::rest_config` returning the default (the
/// redirect was followed to the other mock).
#[test]
fn loopback_download_follows_no_redirect_elsewhere() {
    if proxied() {
        return;
    }
    let other = MockRc::start();
    other.route("GET", "/x.png", Reply::raw(200, "image/png", "ELSEWHERE"));
    let target = format!("{}/x.png", elsewhere(&other));
    let redirecting = |mock: &MockRc| {
        mock.route(
            "GET",
            "/file-upload/f1/r.png",
            Reply::raw(302, "text/plain", "").header("location", &target),
        );
    };
    let s = support::rooms::setup_with("ct-redirect", |m| redirecting(m));
    let url = format!("{}/file-upload/f1/r.png", s.mock.url());
    assert!(fetch(&s.account, url).is_err());
    s.mock
        .wait_request(|r| r.is("GET", "/file-upload/f1/r.png"));
    assert!(other.requests().is_empty());

    if !cfg!(unix) || any_proxy() {
        return;
    }
    // Allowed before the sign-in: the account's client follows it.
    let mock = MockRc::start();
    support::rooms::RoomsMock::install(&mock);
    redirecting(&mock);
    let dirs = dirs("ct-redirect-allowed");
    let rk = start(&dirs);
    rk.set_allow_cleartext(true);
    let account = rk.add_server(probe(&rk, mock.url()).unwrap()).unwrap();
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    let asset = fetch(&account, format!("{}/file-upload/f1/r.png", mock.url())).unwrap();
    assert_eq!(asset.bytes, b"ELSEWHERE");
    assert_eq!(other.requests_to("GET", "/x.png").len(), 1);
}
