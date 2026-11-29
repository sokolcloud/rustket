//! The actor of one account: a tokio task that owns the workspace, the session
//! runner, the sync driver and the login state, and handles one input at a
//! time (design 2.3).
//!
//! Inputs are commands from the handle ([`Cmd`]), results of work the actor
//! spawned ([`Done`]), events of the session runner and the typing tick. After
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
use super::lifecycle::{self, LifeCmd, LifeState};
use super::login::{self, LoginCmd, LoginDone, LoginState};
use super::restore::{self, RestoreCmd, RestoreDone, StartMode};
use super::rooms::{self, RoomCmd, RoomDone, RoomsState};
use super::session::{self, SessionDone, SessionState};
use super::signout::{self, SignOutCmd, SignOutDone};
use super::view::{self, ViewCmd, ViewState};
use crate::dto::account::{AccountPhase, AccountSnapshot, Me};
use crate::dto::room_list::AVATAR_PX;
use crate::{AppShared, FfiError, runtime};

/// Inputs drained without awaiting before the changes are published.
const MAX_BATCH: usize = 64;

/// The reply channel of a command.
pub(crate) type Reply<T> = oneshot::Sender<Result<T, FfiError>>;

/// A command from the account's handle, by area.
pub(crate) enum Cmd {
    Login(LoginCmd),
    // Sent by the `Room` handle (slice S4).
    #[allow(dead_code)]
    Room(RoomCmd),
    Life(LifeCmd),
    View(ViewCmd),
    // Sent by restoring (slice S2) and signing out (slice S6).
    #[allow(dead_code)]
    Restore(RestoreCmd),
    #[allow(dead_code)]
    SignOut(SignOutCmd),
    /// Makes the actor panic (the supervisor test).
    #[cfg(test)]
    Panic,
}

/// The result of work the actor spawned, by area.
pub(crate) enum Done {
    Login(LoginDone),
    Session(SessionDone),
    // Posted by room work (slice S4).
    #[allow(dead_code)]
    Room(RoomDone),
    // Posted by restoring (slice S2) and signing out (slice S6).
    #[allow(dead_code)]
    Restore(RestoreDone),
    #[allow(dead_code)]
    SignOut(SignOutDone),
}

enum Input {
    Cmd(Cmd),
    Done(Done),
    /// `None`: the runner's channel ended.
    Runner(Option<rustket_core::session::runner::RunnerEvent>),
    TypingTick,
    /// The command channel closed. Not expected: the account's shared state
    /// holds the sender for as long as the actor runs, and replaces it only
    /// after the actor is gone. Actors end on `Shutdown` (or a panic).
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
    // Filled by slices S4 (rooms) and S5 (lifecycle).
    #[allow(dead_code)]
    pub(super) rooms: RoomsState,
    #[allow(dead_code)]
    pub(super) life: LifeState,
    pub(super) view: ViewState,
    /// The last state published, without its revision.
    last_state: Option<AccountSnapshot>,
}

/// Starts actor number `generation` of `shared.server_id` and its supervisor;
/// returns the command sender. The first state is published before this
/// returns.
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
        rooms: RoomsState::default(),
        life: LifeState::default(),
        view: ViewState::new(shared.filter()),
        last_state: None,
    };
    restore::prepare(&mut actor, &mode);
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
            shared.mark_stopped(generation);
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
        tokio::select! {
            biased;
            cmd = self.cmd_rx.recv() => cmd.map_or(Input::Closed, Input::Cmd),
            Some(done) = self.done_rx.recv() => Input::Done(done),
            ev = recv_runner(&mut self.session.runner) => Input::Runner(ev),
            () = sleep_until(typing) => Input::TypingTick,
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
        if let Some((_, rx)) = self.session.runner.as_mut() {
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
            Input::Cmd(Cmd::Room(c)) => rooms::handle(self, c),
            Input::Cmd(Cmd::Life(c)) => return lifecycle::handle(self, c),
            Input::Cmd(Cmd::View(c)) => view::handle(self, c),
            Input::Cmd(Cmd::Restore(c)) => restore::handle(self, c),
            Input::Cmd(Cmd::SignOut(c)) => signout::handle(self, c),
            #[cfg(test)]
            Input::Cmd(Cmd::Panic) => panic!("test panic in the account actor"),
            Input::Done(Done::Login(d)) => login::done(self, d),
            Input::Done(Done::Session(d)) => session::done(self, d),
            Input::Done(Done::Room(d)) => rooms::done(self, d),
            Input::Done(Done::Restore(d)) => restore::done(self, d),
            Input::Done(Done::SignOut(d)) => signout::done(self, d),
            Input::Runner(Some(ev)) => session::on_runner(self, ev),
            Input::Runner(None) => session::runner_closed(self),
            Input::TypingTick => self.ws.expire_typing(Instant::now()),
            Input::Closed => return ControlFlow::Break(()),
        }
        ControlFlow::Continue(())
    }

    /// The desktop's `after_update`: takes the changes, lets the areas react,
    /// publishes the state and the room list.
    fn after_batch(&mut self) {
        let changes = self.ws.take_changes();
        rooms::after_changes(self, &changes);
        self.publish_state();
        view::publish(self);
        while self.timers.try_join_next().is_some() {}
    }

    pub(super) fn is_signed_in(&self) -> bool {
        self.credentials.is_some()
    }

    fn me(&self) -> Option<Me> {
        if !self.is_signed_in() {
            return None;
        }
        let me = self.ws.me()?;
        Some(Me {
            user_id: me.id.clone(),
            username: me.username.clone(),
            name: me.name.clone(),
            status: self.ws.my_status().into(),
            avatar_url: me
                .username
                .as_deref()
                .map(|u| self.url.avatar_user(u, Some(AVATAR_PX))),
        })
    }

    fn snapshot(&self) -> AccountSnapshot {
        AccountSnapshot {
            revision: 0,
            server_id: self.sid.as_str().to_owned(),
            phase: self.phase.clone(),
            connection: session::connection(self),
            sync: session::sync_status(self),
            me: self.me(),
            login: login::screen(self),
        }
    }

    /// Publishes the state when it differs from the last one published.
    pub(super) fn publish_state(&mut self) {
        let snapshot = self.snapshot();
        if self.last_state.as_ref() != Some(&snapshot) {
            self.last_state = Some(snapshot.clone());
            self.shared.publish_state(snapshot);
        }
    }

    /// Replaces the workspace (sign-in, sign-out): results of the old one are
    /// dropped from now on.
    pub(super) fn reset_workspace(&mut self) {
        self.epoch += 1;
        self.ws = Workspace::new();
        self.timers.abort_all();
        session::stop(self);
    }

    /// Runs `f` with the app's shared state; `None` once the `Rustket` is gone.
    pub(super) fn with_app<R>(&self, f: impl FnOnce(&Arc<AppShared>) -> R) -> Option<R> {
        self.app.upgrade().map(|app| f(&app))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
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
        let base = std::env::temp_dir().join(format!(
            "rustket-ffi-actor-{}-{}",
            std::process::id(),
            rocketchat::ids::random_id()
        ));
        let dir = |n: &str| base.join(n).to_string_lossy().into_owned();
        HostDirs {
            config_dir: dir("config"),
            data_dir: dir("data"),
            cache_dir: dir("cache"),
        }
    }

    const WAIT: Duration = Duration::from_secs(10);

    fn wait_until(what: &str, f: impl Fn() -> bool) {
        let deadline = std::time::Instant::now() + WAIT;
        while !f() {
            assert!(std::time::Instant::now() < deadline, "timed out: {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// A `Rustket` with its config loaded and a listener that accepts
    /// connections and never answers.
    fn app() -> (Arc<Rustket>, Arc<AppShared>, std::net::TcpListener) {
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
            meta: Some(LoginMeta::default()),
        }
    }

    /// A started `Rustket` with one server that accepts connections and
    /// never answers, and its signed-out account.
    fn account() -> (Arc<Rustket>, Arc<Account>, std::net::TcpListener) {
        let (rk, app, listener) = app();
        let sid = add_server(&app, &listener, "");
        let account = Account::spawn(&app, sid, signed_out()).unwrap();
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

    /// An invalid stored pin is logged without the config lock held.
    #[test]
    fn invalid_pin_is_logged_without_the_config_lock() {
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
        let shared = AccountShared::new(sid.clone(), app.notifier.handle());
        let (_cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let (done_tx, done_rx) = mpsc::unbounded_channel();
        let actor = Actor {
            shared: shared.clone(),
            app: Arc::downgrade(&app),
            sid,
            url: ServerUrl::parse("http://127.0.0.1:1").unwrap(),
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
            rooms: RoomsState::default(),
            life: LifeState::default(),
            view: ViewState::new(shared.filter()),
            last_state: None,
        };
        let layer_sink: Arc<dyn crate::logging::LogSink> = sink.clone();
        let (tx, rx) = channel();
        // On its own thread: holding the lock would deadlock (or panic) it.
        std::thread::spawn(move || {
            let subscriber = tracing_subscriber::registry().with(crate::logging::SinkLayer::new(
                layer_sink,
                crate::logging::LogLevel::Warn,
            ));
            let pins = tracing::subscriber::with_default(subscriber, || session::pins(&actor));
            let _ = tx.send(pins.into_iter().map(|(h, _)| h).collect::<Vec<_>>());
        });
        let hosts = rx.recv_timeout(WAIT).expect("pins() did not return");
        assert_eq!(hosts, vec!["good".to_owned()]);
        assert_eq!(sink.calls.load(Ordering::SeqCst), 1);
    }
}
