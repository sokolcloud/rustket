//! Helpers of the live tests (`tests/live.rs`): the skip rule, simulated
//! devices, REST set-up and clean-up as the dev users, Mailpit and a
//! hand-driven browser for the Keycloak logins (OpenID and SAML).
//!
//! Nothing here prints a token, a login link or a mailed code.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use rocketchat::models::OutgoingMessage;
use rocketchat::models::UserStatus;
use rocketchat::rest::CreateRoom;
use rocketchat::{Credentials, RcDate, RestClient, ServerUrl, TlsConfig};
use rustket_ffi::room::Room;
use rustket_ffi::{
    Account, AccountSnapshot, FfiError, HostDirs, LoginOutcome, MessageBody, MessageRow,
    RoomListSnapshot, RoomRow, Rustket, ServerCandidate, TimelineSnapshot,
};
use serde_json::Value;

use rustket_ffi::{HostSecretStore, HostSecretStoreError};

use super::account::{HostStore, Recorder, Seen, online};
use super::dirs;
use super::rooms::{RoomRec, RoomSeen};

/// How long a live test waits for one condition.
pub const LIVE_WAIT: Duration = Duration::from_secs(30);

/// Every room a live test makes starts with it (gate 7 lists them).
pub const ROOM_PREFIX: &str = "rkffi-live";

/// The dev server's URL; `None` (after the SKIPPED banner) without
/// `RUSTKET_TEST_SERVER`, a panic when `RUSTKET_REQUIRE_LIVE` is set too.
pub fn server() -> Option<String> {
    match std::env::var("RUSTKET_TEST_SERVER") {
        Ok(s) if !s.trim().is_empty() => Some(s.trim().trim_end_matches('/').to_owned()),
        _ => {
            if std::env::var_os("RUSTKET_REQUIRE_LIVE").is_some() {
                panic!("RUSTKET_REQUIRE_LIVE is set but RUSTKET_TEST_SERVER is not");
            }
            eprintln!(
                "\n*** SKIPPED: live test (set RUSTKET_TEST_SERVER=http://localhost:3000 to run) ***\n"
            );
            None
        }
    }
}

pub fn mailpit() -> String {
    std::env::var("RUSTKET_TEST_MAILPIT").unwrap_or_else(|_| "http://localhost:8025".into())
}

pub fn keycloak() -> String {
    std::env::var("RUSTKET_TEST_KEYCLOAK").unwrap_or_else(|_| "http://localhost:8081".into())
}

/// A room or message name unique to this process, time and a random part.
pub fn unique(what: &str) -> String {
    format!(
        "{ROOM_PREFIX}-{what}-{}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis()),
        rocketchat::ids::random_id_len(5).to_lowercase()
    )
}

// --- waiting ---------------------------------------------------------------

/// The runtime of the tests' own REST and HTTP calls (one, so that pooled
/// connections never outlive the runtime they were made on).
fn try_rt() -> Option<&'static tokio::runtime::Runtime> {
    static RT: OnceLock<Option<tokio::runtime::Runtime>> = OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .ok()
    })
    .as_ref()
}

fn rt() -> &'static tokio::runtime::Runtime {
    try_rt().expect("the tests' runtime")
}

/// Runs a clean-up future for at most 10 s; `None` when it cannot run
/// (inside a runtime, no runtime) or timed out. Never panics: it runs in
/// `Drop`, where a panic during unwinding aborts the process and hides the
/// test's own failure.
pub fn quietly<F: std::future::Future>(fut: F) -> Option<F::Output> {
    quietly_within(Duration::from_secs(10), fut)
}

fn quietly_within<F: std::future::Future>(limit: Duration, fut: F) -> Option<F::Output> {
    if tokio::runtime::Handle::try_current().is_ok() {
        return None;
    }
    try_rt()?
        .block_on(async { tokio::time::timeout(limit, fut).await })
        .ok()
}

/// Runs a test-side future (REST set-up, checks) to completion, failing
/// after [`LIVE_WAIT`].
pub fn block<F: std::future::Future>(what: &str, fut: F) -> F::Output {
    rt().block_on(async {
        tokio::time::timeout(LIVE_WAIT, fut)
            .await
            .unwrap_or_else(|_| panic!("timed out: {what}"))
    })
}

/// [`block`] with its own limit (key generation in the test build).
pub fn block_for<F: std::future::Future>(what: &str, limit: Duration, fut: F) -> F::Output {
    rt().block_on(async {
        tokio::time::timeout(limit, fut)
            .await
            .unwrap_or_else(|_| panic!("timed out: {what}"))
    })
}

/// Polls a facade future as a foreign executor would (its own thread and
/// current-thread runtime), failing after [`LIVE_WAIT`].
pub fn call<F>(what: &str, fut: F) -> F::Output
where
    F: std::future::Future + Send + 'static,
    F::Output: Send + 'static,
{
    let (tx, rx) = std::sync::mpsc::channel();
    let thread = std::thread::spawn(move || {
        let out = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(fut);
        let _ = tx.send(out);
    });
    match rx.recv_timeout(LIVE_WAIT) {
        Ok(out) => {
            thread.join().unwrap();
            out
        }
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => panic!("timed out: {what}"),
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => match thread.join() {
            Err(panic) => std::panic::resume_unwind(panic),
            Ok(()) => panic!("{what} ended without a result"),
        },
    }
}

/// Waits (at most [`LIVE_WAIT`]) until `f` finds something in what `rec` saw.
pub fn wait_seen<R>(rec: &Recorder, what: &str, f: impl Fn(&Seen) -> Option<R>) -> R {
    let deadline = Instant::now() + LIVE_WAIT;
    let mut seen = rec.seen.lock().unwrap();
    loop {
        if let Some(r) = f(&seen) {
            return r;
        }
        let Some(left) = deadline.checked_duration_since(Instant::now()) else {
            // Released first: a panic holding it would poison the observer's lock.
            drop(seen);
            panic!("timed out waiting for {what}");
        };
        seen = rec.changed.wait_timeout(seen, left).unwrap().0;
    }
}

/// The newest state seen, once it satisfies `pred`.
pub fn wait_state(
    rec: &Recorder,
    what: &str,
    pred: impl Fn(&AccountSnapshot) -> bool,
) -> AccountSnapshot {
    wait_seen(rec, what, |s| s.states.last().filter(|x| pred(x)).cloned())
}

/// The newest room list seen, once it satisfies `pred`.
pub fn wait_list(
    rec: &Recorder,
    what: &str,
    pred: impl Fn(&RoomListSnapshot) -> bool,
) -> RoomListSnapshot {
    wait_seen(rec, what, |s| s.lists.last().filter(|x| pred(x)).cloned())
}

/// Waits (at most [`LIVE_WAIT`]) until `f` finds something in what `rec` saw.
pub fn wait_room<R>(rec: &RoomRec, what: &str, f: impl Fn(&RoomSeen) -> Option<R>) -> R {
    let deadline = Instant::now() + LIVE_WAIT;
    let mut seen = rec.seen.lock().unwrap();
    loop {
        if let Some(r) = f(&seen) {
            return r;
        }
        let Some(left) = deadline.checked_duration_since(Instant::now()) else {
            // Released first: a panic holding it would poison the observer's lock.
            drop(seen);
            panic!("timed out waiting for {what}");
        };
        seen = rec.changed.wait_timeout(seen, left).unwrap().0;
    }
}

/// The newest timeline seen, once it satisfies `pred`.
pub fn wait_timeline(
    rec: &RoomRec,
    what: &str,
    pred: impl Fn(&TimelineSnapshot) -> bool,
) -> TimelineSnapshot {
    wait_room(rec, what, |s| {
        s.timelines.last().filter(|t| pred(t)).cloned()
    })
}

/// Polls `cond` until it holds (at most [`LIVE_WAIT`]).
pub fn poll_until(what: &str, mut cond: impl FnMut() -> bool) {
    let deadline = Instant::now() + LIVE_WAIT;
    while !cond() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

// --- the facade --------------------------------------------------------------

/// Every login token a device's store was ever given, `token -> user id`:
/// revoked when the device goes, also after the facade deleted it from the
/// store (a sign-out that failed to revoke it on the server).
pub type TokenLog = Arc<Mutex<BTreeMap<String, String>>>;

/// The `uid` of a token entry `rustket:<server id>:<uid>` of the store.
fn token_uid(service: &str, key: &str) -> Option<String> {
    if service != rustket_core::secrets::SERVICE {
        return None;
    }
    let mut parts = key.splitn(3, ':');
    match (parts.next(), parts.next(), parts.next()) {
        (Some(p), Some(sid), Some(uid))
            if p == rustket_core::secrets::SERVICE && sid != "probe" && !uid.contains(':') =>
        {
            Some(uid.to_owned())
        }
        _ => None,
    }
}

/// The host store of a device: [`HostStore`], and every token written to it
/// noted in a [`TokenLog`].
struct LoggingStore {
    inner: Arc<HostStore>,
    log: TokenLog,
}

impl HostSecretStore for LoggingStore {
    fn get(
        &self,
        service: String,
        account: String,
    ) -> Result<Option<Vec<u8>>, HostSecretStoreError> {
        self.inner.get(service, account)
    }

    fn set(
        &self,
        service: String,
        account: String,
        value: Vec<u8>,
    ) -> Result<(), HostSecretStoreError> {
        if let Some(uid) = token_uid(&service, &account)
            && let Ok(token) = String::from_utf8(value.clone())
        {
            self.log
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .insert(token, uid);
        }
        self.inner.set(service, account, value)
    }

    fn delete(&self, service: String, account: String) -> Result<bool, HostSecretStoreError> {
        self.inner.delete(service, account)
    }
}

/// One simulated device: a started `Rustket` with its own directories and an
/// in-memory host secret store. Dropping it revokes, over REST, every login
/// token its store was ever given (also when the test panicked), so that no
/// token a test made stays valid on the shared server.
pub struct Device {
    pub rk: Arc<Rustket>,
    pub store: Arc<HostStore>,
    pub dirs: HostDirs,
    pub tokens_given: TokenLog,
    /// Whether dropping the device revokes the tokens (off only to hand them
    /// to a restarted device, which then revokes them).
    pub revoke_on_drop: bool,
    server: String,
}

impl Device {
    pub fn new(server: &str, name: &str) -> Self {
        let dirs = dirs(name);
        let store = Arc::new(HostStore::default());
        Self::on(server, dirs, store, TokenLog::default())
    }

    /// A device over existing directories, store and token log (a restart).
    pub fn on(server: &str, dirs: HostDirs, store: Arc<HostStore>, log: TokenLog) -> Self {
        let logging = Arc::new(LoggingStore {
            inner: store.clone(),
            log: log.clone(),
        });
        let rk = Rustket::with_host_secrets(dirs.clone(), logging).unwrap();
        let device = Self {
            rk,
            store,
            dirs,
            tokens_given: log,
            revoke_on_drop: true,
            server: server.to_owned(),
        };
        let r = device.rk.clone();
        call("start", async move { r.start().await }).unwrap();
        // The rule the live tests of reading were written for (rule A);
        // the config's default is the other one.
        device.rk.set_mark_read_on_open(true);
        device
    }

    pub fn probe(&self, url: &str) -> Result<Arc<ServerCandidate>, FfiError> {
        let (rk, url) = (self.rk.clone(), url.to_owned());
        call("probe_server", async move { rk.probe_server(url).await })
    }

    /// Probes and adds the dev server; the account has a recording observer.
    pub fn add(&self) -> (Arc<Account>, Arc<Recorder>) {
        let candidate = self.probe(&self.server).unwrap();
        let account = self.rk.add_server(candidate).unwrap();
        let rec = Recorder::new();
        account.set_observer(Some(rec.clone()));
        (account, rec)
    }

    /// [`Self::add`], then a password login that must sign in, then waits
    /// until the account is online, loaded and has published a room list.
    pub fn signed_in(&self, user: &str) -> (Arc<Account>, Arc<Recorder>) {
        let (account, rec) = self.add();
        assert_eq!(
            login(&account, user, &format!("{user}pass")),
            Ok(LoginOutcome::SignedIn)
        );
        wait_loaded(&rec);
        (account, rec)
    }

    /// The login tokens in the store now: `(user id, token)`.
    pub fn tokens(&self, sid: &str) -> Vec<(String, String)> {
        let prefix = format!("{}:{sid}:", rustket_core::secrets::SERVICE);
        self.store
            .entries()
            .into_iter()
            .filter(|((service, _), _)| service == rustket_core::secrets::SERVICE)
            .filter_map(|((_, key), value)| {
                let uid = key.strip_prefix(&prefix)?.to_owned();
                if uid.contains(':') {
                    return None;
                }
                Some((uid, String::from_utf8(value).ok()?))
            })
            .collect()
    }

    /// The token stored for user `uid` of `sid`.
    pub fn token(&self, sid: &str, uid: &str) -> Option<String> {
        self.tokens(sid)
            .into_iter()
            .find(|(u, _)| u == uid)
            .map(|(_, t)| t)
    }

    /// A REST client of the dev server with `uid`'s token from this store.
    pub fn rest_as(&self, sid: &str, uid: &str) -> RestClient {
        let token = self.token(sid, uid).expect("a stored token");
        let c = client(&self.server);
        c.set_credentials(Some(Credentials::new(uid, token)));
        c
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        if !self.revoke_on_drop {
            return;
        }
        let mut all = self
            .tokens_given
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        // Not `entries()`: it unwraps its lock.
        let stored = self
            .store
            .map
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        for ((service, key), value) in stored {
            if let Some(uid) = token_uid(&service, &key)
                && let Ok(token) = String::from_utf8(value)
            {
                all.insert(token, uid);
            }
        }
        for (token, uid) in all {
            revoke(&self.server, &uid, &token);
        }
    }
}

/// Revokes its token when dropped (also on a panic).
pub struct Revoke {
    pub server: String,
    pub uid: String,
    pub token: String,
}

impl Drop for Revoke {
    fn drop(&mut self) {
        revoke(&self.server, &self.uid, &self.token);
    }
}

/// Signs token `token` of `uid` out on the server (nothing when it is dead
/// already). Never panics (it runs in `Drop`).
pub fn revoke(server: &str, uid: &str, token: &str) {
    let Some(c) = try_client(server) else { return };
    c.set_credentials(Some(Credentials::new(uid, token)));
    let _ = quietly(c.logout());
}

pub fn login(account: &Arc<Account>, user: &str, password: &str) -> Result<LoginOutcome, FfiError> {
    let (a, user, password) = (account.clone(), user.to_owned(), password.to_owned());
    call("login_password", async move {
        a.login_password(user, password).await
    })
}

pub fn submit(account: &Arc<Account>, code: &str) -> Result<LoginOutcome, FfiError> {
    let (a, code) = (account.clone(), code.to_owned());
    call("submit_two_factor_code", async move {
        a.submit_two_factor_code(code).await
    })
}

pub fn logout(account: &Arc<Account>) -> Result<(), FfiError> {
    let a = account.clone();
    call("logout", async move { a.logout(false).await })
}

/// Waits until the account is signed in, online, loaded, and a room list
/// with rooms came after that.
pub fn wait_loaded(rec: &Recorder) -> AccountSnapshot {
    let state = wait_state(rec, "online and loaded", online);
    wait_seen(rec, "a room list", |s| {
        s.lists.iter().any(|l| !l.sections.is_empty()).then_some(())
    });
    state
}

pub fn rows(list: &RoomListSnapshot) -> impl Iterator<Item = &RoomRow> {
    list.sections.iter().flat_map(|s| s.rooms.iter())
}

pub fn row_of<'a>(list: &'a RoomListSnapshot, rid: &str) -> Option<&'a RoomRow> {
    rows(list).find(|r| r.rid == rid)
}

/// The row counts as unread. Not the badge: the dev server counts only
/// mentions in groups and channels (`Unread_Count`
/// `user_and_group_mentions_only`), so a plain message gives no number.
pub fn unread(row: &RoomRow) -> bool {
    row.indicator.marked
}

pub fn open(account: &Arc<Account>, rid: &str) -> (Arc<Room>, Arc<RoomRec>) {
    let obs = RoomRec::new();
    let (a, rid, o) = (account.clone(), rid.to_owned(), obs.clone());
    let room = call("open_room", async move { a.open_room(rid, o).await }).unwrap();
    (room, obs)
}

pub fn older(room: &Arc<Room>) -> Result<bool, FfiError> {
    let r = room.clone();
    call("load_older", async move { r.load_older().await })
}

/// The text of a message row (its spans joined), `None` for other bodies.
pub fn text(row: &MessageRow) -> Option<String> {
    match &row.body {
        MessageBody::Rich { text, .. } => Some(
            text.blocks
                .iter()
                .map(|b| b.spans.iter().map(|s| s.text.as_str()).collect::<String>())
                .collect::<Vec<_>>()
                .join("\n"),
        ),
        _ => None,
    }
}

pub fn row_with_text<'a>(t: &'a TimelineSnapshot, wanted: &str) -> Option<&'a MessageRow> {
    t.rows.iter().find(|r| text(r).as_deref() == Some(wanted))
}

// --- REST ----------------------------------------------------------------------

pub fn client(server: &str) -> RestClient {
    try_client(server).expect("a REST client of the test server")
}

fn try_client(server: &str) -> Option<RestClient> {
    let tls = TlsConfig::new().build().ok()?;
    RestClient::new(ServerUrl::parse(server).ok()?, &tls).ok()
}

/// A dev user signed in over REST, for set-up and checks; signed out (this
/// token only) when dropped. Its errors are printed: a `rocketchat::Error`
/// shows the request URL and up to 512 characters of the response body. The
/// endpoints used here carry no token or password in their URLs (those
/// travel in headers and request bodies) and answer none in their bodies.
pub struct Rest(pub RestClient);

impl Rest {
    /// [`Self::login`] that answers `None` where it would panic (for a
    /// guard's `drop`).
    pub fn try_login(server: &str, user: &str) -> Option<Self> {
        let c = try_client(server)?;
        let (r, u) = (c.clone(), user.to_owned());
        quietly(async move { r.login_password(&u, &format!("{u}pass"), None).await })?.ok()?;
        Some(Self(c))
    }

    pub fn login(server: &str, user: &str) -> Self {
        let c = client(server);
        block(
            "REST login",
            c.login_password(user, &format!("{user}pass"), None),
        )
        .unwrap_or_else(|e| panic!("REST login of {user}: {e}"));
        Self(c)
    }

    pub fn user_id(&self) -> String {
        self.0.user_id().unwrap()
    }

    /// A fresh private group of this user with `members`, deleted when the
    /// guard is dropped.
    pub fn group(&self, what: &str, members: &[&str]) -> RoomGuard {
        self.group_named(unique(what), members)
    }

    /// A fresh private group named `name` (unique: the caller's) with
    /// `members`, deleted when the guard is dropped.
    pub fn group_named(&self, name: String, members: &[&str]) -> RoomGuard {
        let room = block(
            "groups.create",
            self.0.groups_create(&CreateRoom {
                members: members.iter().map(|m| (*m).to_owned()).collect(),
                ..CreateRoom::new(name.clone())
            }),
        )
        .unwrap_or_else(|e| panic!("groups.create: {e}"));
        RoomGuard {
            owner: self.0.clone(),
            rid: room.id,
            name,
        }
    }

    /// A guard that deletes room `rid` (made otherwise, e.g. through the
    /// facade) with this user's rights when dropped.
    pub fn guard(&self, rid: String, name: String) -> RoomGuard {
        RoomGuard {
            owner: self.0.clone(),
            rid,
            name,
        }
    }

    /// The guard of a room the facade was asked to create as `name`: of the
    /// id it answered, or, after an error (the server may have made the
    /// room all the same), of the room the server has by that name, if any.
    pub fn guard_made<E>(&self, made: &Result<String, E>, name: &str) -> Option<RoomGuard> {
        let rid = match made {
            Ok(rid) => Some(rid.clone()),
            Err(_) => {
                let (c, n) = (self.0.clone(), name.to_owned());
                quietly(async move { c.rooms_info_by_name(&n).await })
                    .and_then(Result::ok)
                    .map(|r| r.id)
            }
        };
        rid.map(|rid| self.guard(rid, name.to_owned()))
    }

    /// Posts `text` into `rid`; returns the message id.
    pub fn post(&self, rid: &str, text: &str) -> String {
        let m = block(
            "chat.sendMessage",
            self.0.send_message(&OutgoingMessage::new(rid, text)),
        )
        .unwrap_or_else(|e| panic!("chat.sendMessage: {e}"));
        m.id
    }
}

impl Drop for Rest {
    fn drop(&mut self) {
        let _ = quietly(self.0.logout());
    }
}

/// The own status of a dev user as it was before a test (its chosen status,
/// text and a future expiry), set back over REST when dropped unless the
/// test restored it (`restored`), also when the test failed. Never panics.
pub struct StatusRestore {
    pub server: String,
    pub user: String,
    pub status: UserStatus,
    pub text: String,
    pub expires: Option<RcDate>,
    pub restored: bool,
}

impl StatusRestore {
    /// Reads `user`'s status over REST (a token of its own, signed out
    /// after).
    pub fn read(server: &str, user: &str) -> Self {
        let rest = Rest::login(server, user);
        let me = block("me", rest.0.me()).unwrap_or_else(|e| panic!("me: {e}"));
        Self {
            server: server.to_owned(),
            user: user.to_owned(),
            status: me
                .status_default
                .filter(|s| *s != UserStatus::Unknown)
                .unwrap_or(UserStatus::Online),
            text: me.status_text.unwrap_or_default(),
            expires: me.status_expires_at,
            restored: false,
        }
    }

    /// The expiry as it was, while it is still ahead (by a minute).
    pub fn future_expiry(&self) -> Option<RcDate> {
        let soon = chrono::Utc::now().timestamp_millis() + 60_000;
        self.expires.filter(|e| e.timestamp_millis() > soon)
    }
}

impl Drop for StatusRestore {
    fn drop(&mut self) {
        if self.restored {
            return;
        }
        let expires = self.future_expiry();
        let attempt = || {
            Rest::try_login(&self.server, &self.user).and_then(|rest| {
                let (c, st, text) = (rest.0.clone(), self.status, self.text.clone());
                quietly(async move { c.users_set_status(st, Some(&text), expires).await })
            })
        };
        let mut done = attempt();
        // `users.setStatus` takes five calls a minute from one address:
        // wait as the server says (at most 61 s) and try once more.
        if let Some(Err(rocketchat::Error::RateLimited { retry_after, .. })) = &done {
            std::thread::sleep(rate_limit_wait(*retry_after));
            done = attempt();
        }
        if !matches!(done, Some(Ok(()))) {
            use std::io::Write as _;
            let _ = writeln!(
                std::io::stderr(),
                "could not restore the status of {}",
                self.user
            );
        }
    }
}

/// The nickname of a dev user as it was before a test, set back over REST
/// when dropped unless the test restored it (`restored`), also when the test
/// failed. Never panics.
pub struct NicknameRestore {
    pub server: String,
    pub user: String,
    pub nickname: String,
    pub restored: bool,
}

impl NicknameRestore {
    /// Reads `user`'s nickname over REST (a token of its own, signed out
    /// after).
    pub fn read(server: &str, user: &str) -> Self {
        let rest = Rest::login(server, user);
        let me = block("me", rest.0.me()).unwrap_or_else(|e| panic!("me: {e}"));
        Self {
            server: server.to_owned(),
            user: user.to_owned(),
            nickname: me.nickname.unwrap_or_default(),
            restored: false,
        }
    }
}

impl Drop for NicknameRestore {
    fn drop(&mut self) {
        if self.restored {
            return;
        }
        let attempt = || {
            Rest::try_login(&self.server, &self.user).and_then(|rest| {
                let (c, nick) = (rest.0.clone(), self.nickname.clone());
                quietly(async move {
                    c.update_own_basic_info(serde_json::json!({ "nickname": nick }), None)
                        .await
                        .map(drop)
                })
            })
        };
        let mut done = attempt();
        // `users.updateOwnBasicInfo` takes one call a minute: wait as the
        // server says (at most 61 s) and try once more.
        if let Some(Err(rocketchat::Error::RateLimited { retry_after, .. })) = &done {
            std::thread::sleep(rate_limit_wait(*retry_after));
            done = attempt();
        }
        if !matches!(done, Some(Ok(()))) {
            use std::io::Write as _;
            let _ = writeln!(
                std::io::stderr(),
                "could not restore the nickname of {}",
                self.user
            );
        }
    }
}

/// A throwaway user that `admin` created for one test, deleted by `admin`
/// when dropped (also when the test failed). Never panics in `drop`.
pub struct UserGuard {
    admin: Rest,
    pub id: String,
    pub username: String,
    deleted: bool,
}

impl UserGuard {
    /// Creates user `username` with `password` and an address of the
    /// throwaway domain, verified, in the default channels.
    pub fn create(server: &str, username: &str, password: &str) -> Self {
        let admin = Rest::login(server, "admin");
        let user = rocketchat::models::admin::NewUser {
            email: format!("{username}@example.com"),
            name: username.to_owned(),
            password: password.to_owned(),
            username: username.to_owned(),
            verified: Some(true),
            require_password_change: Some(false),
            send_welcome_email: Some(false),
            join_default_channels: Some(true),
            ..Default::default()
        };
        let made = block("users.create", admin.0.admin_user_create(&user))
            .unwrap_or_else(|e| panic!("users.create: {e}"));
        Self {
            admin,
            id: made.id,
            username: username.to_owned(),
            deleted: false,
        }
    }

    /// Deletes the user; answers whether `users.info` no longer finds it.
    pub fn delete(&mut self) -> bool {
        let c = self.admin.0.clone();
        let id = self.id.clone();
        let deleted = quietly_within(
            LIVE_WAIT,
            async move { c.admin_user_delete(&id, true).await },
        );
        self.deleted = matches!(deleted, Some(Ok(_)));
        let c = self.admin.0.clone();
        let id = self.id.clone();
        let gone = quietly_within(LIVE_WAIT, async move {
            c.users_info(rocketchat::rest::UserLookup::Id(&id)).await
        });
        self.deleted && matches!(gone, Some(Err(_)))
    }

    /// The test had the user deleted: answers whether the server no longer
    /// finds it by `users.info` (as `admin`); then nothing is left to delete.
    pub fn is_gone(&mut self) -> bool {
        let c = self.admin.0.clone();
        let id = self.id.clone();
        let info = block("users.info", async move {
            c.users_info(rocketchat::rest::UserLookup::Id(&id)).await
        });
        // The server's own answer, not a failure to ask it.
        self.deleted = matches!(&info, Err(e @ rocketchat::Error::Api { .. }) if !e.is_transient());
        self.deleted
    }
}

/// A boolean setting of the dev server switched for one test from its
/// resting state, the opposite of what the test needs: set back on every
/// exit but a kill (when dropped, also when the test failed); the next run
/// repairs that, since what it reads first does not matter. Two runs at once
/// can disturb each other. Never panics in `drop`.
pub struct SettingSwitch {
    admin: Rest,
    id: &'static str,
    resting: bool,
    restored: bool,
}

impl SettingSwitch {
    /// Sets setting `id` to `on`, until then `!on` at rest; says so when it
    /// was found on `on` already (a killed run left it, or one is running).
    pub fn set(server: &str, id: &'static str, on: bool) -> Self {
        let admin = Rest::login(server, "admin");
        let found = block("read the setting", Self::read(&admin.0, id))
            .unwrap_or_else(|e| panic!("reading {id}: {e}"));
        if found == on {
            eprintln!("{id} was {on} already; it is set to {} at the end", !on);
        }
        let switch = Self {
            admin,
            id,
            resting: !on,
            restored: false,
        };
        block("switch the setting", Self::write(&switch.admin.0, id, on))
            .unwrap_or_else(|e| panic!("setting {id}: {e}"));
        switch
    }

    async fn read(admin: &RestClient, id: &str) -> rocketchat::Result<bool> {
        let v: serde_json::Value = admin
            .get(&format!("settings/{id}"), &Default::default())
            .await?;
        v["value"]
            .as_bool()
            .ok_or_else(|| rocketchat::Error::Protocol(format!("{id} is not a boolean")))
    }

    async fn write(admin: &RestClient, id: &str, on: bool) -> rocketchat::Result<()> {
        let _: serde_json::Value = admin
            .post_with(
                &format!("settings/{id}"),
                &serde_json::json!({ "value": on }),
                Some(&rocketchat::auth::TwoFactorCode::password("adminpass")),
            )
            .await?;
        Ok(())
    }

    /// Sets the setting back; whether the server then reads so.
    pub fn restore(&mut self) -> bool {
        let (admin, id, resting) = (self.admin.0.clone(), self.id, self.resting);
        let back = quietly(async move {
            for _ in 0..5 {
                if Self::write(&admin, id, resting).await.is_ok()
                    && Self::read(&admin, id).await.is_ok_and(|v| v == resting)
                {
                    return true;
                }
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
            false
        });
        self.restored = back == Some(true);
        self.restored
    }
}

impl Drop for SettingSwitch {
    fn drop(&mut self) {
        if !self.restored && !self.restore() {
            use std::io::Write as _;
            let _ = writeln!(
                std::io::stderr(),
                "could not set {} back to {}",
                self.id,
                self.resting
            );
        }
    }
}

impl Drop for UserGuard {
    fn drop(&mut self) {
        if !self.deleted && !self.delete() {
            use std::io::Write as _;
            let _ = writeln!(
                std::io::stderr(),
                "could not delete the test user {}",
                self.username
            );
        }
    }
}

/// A dev user's default avatar, put back over REST when dropped unless the
/// test did (`restored`), also when the test failed. Never panics.
pub struct AvatarRestore {
    pub server: String,
    pub user: String,
    pub restored: bool,
}

impl AvatarRestore {
    /// `None`, with a printed line, when `user` has a custom avatar now (its
    /// `avatarETag`): a test could not put it back.
    pub fn read(server: &str, user: &str) -> Option<Self> {
        let rest = Rest::login(server, user);
        let me = block("me", rest.0.me()).unwrap_or_else(|e| panic!("me: {e}"));
        if me.avatar_etag.is_some() {
            eprintln!("skipped: {user} has a custom avatar, which this test could not put back");
            return None;
        }
        Some(Self {
            server: server.to_owned(),
            user: user.to_owned(),
            restored: false,
        })
    }
}

impl Drop for AvatarRestore {
    fn drop(&mut self) {
        if self.restored {
            return;
        }
        let attempt = || {
            Rest::try_login(&self.server, &self.user).and_then(|rest| {
                let c = rest.0.clone();
                let uid = c.user_id()?;
                quietly(async move { c.users_reset_avatar(&uid).await })
            })
        };
        let mut done = attempt();
        if let Some(Err(rocketchat::Error::RateLimited { retry_after, .. })) = &done {
            std::thread::sleep(rate_limit_wait(*retry_after));
            done = attempt();
        }
        if !matches!(done, Some(Ok(()))) {
            use std::io::Write as _;
            let _ = writeln!(
                std::io::stderr(),
                "could not restore the avatar of {}",
                self.user
            );
        }
    }
}

/// How long to wait after a rate-limited answer: what the server said, a
/// minute when it said nothing, never more than 61 s.
pub fn rate_limit_wait(retry_after: Option<Duration>) -> Duration {
    retry_after
        .unwrap_or(Duration::from_secs(60))
        .min(Duration::from_secs(61))
}

/// A room made by a test, deleted by its owner when dropped (also when the
/// test fails).
pub struct RoomGuard {
    owner: RestClient,
    pub rid: String,
    pub name: String,
}

impl Drop for RoomGuard {
    fn drop(&mut self) {
        if !matches!(quietly(self.owner.rooms_delete(&self.rid)), Some(Ok(()))) {
            use std::io::Write as _;
            let _ = writeln!(
                std::io::stderr(),
                "could not delete the test room {}",
                self.name
            );
        }
    }
}

/// Removes, when dropped (also when the test fails), the invite links of
/// room `rid`: the server keeps a link after its room is deleted, and only a
/// user with the global `create-invite-links` (an admin on the dev server)
/// may remove it (`listInvites`, `DELETE removeInvite/<id>`). Signs in as
/// `admin` for it and out again (this token only). Never prints a link.
pub struct InviteSweep {
    pub server: String,
    pub rid: String,
}

impl Drop for InviteSweep {
    fn drop(&mut self) {
        use std::io::Write as _;
        let rid = self.rid.clone();
        let swept = Rest::try_login(&self.server, "admin").and_then(|admin| {
            let c = admin.0.clone();
            quietly(async move {
                // A failed list is a failed sweep (said below), never
                // "nothing to remove".
                let list: Vec<serde_json::Value> = c
                    .get("listInvites", &rocketchat::rest::Query::new())
                    .await
                    .ok()?;
                let mut removed = Some(0usize);
                for invite in list {
                    if invite["rid"] != rid.as_str() {
                        continue;
                    }
                    let Some(id) = invite["_id"].as_str() else {
                        continue;
                    };
                    let done: Result<serde_json::Value, _> = c
                        .delete(
                            &format!("removeInvite/{id}"),
                            &rocketchat::rest::Query::new(),
                        )
                        .await;
                    removed = removed.zip(done.ok()).map(|(n, _)| n + 1);
                }
                removed
            })
            .flatten()
        });
        if swept.is_none() {
            let _ = writeln!(
                std::io::stderr(),
                "could not remove the invite links of the test room {}",
                self.rid
            );
        }
    }
}

/// The HTTP status of `GET /api/v1/me` with `uid` and `token`.
pub fn me_status(server: &str, uid: &str, token: &str) -> u16 {
    let c = client(server);
    c.set_credentials(Some(Credentials::new(uid, token)));
    let url = ServerUrl::parse(server).unwrap().api("me");
    block("GET me", async move {
        c.request(reqwest::Method::GET, &url, None)
            .send()
            .await
            .map(|r| r.status().as_u16())
    })
    .unwrap_or_else(|e| panic!("GET me: {}", e.without_url()))
}

// --- plain HTTP: Mailpit and the browser ---------------------------------------

/// An HTTP client that follows no redirect.
pub fn plain_http() -> reqwest::Client {
    let tls = TlsConfig::new().build().unwrap();
    reqwest::Client::builder()
        .tls_backend_preconfigured(tls.http_client_config())
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap()
}

/// The id and text of the newest "Authentication code" mail to `to`.
pub async fn newest_mail(to: &str) -> Option<(String, String)> {
    let http = plain_http();
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("query", &format!("to:{to} subject:\"Authentication code\""))
        .append_pair("limit", "1")
        .finish();
    let list: Value = http
        .get(format!("{}/api/v1/search?{query}", mailpit()))
        .send()
        .await
        .ok()?
        .json()
        .await
        .ok()?;
    let id = list["messages"][0]["ID"].as_str()?.to_owned();
    let msg: Value = http
        .get(format!("{}/api/v1/message/{id}", mailpit()))
        .send()
        .await
        .ok()?
        .json()
        .await
        .ok()?;
    Some((id, msg["Text"].as_str().unwrap_or_default().to_owned()))
}

pub fn extract_code(text: &str) -> Option<String> {
    let idx = text.find("authentication code:")?;
    let code: String = text[idx + "authentication code:".len()..]
        .trim_start()
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '-')
        .collect();
    (!code.is_empty()).then_some(code)
}

/// Waits for the code mailed to `to`: in a mail other than `before` when
/// the server sent a new one (`sent`), else the newest (the server reuses an
/// unexpired code without mailing it again).
pub fn wait_code(to: &str, before: Option<&str>, sent: bool) -> String {
    let deadline = Instant::now() + LIVE_WAIT;
    loop {
        if let Some((id, text)) = block("Mailpit", newest_mail(to))
            && (!sent || before != Some(id.as_str()))
            && let Some(code) = extract_code(&text)
        {
            return code;
        }
        assert!(
            Instant::now() < deadline,
            "no new authentication code for {to} in Mailpit"
        );
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// A browser run over HTTP: cookies by hand, one jar per host.
///
/// The dev server runs in production mode over plain HTTP. Its OAuth session
/// cookie (`oauth`, which the modern flow needs to carry the login's state
/// and `loginClient` from `/oauth/<service>` to `/_oauth/<service>`) is
/// `Secure`, and the server sets it only for a request that came over HTTPS:
/// over plain HTTP the modern flow ends on `/login`. A browser made by
/// [`Browser::for_server`] therefore sends `X-Forwarded-Proto: https` to the
/// server, as a TLS-terminating proxy in front of a production server does.
#[derive(Default)]
pub struct Browser {
    jars: BTreeMap<String, BTreeMap<String, String>>,
    /// `host:port` of the Rocket.Chat server, for `X-Forwarded-Proto`.
    proxied: Option<String>,
}

/// Where a Keycloak OAuth browser run ended.
pub enum OAuthEnd {
    /// A `rocketchat://auth` link the server handed back itself: a redirect,
    /// or the legacy `/_oauth/<service>` page's configuration.
    Link(String),
    /// The URL of the server's last page, which opens no link without a
    /// script (the modern flow's `/home?loginCode=..&loginClient=..`).
    Page(String),
}

fn host_of(url: &str) -> String {
    url::Url::parse(url)
        .ok()
        .and_then(|u| {
            u.host_str()
                .map(|h| format!("{h}:{}", u.port_or_known_default().unwrap_or(0)))
        })
        .unwrap_or_default()
}

/// Unescapes repeatedly: the RC redirect page double-escapes the deep link.
pub fn html_unescape(s: &str) -> String {
    let mut cur = s.to_owned();
    loop {
        let next = cur
            .replace("&#x2F;", "/")
            .replace("&#47;", "/")
            .replace("&quot;", "\"")
            .replace("&#34;", "\"")
            .replace("&#39;", "'")
            .replace("&#x27;", "'")
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&amp;", "&");
        if next == cur {
            return cur;
        }
        cur = next;
    }
}

/// A URL without its values: path segments that look like tokens become
/// `<token>`, the query keeps its parameter names only.
pub fn url_shape(url: &str) -> String {
    let Ok(u) = url::Url::parse(url) else {
        return "<not a URL>".into();
    };
    // The secrets in these paths are 17 (server) or 43 (client) characters
    // long; a shorter one would be printed.
    let path = u
        .path()
        .split('/')
        .map(|s| if s.len() >= 17 { "<token>" } else { s })
        .collect::<Vec<_>>()
        .join("/");
    let mut names: Vec<String> = u.query_pairs().map(|(k, _)| k.into_owned()).collect();
    names.sort();
    names.dedup();
    let host = u
        .host_str()
        .map(|h| match u.port() {
            Some(p) => format!("{h}:{p}"),
            None => h.to_owned(),
        })
        .unwrap_or_default();
    let query = if names.is_empty() {
        String::new()
    } else {
        format!("?{}", names.join("&"))
    };
    format!("{}://{host}{path}{query}", u.scheme())
}

/// The first form of `page`: its action and its hidden inputs.
fn post_form(page: &str) -> (String, Vec<(String, String)>) {
    let attr = |tag: &str, name: &str| -> Option<String> {
        let key = format!(" {name}=\"");
        let at = tag.find(&key)? + key.len();
        let end = tag[at..].find('"')?;
        Some(html_unescape(&tag[at..at + end]))
    };
    let form_at = page
        .find("<form")
        .unwrap_or_else(|| panic!("browser: no form"));
    let form_end = page[form_at..]
        .find('>')
        .unwrap_or_else(|| panic!("browser: the form's start"));
    let action = attr(&page[form_at..form_at + form_end], "action")
        .unwrap_or_else(|| panic!("browser: the form's action"));
    let inputs = page[form_at..]
        .split("<input")
        .skip(1)
        .filter_map(|rest| {
            let tag = &rest[..rest.find('>')?];
            if attr(tag, "type").as_deref() != Some("hidden") {
                return None;
            }
            Some((attr(tag, "name")?, attr(tag, "value").unwrap_or_default()))
        })
        .collect();
    (action, inputs)
}

impl Browser {
    /// A browser that reaches `server` as through an HTTPS proxy (see
    /// [`Browser`]).
    pub fn for_server(server: &str) -> Self {
        Self {
            proxied: Some(host_of(server)),
            ..Self::default()
        }
    }

    fn cookie(&self, url: &str) -> String {
        self.jars
            .get(&host_of(url))
            .map(|jar| {
                jar.iter()
                    .map(|(k, v)| format!("{k}={v}"))
                    .collect::<Vec<_>>()
                    .join("; ")
            })
            .unwrap_or_default()
    }

    fn keep(&mut self, url: &str, resp: &reqwest::Response) {
        let jar = self.jars.entry(host_of(url)).or_default();
        for v in resp.headers().get_all(reqwest::header::SET_COOKIE) {
            let Ok(v) = v.to_str() else { continue };
            let pair = v.split(';').next().unwrap_or_default();
            if let Some((k, val)) = pair.split_once('=') {
                jar.insert(k.trim().to_owned(), val.trim().to_owned());
            }
        }
    }

    /// One request; `Err(location)` for a redirect, `Ok(body)` for a 200.
    async fn request(
        &mut self,
        http: &reqwest::Client,
        url: &str,
        form: Option<String>,
    ) -> Result<String, String> {
        let mut rb = match &form {
            Some(body) => http
                .post(url)
                .header("content-type", "application/x-www-form-urlencoded")
                .body(body.clone()),
            None => http.get(url),
        };
        if self.proxied.as_deref() == Some(host_of(url).as_str()) {
            rb = rb.header("x-forwarded-proto", "https");
        }
        let resp = rb
            .header("cookie", self.cookie(url))
            .send()
            .await
            .unwrap_or_else(|_| panic!("browser: a request failed"));
        self.keep(url, &resp);
        let status = resp.status();
        if status.is_redirection() {
            // Fixed texts only: a location or URL may carry the login's
            // state or code.
            let location = resp
                .headers()
                .get("location")
                .and_then(|v| v.to_str().ok())
                .unwrap_or_else(|| panic!("browser: a redirect without a location"))
                .to_owned();
            let next = url::Url::parse(url)
                .and_then(|u| u.join(&location))
                .unwrap_or_else(|_| panic!("browser: a bad redirect location"));
            return Err(next.to_string());
        }
        assert_eq!(status.as_u16(), 200, "browser: unexpected status");
        // Not `unwrap`: a reqwest error prints its URL.
        Ok(resp
            .text()
            .await
            .unwrap_or_else(|_| panic!("browser: reading a page failed")))
    }

    /// Plays a Keycloak login of `kcuser` from `start`: every redirect, the
    /// Keycloak login form and a SAML response Keycloak posts back (a form a
    /// browser submits by script). Stops at a `rocketchat:` location or at
    /// the first other page. Returns where it ended (that location or the
    /// page's URL), the page (empty for a location) and each step's shape:
    /// method, URL without values, status.
    pub async fn run(&mut self, start: &str) -> (String, String, Vec<String>) {
        let http = plain_http();
        let mut steps = Vec::new();
        let (mut url, mut form) = (start.to_owned(), None::<String>);
        for _ in 0..15 {
            let method = if form.is_some() { "POST" } else { "GET" };
            let fields = form.as_deref().map(|f| {
                url::form_urlencoded::parse(f.as_bytes())
                    .map(|(k, _)| k.into_owned())
                    .collect::<Vec<_>>()
                    .join(",")
            });
            let result = self.request(&http, &url, form.take()).await;
            let mut step = format!("{method} {}", url_shape(&url));
            if let Some(fields) = fields {
                step += &format!(" [form: {fields}]");
            }
            match result {
                Err(location) => {
                    steps.push(format!("{step} -> 302 {}", url_shape(&location)));
                    if location.starts_with("rocketchat:") {
                        return (location, String::new(), steps);
                    }
                    url = location;
                }
                Ok(page) => {
                    steps.push(format!("{step} -> 200"));
                    if page.contains("name=\"SAMLResponse\"") {
                        let (action, inputs) = post_form(&page);
                        let mut body = url::form_urlencoded::Serializer::new(String::new());
                        for (k, v) in &inputs {
                            body.append_pair(k, v);
                        }
                        (url, form) = (action, Some(body.finish()));
                    } else if page.contains("id=\"kc-form-login\"") {
                        let (action, _) = post_form(&page);
                        let body = url::form_urlencoded::Serializer::new(String::new())
                            .append_pair("username", "kcuser")
                            .append_pair("password", "kcpass")
                            .append_pair("credentialId", "")
                            .finish();
                        (url, form) = (action, Some(body));
                    } else {
                        return (url, page, steps);
                    }
                }
            }
        }
        panic!("browser: too many steps");
    }

    /// Plays the SAML login for `kcuser` from `start` (the server's
    /// `/_saml/authorize` URL), see [`Browser::run`]. Returns where the
    /// browser ends and the steps' shapes.
    pub async fn saml_login(&mut self, start: &str) -> (String, Vec<String>) {
        let (end, _, steps) = self.run(start).await;
        (end, steps)
    }

    /// Plays the Keycloak OAuth login for `kcuser` from `start` (the
    /// facade's URL: Keycloak's authorize URL in the legacy flow, the
    /// server's `/oauth/keycloak` in the modern one), see [`Browser::run`].
    /// Returns where it ended and the steps' shapes.
    pub async fn keycloak_login(&mut self, start: &str) -> (OAuthEnd, Vec<String>) {
        let (end, page, steps) = self.run(start).await;
        if end.starts_with("rocketchat:") {
            return (OAuthEnd::Link(end), steps);
        }
        let Some(start) = page.find("id=\"config\"") else {
            return (OAuthEnd::Page(end), steps);
        };
        // The legacy `/_oauth/<service>` page: its configuration names the link.
        let open = start
            + page[start..]
                .find('>')
                .unwrap_or_else(|| panic!("browser: the config's start"))
            + 1;
        let close = open
            + page[open..]
                .find('<')
                .unwrap_or_else(|| panic!("browser: the config's end"));
        let config: Value = serde_json::from_str(&html_unescape(&page[open..close]))
            .unwrap_or_else(|_| panic!("browser: the config is not JSON"));
        let link = config["redirectUrl"]
            .as_str()
            .unwrap_or_else(|| panic!("browser: no redirectUrl in the config"))
            .to_owned();
        assert!(
            link.starts_with("rocketchat://auth"),
            "browser: not an auth link"
        );
        (OAuthEnd::Link(link), steps)
    }

    /// What the server's web app does on the page a modern OAuth login ends
    /// on (`/home?loginCode=..&loginClient=..`, `useOAuthLogin`): it redeems
    /// the one-time code (`POST /api/v1/loginCode.redeem`) for a login token
    /// and, for `loginClient` `desktop` or `mobile`, opens
    /// `rocketchat://auth?host=<origin>&token=<token>&userId=<id>`
    /// (`buildDeepLinkURL`, which does not encode the values). The HTTP
    /// browser runs no script: this plays it. `None` when the page carries
    /// no code or no such `loginClient` (the page then signs the browser
    /// itself in, or does nothing), and, unlike the web app, when the page
    /// is not `/home`: a run that ends elsewhere fails before a token is made.
    pub async fn web_app_oauth_link(&mut self, page: &str) -> Option<String> {
        let url = url::Url::parse(page).ok()?;
        if url.path() != "/home" {
            return None;
        }
        let param = |name: &str| {
            url.query_pairs()
                .find(|(k, _)| k == name)
                .map(|(_, v)| v.into_owned())
        };
        let code = param("loginCode")?;
        if !matches!(param("loginClient").as_deref(), Some("desktop" | "mobile")) {
            return None;
        }
        let origin = url.origin().ascii_serialization();
        let redeemed: Value = plain_http()
            .post(format!("{origin}/api/v1/loginCode.redeem"))
            .json(&serde_json::json!({ "code": code }))
            .send()
            .await
            .unwrap_or_else(|_| panic!("browser: loginCode.redeem failed"))
            .json()
            .await
            .unwrap_or_else(|_| panic!("browser: loginCode.redeem is not JSON"));
        assert_eq!(
            redeemed["success"].as_bool(),
            Some(true),
            "browser: loginCode.redeem refused the code"
        );
        let token = redeemed["loginToken"].as_str()?;
        let uid = redeemed["userId"].as_str()?;
        Some(format!(
            "rocketchat://auth?host={origin}&token={token}&userId={uid}"
        ))
    }
}
