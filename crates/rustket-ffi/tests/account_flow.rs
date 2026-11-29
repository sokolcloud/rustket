//! Adding a server (the probe, the certificate check, the config entry) and
//! the account behind it (password login, the session, the room list and the
//! observer), against the mock server of `support/mock_rc.rs`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

use rustket_core::ServerId;
use rustket_ffi::{
    Account, AccountNotice, AccountObserver, AccountPhase, AccountSnapshot, AuthRejection,
    BadgeVariant, Connection, ErrorKind, FfiError, HostDirs, HostSecretStore, HostSecretStoreError,
    LogLevel, LogSink, LoginOutcome, LoginService, LoginServiceKind, RoomKind, RoomListSnapshot,
    RoomRow, Rustket, SecretsBackend, ServerCandidate, SignedOutReason, SyncStatus, TextLabel,
    TextValue, TwoFactorMethod, set_log_sink,
};
use serde_json::{Value, json};
use support::mock_rc::{Gate, MockRc, Reply, TOKEN, UID, WAIT, fixture};
use support::{block_on_foreign, dirs, proxied};

fn start(dirs: &HostDirs) -> Arc<Rustket> {
    let rk = Rustket::with_memory_secrets(dirs.clone()).unwrap();
    let r = rk.clone();
    block_on_foreign(async move { r.start().await }).unwrap();
    rk
}

fn probe(rk: &Arc<Rustket>, url: String) -> Result<Arc<ServerCandidate>, FfiError> {
    let rk = rk.clone();
    block_on_foreign(async move { rk.probe_server(url).await })
}

#[test]
fn probe_reads_meta_and_services() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    mock.set_setting("Site_Name", json!("Team \u{202E}Chat"));
    mock.set_setting("LDAP_Enable", json!(true));
    let rk = start(&dirs("probe"));
    let info = probe(&rk, format!(" {}/?x=1 ", mock.url())).unwrap().info();
    assert_eq!(info.url, mock.url());
    assert_eq!(info.version.as_deref(), Some("8.9"));
    assert_eq!(info.site_name, "Team Chat", "bidi controls are dropped");
    assert!(info.login.form);
    assert!(info.login.ldap);
    assert_eq!(info.existing_server_id, None);
    // settings_oauth.json: the services the server shows, in its order.
    let services: Vec<(String, LoginServiceKind)> = info
        .login
        .services
        .iter()
        .map(|s| (s.name.clone(), s.kind))
        .collect();
    assert_eq!(
        services,
        [
            ("cas".to_owned(), LoginServiceKind::Cas),
            ("gitlab".to_owned(), LoginServiceKind::OAuth),
            ("google".to_owned(), LoginServiceKind::OAuth),
            ("github".to_owned(), LoginServiceKind::OAuth),
            ("keycloak".to_owned(), LoginServiceKind::OAuth),
            ("saml".to_owned(), LoginServiceKind::Saml),
        ]
    );
    let saml: &LoginService = info.login.services.last().unwrap();
    assert_eq!(saml.label, "Company SSO");
    // The public settings were asked for by id.
    let settings = mock.wait_request(|r| r.is("GET", "/api/v1/settings.public"));
    let ids = settings.query_param("_id").unwrap();
    assert!(ids.split(',').any(|i| i == "Site_Name"), "{ids}");
    assert_eq!(mock.requests_to("GET", "/api/info").len(), 1);
}

#[test]
fn probe_untrusted_certificate_is_certificate_error() {
    if proxied() {
        return;
    }
    let mock = MockRc::start_tls();
    let rk = Rustket::with_memory_secrets(dirs("tls")).unwrap();
    let r = probe(&rk, mock.url_localhost());
    assert!(
        matches!(&r, Err(FfiError::Certificate { host: Some(h) }) if h == "localhost"),
        "{:?}",
        r.err()
    );
    assert!(mock.requests().is_empty(), "a request passed the handshake");
}

#[test]
fn probe_refuses_what_is_not_rocket_chat() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    mock.route(
        "GET",
        "/api/info",
        Reply::raw(200, "text/html", "<html>hi</html>"),
    );
    let rk = Rustket::with_memory_secrets(dirs("not-rc")).unwrap();
    assert_eq!(
        probe(&rk, mock.url()).map(|_| ()),
        Err(FfiError::NotRocketChat)
    );
    mock.route(
        "GET",
        "/api/info",
        Reply::raw(404, "text/plain", "Not Found"),
    );
    assert_eq!(
        probe(&rk, mock.url()).map(|_| ()),
        Err(FfiError::NotRocketChat)
    );
    let r = probe(&rk, "https://user:S3cretPw@chat.example.com".to_owned());
    assert!(
        matches!(&r, Err(FfiError::InvalidUrl { reason }) if !reason.contains("S3cretPw")),
        "{:?}",
        r.err()
    );
}

#[test]
fn add_server_writes_entry_and_refuses_duplicate() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let dirs = dirs("add");

    // Before `start` there is no config to add to.
    let cold = Rustket::with_memory_secrets(dirs.clone()).unwrap();
    assert!(cold.accounts().is_empty());
    let candidate = probe(&cold, mock.url()).unwrap();
    assert!(matches!(
        cold.add_server(candidate.clone()),
        Err(FfiError::NotInitialized { .. })
    ));
    drop(cold);

    let rk = start(&dirs);
    assert!(rk.accounts().is_empty());
    let account = rk.add_server(candidate.clone()).unwrap();
    let sid = account.server_id();
    let info = account.info();
    assert_eq!(info.url, mock.url());
    assert_eq!(info.name, "Mock Chat");
    assert!(!info.signed_in);
    assert_eq!(rk.accounts(), std::slice::from_ref(&info));
    assert_eq!(rk.account(sid.clone()).unwrap().server_id(), sid);
    assert!(matches!(
        rk.account("not-a-server".into()),
        Err(FfiError::UnknownServer)
    ));
    // The same candidate again, and a fresh probe that now knows the server.
    assert_eq!(
        rk.add_server(candidate).map(|_| ()),
        Err(FfiError::ServerExists {
            server_id: sid.clone()
        })
    );
    let again = probe(&rk, format!("{}/", mock.url())).unwrap();
    assert_eq!(
        again.info().existing_server_id.as_deref(),
        Some(sid.as_str())
    );
    assert_eq!(
        rk.add_server(again).map(|_| ()),
        Err(FfiError::ServerExists {
            server_id: sid.clone()
        })
    );
    // Dropping the last `Rustket` waits for the config writer.
    drop(rk);

    let config = rustket_core::AppConfig::load(Path::new(&dirs.config_dir)).unwrap();
    assert_eq!(config.servers.len(), 1);
    let entry = &config.servers[0];
    assert_eq!(entry.id.as_str(), sid);
    assert_eq!(entry.url, mock.url());
    assert_eq!(entry.display_name, "Mock Chat");
    assert_eq!(entry.user_id, None);
    assert_eq!(
        config.active_server.as_ref().map(|s| s.as_str()),
        Some(sid.as_str())
    );

    // A new process sees the server after `start`.
    let restarted = Rustket::with_memory_secrets(dirs.clone()).unwrap();
    assert!(matches!(
        restarted.account(sid.clone()),
        Err(FfiError::UnknownServer)
    ));
    let r = restarted.clone();
    let listed = block_on_foreign(async move { r.start().await }).unwrap();
    assert_eq!(listed, [info]);
    assert_eq!(restarted.account(sid.clone()).unwrap().server_id(), sid);
}

// --- the account ------------------------------------------------------------

const FIXTURE_ROOM: &str = "6aef4cdcf7fd708252117574";

/// What an observer received, in order.
#[derive(Default)]
struct Seen {
    states: Vec<AccountSnapshot>,
    lists: Vec<RoomListSnapshot>,
    notices: Vec<AccountNotice>,
}

/// Records every callback. `gate` makes the first `on_room_list` wait for the
/// test; `fail` makes every callback return an error after recording.
#[derive(Default)]
struct Recorder {
    seen: Mutex<Seen>,
    changed: Condvar,
    gate: Mutex<Option<(Sender<()>, Receiver<()>)>>,
    fail: bool,
}

impl Recorder {
    fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    fn result(&self) -> Result<(), FfiError> {
        if self.fail {
            Err(FfiError::Internal {
                reason: "the observer failed".into(),
            })
        } else {
            Ok(())
        }
    }

    fn record(&self, f: impl FnOnce(&mut Seen)) {
        f(&mut self.seen.lock().unwrap());
        self.changed.notify_all();
    }

    /// Waits (at most [`WAIT`]) until `f` finds something in what was seen.
    fn wait<R>(&self, what: &str, f: impl Fn(&Seen) -> Option<R>) -> R {
        let deadline = Instant::now() + WAIT;
        let mut seen = self.seen.lock().unwrap();
        loop {
            if let Some(r) = f(&seen) {
                return r;
            }
            let left = deadline
                .checked_duration_since(Instant::now())
                .unwrap_or_else(|| panic!("timed out waiting for {what}"));
            seen = self.changed.wait_timeout(seen, left).unwrap().0;
        }
    }

    fn wait_state(&self, what: &str, pred: impl Fn(&AccountSnapshot) -> bool) -> AccountSnapshot {
        self.wait(what, |s| s.states.iter().rev().find(|x| pred(x)).cloned())
    }

    fn wait_list(&self, what: &str, pred: impl Fn(&RoomListSnapshot) -> bool) -> RoomListSnapshot {
        self.wait(what, |s| s.lists.iter().rev().find(|x| pred(x)).cloned())
    }
}

impl AccountObserver for Recorder {
    fn on_state(&self, state: AccountSnapshot) -> Result<(), FfiError> {
        self.record(|s| s.states.push(state));
        self.result()
    }

    fn on_room_list(&self, list: RoomListSnapshot) -> Result<(), FfiError> {
        let gate = self.gate.lock().unwrap().take();
        if let Some((entered, release)) = gate {
            entered.send(()).unwrap();
            release.recv().unwrap();
        }
        self.record(|s| s.lists.push(list));
        self.result()
    }

    fn on_notice(&self, notice: AccountNotice) -> Result<(), FfiError> {
        self.record(|s| s.notices.push(notice));
        self.result()
    }
}

/// A started `Rustket` with the mock server added; the account is signed out.
fn account_on(mock: &MockRc, name: &str) -> (Arc<Rustket>, Arc<Account>, HostDirs) {
    let dirs = dirs(name);
    let rk = start(&dirs);
    let candidate = probe(&rk, mock.url()).unwrap();
    let account = rk.add_server(candidate).unwrap();
    (rk, account, dirs)
}

fn login(account: &Arc<Account>, user: &str, password: &str) -> Result<LoginOutcome, FfiError> {
    let (a, user, password) = (account.clone(), user.to_owned(), password.to_owned());
    block_on_foreign(async move { a.login_password(user, password).await })
}

fn online(s: &AccountSnapshot) -> bool {
    s.phase == AccountPhase::SignedIn
        && s.connection == Connection::Online
        && s.sync == SyncStatus::Idle
}

/// Signs in and waits until the session is online, the initial load is in and
/// a room list with rooms was published (all after this call).
fn sign_in(account: &Arc<Account>, rec: &Recorder) {
    let (states, lists) = {
        let seen = rec.seen.lock().unwrap();
        (seen.states.len(), seen.lists.len())
    };
    assert_eq!(login(account, "alice", "pw"), Ok(LoginOutcome::SignedIn));
    rec.wait("online", |s| {
        s.states[states..].iter().find(|x| online(x)).cloned()
    });
    rec.wait("a room list", |s| {
        s.lists[lists..]
            .iter()
            .find(|l| !l.sections.is_empty())
            .cloned()
    });
}

fn row<'a>(list: &'a RoomListSnapshot, rid: &str) -> Option<&'a RoomRow> {
    list.sections
        .iter()
        .flat_map(|s| &s.rooms)
        .find(|r| r.rid == rid)
}

/// The text values inside a preview line, depth first.
fn texts(t: &rustket_ffi::LocalizedText, out: &mut Vec<String>) {
    for a in &t.args {
        match &a.value {
            TextValue::Text { value } => out.push(value.clone()),
            TextValue::Localized { value } => texts(value, out),
            TextValue::Count { .. } => {}
        }
    }
}

/// Polls `path` until `pred` holds for its text (the config writer saves in
/// the background).
fn wait_file(path: &Path, pred: impl Fn(&str) -> bool) -> String {
    let deadline = Instant::now() + WAIT;
    loop {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        if pred(&text) {
            return text;
        }
        assert!(
            Instant::now() < deadline,
            "{} never matched",
            path.display()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn password_login_starts_session_and_publishes_room_list() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let (rk, account, dirs) = account_on(&mock, "login");
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    let first = rec.wait_state("the signed-out state", |_| true);
    assert_eq!(first.phase, AccountPhase::SignedOut { reason: None });
    let screen = first.login.expect("a login screen");
    assert_eq!(screen.site_name, "Mock Chat");
    assert!(screen.options.is_some_and(|o| o.form));

    assert_eq!(login(&account, "alice", "pw"), Ok(LoginOutcome::SignedIn));
    // The state already shows what the call returned.
    assert_eq!(account.state().phase, AccountPhase::SignedIn);
    assert!(account.info().signed_in);
    assert!(rk.accounts()[0].signed_in);
    let login_req = mock.wait_request(|r| r.is("POST", "/api/v1/login"));
    assert_eq!(login_req.json()["user"], "alice");
    assert_ne!(
        login_req.json()["password"],
        "pw",
        "the password goes as a digest"
    );

    let state = rec.wait_state("online", online);
    let me = state.me.expect("me");
    assert_eq!(me.user_id, UID);
    assert_eq!(me.username.as_deref(), Some("alice"));
    assert!(state.login.is_none());
    assert!(account.info().signed_in);
    // The session resumed with the stored token and loaded everything.
    let (_, ddp_login) = mock.wait_ddp(|_, v| v["msg"] == "method" && v["method"] == "login");
    assert_eq!(ddp_login["params"][0]["resume"], TOKEN);
    assert!(
        !mock
            .requests_to("GET", "/api/v1/subscriptions.get")
            .is_empty()
    );

    // subscriptions_get.json + rooms_get.json: the DM with admin is closed
    // (`open: false`); the rest is grouped by type.
    let list = rec.wait_list("the room list", |l| !l.sections.is_empty());
    let shape: Vec<(String, Vec<&str>)> = list
        .sections
        .iter()
        .map(|s| {
            let mut rids: Vec<&str> = s.rooms.iter().map(|r| r.rid.as_str()).collect();
            rids.sort_unstable();
            (s.id.clone(), rids)
        })
        .collect();
    assert_eq!(
        shape,
        [
            ("discussions".to_owned(), vec!["6aef4cddf7fd7082521175bb"]),
            (
                "channels".to_owned(),
                vec![
                    "6aef4adcf7fd708252117507",
                    "6aef4cdcf7fd708252117574",
                    "GENERAL"
                ]
            ),
            (
                "private_groups".to_owned(),
                vec!["6aef4adcf7fd70825211750c"]
            ),
        ],
        "{list:#?}"
    );
    let channels = &list.sections[1];
    assert_eq!(
        channels.title,
        TextLabel::Localized {
            text: rustket_ffi::LocalizedText {
                key: "sidebar.channels".into(),
                args: vec![]
            }
        }
    );
    // The newest activity first.
    assert_eq!(channels.rooms[0].rid, FIXTURE_ROOM);
    let fixture_room = &channels.rooms[0];
    assert_eq!(fixture_room.name, "fixture-1794067676");
    assert_eq!(fixture_room.kind, RoomKind::Channel);
    assert_eq!(
        fixture_room.avatar_url,
        format!("{}/avatar/room/{FIXTURE_ROOM}?size=128", mock.url())
    );
    // One unread thread, under the Rocket.Chat scheme (the default).
    assert_eq!(fixture_room.indicator.count, 1);
    assert_eq!(fixture_room.indicator.variant, Some(BadgeVariant::Thread));
    let preview = fixture_room.preview.as_ref().expect("a preview");
    assert_eq!(preview.text.key, "preview.you");
    let mut t = Vec::new();
    texts(&preview.text, &mut t);
    assert_eq!(t, ["message with url preview https://example.com"]);
    // general: one unread message with a mention.
    let general = row(&list, "GENERAL").unwrap();
    assert_eq!(general.indicator.count, 1);
    assert_eq!(general.indicator.variant, Some(BadgeVariant::Mention));
    assert!(general.indicator.highlighted && general.indicator.marked);
    let discussion = &list.sections[0].rooms[0];
    assert_eq!(discussion.kind, RoomKind::Discussion);
    assert_eq!(discussion.name, "fixture-1794067676-discussion");

    // The filter narrows the list.
    account.set_room_filter("dev-".into());
    let filtered = rec.wait_list("the filtered list", |l| l.filter == "dev-");
    let mut rids: Vec<&str> = filtered
        .sections
        .iter()
        .flat_map(|s| s.rooms.iter().map(|r| r.rid.as_str()))
        .collect();
    rids.sort_unstable();
    assert_eq!(
        rids,
        ["6aef4adcf7fd708252117507", "6aef4adcf7fd70825211750c"]
    );
    assert_eq!(account.room_list(), filtered);

    // The server entry knows the user; the token is not in the config.
    let config = wait_file(&Path::new(&dirs.config_dir).join("config.toml"), |t| {
        t.contains(UID)
    });
    assert!(config.contains("alice"));
    assert!(!config.contains(TOKEN));
}

#[test]
fn room_list_prefs_are_shared_and_regroup_the_list() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let (rk, account, _dirs) = account_on(&mock, "prefs");
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    let mut prefs = rk.room_list_prefs();
    assert!(prefs.group_by_type);
    prefs.group_by_type = false;
    rk.set_room_list_prefs(prefs);
    assert_eq!(rk.room_list_prefs(), prefs);
    let list = rec.wait_list("one section", |l| {
        l.sections.len() == 1 && l.sections[0].id == "conversations"
    });
    assert_eq!(list.sections[0].rooms.len(), 5);
}

#[test]
fn slow_observer_gets_latest_snapshot_only() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let (_rk, account, _dirs) = account_on(&mock, "slow");
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);

    let slow = Recorder::new();
    let (entered_tx, entered) = channel();
    let (release, release_rx) = channel();
    *slow.gate.lock().unwrap() = Some((entered_tx, release_rx));
    account.set_observer(Some(slow.clone()));
    // The observer is inside its first `on_room_list` now.
    entered.recv_timeout(WAIT).unwrap();
    // Six lists computed one after another while it waits: `room_list`
    // serves each at once.
    let filters: Vec<String> = (0..5)
        .map(|i| format!("zz{i}"))
        .chain(["dev-".into()])
        .collect();
    for f in &filters {
        account.set_room_filter(f.clone());
        let deadline = Instant::now() + WAIT;
        while account.room_list().filter != *f {
            assert!(Instant::now() < deadline, "the actor never computed {f}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    release.send(()).unwrap();
    slow.wait_list("the final list", |l| l.filter == "dev-");
    let seen = slow.seen.lock().unwrap();
    // The gated call, then the newest list: none of the filters in between.
    assert!(
        seen.lists.len() <= 3,
        "{} lists delivered",
        seen.lists.len()
    );
    for l in &seen.lists[1..] {
        assert_eq!(l.filter, "dev-", "an older list was delivered");
    }
}

#[test]
fn failing_observer_does_not_stop_account() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let (_rk, account, _dirs) = account_on(&mock, "failing");
    let rec = Arc::new(Recorder {
        fail: true,
        ..Recorder::default()
    });
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    account.set_room_filter("general".into());
    let list = rec.wait_list("the filtered list", |l| l.filter == "general");
    assert_eq!(list.sections.len(), 1);
    assert!(online(&account.state()));
}

/// Removes itself from the account and reads it when dropped, as a Swift
/// `deinit` may do.
struct Reentrant {
    account: Weak<Account>,
    dropped: Mutex<Sender<()>>,
}

impl AccountObserver for Reentrant {
    fn on_state(&self, _: AccountSnapshot) -> Result<(), FfiError> {
        Ok(())
    }
    fn on_room_list(&self, _: RoomListSnapshot) -> Result<(), FfiError> {
        Ok(())
    }
    fn on_notice(&self, _: AccountNotice) -> Result<(), FfiError> {
        Ok(())
    }
}

impl Drop for Reentrant {
    fn drop(&mut self) {
        if let Some(a) = self.account.upgrade() {
            let _ = a.state();
            let _ = a.room_list();
            a.set_observer(None);
        }
        let _ = self.dropped.lock().unwrap().send(());
    }
}

#[test]
fn replaced_observer_may_reenter_on_drop() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let (_rk, account, _dirs) = account_on(&mock, "reenter");
    let (dropped_tx, dropped) = channel();
    account.set_observer(Some(Arc::new(Reentrant {
        account: Arc::downgrade(&account),
        dropped: Mutex::new(dropped_tx),
    })));
    let rec = Recorder::new();
    let (a, r) = (account.clone(), rec.clone());
    // Replaced from another thread, so a deadlock fails the test instead of
    // hanging it.
    std::thread::spawn(move || a.set_observer(Some(r)));
    dropped
        .recv_timeout(WAIT)
        .expect("replacing the observer deadlocked");
    // The account still works.
    assert_eq!(login(&account, "alice", "pw"), Ok(LoginOutcome::SignedIn));
    let deadline = Instant::now() + WAIT;
    while !online(&account.state()) {
        assert!(Instant::now() < deadline, "never online");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[derive(Default)]
struct Logs(Mutex<Vec<String>>);

impl LogSink for Logs {
    fn log(&self, level: LogLevel, target: String, message: String) -> Result<(), FfiError> {
        self.0
            .lock()
            .unwrap()
            .push(format!("{level:?} {target} {message}"));
        Ok(())
    }
}

/// The process-wide log sink at trace level, installed once for this binary.
fn logs() -> Arc<Logs> {
    static LOGS: OnceLock<Arc<Logs>> = OnceLock::new();
    LOGS.get_or_init(|| {
        let logs = Arc::new(Logs::default());
        set_log_sink(logs.clone(), LogLevel::Trace).unwrap();
        logs
    })
    .clone()
}

#[test]
fn no_token_in_snapshots_errors_or_logs() {
    if proxied() {
        return;
    }
    const PASSWORD: &str = "Pa55w0rd-9f3e1c";
    let logs = logs();
    let mock = MockRc::start();
    let (_rk, account, dirs) = account_on(&mock, "secrets");
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));

    mock.push_login(Reply::fixture(401, "login_unauthorized.json"));
    let refused = login(&account, "alice", PASSWORD).unwrap_err();
    assert_eq!(
        login(&account, "alice", PASSWORD),
        Ok(LoginOutcome::SignedIn)
    );
    rec.wait_state("online", online);
    rec.wait_list("a room list", |l| !l.sections.is_empty());
    // Something live, so the logs hold session traffic too.
    mock.stream(
        "stream-room-messages",
        "__my_messages__",
        json!([{"_id": "m-secret", "rid": FIXTURE_ROOM, "msg": "hello",
                "ts": {"$date": 1_794_067_677_488_i64}, "u": {"_id": "u2", "username": "bob"}},
               {"roomParticipant": true}]),
    );
    let config = wait_file(&Path::new(&dirs.config_dir).join("config.toml"), |t| {
        t.contains(UID)
    });

    // The same through LDAP, which sends the password itself.
    let ldap_mock = MockRc::start();
    ldap_mock.set_setting("LDAP_Enable", json!(true));
    let (_ldap_rk, ldap_account, _ldap_dirs) = account_on(&ldap_mock, "secrets-ldap");
    ldap_mock.push_login(Reply::fixture(401, "login_unauthorized.json"));
    let ldap_refused = login(&ldap_account, "alice", PASSWORD).unwrap_err();
    assert_eq!(
        login(&ldap_account, "alice", PASSWORD),
        Ok(LoginOutcome::SignedIn)
    );
    let ldap_req = ldap_mock.wait_request(|r| r.is("POST", "/api/v1/login"));
    assert_eq!(ldap_req.json()["ldapPass"], PASSWORD, "an LDAP login");

    let seen = rec.seen.lock().unwrap();
    let mut outputs = vec![
        format!("{refused:?}"),
        refused.to_string(),
        format!("{ldap_refused:?}"),
        ldap_refused.to_string(),
        format!("{:?}", account.state()),
        format!("{:?}", account.info()),
        format!("{:?}", account.room_list()),
        format!("{:?}", ldap_account.state()),
        config,
    ];
    outputs.extend(seen.states.iter().map(|s| format!("{s:?}")));
    outputs.extend(seen.lists.iter().map(|s| format!("{s:?}")));
    outputs.extend(seen.notices.iter().map(|s| format!("{s:?}")));
    drop(seen);
    let logged = logs.0.lock().unwrap().clone();
    assert!(!logged.is_empty(), "nothing was logged");
    outputs.extend(logged);
    // The digest the password login sends signs in like the password.
    let digest = rocketchat::auth::sha256_hex(PASSWORD);
    for out in &outputs {
        assert!(!out.contains(TOKEN), "token in {out}");
        assert!(!out.contains(PASSWORD), "password in {out}");
        assert!(!out.contains(&digest), "password digest in {out}");
    }
}

#[test]
fn wrong_password_is_unauthorized_and_stays_signed_out() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let (_rk, account, _dirs) = account_on(&mock, "wrong");
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    mock.push_login(Reply::fixture(401, "login_unauthorized.json"));
    assert_eq!(
        login(&account, "alice", "wrong"),
        Err(FfiError::Unauthorized {
            rejection: AuthRejection::InvalidCredentials
        })
    );
    mock.push_login(Reply::json(
        401,
        json!({"success": false, "error": "error-login-blocked-for-user",
               "message": "Too many failed attempts"}),
    ));
    assert_eq!(
        login(&account, "alice", "wrong"),
        Err(FfiError::Unauthorized {
            rejection: AuthRejection::LoginBlocked
        })
    );
    let state = account.state();
    assert_eq!(state.phase, AccountPhase::SignedOut { reason: None });
    assert_eq!(state.connection, Connection::Offline);
    let screen = state.login.expect("the login screen");
    assert!(!screen.busy);
    assert!(screen.two_factor.is_none());
    assert!(!account.info().signed_in);
    assert_eq!(mock.ddp_connections(), 0, "a session started");
    assert_eq!(
        login(&account, " ", "pw").map(|_| ()),
        Err(FfiError::InvalidArgument {
            reason: "a user name and a password are required".into()
        })
    );
}

#[test]
fn two_factor_challenge_gives_prompt() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let (_rk, account, _dirs) = account_on(&mock, "2fa");
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    mock.push_login(Reply::fixture(401, "login_totp_required_email.json"));
    let Ok(LoginOutcome::TwoFactorRequired { prompt }) = login(&account, "carol", "pw") else {
        panic!("no two-factor prompt");
    };
    // The state already shows the prompt.
    assert_eq!(
        account.state().login.and_then(|l| l.two_factor).as_ref(),
        Some(&prompt)
    );
    assert_eq!(prompt.method, TwoFactorMethod::Email);
    assert_eq!(prompt.available, [TwoFactorMethod::Email]);
    assert_eq!(prompt.email_or_username.as_deref(), Some("carol"));
    assert!(!prompt.code_sent);
    assert!(prompt.expires_at_ms.is_some());
    let state = rec.wait_state("the prompt", |s| {
        s.login.as_ref().is_some_and(|l| l.two_factor.is_some())
    });
    assert_eq!(state.login.unwrap().two_factor, Some(prompt));
    assert_eq!(state.phase, AccountPhase::SignedOut { reason: None });
    let a = account.clone();
    let submitted =
        block_on_foreign(async move { a.submit_two_factor_code("123456".into()).await });
    assert!(matches!(submitted, Err(FfiError::Unsupported { .. })));
}

/// The fixture document `id` of `list` in `file`, changed by `edit`.
fn fixture_doc(file: &str, key: &str, id: &str, edit: impl FnOnce(&mut Value)) -> Value {
    let all: Value = serde_json::from_str(&fixture(file)).unwrap();
    let mut doc = all["update"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d[key] == id)
        .unwrap()
        .clone();
    edit(&mut doc);
    doc
}

/// 2030-01-01T00:00:00Z.
const LIVE_MS: i64 = 1_893_456_000_000;

/// An EJSON date (`{"$date": ms}`, as DDP sends dates) from a REST one.
fn ejson(iso: &Value) -> Value {
    let ms = rocketchat::RcDate::parse_iso(iso.as_str().unwrap())
        .unwrap()
        .timestamp_millis();
    json!({ "$date": ms })
}

/// A DDP frame captured from the dev server
/// (`crates/rocketchat/tests/fixtures/ddp/`), its event renamed for user
/// [`UID`] and its arguments changed by `edit`.
fn ddp_frame(name: &str, edit: impl FnOnce(&mut Vec<Value>)) -> Value {
    let mut frame: Value = serde_json::from_str(&fixture(&format!("ddp/{name}"))).unwrap();
    let event = frame["fields"]["eventName"].as_str().unwrap().to_owned();
    if let Some((_, kind)) = event.split_once('/') {
        frame["fields"]["eventName"] = json!(format!("{UID}/{kind}"));
    }
    edit(frame["fields"]["args"].as_array_mut().unwrap());
    frame
}

/// Makes a captured message bob's "live from bob" in the fixture room.
fn live_message(m: &mut Value) {
    let obj = m.as_object_mut().unwrap();
    obj.remove("md");
    obj.remove("mentions");
    m["_id"] = json!("m-live");
    m["rid"] = json!(FIXTURE_ROOM);
    m["msg"] = json!("live from bob");
    m["u"] = json!({"_id": "u-bob", "username": "bob", "name": "Bob"});
    m["ts"] = json!({ "$date": LIVE_MS });
    m["_updatedAt"] = json!({ "$date": LIVE_MS });
}

#[test]
fn live_message_updates_preview_and_unread() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let (_rk, account, _dirs) = account_on(&mock, "live");
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);

    // Captured frames, moved to the fixture room and user.
    let room = fixture_doc("rooms_get.json", "_id", FIXTURE_ROOM, |_| {});
    let sub = fixture_doc("subscriptions_get.json", "rid", FIXTURE_ROOM, |_| {});
    mock.push(ddp_frame("my_messages_new.json", |args| {
        live_message(&mut args[0]);
        args[1]["roomName"] = room["name"].clone();
    }));
    mock.push(ddp_frame("rooms_changed_updated.json", |args| {
        let r = &mut args[1];
        r["_id"] = json!(FIXTURE_ROOM);
        r["name"] = room["name"].clone();
        r["fname"] = room["fname"].clone();
        live_message(&mut r["lastMessage"]);
        r["lm"] = json!({ "$date": LIVE_MS });
        r["_updatedAt"] = json!({ "$date": LIVE_MS });
    }));
    mock.push(ddp_frame("subscriptions_changed_updated.json", |args| {
        let s = &mut args[1];
        for key in ["_id", "rid", "name", "fname", "u", "roles", "tunread"] {
            s[key] = sub[key].clone();
        }
        s["ls"] = ejson(&sub["ls"]);
        s["unread"] = json!(2);
        s["userMentions"] = json!(1);
        s["alert"] = json!(true);
        s["_updatedAt"] = json!({ "$date": LIVE_MS });
    }));

    let list = rec.wait_list("the live preview and badge", |l| {
        row(l, FIXTURE_ROOM).is_some_and(|r| {
            r.indicator.count == 3
                && r.preview
                    .as_ref()
                    .is_some_and(|p| p.text.key == "preview.author")
        })
    });
    let r = row(&list, FIXTURE_ROOM).unwrap();
    let mut t = Vec::new();
    texts(&r.preview.as_ref().unwrap().text, &mut t);
    assert_eq!(t, ["bob", "live from bob"]);
    // Two unread messages and one unread thread; the mention wins the colour.
    assert_eq!(r.indicator.variant, Some(BadgeVariant::Mention));
    assert!(r.indicator.highlighted);
    assert_eq!(r.last_activity_ms, Some(LIVE_MS));
}

#[test]
fn killed_connection_reconnects_and_resyncs_with_delta() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let (_rk, account, _dirs) = account_on(&mock, "reconnect");
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    assert!(
        mock.requests_to("GET", "/api/v1/subscriptions.get")
            .iter()
            .all(|r| r.query_param("updatedSince").is_none()),
        "the first load is a full one"
    );
    let reconnecting =
        |s: &AccountSnapshot| matches!(s.connection, Connection::Reconnecting { .. });
    mock.refuse(true);
    mock.kill();
    rec.wait_state("reconnecting", reconnecting);
    mock.refuse(false);
    // Online again after reconnecting, and a delta sync since the last one.
    rec.wait("online after reconnecting", |s| {
        let at = s.states.iter().position(reconnecting)?;
        s.states[at..].iter().find(|x| online(x)).cloned()
    });
    let delta = mock.wait_request(|r| {
        r.is("GET", "/api/v1/subscriptions.get") && r.query_param("updatedSince").is_some()
    });
    assert_eq!(delta.header("x-auth-token"), Some(TOKEN));
    assert!(mock.ddp_connections() >= 2);
}

// --- helpers of the tests below ----------------------------------------------

/// Polls `cond` until it holds (at most [`WAIT`]).
fn wait_until(what: &str, cond: impl Fn() -> bool) {
    let deadline = Instant::now() + WAIT;
    while !cond() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Waits until a log line of server `sid` contains `needle` (the trace-level
/// sink of [`logs`] must be installed before the line is logged).
fn wait_log(logs: &Logs, sid: &str, needle: &str) {
    let server = format!("server={sid}");
    wait_until(needle, || {
        logs.0
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.contains(needle) && l.contains(&server))
    });
}

/// Polls `fut` once from a foreign thread and drops it, as Kotlin does when
/// the calling coroutine is cancelled.
fn poll_once_and_drop<F: std::future::Future + Send + 'static>(fut: F) {
    std::thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(async move {
                let mut fut = Box::pin(fut);
                std::future::poll_fn(|cx| {
                    assert!(fut.as_mut().poll(cx).is_pending());
                    std::task::Poll::Ready(())
                })
                .await;
            });
    })
    .join()
    .unwrap();
}

fn signed_out(reason: SignedOutReason) -> impl Fn(&AccountSnapshot) -> bool {
    move |s| {
        s.phase
            == AccountPhase::SignedOut {
                reason: Some(reason),
            }
    }
}

/// A host secret store in memory. `fail_set` fails writes, `unavailable`
/// every call.
#[derive(Default)]
struct HostStore {
    map: Mutex<BTreeMap<(String, String), Vec<u8>>>,
    fail_set: AtomicBool,
    unavailable: AtomicBool,
}

impl HostStore {
    fn check(&self) -> Result<(), HostSecretStoreError> {
        if self.unavailable.load(Ordering::SeqCst) {
            return Err(HostSecretStoreError::Unavailable {
                reason: "device locked".into(),
            });
        }
        Ok(())
    }

    fn entries(&self) -> BTreeMap<(String, String), Vec<u8>> {
        self.map.lock().unwrap().clone()
    }
}

impl HostSecretStore for HostStore {
    fn get(
        &self,
        service: String,
        account: String,
    ) -> Result<Option<Vec<u8>>, HostSecretStoreError> {
        self.check()?;
        Ok(self.map.lock().unwrap().get(&(service, account)).cloned())
    }

    fn set(
        &self,
        service: String,
        account: String,
        value: Vec<u8>,
    ) -> Result<(), HostSecretStoreError> {
        self.check()?;
        if self.fail_set.load(Ordering::SeqCst) {
            return Err(HostSecretStoreError::Failure {
                reason: "keystore write failed".into(),
            });
        }
        self.map.lock().unwrap().insert((service, account), value);
        Ok(())
    }

    fn delete(&self, service: String, account: String) -> Result<bool, HostSecretStoreError> {
        self.check()?;
        Ok(self
            .map
            .lock()
            .unwrap()
            .remove(&(service, account))
            .is_some())
    }
}

/// Like [`account_on`], with secrets in `store` (opened by `start`).
fn account_with_store(
    mock: &MockRc,
    name: &str,
    store: &Arc<HostStore>,
) -> (Arc<Rustket>, Arc<Account>, HostDirs) {
    let dirs = dirs(name);
    let rk = Rustket::with_host_secrets(dirs.clone(), store.clone()).unwrap();
    let r = rk.clone();
    block_on_foreign(async move { r.start().await }).unwrap();
    let candidate = probe(&rk, mock.url()).unwrap();
    let account = rk.add_server(candidate).unwrap();
    (rk, account, dirs)
}

/// The host store entry of the token of `sid`'s user [`UID`].
fn token_entry(sid: &str) -> (String, String) {
    (
        rustket_core::secrets::SERVICE.to_owned(),
        rustket_core::secrets::secret_key(&ServerId(sid.to_owned()), UID),
    )
}

// --- the token in the secret store ---------------------------------------------

#[test]
fn token_is_stored_under_the_account_key() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let store = Arc::new(HostStore::default());
    let (_rk, account, dirs) = account_with_store(&mock, "token", &store);
    assert!(store.entries().is_empty(), "the probe left an entry");
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    wait_until("the stored token", || !store.entries().is_empty());
    let entries = store.entries();
    assert_eq!(
        entries.into_iter().collect::<Vec<_>>(),
        [(token_entry(&account.server_id()), TOKEN.as_bytes().to_vec())]
    );
    let config = wait_file(&Path::new(&dirs.config_dir).join("config.toml"), |t| {
        t.contains(UID)
    });
    assert!(!config.contains(TOKEN));
    assert!(
        rec.seen.lock().unwrap().notices.is_empty(),
        "{:?}",
        rec.seen.lock().unwrap().notices
    );
}

#[test]
fn token_not_saved_is_reported_and_stays_signed_in() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let store = Arc::new(HostStore::default());
    let (_rk, account, dirs) = account_with_store(&mock, "token-fails", &store);
    store.fail_set.store(true, Ordering::SeqCst);
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    let notice = rec.wait("TokenNotSaved", |s| {
        s.notices
            .iter()
            .find(|n| matches!(n, AccountNotice::TokenNotSaved { .. }))
            .cloned()
    });
    let AccountNotice::TokenNotSaved { error } = &notice else {
        unreachable!()
    };
    assert_eq!(error.kind, ErrorKind::Internal);
    assert!(
        error
            .reason
            .as_deref()
            .is_some_and(|r| r.contains("keystore write failed")),
        "{error:?}"
    );
    let debug = format!("{notice:?}");
    assert!(!debug.contains(TOKEN), "{debug}");
    assert!(online(&account.state()));
    assert!(store.entries().is_empty());
    let config = wait_file(&Path::new(&dirs.config_dir).join("config.toml"), |t| {
        t.contains(UID)
    });
    assert!(!config.contains(TOKEN));
}

/// The platform store fails its probe at start, so the token of a login is
/// kept in memory; once the store works, `secrets_status` moves it there.
#[test]
fn token_in_memory_moves_to_the_platform_store() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let store = Arc::new(HostStore::default());
    store.unavailable.store(true, Ordering::SeqCst);
    let (rk, account, _dirs) = account_with_store(&mock, "token-memory", &store);
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    let status = |rk: &Arc<Rustket>| {
        let rk = rk.clone();
        block_on_foreign(async move { rk.secrets_status().await })
            .unwrap()
            .backend
    };
    store.unavailable.store(false, Ordering::SeqCst);
    // The token write runs in the background: once it is in memory, the
    // store takes it over.
    wait_until("the token in the platform store", || {
        status(&rk) == SecretsBackend::Platform
            && store
                .entries()
                .get(&token_entry(&account.server_id()))
                .is_some_and(|v| v == TOKEN.as_bytes())
    });
    assert!(rec.seen.lock().unwrap().notices.is_empty());
}

/// Kotlin cancels the coroutine of `login_password` while the request runs:
/// the login still completes, the account signs in and the token is stored.
#[test]
fn cancelled_login_still_signs_in_and_stores_the_token() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let store = Arc::new(HostStore::default());
    let (_rk, account, _dirs) = account_with_store(&mock, "cancelled", &store);
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    let gate = Gate::new();
    mock.push_login(Reply::fixture(200, "login_success.json").held(&gate));
    let a = account.clone();
    poll_once_and_drop(async move { a.login_password("alice".into(), "pw".into()).await });
    mock.wait_request(|r| r.is("POST", "/api/v1/login"));
    gate.open();
    rec.wait_state("online", online);
    wait_until("the stored token", || {
        store
            .entries()
            .contains_key(&token_entry(&account.server_id()))
    });
}

// --- the session's generations and the end of a session ---------------------

/// An initial load still running when the server ends the session is
/// dropped when it finally answers: it does not overwrite the next session's
/// data, and the sync does not stay `Loading`.
#[test]
fn initial_load_of_an_ended_session_is_dropped() {
    if proxied() {
        return;
    }
    let logs = logs();
    let mock = MockRc::start();
    let gate = Gate::new();
    let calls = Arc::new(AtomicUsize::new(0));
    let (c, g) = (calls.clone(), gate.clone());
    // The first full load gets no rooms, and only once the gate opens.
    mock.route_fn("GET", "/api/v1/subscriptions.get", move |_| {
        if c.fetch_add(1, Ordering::SeqCst) == 0 {
            Reply::json(200, json!({"update": [], "remove": [], "success": true})).held(&g)
        } else {
            Reply::fixture(200, "subscriptions_get.json")
        }
    });
    let (_rk, account, _dirs) = account_on(&mock, "stale-load");
    let sid = account.server_id();
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    assert_eq!(login(&account, "alice", "pw"), Ok(LoginOutcome::SignedIn));
    rec.wait_state("loading", |s| s.sync == SyncStatus::Loading);
    mock.wait_request(|r| r.is("GET", "/api/v1/subscriptions.get"));
    // The server ends the session while the load waits.
    mock.stream(
        "stream-notify-user",
        &format!("{UID}/force_logout"),
        json!([]),
    );
    rec.wait_state("signed out", signed_out(SignedOutReason::ForceLogout));
    sign_in(&account, &rec);
    gate.open();
    wait_log(&logs, &sid, "dropping the initial load of an old session");
    let state = account.state();
    assert!(online(&state), "{state:?}");
    assert!(!account.room_list().sections.is_empty());
}

#[test]
fn ended_sessions_sign_out_and_signing_in_again_works() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let (_rk, account, dirs) = account_on(&mock, "ended");
    let key = rustket_core::secrets::secret_key(&ServerId(account.server_id()), UID);
    let config_path = Path::new(&dirs.config_dir).join("config.toml");
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    let notices = |rec: &Recorder| rec.seen.lock().unwrap().notices.clone();

    // The token is revoked and the socket drops: the resume is refused.
    let lists = rec.seen.lock().unwrap().lists.len();
    mock.accept_token(false);
    mock.kill();
    let state = rec.wait_state("signed out", signed_out(SignedOutReason::SessionExpired));
    assert_eq!(state.connection, Connection::Offline);
    assert_eq!(state.me, None);
    assert!(state.login.is_some());
    assert!(!account.info().signed_in);
    // Only lists published after the session ended count.
    rec.wait("an empty list", |s| {
        s.lists[lists..]
            .iter()
            .find(|l| l.sections.is_empty())
            .cloned()
    });
    assert_eq!(
        notices(&rec),
        [AccountNotice::SignedOut {
            reason: SignedOutReason::SessionExpired
        }]
    );
    // The token is recorded for deletion, so it is never restored.
    wait_file(&config_path, |t| t.contains(&key));
    mock.accept_token(true);
    sign_in(&account, &rec);
    wait_file(&config_path, |t| t.contains(UID) && !t.contains(&key));

    // An administrator ends every session of the user.
    mock.stream(
        "stream-notify-user",
        &format!("{UID}/force_logout"),
        json!([]),
    );
    rec.wait_state("signed out", signed_out(SignedOutReason::ForceLogout));

    // The token is refused when the session starts.
    mock.accept_token(false);
    assert_eq!(login(&account, "alice", "pw"), Ok(LoginOutcome::SignedIn));
    rec.wait_state("signed out", signed_out(SignedOutReason::Rejected));
    mock.accept_token(true);
    sign_in(&account, &rec);
    assert_eq!(
        notices(&rec)
            .into_iter()
            .filter_map(|n| match n {
                AccountNotice::SignedOut { reason } => Some(reason),
                _ => None,
            })
            .collect::<Vec<_>>(),
        [
            SignedOutReason::SessionExpired,
            SignedOutReason::ForceLogout,
            SignedOutReason::Rejected
        ]
    );
}

/// The login options fetched after a sign-out fail: the previous options stay
/// next to the error, and `reconnect` fetches them again.
#[test]
fn reconnect_after_a_sign_out_retries_failed_login_options() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let (_rk, account, _dirs) = account_on(&mock, "options-retry");
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    mock.route(
        "GET",
        "/api/info",
        Reply::json(500, json!({"success": false})),
    );
    mock.stream(
        "stream-notify-user",
        &format!("{UID}/force_logout"),
        json!([]),
    );
    let failed = rec.wait_state("the options error", |s| {
        signed_out(SignedOutReason::ForceLogout)(s)
            && s.login.as_ref().is_some_and(|l| l.options_error.is_some())
    });
    assert!(
        failed.login.unwrap().options.is_some(),
        "the previous options"
    );
    mock.route("GET", "/api/info", Reply::fixture(200, "info.json"));
    let states = rec.seen.lock().unwrap().states.len();
    account.reconnect();
    let state = rec.wait("the options again", |s| {
        s.states[states..]
            .iter()
            .find(|x| {
                x.login
                    .as_ref()
                    .is_some_and(|l| l.options.is_some() && l.options_error.is_none())
            })
            .cloned()
    });
    assert!(
        matches!(state.phase, AccountPhase::SignedOut { .. }),
        "{state:?}"
    );
}

#[test]
fn unauthorized_sync_signs_out() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    mock.route(
        "GET",
        "/api/v1/subscriptions.get",
        Reply::fixture(401, "error_not_logged_in.json"),
    );
    let (_rk, account, _dirs) = account_on(&mock, "sync-401");
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    assert_eq!(login(&account, "alice", "pw"), Ok(LoginOutcome::SignedIn));
    rec.wait_state("signed out", signed_out(SignedOutReason::Rejected));
    rec.wait("the notice", |s| {
        s.notices
            .contains(&AccountNotice::SignedOut {
                reason: SignedOutReason::Rejected,
            })
            .then_some(())
    });
}

/// `reconnect` on a live session reconnects it and catches up with a delta,
/// as the desktop's retry does: no second session, no second full load.
#[test]
fn reconnect_on_a_live_session_resyncs_with_delta() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let (_rk, account, _dirs) = account_on(&mock, "reconnect-now");
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    let full = |mock: &MockRc| {
        mock.requests_to("GET", "/api/v1/subscriptions.get")
            .iter()
            .filter(|r| r.query_param("updatedSince").is_none())
            .count()
    };
    assert_eq!(full(&mock), 1);
    let connections = mock.ddp_connections();
    account.reconnect();
    mock.wait_request(|r| {
        r.is("GET", "/api/v1/subscriptions.get") && r.query_param("updatedSince").is_some()
    });
    wait_until("online again", || online(&account.state()));
    assert_eq!(full(&mock), 1, "a second full load");
    assert_eq!(mock.ddp_connections(), connections + 1);
}

#[test]
fn failed_sync_retries_then_recovers() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let calls = Arc::new(AtomicUsize::new(0));
    let c = calls.clone();
    mock.route_fn("GET", "/api/v1/subscriptions.get", move |_| {
        if c.fetch_add(1, Ordering::SeqCst) == 0 {
            Reply::json(500, json!({"success": false}))
        } else {
            Reply::fixture(200, "subscriptions_get.json")
        }
    });
    let (_rk, account, _dirs) = account_on(&mock, "retry");
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    assert_eq!(login(&account, "alice", "pw"), Ok(LoginOutcome::SignedIn));
    let retrying = rec.wait_state("retrying", |s| {
        matches!(s.sync, SyncStatus::Retrying { attempt: 1, .. })
    });
    let SyncStatus::Retrying { error, .. } = retrying.sync else {
        unreachable!()
    };
    assert_eq!(error.kind, ErrorKind::Server);
    rec.wait_state("online", online);
    rec.wait_list("a room list", |l| !l.sections.is_empty());
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

#[test]
fn dropping_rustket_closes_the_session() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let (rk, account, _dirs) = account_on(&mock, "drop");
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    drop(rk);
    mock.wait_ddp(|_, v| v["msg"] == "closed");
}

/// A login replaced by a newer one succeeds late: its token is revoked.
#[test]
fn superseded_login_is_revoked() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let (_rk, account, _dirs) = account_on(&mock, "superseded");
    let gate = Gate::new();
    mock.push_login(Reply::fixture(200, "login_success.json").held(&gate));
    let a = account.clone();
    let first = std::thread::spawn(move || login(&a, "alice", "pw"));
    mock.wait_request(|r| r.is("POST", "/api/v1/login"));
    assert_eq!(login(&account, "alice", "pw"), Ok(LoginOutcome::SignedIn));
    assert_eq!(first.join().unwrap(), Err(FfiError::Cancelled));
    assert!(mock.requests_to("POST", "/api/v1/logout").is_empty());
    gate.open();
    let logout = mock.wait_request(|r| r.is("POST", "/api/v1/logout"));
    assert_eq!(logout.header("x-auth-token"), Some(TOKEN));
}

// --- login options ------------------------------------------------------------

/// A `Rustket` restarted on `dirs` (the account then fetches its options).
fn restart(dirs: &HostDirs) -> (Arc<Rustket>, Arc<Account>) {
    let rk = start(dirs);
    let sid = rk.accounts()[0].server_id.clone();
    let account = rk.account(sid).unwrap();
    (rk, account)
}

/// Without the login options it is unknown whether the form signs in
/// through LDAP: the login is refused and the options are fetched again.
#[test]
fn login_without_options_is_refused_and_fetches_them() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let (rk, account, dirs) = account_on(&mock, "no-options");
    drop((rk, account));
    mock.refuse(true);
    let (_rk, account) = restart(&dirs);
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    rec.wait_state("the options error", |s| {
        s.login.as_ref().is_some_and(|l| l.options_error.is_some())
    });
    mock.refuse(false);
    assert_eq!(login(&account, "alice", "pw"), Err(FfiError::NotConnected));
    assert!(mock.requests_to("POST", "/api/v1/login").is_empty());
    rec.wait_state("the options", |s| {
        s.login
            .as_ref()
            .is_some_and(|l| l.options.is_some() && l.options_error.is_none())
    });
    assert_eq!(login(&account, "alice", "pw"), Ok(LoginOutcome::SignedIn));
}

/// A slow first fetch of the options that fails after a retry succeeded does
/// not put an error over the options.
#[test]
fn late_failure_of_an_older_options_fetch_is_dropped() {
    if proxied() {
        return;
    }
    let logs = logs();
    let mock = MockRc::start();
    let (rk, account, dirs) = account_on(&mock, "stale-options");
    drop((rk, account));
    let gate = Gate::new();
    let calls = Arc::new(AtomicUsize::new(0));
    let (c, g) = (calls.clone(), gate.clone());
    mock.route_fn("GET", "/api/info", move |_| {
        if c.fetch_add(1, Ordering::SeqCst) == 0 {
            Reply::json(500, json!({"success": false})).held(&g)
        } else {
            Reply::fixture(200, "info.json")
        }
    });
    let (_rk, account) = restart(&dirs);
    let sid = account.server_id();
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    // The first fetch is held; the retry starts after it.
    wait_until("the first fetch", || calls.load(Ordering::SeqCst) == 1);
    account.reconnect();
    rec.wait_state("the options", |s| {
        s.login.as_ref().is_some_and(|l| l.options.is_some())
    });
    gate.open();
    wait_log(&logs, &sid, "dropping the login options of an older fetch");
    let screen = account.state().login.unwrap();
    assert!(screen.options.is_some());
    assert_eq!(screen.options_error, None);
}

// --- observers ------------------------------------------------------------------

/// The host replaces the observer while the callback thread is inside the old
/// one: the new observer gets the current state and room list.
#[test]
fn observer_replaced_during_a_callback_gets_the_current_list() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let (_rk, account, _dirs) = account_on(&mock, "replace");
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    let slow = Recorder::new();
    let (entered_tx, entered) = channel();
    let (release, release_rx) = channel();
    *slow.gate.lock().unwrap() = Some((entered_tx, release_rx));
    account.set_observer(Some(slow.clone()));
    entered.recv_timeout(WAIT).unwrap();
    let new = Recorder::new();
    account.set_observer(Some(new.clone()));
    release.send(()).unwrap();
    new.wait_state("the state", online);
    new.wait_list("the list", |l| !l.sections.is_empty());
}
