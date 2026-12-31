//! The actor of one account: a tokio task that owns the workspace, the session
//! runner, the sync driver and the login state, and handles one input at a
//! time (design 2.3).
//!
//! Inputs are commands from the handle ([`Cmd`]), results of work the actor
//! spawned ([`Done`]), events of the session runner, the typing tick and
//! the calls' tick. After
//! each batch of inputs, [`Actor::after_batch`] takes the workspace changes and
//! publishes what changed, like the desktop's `after_update`.
//!
//! Two generations guard late results (design 2.5): `epoch` grows when the
//! workspace is replaced (sign-in, sign-out), the session's `gen` with every
//! runner spawn. A supervisor task marks the account failed when the actor
//! panics (design 2.6).

use std::ops::ControlFlow;
use std::sync::{Arc, Weak};
use std::time::Instant;

use rocketchat::{Credentials, RestClient, ServerUrl};
use rustket_core::{ServerId, Workspace};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinSet;

use super::AccountShared;
use super::browser::{self, BrowserCmd, BrowserDone};
use super::cache::{self, CacheDone, CacheState, OfflineShared};
use super::calls::{self, CallCmd, CallDone, CallsState};
use super::e2e::{self, E2eCmd, E2eDone, E2eState};
use super::find::{self, FindCmd, FindDone, FindState};
use super::kept::{self, KeptDone, KeptState};
use super::lifecycle::{self, LifeCmd, LifeDone, LifeState};
use super::login::{self, LoginCmd, LoginDone, LoginState};
use super::own::{self, OwnCmd, OwnDone, OwnState};
use super::push::{self, PushAcct, PushCmd, PushDone};
use super::restore::{self, RestoreCmd, RestoreDone, RestoreState, StartMode};
use super::rooms::{self, RoomCmd, RoomDone, RoomsState};
use super::search::{self, SearchCmd, SearchDone, SearchState};
use super::session::{self, SessionDone, SessionState};
use super::signout::{self, SignOutCmd, SignOutDone};
use super::view::{self, ViewCmd, ViewState};
use crate::dto::account::{Abilities, AccountNotice, AccountPhase, AccountSnapshot, Me};
use crate::dto::room_list::AVATAR_PX;
use crate::dto::text::{MAX_ID_LEN, MAX_LABEL, label, line};
use crate::dto::upload::UploadsSummary;
use crate::{AppShared, FfiError, runtime};

/// Inputs drained without awaiting before the changes are published.
const MAX_BATCH: usize = 64;

/// The reply channel of a command.
pub(crate) type Reply<T> = oneshot::Sender<Result<T, FfiError>>;

/// A command from the account's handle, by area.
pub(crate) enum Cmd {
    Login(LoginCmd),
    Browser(BrowserCmd),
    Room(RoomCmd),
    Find(FindCmd),
    Search(SearchCmd),
    Own(OwnCmd),
    Push(PushCmd),
    Life(LifeCmd),
    View(ViewCmd),
    Restore(RestoreCmd),
    SignOut(SignOutCmd),
    E2e(E2eCmd),
    Call(CallCmd),
    /// Makes the actor panic (the supervisor test).
    #[cfg(test)]
    Panic,
}

/// The result of work the actor spawned, by area.
pub(crate) enum Done {
    Login(LoginDone),
    Browser(BrowserDone),
    Session(SessionDone),
    Room(RoomDone),
    Find(FindDone),
    Search(SearchDone),
    Own(OwnDone),
    Push(PushDone),
    Restore(RestoreDone),
    Life(LifeDone),
    Cache(CacheDone),
    E2e(E2eDone),
    Call(CallDone),
    Kept(KeptDone),
    // No sign-out work posts a result: the revoke answers its caller itself.
    #[allow(dead_code)]
    SignOut(SignOutDone),
}

enum Input {
    Cmd(Cmd),
    Done(Done),
    /// `None`: the runner's channel ended.
    Runner(Option<rustket_core::session::runner::RunnerEvent>),
    TypingTick,
    /// A question about a call is due (`CallsState::wake`).
    CallsTick,
    /// A message that failed in passing is due again (`rooms::sends`).
    SendsTick,
    /// The command channel closed. Not expected: the account's shared state
    /// holds the sender for as long as the actor runs, and replaces it only
    /// after the actor is gone. Actors end on `Shutdown`, on removing their
    /// server (or a panic).
    Closed,
}

pub(super) struct Actor {
    pub(super) shared: Arc<AccountShared>,
    pub(super) app: Weak<AppShared>,
    pub(super) sid: ServerId,
    pub(super) url: ServerUrl,
    /// The server's display name from the config.
    pub(super) site_name: String,
    cmd_rx: mpsc::UnboundedReceiver<Cmd>,
    pub(super) done_tx: mpsc::UnboundedSender<Done>,
    done_rx: mpsc::UnboundedReceiver<Done>,
    pub(super) ws: Workspace,
    pub(super) phase: AccountPhase,
    pub(super) credentials: Option<Credentials>,
    /// The account's own REST client (credentials set), for requests that do
    /// not need the session.
    pub(super) rest: Option<RestClient>,
    /// Grows whenever the workspace is replaced.
    pub(super) epoch: u64,
    /// Sync retries and other sleeps that post a `Done`.
    pub(super) timers: JoinSet<()>,
    pub(super) session: SessionState,
    pub(super) login: LoginState,
    pub(super) restore: RestoreState,
    pub(super) rooms: RoomsState,
    /// The searches of `find` (`find`).
    pub(super) find: FindState,
    /// The search of every room's messages (`search`).
    pub(super) search: SearchState,
    /// The own status's writes (`own`).
    pub(super) own: OwnState,
    /// The device's push token and its registration (`push`).
    pub(super) push: PushAcct,
    pub(super) life: LifeState,
    pub(super) view: ViewState,
    /// The offline cache (`cache`).
    pub(super) cache: CacheState,
    /// The end-to-end encryption keys (`e2e`).
    pub(super) e2e: E2eState,
    /// The video calls (`calls`).
    pub(super) calls: CallsState,
    /// The memory of encrypted rooms (`kept`).
    pub(super) kept: KeptState,
    /// The app's offline caches, kept for `Drop` (the app may be gone).
    pub(super) offline: Arc<OfflineShared>,
    /// The last state published, without its revision.
    last_state: Option<AccountSnapshot>,
}

/// Starts actor number `generation` of `shared.server_id` and its supervisor;
/// returns the command sender. The first state is published before this
/// returns.
///
/// Runs under the account's link lock, and also under the app's `accounts`
/// lock for a new account (`AppShared::spawn_account`): only in-memory work
/// here and in `restore::prepare` (a config read, a slot put, spawning the
/// tasks). No logging, no host or secret-store call, no
/// blocking; such work belongs in the actor task (`restore::start`).
pub(super) fn spawn(
    app: &Arc<AppShared>,
    shared: Arc<AccountShared>,
    mode: StartMode,
    generation: u64,
) -> Result<mpsc::UnboundedSender<Cmd>, FfiError> {
    let rt = runtime::runtime()?;
    let sid = shared.server_id.clone();
    let (url, site_name) = app
        .config
        .read(|c| {
            c.server(&sid)
                .map(|e| (e.url.clone(), e.display_name.clone()))
        })?
        .ok_or(FfiError::UnknownServer)?;
    let url = ServerUrl::parse(&url).map_err(|_| FfiError::InvalidUrl {
        reason: "the configured server address is invalid".to_owned(),
    })?;
    let (tx, cmd_rx) = mpsc::unbounded_channel();
    let (done_tx, done_rx) = mpsc::unbounded_channel();
    let mut actor = Actor {
        shared: shared.clone(),
        app: Arc::downgrade(app),
        sid: sid.clone(),
        url,
        site_name,
        cmd_rx,
        done_tx,
        done_rx,
        ws: Workspace::new(),
        phase: AccountPhase::SignedOut { reason: None },
        credentials: None,
        rest: None,
        epoch: 0,
        timers: JoinSet::new(),
        session: SessionState::default(),
        login: LoginState::default(),
        restore: RestoreState::default(),
        rooms: RoomsState::default(),
        find: FindState::default(),
        search: SearchState::default(),
        own: OwnState::default(),
        push: PushAcct::new(app.push.token()),
        life: LifeState::starting(&app.net),
        view: ViewState::new(shared.filter()),
        cache: CacheState::default(),
        e2e: E2eState::new(),
        calls: CallsState::default(),
        kept: KeptState::default(),
        offline: app.offline.clone(),
        last_state: None,
    };
    restore::prepare(&mut actor, &mode);
    if let Some(uid) = actor.restore.user().map(str::to_owned) {
        cache::unsent::session_goes_on(&mut actor, &uid);
    }
    actor.publish_state();
    let task = rt.spawn(actor.run(mode));
    rt.spawn(async move {
        if let Err(e) = task.await
            && e.is_panic()
        {
            // The payload is not logged: it may quote state.
            tracing::error!(server = %sid, "the account actor panicked; the account is stopped");
            #[cfg(test)]
            let gate = shared
                .supervisor_gate
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take();
            #[cfg(test)]
            if let Some(g) = &gate {
                let _ = g.entered.send(());
                let _ = g.release.recv();
            }
            // A browser login the actor left ends after the state that shows
            // it gone.
            if shared.mark_stopped(generation) && shared.take_browser_dropped() {
                shared.notice(AccountNotice::BrowserLoginEnded);
            }
            #[cfg(test)]
            if let Some(g) = gate {
                let _ = g.done.send(());
            }
        }
    });
    Ok(tx)
}

async fn recv_runner(
    runner: &mut Option<session::Runner>,
) -> Option<rustket_core::session::runner::RunnerEvent> {
    match runner {
        Some((_, rx)) => rx.recv().await,
        None => std::future::pending().await,
    }
}

async fn sleep_until(at: Option<Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(tokio::time::Instant::from_std(at)).await,
        None => std::future::pending().await,
    }
}

impl Actor {
    async fn run(mut self, mode: StartMode) {
        restore::start(&mut self, mode);
        self.after_batch();
        loop {
            let input = self.next().await;
            let mut flow = self.handle(input);
            for _ in 0..MAX_BATCH {
                if flow.is_break() {
                    break;
                }
                match self.try_next() {
                    Some(input) => flow = self.handle(input),
                    None => break,
                }
            }
            self.after_batch();
            if flow.is_break() {
                break;
            }
        }
    }

    async fn next(&mut self) -> Input {
        let typing = self.ws.typing().next_expiry();
        let sends = rooms::sends::wake(self);
        tokio::select! {
            biased;
            cmd = self.cmd_rx.recv() => cmd.map_or(Input::Closed, Input::Cmd),
            Some(done) = self.done_rx.recv() => Input::Done(done),
            ev = recv_runner(&mut self.session.runner), if !kept::is_reading(self) => Input::Runner(ev),
            () = sleep_until(typing) => Input::TypingTick,
            () = sleep_until(self.calls.wake) => Input::CallsTick,
            () = sleep_until(sends) => Input::SendsTick,
        }
    }

    /// The next input that is ready now, without waiting.
    fn try_next(&mut self) -> Option<Input> {
        use mpsc::error::TryRecvError;
        match self.cmd_rx.try_recv() {
            Ok(cmd) => return Some(Input::Cmd(cmd)),
            Err(TryRecvError::Disconnected) => return Some(Input::Closed),
            Err(TryRecvError::Empty) => {}
        }
        if let Ok(done) = self.done_rx.try_recv() {
            return Some(Input::Done(done));
        }
        if !kept::is_reading(self)
            && let Some((_, rx)) = self.session.runner.as_mut()
        {
            match rx.try_recv() {
                Ok(ev) => return Some(Input::Runner(Some(ev))),
                Err(TryRecvError::Disconnected) => return Some(Input::Runner(None)),
                Err(TryRecvError::Empty) => {}
            }
        }
        None
    }

    /// One input, dispatched to its area. `Break` ends the actor.
    fn handle(&mut self, input: Input) -> ControlFlow<()> {
        match input {
            Input::Cmd(Cmd::Login(c)) => login::handle(self, c),
            Input::Cmd(Cmd::Browser(c)) => browser::handle(self, c),
            Input::Cmd(Cmd::Room(c)) => rooms::handle(self, c),
            Input::Cmd(Cmd::Find(c)) => find::handle(self, c),
            Input::Cmd(Cmd::Search(c)) => search::handle(self, c),
            Input::Cmd(Cmd::Own(c)) => own::handle(self, c),
            Input::Cmd(Cmd::Push(c)) => push::handle(self, c),
            Input::Cmd(Cmd::Life(c)) => return lifecycle::handle(self, c),
            Input::Cmd(Cmd::View(c)) => view::handle(self, c),
            Input::Cmd(Cmd::Restore(c)) => restore::handle(self, c),
            Input::Cmd(Cmd::SignOut(c)) => return signout::handle(self, c),
            Input::Cmd(Cmd::E2e(c)) => e2e::handle(self, c),
            Input::Cmd(Cmd::Call(c)) => calls::handle(self, c),
            #[cfg(test)]
            Input::Cmd(Cmd::Panic) => panic!("test panic in the account actor"),
            Input::Done(Done::Login(d)) => login::done(self, d),
            Input::Done(Done::Browser(d)) => browser::done(self, d),
            Input::Done(Done::Session(d)) => session::done(self, d),
            Input::Done(Done::Room(d)) => rooms::done(self, d),
            Input::Done(Done::Find(d)) => find::done(self, d),
            Input::Done(Done::Search(d)) => search::done(self, d),
            Input::Done(Done::Own(d)) => own::done(self, d),
            Input::Done(Done::Push(d)) => push::done(self, d),
            Input::Done(Done::Restore(d)) => restore::done(self, d),
            Input::Done(Done::SignOut(d)) => signout::done(self, d),
            Input::Done(Done::Life(d)) => lifecycle::done(self, d),
            Input::Done(Done::Cache(d)) => cache::done(self, d),
            Input::Done(Done::E2e(d)) => e2e::done(self, d),
            Input::Done(Done::Call(d)) => calls::done(self, d),
            Input::Done(Done::Kept(d)) => kept::done(self, d),
            Input::Runner(Some(ev)) => session::on_runner(self, ev),
            Input::Runner(None) => session::runner_closed(self),
            Input::TypingTick => self.ws.expire_typing(Instant::now()),
            // The batch's end asks (`calls::after_batch`).
            Input::CallsTick => self.calls.wake = None,
            Input::SendsTick => rooms::sends::woken(self),
            Input::Closed => return ControlFlow::Break(()),
        }
        ControlFlow::Continue(())
    }

    /// The desktop's `after_update`: the encryption keys' step (it feeds
    /// the manager with the pending changes, `e2e::after_batch`), the memory
    /// of encrypted rooms (`kept::after_batch`), the messages that are sent by
    /// themselves (`rooms::sends::pass`), the offline
    /// cache's pass (it reads the pending changes), then takes the changes,
    /// lets the areas react, publishes the state and the room list; last, a
    /// suspension held for the batch is answered.
    pub(super) fn after_batch(&mut self) {
        e2e::after_batch(self);
        kept::after_batch(self);
        rooms::quick::pass(self);
        rooms::sends::pass(self);
        cache::pass(self);
        let changes = self.ws.take_changes();
        rooms::after_changes(self, &changes);
        super::profile::after_changes(self, &changes);
        super::push::after_changes(self, &changes);
        self.publish_state();
        view::publish(self);
        search::after_batch(self, &changes);
        calls::after_batch(self);
        while self.timers.try_join_next().is_some() {}
        rooms::flush(self);
        lifecycle::answer_suspends(self);
    }

    pub(super) fn is_signed_in(&self) -> bool {
        self.credentials.is_some()
    }

    fn me(&self) -> Option<Me> {
        if !self.is_signed_in() {
            return None;
        }
        let me = self.ws.me()?;
        let now = chrono::Utc::now().timestamp_millis();
        Some(Me {
            user_id: me.id.clone(),
            username: me.username.clone(),
            name: me.name.as_deref().map(|n| label(n, MAX_LABEL)),
            status: self.ws.my_status().into(),
            // A user name too long for an address is not used in one.
            avatar_url: me
                .username
                .as_deref()
                .filter(|u| u.len() <= MAX_ID_LEN)
                .map(|u| self.url.avatar_user(u, Some(AVATAR_PX))),
            status_text: me
                .status_text
                .as_deref()
                .map(|t| line(t, MAX_LABEL))
                .filter(|t| !t.is_empty()),
            status_expires_at_ms: self
                .ws
                .my_status_expiry(now)
                .map(|at| at.timestamp_millis()),
            status_text_cut: rustket_core::own_status::text_cut(&self.ws),
        })
    }

    fn snapshot(&self) -> AccountSnapshot {
        let encryption = e2e::encryption(self);
        AccountSnapshot {
            revision: 0,
            server_id: self.sid.as_str().to_owned(),
            phase: lifecycle::phase(self),
            connection: session::connection(self),
            sync: session::sync_status(self),
            me: self.me(),
            login: login::screen(self),
            abilities: if self.is_signed_in() {
                Abilities::of(&self.ws)
            } else {
                Abilities::default()
            },
            saved_data: cache::saved_data(self),
            encryption,
            insecure: e2e::insecure(self, encryption),
            push: push::state(self),
            uploads_active: rooms::uploads_active(self),
            kept_revision: cache::unsent::kept_revision(self),
        }
    }

    /// Publishes the state when it differs from the last one published;
    /// the server version of `AccountInfo` and the uploads' summary go first.
    pub(super) fn publish_state(&mut self) {
        // Signed in, the session's version once the load brought it, the
        // login options' until then.
        let session = if self.is_signed_in() {
            self.ws
                .server_info()
                .and_then(rocketchat::models::ServerInfo::best_version)
        } else {
            None
        };
        let version = session.or(self.login.server_version.as_deref());
        self.shared.set_server_version(version);
        let snapshot = self.snapshot();
        if self.last_state.as_ref() != Some(&snapshot) {
            self.last_state = Some(snapshot.clone());
            self.shared.publish_state(snapshot);
        }
    }

    /// Replaces the workspace (sign-in, sign-out): open rooms end, results
    /// of the old one are dropped from now on.
    pub(super) fn reset_workspace(&mut self) {
        rooms::workspace_replaced(self);
        find::workspace_replaced(self);
        search::workspace_replaced(self);
        own::workspace_replaced(self);
        push::workspace_replaced(self);
        e2e::files::workspace_replaced(self);
        self.e2e.shown.forget_texts();
        calls::workspace_replaced(self);
        kept::workspace_replaced(self);
        self.epoch += 1;
        self.ws = Workspace::new();
        self.timers.abort_all();
        session::stop(self);
    }

    /// Runs `f` with the app's shared state; `None` once the `Rustket` is gone.
    pub(super) fn with_app<R>(&self, f: impl FnOnce(&Arc<AppShared>) -> R) -> Option<R> {
        self.app.upgrade().map(|app| f(&app))
    }

    /// Whether `http://` servers other than this device are allowed now
    /// (`crate::cleartext`); not once the `Rustket` is gone.
    pub(super) fn cleartext_allowed(&self) -> bool {
        self.with_app(|app| app.cleartext_allowed())
            .unwrap_or(false)
    }

    /// `CleartextNotAllowed` when the account's server may not be reached
    /// now: an `http://` server that is not this device, not allowed.
    pub(super) fn check_cleartext(&self) -> Result<(), FfiError> {
        crate::cleartext::check(self.cleartext_allowed(), &self.url)
    }
}

/// The actor ends (`Shutdown`, the removal of its server, or a panic, then
/// while unwinding): results still queued are drained, a successful login
/// among them is revoked and an open of the offline cache handed over as
/// stale ([`login::revoke_queued`]). An open cache closes with the actor
/// (its worker writes what is queued and stops). A pending browser login
/// ends with the actor's fields, silently: after a panic the supervisor
/// raises `BrowserLoginEnded` once `Failed` is published (or a restart that
/// came first raises it after the new actor's first state); on `Shutdown` the
/// app is closing and nothing is raised. A login obtained for it is revoked
/// all the same.
impl Drop for Actor {
    fn drop(&mut self) {
        e2e::on_drop(&mut self.e2e);
        // Its uploads end with its fields. No newer actor runs yet: this
        // one's command channel is still open.
        self.shared.edit_uploads(UploadsSummary::stop);
        // Its downloads end with `AccountStopped` and leave no part file.
        self.shared
            .downloads
            .stop(super::download::Stop::AccountStopped);
        if let Some(b) = self.login.browser.as_mut() {
            b.mute();
            self.shared.set_browser_dropped();
        }
        let (_, fresh) = mpsc::unbounded_channel();
        login::revoke_queued(
            std::mem::replace(&mut self.done_rx, fresh),
            self.offline.clone(),
            self.sid.clone(),
        );
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
pub(super) mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::Ordering;
    use std::sync::mpsc::{Receiver, Sender, channel};
    use std::time::Duration;

    use rustket_core::config::ServerEntry;
    use rustket_core::login::LoginMeta;

    use super::super::{Account, AccountObserver};
    use super::*;
    use crate::dto::account::AccountNotice;
    use crate::dto::room_list::RoomListSnapshot;
    use crate::{HostDirs, Rustket};
    use rustket_core::secrets::{SecretStore as _, secret_key};

    struct States(Mutex<Sender<AccountSnapshot>>);

    impl AccountObserver for States {
        fn on_state(&self, state: AccountSnapshot) -> Result<(), FfiError> {
            let _ = self.0.lock().unwrap().send(state);
            Ok(())
        }
        fn on_room_list(&self, _: RoomListSnapshot) -> Result<(), FfiError> {
            Ok(())
        }
        fn on_notice(&self, _: AccountNotice) -> Result<(), FfiError> {
            Ok(())
        }
    }

    fn dirs() -> HostDirs {
        let base = crate::test_dirs::base("actor");
        let dir = |n: &str| base.join(n).to_string_lossy().into_owned();
        HostDirs {
            config_dir: dir("config"),
            data_dir: dir("data"),
            cache_dir: dir("cache"),
        }
    }

    const WAIT: Duration = Duration::from_secs(10);

    pub(in crate::account) fn wait_until(what: &str, f: impl Fn() -> bool) {
        let deadline = std::time::Instant::now() + WAIT;
        while !f() {
            assert!(std::time::Instant::now() < deadline, "timed out: {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// A `Rustket` with its config loaded and a listener that accepts
    /// connections and never answers.
    pub(in crate::account) fn app() -> (Arc<Rustket>, Arc<AppShared>, std::net::TcpListener) {
        let rk = Rustket::with_memory_secrets(dirs()).unwrap();
        let app = rk.shared.clone();
        runtime::runtime()
            .unwrap()
            .block_on(app.config.load())
            .unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        (rk, app, listener)
    }

    /// Configures a server at `path` of `listener`.
    fn add_server(app: &AppShared, listener: &std::net::TcpListener, path: &str) -> ServerId {
        let url = format!(
            "http://127.0.0.1:{}{path}",
            listener.local_addr().unwrap().port()
        );
        app.config
            .edit(|c| c.add_server(ServerEntry::new(url, "Chat")))
            .unwrap()
    }

    fn signed_out() -> StartMode {
        StartMode::SignedOut {
            meta: LoginMeta::default(),
            version: None,
        }
    }

    /// A started `Rustket` with one server that accepts connections and
    /// never answers, and its signed-out account.
    fn account() -> (Arc<Rustket>, Arc<Account>, std::net::TcpListener) {
        let (rk, app, listener) = app();
        let sid = add_server(&app, &listener, "");
        let account = app.spawn_account(sid, signed_out()).unwrap();
        (rk, account, listener)
    }

    fn wait_phase(rx: &Receiver<AccountSnapshot>, pred: impl Fn(&AccountPhase) -> bool) {
        loop {
            let s = rx
                .recv_timeout(Duration::from_secs(10))
                .expect("no matching state");
            if pred(&s.phase) {
                return;
            }
        }
    }

    #[test]
    fn actor_panic_marks_account_failed() {
        // The server never answers: the restarted account asks it for its
        // login options and waits.
        let (_rk, account, _listener) = account();
        let (tx, rx) = channel();
        account.set_observer(Some(Arc::new(States(Mutex::new(tx)))));
        wait_phase(&rx, |p| matches!(p, AccountPhase::SignedOut { .. }));
        account.set_room_filter("dev".into());
        wait_until("the filtered list", || account.room_list().filter == "dev");
        let revision = account.room_list().revision;

        account.send(Cmd::Panic).unwrap();
        wait_phase(&rx, |p| matches!(p, AccountPhase::Failed { .. }));
        let state = account.state();
        assert!(
            matches!(&state.phase, AccountPhase::Failed { error }
                if error.kind == crate::ErrorKind::AccountStopped),
            "{state:?}"
        );
        assert_eq!(
            account.send(Cmd::View(ViewCmd::PrefsChanged)).err(),
            Some(FfiError::AccountStopped)
        );
        let a = account.clone();
        let login = std::thread::spawn(move || {
            runtime::runtime()
                .unwrap()
                .block_on(a.login_password("ann".into(), "pw".into()))
        })
        .join()
        .unwrap();
        assert_eq!(login, Err(FfiError::AccountStopped));

        // `reconnect` restarts it, signed out. The restarted account asks for
        // its login options; nothing below depends on the answer (a proxy
        // from the environment may carry the request elsewhere).
        account.reconnect();
        wait_phase(&rx, |p| matches!(p, AccountPhase::SignedOut { .. }));
        assert!(account.send(Cmd::View(ViewCmd::PrefsChanged)).is_ok());
        // The room list of the new actor goes on from the old revision, with
        // the old filter.
        wait_until("a newer list", || account.room_list().revision > revision);
        assert_eq!(account.room_list().filter, "dev");
    }

    /// A stopped account with a stored token restarts signed in: the restart
    /// restores the session instead of showing the login.
    #[test]
    fn restarted_account_restores_its_session() {
        let (_rk, app, listener) = app();
        runtime::runtime()
            .unwrap()
            .block_on(app.secrets.status())
            .unwrap();
        let sid = add_server(&app, &listener, "");
        app.config
            .edit(|c| c.server_mut(&sid).unwrap().user_id = Some("u1".into()))
            .unwrap();
        app.secrets
            .store()
            .unwrap()
            .set(&secret_key(&sid, "u1"), "token-1")
            .unwrap();
        let account = app.spawn_account(sid, signed_out()).unwrap();
        let (tx, rx) = channel();
        account.set_observer(Some(Arc::new(States(Mutex::new(tx)))));
        wait_phase(&rx, |p| matches!(p, AccountPhase::SignedOut { .. }));
        account.send(Cmd::Panic).unwrap();
        wait_phase(&rx, |p| matches!(p, AccountPhase::Failed { .. }));
        account.reconnect();
        wait_phase(&rx, |p| *p == AccountPhase::SignedIn);
        assert!(account.info().signed_in);
    }

    /// The platform store failed its probe, so tokens are kept in memory; the
    /// user signed in by hand meanwhile (this process stored the token there).
    /// A restart of the stopped account signs in from that token.
    #[test]
    fn restarted_account_restores_from_a_forced_memory_store() {
        let store = Arc::new(crate::secrets::tests::TestStore::default());
        store.unavailable.store(true, Ordering::SeqCst);
        let rk = Rustket::with_host_secrets(dirs(), store).unwrap();
        let app = rk.shared.clone();
        let rt = runtime::runtime().unwrap();
        rt.block_on(app.config.load()).unwrap();
        rt.block_on(app.secrets.status()).unwrap();
        let opened = app.secrets.store().unwrap();
        assert_eq!(
            opened.backend(),
            rustket_core::secrets::SecretBackend::MemoryForced
        );
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let sid = add_server(&app, &listener, "");
        app.config
            .edit(|c| c.server_mut(&sid).unwrap().user_id = Some("u1".into()))
            .unwrap();
        opened.set(&secret_key(&sid, "u1"), "token-1").unwrap();
        let account = app.spawn_account(sid, signed_out()).unwrap();
        let (tx, rx) = channel();
        account.set_observer(Some(Arc::new(States(Mutex::new(tx)))));
        wait_phase(&rx, |p| matches!(p, AccountPhase::SignedOut { .. }));
        account.send(Cmd::Panic).unwrap();
        wait_phase(&rx, |p| matches!(p, AccountPhase::Failed { .. }));
        account.reconnect();
        wait_phase(&rx, |p| *p == AccountPhase::SignedIn);
        assert!(account.info().signed_in);
        drop(rk);
    }

    /// The host restarts the account while the panicked actor unwinds, before
    /// its supervisor ran: the restart takes effect at once, the supervisor
    /// does not mark the new actor failed, and a second call starts nothing.
    #[test]
    fn restart_while_unwinding_is_kept() {
        let (_rk, account, _listener) = account();
        let (entered_tx, entered) = channel();
        let (release, release_rx) = channel();
        let (done_tx, done) = channel();
        *account.shared.supervisor_gate.lock().unwrap() = Some(super::super::SupervisorGate {
            entered: entered_tx,
            release: release_rx,
            done: done_tx,
        });
        account.send(Cmd::Panic).unwrap();
        // The actor is gone; its supervisor has not marked the account yet.
        entered.recv_timeout(WAIT).unwrap();
        assert!(!account.shared.is_stopped());
        account.reconnect();
        assert_eq!(account.shared.link().generation, 2);
        account.reconnect();
        assert_eq!(account.shared.link().generation, 2, "restarted twice");
        release.send(()).unwrap();
        done.recv_timeout(WAIT).unwrap();
        assert!(!account.shared.is_stopped());
        let state = account.state();
        assert!(
            matches!(state.phase, AccountPhase::SignedOut { .. }),
            "{state:?}"
        );
        assert!(account.send(Cmd::View(ViewCmd::PrefsChanged)).is_ok());
    }

    /// Two threads asking for the account of one server at once get the same
    /// account, and only one actor starts.
    #[test]
    fn concurrent_spawns_start_one_actor() {
        let (_rk, app, listener) = app();
        const SERVERS: u64 = 16;
        for i in 0..SERVERS {
            let sid = add_server(&app, &listener, &format!("/s{i}"));
            let barrier = Arc::new(std::sync::Barrier::new(2));
            let spawn = || {
                let (app, sid, barrier) = (app.clone(), sid.clone(), barrier.clone());
                std::thread::spawn(move || {
                    barrier.wait();
                    app.spawn_account(sid, signed_out()).unwrap()
                })
            };
            let (a, b) = (spawn(), spawn());
            let (a, b) = (a.join().unwrap(), b.join().unwrap());
            assert!(Arc::ptr_eq(&a, &b), "two accounts for one server");
            assert!(a.shared.link().is_live());
        }
        assert_eq!(app.actors_started.load(Ordering::SeqCst), SERVERS);
        assert_eq!(app.account_handles().len() as u64, SERVERS);
    }

    /// Once the `Rustket` is dropped, its accounts' actors end and no new
    /// account starts, even while something else holds the shared state.
    #[test]
    fn spawn_after_close_is_refused() {
        let (rk, app, listener) = app();
        let first = add_server(&app, &listener, "/a");
        let second = add_server(&app, &listener, "/b");
        let account = app.spawn_account(first.clone(), signed_out()).unwrap();
        drop(rk);
        assert!(app.is_closed());
        wait_until("the actor ends", || !account.shared.link().is_live());
        assert_eq!(
            app.spawn_account(second, signed_out()).err(),
            Some(FfiError::AccountStopped)
        );
        assert_eq!(
            app.spawn_account(first, signed_out()).err(),
            Some(FfiError::AccountStopped)
        );
        assert_eq!(app.actors_started.load(Ordering::SeqCst), 1);
    }

    /// A stopped account does not restart once the `Rustket` is dropped.
    #[test]
    fn reconnect_after_close_starts_nothing() {
        let (rk, app, listener) = app();
        let sid = add_server(&app, &listener, "");
        let account = app.spawn_account(sid, signed_out()).unwrap();
        account.send(Cmd::Panic).unwrap();
        wait_until("the account is stopped", || account.shared.is_stopped());
        drop(rk);
        account.reconnect();
        let link = account.shared.link();
        assert!(!link.is_live());
        assert_eq!(link.generation, 1);
        drop(link);
        assert_eq!(app.actors_started.load(Ordering::SeqCst), 1);
        assert!(matches!(account.state().phase, AccountPhase::Failed { .. }));
    }

    /// The next result spawned work of `actor` posts (at most [`WAIT`]).
    pub(in crate::account) fn next_done(actor: &mut Actor) -> Done {
        runtime::runtime()
            .unwrap()
            .block_on(async { tokio::time::timeout(WAIT, actor.done_rx.recv()).await })
            .expect("no result posted")
            .unwrap()
    }

    /// The next result spawned work of `actor` posts, on the runtime (and its
    /// clock) that polls this.
    pub(in crate::account) async fn next_posted(actor: &mut Actor) -> Done {
        actor.done_rx.recv().await.unwrap()
    }

    /// What the actor's loop takes of the events its session queued: the waiting
    /// step's and the ready step's.
    pub(in crate::account) fn takes_from_the_session(
        actor: &mut Actor,
        window: Duration,
    ) -> [bool; 2] {
        use rustket_core::session::runner::RunnerEvent;
        let rt = runtime::runtime().unwrap();
        let (tx, rx) = mpsc::channel(2);
        actor.session.runner.as_mut().unwrap().1 = rx;
        for _ in 0..2 {
            assert!(tx.try_send(RunnerEvent::Ended).is_ok());
        }
        let waited = rt.block_on(async { tokio::time::timeout(window, actor.next()).await });
        [
            matches!(waited, Ok(Input::Runner(_))),
            matches!(actor.try_next(), Some(Input::Runner(_))),
        ]
    }

    /// The next result spawned work of `actor` posts within `window`, if any
    /// (a window in which nothing must be posted).
    pub(in crate::account) fn done_within(actor: &mut Actor, window: Duration) -> Option<Done> {
        runtime::runtime()
            .unwrap()
            .block_on(async { tokio::time::timeout(window, actor.done_rx.recv()).await })
            .ok()
            .flatten()
    }

    /// An actor of `sid` at `url` that is not running, and its command sender.
    pub(in crate::account) fn bare_actor(
        app: &Arc<AppShared>,
        sid: ServerId,
        url: &str,
    ) -> (Actor, mpsc::UnboundedSender<Cmd>) {
        let shared = AccountShared::new(sid.clone(), app.notifier.handle());
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let (done_tx, done_rx) = mpsc::unbounded_channel();
        let actor = Actor {
            shared: shared.clone(),
            app: Arc::downgrade(app),
            sid,
            url: ServerUrl::parse(url).unwrap(),
            site_name: String::new(),
            cmd_rx,
            done_tx,
            done_rx,
            ws: Workspace::new(),
            phase: AccountPhase::SignedOut { reason: None },
            credentials: None,
            rest: None,
            epoch: 0,
            timers: JoinSet::new(),
            session: SessionState::default(),
            login: LoginState::default(),
            restore: RestoreState::default(),
            rooms: RoomsState::default(),
            find: FindState::default(),
            search: SearchState::default(),
            own: OwnState::default(),
            push: PushAcct::new(app.push.token()),
            life: LifeState::default(),
            view: ViewState::new(shared.filter()),
            cache: CacheState::default(),
            e2e: E2eState::new(),
            calls: CallsState::default(),
            kept: KeptState::default(),
            offline: app.offline.clone(),
            last_state: None,
        };
        (actor, cmd_tx)
    }

    /// The actor panics while a successful login waits in its queue: the
    /// unwinding drops the actor, and its destructor revokes that login.
    #[test]
    fn login_queued_when_the_actor_panics_is_revoked() {
        use std::io::{Read as _, Write as _};

        let (_rk, app, listener) = app();
        let sid = add_server(&app, &listener, "");
        let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let (actor, cmd_tx) = bare_actor(&app, sid, &url);
        let client = RestClient::new(
            ServerUrl::parse(&url).unwrap(),
            &rustket_core::session::tls_for(&[]).unwrap(),
        )
        .unwrap();
        let login = rocketchat::rest::LoginResult {
            user_id: "u1".into(),
            auth_token: "token-1".into(),
            me: None,
        };
        client.set_credentials(Some(login.credentials()));
        // Both are queued before the actor runs; commands go first, so the
        // actor panics with the login result still queued.
        assert!(
            actor
                .done_tx
                .send(Done::Login(LoginDone::Result {
                    epoch: 0,
                    client,
                    result: Box::new(Ok(login)),
                }))
                .is_ok()
        );
        assert!(cmd_tx.send(Cmd::Panic).is_ok());
        let rt = runtime::runtime().unwrap();
        let task = rt.spawn(actor.run(signed_out()));
        let joined = rt.block_on(async { tokio::time::timeout(WAIT, task).await });
        assert!(joined.unwrap().unwrap_err().is_panic());

        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut head = Vec::new();
            let mut buf = [0u8; 1024];
            while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = stream.read(&mut buf).unwrap();
                if n == 0 {
                    break;
                }
                head.extend_from_slice(&buf[..n]);
            }
            let body = r#"{"success":true}"#;
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = tx.send(String::from_utf8_lossy(&head).into_owned());
        });
        let head = rx.recv_timeout(WAIT).expect("the login was not revoked");
        assert!(head.starts_with("POST /api/v1/logout "), "{head}");
    }

    /// A sign-out the actor takes after the `Rustket` is gone (queued before
    /// the drop) changes nothing and answers `AccountStopped`: the saved
    /// user stays, nothing is marked for deletion.
    #[test]
    fn logout_after_the_rustket_is_gone_changes_nothing() {
        let dirs = dirs();
        let rk = Rustket::with_memory_secrets(dirs.clone()).unwrap();
        let app = rk.shared.clone();
        let rt = runtime::runtime().unwrap();
        rt.block_on(app.config.load()).unwrap();
        let sid = app
            .config
            .edit(|c| {
                let sid = c.add_server(ServerEntry::new("http://127.0.0.1:1", "Chat"));
                c.server_mut(&sid).unwrap().user_id = Some("u1".into());
                sid
            })
            .unwrap();
        let (mut actor, cmd_tx) = bare_actor(&app, sid.clone(), "http://127.0.0.1:1");
        actor.phase = AccountPhase::WaitingForSecrets;
        let shared = actor.shared.clone();
        let (reply, answer) = oneshot::channel();
        let logout = SignOutCmd::Logout {
            everywhere: false,
            reply,
        };
        assert!(cmd_tx.send(Cmd::SignOut(logout)).is_ok());
        assert!(cmd_tx.send(Cmd::Life(LifeCmd::Shutdown)).is_ok());
        let weak = Arc::downgrade(&app);
        drop((rk, app));
        assert!(weak.upgrade().is_none(), "the app is still held");

        let task = rt.spawn(actor.run(signed_out()));
        rt.block_on(async { tokio::time::timeout(WAIT, task).await })
            .unwrap()
            .unwrap();
        assert_eq!(
            answer.blocking_recv().unwrap(),
            Err(FfiError::AccountStopped)
        );
        assert_eq!(shared.signouts.load(Ordering::SeqCst), 0);
        let state = shared.state.get().unwrap();
        assert_eq!(state.phase, AccountPhase::WaitingForSecrets);
        let saved = rustket_core::AppConfig::load(std::path::Path::new(&dirs.config_dir)).unwrap();
        assert_eq!(saved.server(&sid).unwrap().user_id.as_deref(), Some("u1"));
        assert!(saved.pending_secret_deletions.is_empty());
    }

    /// A log sink that reads the config, like a host sink that calls back
    /// into the facade.
    struct ConfigReadingSink {
        app: Weak<AppShared>,
        calls: std::sync::atomic::AtomicUsize,
    }

    impl crate::logging::LogSink for ConfigReadingSink {
        fn log(&self, _: crate::logging::LogLevel, _: String, _: String) -> Result<(), FfiError> {
            if let Some(app) = self.app.upgrade() {
                app.config.read(|_| ())?;
            }
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    /// An invalid stored pin is logged once, and a sink that calls back into
    /// the facade (reads the config) gets it: the sink runs on its own thread,
    /// so it cannot meet a lock the logging code holds.
    #[test]
    fn invalid_pin_is_logged_to_a_sink_that_reads_the_config() {
        use rustket_core::config::PinnedCertificate;
        use tracing_subscriber::layer::SubscriberExt as _;

        let (_rk, app, listener) = app();
        let sid = add_server(&app, &listener, "");
        app.config
            .edit(|c| {
                let entry = c.servers.iter_mut().find(|e| e.id == sid).unwrap();
                entry.pinned_certificates = vec![
                    PinnedCertificate {
                        host: "bad".into(),
                        sha256: "zz".into(),
                    },
                    PinnedCertificate {
                        host: "good".into(),
                        sha256: "01".repeat(32),
                    },
                ];
            })
            .unwrap();
        let sink = Arc::new(ConfigReadingSink {
            app: Arc::downgrade(&app),
            calls: std::sync::atomic::AtomicUsize::new(0),
        });
        let (actor, _cmd_tx) = bare_actor(&app, sid, "http://127.0.0.1:1");
        let layer_sink: Arc<dyn crate::logging::LogSink> = sink.clone();
        let (tx, rx) = channel();
        // On its own thread: a deadlock fails the test instead of hanging it.
        std::thread::spawn(move || {
            let (layer, log_thread) =
                crate::logging::SinkLayer::start(layer_sink, crate::logging::LogLevel::Warn)
                    .unwrap();
            let subscriber = tracing_subscriber::registry().with(layer);
            let pins = tracing::subscriber::with_default(subscriber, || session::pins(&actor));
            // Ends once the subscriber is gone and the line is delivered.
            let _ = log_thread.join();
            let _ = tx.send(pins.into_iter().map(|(h, _)| h).collect::<Vec<_>>());
        });
        let hosts = rx.recv_timeout(WAIT).expect("pins() did not return");
        assert_eq!(hosts, vec!["good".to_owned()]);
        assert_eq!(sink.calls.load(Ordering::SeqCst), 1);
    }
}
