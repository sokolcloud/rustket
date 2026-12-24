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

fn download(account: &Arc<Account>, url: String) -> Result<rustket_ffi::DownloadedFile, FfiError> {
    let a = account.clone();
    call("download", async move {
        a.download(url, None, None, None).await
    })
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
/// download went out), which `download` shares (`asset_client`).
#[test]
fn restored_account_is_refused_until_allowed() {
    if proxied() {
        return;
    }
    let (mock, rk, account, rec) = restored_elsewhere("ct-restored");
    let avatar = format!("{}/avatar/bob", elsewhere(&mock));
    assert!(refused(&fetch(&account, avatar.clone())));
    assert!(refused(&download(&account, avatar.clone())));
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

/// The switch turned off while files are sent, then a suspension: the file
/// that waited does not start over `http://` elsewhere, it fails
/// `CleartextNotAllowed` when its turn comes. Pins the check of
/// `asset_client` at each start.
#[cfg(unix)]
#[test]
fn cleartext_switched_off_fails_the_waiting_upload() {
    use rustket_ffi::{FileOptions, FileToSend, UploadState};
    use serde_json::json;
    use support::mock_rc::Gate;
    use support::rooms as r;
    if proxied() || any_proxy() {
        return;
    }
    let mock = MockRc::start();
    r::RoomsMock::install(&mock);
    let gate = Gate::new();
    let media = format!("/api/v1/rooms.media/{}", r::MAIN);
    let answer = json!({"file": {"_id": "f", "url": "/file-upload/f/x"}, "success": true});
    mock.route("POST", &media, Reply::json(200, answer).held(&gate));
    let rk = start(&dirs("ct-upload"));
    rk.set_allow_cleartext(true);
    let account = rk
        .add_server(probe(&rk, elsewhere(&mock)).unwrap())
        .unwrap();
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    let room = r::open(&account, r::MAIN, &r::RoomRec::new()).unwrap();
    let path = Path::new(&dirs("ct-upload-files").cache_dir).join("a.txt");
    std::fs::write(&path, "a file").unwrap();
    let ids = [(); 3].map(|()| {
        let (room, path) = (room.clone(), path.to_string_lossy().into_owned());
        let file = FileToSend {
            path,
            name: "a.txt".into(),
            mime: None,
            width: None,
            height: None,
        };
        call("send_file", async move {
            room.send_file(file, FileOptions::default()).await
        })
        .unwrap()
    });
    wait_until("two at the server", || {
        mock.requests_to("POST", &media).len() == 2
    });
    rk.set_allow_cleartext(false);
    let rr = rk.clone();
    call("suspend", async move { rr.suspend().await }).unwrap();
    gate.open();
    wait_until("the uploads ended", || account.state().uploads_active == 0);
    assert_eq!(mock.requests_to("POST", &media).len(), 2);
    let rows = room.uploads();
    assert!(
        rows.iter().any(|u| u.id == ids[2]
            && matches!(&u.state, UploadState::Failed { error }
                if error.kind == ErrorKind::CleartextNotAllowed)),
        "{rows:?}"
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

/// The storage that the server redirects its files to gets new connections when
/// the session is back, as the place of the server is asked again then, and the
/// file loads before, meanwhile and after.
#[test]
fn a_return_renews_the_connections_to_the_storage() {
    use std::io::{Read, Write};
    use std::sync::atomic::{AtomicUsize, Ordering};

    if proxied() || any_proxy() {
        return;
    }
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let conns = Arc::new(AtomicUsize::new(0));
    let accepted = conns.clone();
    std::thread::spawn(move || {
        for s in listener.incoming() {
            let mut s = s.unwrap();
            accepted.fetch_add(1, Ordering::SeqCst);
            std::thread::spawn(move || {
                let mut buf = [0; 4096];
                while s.read(&mut buf).is_ok_and(|n| n > 0) {
                    let a =
                        "HTTP/1.1 200 OK\r\ncontent-type: image/png\r\ncontent-length: 2\r\n\r\nS3";
                    let _ = s.write_all(a.as_bytes());
                }
            });
        }
    });
    let mock = MockRc::start();
    support::rooms::RoomsMock::install(&mock);
    mock.route(
        "GET",
        "/file-upload/f1/s.png",
        Reply::raw(302, "text/plain", "")
            .header("location", &format!("http://127.0.0.1:{port}/s.png")),
    );
    let rk = start(&dirs("ct-storage"));
    rk.set_allow_cleartext(true);
    let account = rk.add_server(probe(&rk, mock.url()).unwrap()).unwrap();
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    let load = || {
        let url = format!("{}/file-upload/f1/s.png", mock.url());
        assert_eq!(fetch(&account, url).unwrap().bytes, b"S3");
        conns.load(Ordering::SeqCst)
    };
    let connected = || account.state().connection == Connection::Online;
    wait_until("connected", connected);
    load();
    mock.refuse_websocket(true);
    mock.kill();
    wait_until("offline", || !connected());
    let away = load();
    assert_eq!(load(), away, "used again");
    mock.refuse_websocket(false);
    // By itself: a reconnect asked for renews everything.
    wait_until("back", connected);
    assert_eq!(load(), away + 1);
}

/// The switch turned off while a session elsewhere runs: `Room.search` and
/// `Room.locate` (of a message that is not loaded) answer
/// `CleartextNotAllowed` and send nothing. Seen to catch: the check of
/// `rooms::search` removed (the search went out; the reviewer's mutant S20)
/// and the one of `links::locate_step` (the message was fetched; L11).
#[cfg(unix)]
#[test]
fn switch_turned_off_stops_search_and_locate() {
    use support::rooms::{MAIN, RoomRec, RoomsMock, ThreadRoutes, first_page, mid, open};
    use support::search::{captured_page, install, search, searches};

    if proxied() || any_proxy() {
        return;
    }
    let mock = MockRc::start();
    let rooms = RoomsMock::install(&mock);
    let _threads = ThreadRoutes::install(&mock, &rooms);
    let route = install(&mock);
    let rk = start(&dirs("ct-search"));
    rk.set_allow_cleartext(true);
    let account = rk
        .add_server(probe(&rk, elsewhere(&mock)).unwrap())
        .unwrap();
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    let obs = RoomRec::new();
    let room = open(&account, MAIN, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    route.push(captured_page(MAIN));
    assert!(search(&room, "zebra", 0).is_ok());
    rk.set_allow_cleartext(false);
    let sent = searches(&mock).len();
    let s = search(&room, "zebra", 0);
    assert!(
        matches!(s, Err(FfiError::CleartextNotAllowed { .. })),
        "{s:?}"
    );
    assert_eq!(searches(&mock).len(), sent);
    // MAIN's first page holds its messages 70 to 119.
    let (r, id) = (room.clone(), mid(MAIN, 3));
    let l = call("locate", async move { r.locate(id).await });
    assert!(
        matches!(l, Err(FfiError::CleartextNotAllowed { .. })),
        "{l:?}"
    );
    assert!(
        mock.requests_to("GET", "/api/v1/chat.getMessage")
            .is_empty()
    );
    room.detach();
}

/// The switch turned off while a session elsewhere runs: a message search
/// of every room stops (`Stopped { NotConnected }`, its requests dropped),
/// a new query answers `CleartextNotAllowed`, and nothing more is sent
/// (the provider's lookup, `rocketchatSearch.search`, `chat.search`). Seen
/// to catch: the check of `account::search::client` removed (the run went
/// on and asked the third room once one of the two held answers ended)
/// and the one of `account::search::query` (the new query was taken).
#[cfg(unix)]
#[test]
fn switch_turned_off_stops_the_message_search() {
    use rustket_ffi::{SearchPhase, SearchStop};
    use support::find::serve_rooms;
    use support::mock_rc::Gate;
    use support::rooms::{RoomsMock, T0};
    use support::search_all::*;

    if proxied() || any_proxy() {
        return;
    }
    let mock = MockRc::start();
    let _rooms = RoomsMock::install(&mock);
    let (subs, all) = rooms(0);
    serve_rooms(&mock, subs, all);
    let routes = Routes::install(&mock);
    let gate = Gate::new();
    routes.search.push(B, found(docs_of(B, 1, T0)).held(&gate));
    routes.search.push(A, found(docs_of(A, 1, T0)).held(&gate));
    let rk = start(&dirs("ct-search-all"));
    rk.set_allow_cleartext(true);
    let account = rk
        .add_server(probe(&rk, elsewhere(&mock)).unwrap())
        .unwrap();
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    let obs = SearchRec::new();
    let search = open_search(&account, &obs).unwrap();
    let serial = set_query(&search, "found").unwrap();
    // Two held: nothing else starts until one ends.
    wait_searches(&mock, 2);
    rk.set_allow_cleartext(false);
    let before = mock.requests().len();
    let r = set_query(&search, "found");
    assert!(refused(&r), "{r:?}");
    obs.wait_snapshot("stopped", |x| {
        x.serial == serial
            && x.phase
                == SearchPhase::Stopped {
                    why: SearchStop::NotConnected,
                }
    });
    gate.open();
    std::thread::sleep(std::time::Duration::from_millis(2500));
    let sent: Vec<String> = mock.requests()[before..]
        .iter()
        .map(|r| r.path.clone())
        .filter(|p| !p.contains("subscriptions.read"))
        .collect();
    assert!(sent.is_empty(), "{sent:?}");
    assert_eq!(lookups(&mock), 1);
    search.detach();
}

/// The calls of the room details: with the switch turned off while a
/// session elsewhere runs, the three reads that ask the server, the user's
/// card and the three room actions answer `CleartextNotAllowed` and send
/// nothing. Seen to catch: the check of `details::checks` removed, the one
/// of `room_actions::step` and the card's (the reviewer's mutants M24, M46,
/// M47), and the people's writes (`member_action`, `invite`, `invite_link`:
/// the check of `people::checks` removed), and the room's administration
/// (`save_settings`, `set_archived`, `delete`: the check of
/// `room_actions::step`; the read of the room after a refused save of
/// several fields: the check of `room_actions::reread`). `Room.suggest` too: with `ask_server` refused, without it the
/// account's own answer with nothing loaded (`pending` false: the server
/// cannot be asked); seen to catch the checks of `suggest::client` and
/// `suggest::asking_client` removed (the members' load and the query went
/// out).
#[cfg(unix)]
#[test]
fn switch_turned_off_stops_the_room_details() {
    use serde_json::json;
    use support::details::*;
    use support::rooms::{MAIN, RoomRec, RoomsMock, T0, first_page, iso, open};

    if proxied() || any_proxy() {
        return;
    }
    let mock = MockRc::start();
    let _rooms = RoomsMock::install(&mock);
    let list: Vec<serde_json::Value> = [
        "leave-c",
        "leave-p",
        "view-c-room",
        "view-d-room",
        "set-moderator",
        "add-user-to-joined-room",
        "create-invite-links",
        "edit-room",
        "archive-room",
        "delete-c",
    ]
    .into_iter()
    .map(|id| json!({"_id": id, "roles": ["admin", "user"], "_updatedAt": iso(T0)}))
    .collect();
    mock.route(
        "GET",
        "/api/v1/permissions.listAll",
        Reply::json(200, json!({"update": list, "remove": [], "success": true})),
    );
    let routes = DetailsRoutes::install(&mock);
    let _actions = ActionRoutes::install(&mock);
    let rk = start(&dirs("ct-details"));
    rk.set_allow_cleartext(true);
    let account = rk
        .add_server(probe(&rk, elsewhere(&mock)).unwrap())
        .unwrap();
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    let obs = RoomRec::new();
    let room = open(&account, MAIN, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    routes.members.push(page("members", Vec::new()));
    assert!(members(&room, "", false, 0).is_ok());
    // A save of two fields whose refusal comes after the switch was turned
    // off: answered as it is, the room not read (`room_actions::reread`).
    let gate = support::mock_rc::Gate::new();
    mock.route(
        "POST",
        "/api/v1/rooms.saveRoomSettings",
        Reply::json(
            400,
            json!({"success": false, "errorType": "error-action-not-allowed", "error": "x"}),
        )
        .held(&gate),
    );
    let r = room.clone();
    let saving = std::thread::spawn(move || {
        call("save_settings", async move {
            let changes = rustket_ffi::RoomSettingsChanges {
                topic: Some("two".into()),
                description: Some("fields".into()),
                ..Default::default()
            };
            r.save_settings(changes).await
        })
    });
    mock.wait_request(|r| r.is("POST", "/api/v1/rooms.saveRoomSettings"));
    rk.set_allow_cleartext(false);
    gate.open();
    assert_eq!(
        join_within(saving),
        Err(FfiError::Refused {
            refusal: rustket_ffi::Refusal::NotAllowed
        })
    );
    assert!(mock.requests_to("GET", "/api/v1/rooms.info").is_empty());
    let before = mock.requests().len();
    let refused = |r: Result<(), FfiError>, what: &str| {
        assert!(
            matches!(r, Err(FfiError::CleartextNotAllowed { .. })),
            "{what}: {r:?}"
        );
    };
    refused(members(&room, "", false, 0).map(|_| ()), "members");
    refused(
        files(&room, rustket_ffi::FileKind::All, "", 0).map(|_| ()),
        "files",
    );
    refused(
        message_list(&room, rustket_ffi::MessageListKind::Pinned, 0).map(|_| ()),
        "message_list",
    );
    refused(user_card(&account, "bob", None).map(|_| ()), "user_card");
    refused(set_favorite(&room, true), "set_favorite");
    refused(hide(&room), "hide");
    refused(leave(&room), "leave");
    let r = room.clone();
    refused(
        call("member_action", async move {
            r.member_action(
                "u-bob".into(),
                "bob".into(),
                rustket_ffi::MemberAction::SetModerator,
            )
            .await
        }),
        "member_action",
    );
    let r = room.clone();
    refused(
        call("invite", async move { r.invite(vec!["bob".into()]).await }).map(|_| ()),
        "invite",
    );
    let r = room.clone();
    refused(
        call("invite_link", async move { r.invite_link().await }).map(|_| ()),
        "invite_link",
    );
    let r = room.clone();
    refused(
        call("save_settings", async move {
            let changes = rustket_ffi::RoomSettingsChanges {
                topic: Some("a new topic".into()),
                ..Default::default()
            };
            r.save_settings(changes).await
        }),
        "save_settings",
    );
    let r = room.clone();
    refused(
        call("set_archived", async move { r.set_archived(true).await }),
        "set_archived",
    );
    let r = room.clone();
    refused(call("delete", async move { r.delete().await }), "delete");
    let r = room.clone();
    let asked = call(
        "suggest",
        async move { r.suggest("@b".into(), 2, true).await },
    );
    refused(asked.map(|_| ()), "suggest");
    let r = room.clone();
    refused(
        call("run_command", async move {
            r.run_command("/topic x".into()).await
        }),
        "run_command",
    );
    let r = room.clone();
    let local = call(
        "suggest",
        async move { r.suggest("@b".into(), 2, false).await },
    )
    .unwrap()
    .unwrap();
    assert!(!local.pending);
    let sent: Vec<String> = mock.requests()[before..]
        .iter()
        .map(|r| r.path.clone())
        .filter(|p| !p.contains("subscriptions.read"))
        .collect();
    assert!(sent.is_empty(), "{sent:?}");
    room.detach();
}

/// Video calls: with the switch turned off while a session elsewhere runs,
/// the three calls answer `CleartextNotAllowed` and a reported row asks for
/// nothing; turned on again, the row is asked for. Seen to catch: the check
/// removed from `calls::ready`.
#[cfg(unix)]
#[test]
fn switch_turned_off_stops_the_video_calls() {
    use serde_json::json;
    use support::rooms::{BOB, QUIET, RoomRec, RoomsMock, T0, iso, message, open, row};

    if proxied() || any_proxy() {
        return;
    }
    let mock = MockRc::start();
    let rooms = RoomsMock::install(&mock);
    let ts = T0 + 1_000_000;
    let mut m = message(QUIET, "m-call", ts, (BOB, "bob"), "");
    m["t"] = json!("videoconf");
    m["blocks"] = json!([{"type": "video_conf", "callId": "c1"}]);
    let mut history = rooms.history.lock().unwrap();
    history.get_mut(QUIET).unwrap().push((ts, m));
    drop(history);
    let list = json!([
        {"_id": "call-management", "roles": ["user"], "_updatedAt": iso(T0)},
        {"_id": "view-c-room", "roles": ["user"], "_updatedAt": iso(T0)},
    ]);
    mock.route(
        "GET",
        "/api/v1/permissions.listAll",
        Reply::json(200, json!({"update": list, "remove": [], "success": true})),
    );
    let rk = start(&dirs("ct-calls"));
    rk.set_allow_cleartext(true);
    let account = rk
        .add_server(probe(&rk, elsewhere(&mock)).unwrap())
        .unwrap();
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    let obs = RoomRec::new();
    let room = open(&account, QUIET, &obs).unwrap();
    let t = obs.wait_timeline("the call's message", |t| {
        row(t, "m-call").is_some() && t.first_page_loaded
    });
    assert!(row(&t, "m-call").unwrap().call.is_some());
    assert_eq!(
        t.header.video_call,
        Some(rustket_ffi::VideoCallOffer::Available)
    );
    room.set_visible(true);
    let asked = || -> Vec<String> {
        let all = mock.requests();
        let paths = all.iter().map(|r| r.path.clone());
        paths.filter(|p| p.contains("video-conference.")).collect()
    };

    rk.set_allow_cleartext(false);
    let a = account.clone();
    let r = call("video_call_options", async move {
        a.video_call_options(QUIET.into()).await
    });
    assert!(refused(&r), "{r:?}");
    let a = account.clone();
    let r = call("start_video_call", async move {
        a.start_video_call(QUIET.into()).await
    });
    assert!(refused(&r), "{r:?}");
    let a = account.clone();
    let r = call("join_video_call", async move {
        a.join_video_call("c1".into(), true, true).await
    });
    assert!(refused(&r), "{r:?}");
    support::rooms::shown(&room, "m-call");
    std::thread::sleep(std::time::Duration::from_millis(500));
    assert!(asked().is_empty(), "{:?}", asked());

    rk.set_allow_cleartext(true);
    support::rooms::shown(&room, "m-call");
    mock.wait_request(|r| r.path.contains("video-conference."));
    let sent = asked();
    assert!(
        sent.len() == 1 && sent[0].contains("video-conference.info"),
        "{sent:?}"
    );
}

/// The rule is asked again before each later name of an invite: with the
/// switch turned off while the first name's request runs (a session
/// elsewhere), the invite stops `CleartextNotAllowed` before the second
/// name, which is not asked.
#[cfg(unix)]
#[test]
fn switch_turned_off_stops_an_invite_before_its_next_name() {
    use serde_json::json;
    use support::rooms::{MAIN, RoomRec, RoomsMock, T0, first_page, iso, open};

    if proxied() || any_proxy() {
        return;
    }
    let mock = MockRc::start();
    let _rooms = RoomsMock::install(&mock);
    let list: Vec<serde_json::Value> = ["view-c-room", "add-user-to-joined-room"]
        .into_iter()
        .map(|id| json!({"_id": id, "roles": ["admin", "user"], "_updatedAt": iso(T0)}))
        .collect();
    mock.route(
        "GET",
        "/api/v1/permissions.listAll",
        Reply::json(200, json!({"update": list, "remove": [], "success": true})),
    );
    let gate = support::mock_rc::Gate::new();
    mock.route(
        "POST",
        "/api/v1/channels.invite",
        Reply::json(200, json!({"success": true})).held(&gate),
    );
    let rk = start(&dirs("ct-invite"));
    rk.set_allow_cleartext(true);
    let account = rk
        .add_server(probe(&rk, elsewhere(&mock)).unwrap())
        .unwrap();
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    let obs = RoomRec::new();
    let room = open(&account, MAIN, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    let r = room.clone();
    let inviting = std::thread::spawn(move || {
        call("invite", async move {
            r.invite(vec!["carol".into(), "dave".into()]).await
        })
    });
    mock.wait_request(|r| r.is("POST", "/api/v1/channels.invite"));
    rk.set_allow_cleartext(false);
    gate.open();
    let out = join_within(inviting).unwrap();
    assert_eq!(out.added, ["carol"]);
    assert!(out.failed.is_empty());
    let stop = out.stopped.unwrap();
    assert_eq!(stop.error.kind, ErrorKind::CleartextNotAllowed);
    assert_eq!(stop.unsure, None);
    assert_eq!(stop.not_tried, ["dave"]);
    assert_eq!(mock.requests_to("POST", "/api/v1/channels.invite").len(), 1);
    room.detach();
}
