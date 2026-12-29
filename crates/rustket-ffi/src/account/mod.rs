//! The handle of one configured server ([`Account`]) and the actor behind it.
//!
//! Every account runs one actor task (`actor.rs`) that owns its workspace,
//! session and sync state. Exported calls send a command and, when they have
//! a result, await its reply: the work lives in the actor, so a caller that
//! stops waiting (Kotlin cancellation) never stops it halfway. The handle reads
//! the latest snapshots from shared slots (`notify::Slot`), which also deliver
//! them to the [`AccountObserver`] on the callback thread.
//!
//! # Areas
//!
//! The commands (`Cmd`) and results of spawned work (`Done`) are split by area,
//! one file each, so that each area's behaviour lives in its own file:
//! `login` (password login, two-factor rounds, cancelling, the login
//! options), `restore` (how an account starts: restored from its stored token
//! or signed out), `browser` (browser logins),
//! `rooms` (open rooms), `find` (finding people and rooms), `search`
//! (searching the messages of every room), `own` (the own status and the
//! queue of the own writes), `profile` (the own profile and avatar),
//! `credentials` (the own e-mail address and password), `e2e` (the
//! end-to-end encryption keys), `push` (the registration of the device's
//! push token), `lifecycle`
//! (reconnect, shutdown, suspend and resume), `signout` (signing out,
//! a session the server ended, purging the secrets of signed-out accounts,
//! removing a server), `session` (the session runner and sync), `view`
//! (the room list and its filter), `cache` (the offline cache: its open,
//! writes and deletion), `kept` (which rooms were encrypted, over restarts) and `calls` (video calls).

pub(crate) mod actions;
pub(crate) mod actor;
pub(crate) mod browser;
pub(crate) mod cache;
pub(crate) mod calls;
pub(crate) mod credentials;
pub(crate) mod deletion;
pub(crate) mod download;
pub(crate) mod e2e;
pub(crate) mod find;
pub(crate) mod kept;
pub(crate) mod lifecycle;
pub(crate) mod login;
pub(crate) mod own;
pub(crate) mod profile;
pub(crate) mod push;
mod reading;
pub(crate) mod restore;
pub(crate) mod rooms;
pub(crate) mod search;
mod session;
pub(crate) mod signout;
mod view;

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use rustket_core::ServerId;
use tokio::sync::{mpsc, oneshot};

use crate::dto::account::{
    Abilities, AccountInfo, AccountNotice, AccountPhase, AccountSnapshot, Connection, LoginOutcome,
    SyncStatus,
};
use crate::dto::room_list::RoomListSnapshot;
use crate::dto::upload::UploadsSummary;
use crate::notify::{NotifyHandle, ObserverCell, Slot};
use crate::{AppShared, FfiError, runtime};

pub(crate) use actor::{Cmd, Reply};
use restore::StartMode;

/// Receives the state of one account. Implemented by the host app; called on
/// the Rust thread `rustket-cb`, one call at a time, never on the UI thread.
/// An error a method returns is logged and otherwise ignored.
#[uniffi::export(foreign)]
pub trait AccountObserver: Send + Sync {
    /// The latest state. Coalesced: a slow observer gets only the newest.
    fn on_state(&self, state: AccountSnapshot) -> Result<(), FfiError>;
    /// The latest room list. Coalesced like `on_state`; computed only while
    /// an observer is set.
    fn on_room_list(&self, list: RoomListSnapshot) -> Result<(), FfiError>;
    /// A one-off event, in the order raised and never coalesced. A notice
    /// goes to the observer that is set when it is delivered on the callback
    /// thread: one still queued when the observer is removed is lost, and
    /// one queued before the observer is replaced reaches the new one.
    /// `set_observer` sends the current state and room list again, never a
    /// past notice.
    fn on_notice(&self, notice: AccountNotice) -> Result<(), FfiError>;
}

pub(crate) type StateSlot = Slot<AccountSnapshot, dyn AccountObserver>;
pub(crate) type ListSlot = Slot<RoomListSnapshot, dyn AccountObserver>;

/// The running actor of an account.
#[derive(Default)]
pub(crate) struct ActorLink {
    /// Its command sender; `None` before the first actor started.
    tx: Option<mpsc::UnboundedSender<Cmd>>,
    /// Grows with every actor started for this account.
    generation: u64,
    /// The server was removed (`Rustket.remove_server`): no actor starts
    /// again.
    removed: bool,
}

impl ActorLink {
    /// The actor runs: its receiver is alive. A panicked actor's receiver is
    /// gone while it is still unwinding, before its supervisor runs.
    fn is_live(&self) -> bool {
        self.tx.as_ref().is_some_and(|tx| !tx.is_closed())
    }
}

/// What the supervisor test waits on: `entered` before it marks the account
/// stopped, `release` to go on, `done` afterwards.
#[cfg(test)]
pub(crate) struct SupervisorGate {
    pub(crate) entered: std::sync::mpsc::Sender<()>,
    pub(crate) release: std::sync::mpsc::Receiver<()>,
    pub(crate) done: std::sync::mpsc::Sender<()>,
}

/// What an account's handle, its actor and its supervisor share. It outlives
/// actors: a stopped account restarts with the same slots and observer.
pub(crate) struct AccountShared {
    pub(crate) server_id: ServerId,
    pub(crate) observer: Arc<ObserverCell<dyn AccountObserver>>,
    pub(crate) state: Arc<StateSlot>,
    pub(crate) room_list: Arc<ListSlot>,
    notify: NotifyHandle,
    /// The revision of the last state snapshot.
    state_rev: AtomicU64,
    /// The revision of the last room list.
    list_rev: AtomicU64,
    /// The room-list filter, kept across actor restarts.
    filter: Mutex<String>,
    /// The server's version as the account last knew it (`AccountInfo`),
    /// set by the actor before the state of the same batch is published. A
    /// leaf lock.
    server_version: Mutex<Option<String>>,
    /// What `Account.check_profile` reads (`profile`), set by the actor after
    /// a batch that changed the own record or the settings. A leaf lock.
    profile: Mutex<Option<Arc<profile::ProfileBase>>>,
    /// The password policy of this sign-in, once `Account.password_policy`
    /// read it (`credentials`); what `Account.check_password` reads. Set
    /// and cleared by the actor. A leaf lock.
    password_policy: Mutex<Option<Arc<rustket_core::profile::PasswordPolicy>>>,
    /// What `Account.uploads_summary` reads (`rooms::uploads`). Outlives the
    /// actor: `failures` only grows in a process. A leaf lock, held to copy.
    uploads: Mutex<UploadsSummary>,
    /// What `Account.kept_messages` names and its count
    /// (`cache::unsent::kept_revision`). Outlives the actor. A leaf lock.
    named: Mutex<cache::unsent::Named>,
    signed_in: AtomicBool,
    /// Grows with every sign-out (by the host or the server). A token write
    /// started before a sign-out is skipped (`login::store_token`).
    pub(crate) signouts: Arc<AtomicU64>,
    /// The token writes under way, also those of an actor that ended;
    /// `suspend` waits for them (`lifecycle`).
    pub(crate) token_writes: login::TokenWrites,
    /// Rooms that waited for a pass that decrypts shown messages and were
    /// visited by one (`e2e`), for the facade's tests of the work.
    pub(crate) e2e_room_revisits: AtomicU64,
    /// The actor ended after a panic: commands fail with `AccountStopped`.
    stopped: AtomicBool,
    /// The account's downloads (`download`): their limit, the gate a
    /// removal of their directory takes, and what stops them.
    pub(crate) downloads: download::Downloads,
    /// The file keys of this account's decrypted messages and files lists,
    /// by the token of their marked addresses (`e2e::files`). A leaf lock,
    /// held only inside its own methods.
    pub(crate) e2e_files: rustket_core::e2e::files::FileRegistry,
    /// The last actor ended with a browser login pending (its destructor
    /// ended it silently); the supervisor raises `BrowserLoginEnded` for it
    /// after a panic, or a restart that came before the supervisor does.
    browser_dropped: AtomicBool,
    /// Held while an actor starts and while a supervisor marks the account
    /// stopped, so that a restart and the old actor's supervisor never
    /// interleave. Lock order: the app's `accounts`, then `actor`, then the
    /// config and the slots.
    actor: Mutex<ActorLink>,
    #[cfg(test)]
    pub(crate) supervisor_gate: Mutex<Option<SupervisorGate>>,
    /// The next `send_life` panics with the link locked.
    #[cfg(test)]
    life_fault: AtomicBool,
}

impl AccountShared {
    pub(crate) fn new(server_id: ServerId, notify: NotifyHandle) -> Arc<Self> {
        let observer = ObserverCell::<dyn AccountObserver>::new();
        Arc::new(Self {
            server_id,
            state: Slot::new(notify.clone(), observer.clone(), "on_state", |o, s| {
                o.on_state(s)
            }),
            room_list: Slot::new(notify.clone(), observer.clone(), "on_room_list", |o, l| {
                o.on_room_list(l)
            }),
            observer,
            notify,
            state_rev: AtomicU64::new(0),
            list_rev: AtomicU64::new(0),
            filter: Mutex::default(),
            server_version: Mutex::default(),
            profile: Mutex::default(),
            password_policy: Mutex::default(),
            uploads: Mutex::default(),
            named: Mutex::default(),
            signed_in: AtomicBool::new(false),
            signouts: Arc::default(),
            token_writes: login::TokenWrites::default(),
            e2e_room_revisits: AtomicU64::new(0),
            stopped: AtomicBool::new(false),
            downloads: download::Downloads::new(),
            e2e_files: rustket_core::e2e::files::FileRegistry::new(),
            browser_dropped: AtomicBool::new(false),
            actor: Mutex::default(),
            #[cfg(test)]
            supervisor_gate: Mutex::new(None),
            #[cfg(test)]
            life_fault: AtomicBool::new(false),
        })
    }

    fn link(&self) -> MutexGuard<'_, ActorLink> {
        self.actor.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Starts a new actor in `mode`; `link` is this account's locked link.
    /// Returns the previous actor's command sender, for the caller to drop
    /// after releasing the link: a command left in its channel may hold a
    /// foreign object, whose release may call back into the account.
    fn start_actor(
        self: &Arc<Self>,
        link: &mut ActorLink,
        app: &Arc<AppShared>,
        mode: StartMode,
    ) -> Result<Option<mpsc::UnboundedSender<Cmd>>, FfiError> {
        let generation = link.generation + 1;
        let tx = actor::spawn(app, self.clone(), mode, generation)?;
        let old = link.tx.replace(tx);
        link.generation = generation;
        self.stopped.store(false, Ordering::Release);
        // The earlier actor ended with a browser login pending and no
        // supervisor reported it (this restart came first): its end is
        // raised now, after the new actor's first state, which shows no
        // browser login. A queue push, allowed under the link's lock.
        if self.browser_dropped.swap(false, Ordering::AcqRel) {
            self.notice(AccountNotice::BrowserLoginEnded);
        }
        #[cfg(test)]
        app.actors_started.fetch_add(1, Ordering::SeqCst);
        Ok(old)
    }

    /// Sends `Shutdown` to the current actor, if it runs. Under the link's
    /// lock and regardless of `stopped`: a restart that raced the `Rustket`'s
    /// close either ran before (and its actor gets the command) or sees the
    /// close (`Account::reconnect`).
    fn shutdown(&self) {
        let link = self.link();
        if let Some(tx) = &link.tx {
            let _ = tx.send(Cmd::Life(lifecycle::LifeCmd::Shutdown));
        }
    }

    /// Sends a lifecycle command like [`Self::shutdown`]: under the link's
    /// lock and regardless of `stopped`, so an actor restarted while
    /// `suspend` or `resume` runs either read the app's flag when it started
    /// or gets `cmd`. Returns whether the actor took it; a failed send drops
    /// only a oneshot sender.
    pub(crate) fn send_life(&self, cmd: lifecycle::LifeCmd) -> bool {
        let link = self.link();
        #[cfg(test)]
        assert!(
            !self.life_fault.swap(false, Ordering::SeqCst),
            "{}",
            lifecycle::FAULT
        );
        link.tx
            .as_ref()
            .is_some_and(|tx| tx.send(Cmd::Life(cmd)).is_ok())
    }

    /// The server is being removed: no actor of this account starts again
    /// (`Account::reconnect` checks it under the link's lock).
    pub(crate) fn mark_removed(&self) {
        self.link().removed = true;
    }

    /// Sends `cmd` to the actor; `AccountStopped` when it is gone.
    pub(crate) fn send(&self, cmd: Cmd) -> Result<(), FfiError> {
        if self.is_stopped() {
            return Err(FfiError::AccountStopped);
        }
        let tx = self.link().tx.clone().ok_or(FfiError::AccountStopped)?;
        tx.send(cmd).map_err(|_| FfiError::AccountStopped)
    }

    /// Publishes `snapshot` with the next revision.
    pub(crate) fn publish_state(&self, mut snapshot: AccountSnapshot) {
        snapshot.revision = self.state_rev.fetch_add(1, Ordering::Relaxed) + 1;
        self.signed_in.store(
            matches!(
                snapshot.phase,
                AccountPhase::SignedIn | AccountPhase::Suspended
            ),
            Ordering::Relaxed,
        );
        self.state.put(snapshot);
    }

    /// Publishes `list` with the next revision.
    pub(crate) fn publish_room_list(&self, mut list: RoomListSnapshot) {
        list.revision = self.list_rev.fetch_add(1, Ordering::Relaxed) + 1;
        self.room_list.put(list);
    }

    pub(crate) fn filter(&self) -> String {
        self.filter
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub(crate) fn set_filter(&self, filter: &str) {
        filter.clone_into(&mut self.filter.lock().unwrap_or_else(PoisonError::into_inner));
    }

    pub(crate) fn server_version(&self) -> Option<String> {
        self.server_version
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub(crate) fn set_server_version(&self, version: Option<&str>) {
        let mut v = self
            .server_version
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if v.as_deref() != version {
            *v = version.map(str::to_owned);
        }
    }

    pub(crate) fn profile_base(&self) -> Option<Arc<profile::ProfileBase>> {
        self.profile
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Replaces the base of `check_profile`; the old one is dropped after
    /// the lock.
    pub(crate) fn set_profile_base(&self, base: Option<Arc<profile::ProfileBase>>) {
        let old = std::mem::replace(
            &mut *self.profile.lock().unwrap_or_else(PoisonError::into_inner),
            base,
        );
        drop(old);
    }

    pub(crate) fn password_policy(&self) -> Option<Arc<rustket_core::profile::PasswordPolicy>> {
        self.password_policy
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Replaces the kept password policy; the old one is dropped after the
    /// lock.
    pub(crate) fn set_password_policy(
        &self,
        policy: Option<Arc<rustket_core::profile::PasswordPolicy>>,
    ) {
        let old = std::mem::replace(
            &mut *self
                .password_policy
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
            policy,
        );
        drop(old);
    }

    pub(crate) fn uploads_summary(&self) -> UploadsSummary {
        self.uploads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Changes the uploads' summary; `f` only sets its fields.
    pub(crate) fn edit_uploads(&self, f: impl FnOnce(&mut UploadsSummary)) {
        f(&mut self.uploads.lock().unwrap_or_else(PoisonError::into_inner));
    }

    /// The callback queue, for the slots of a room's objects.
    pub(crate) fn notify_handle(&self) -> NotifyHandle {
        self.notify.clone()
    }

    /// Queues a notice for the observer (dropped when none is set).
    pub(crate) fn notice(&self, notice: AccountNotice) {
        self.notify
            .notice(&self.observer, "on_notice", move |o| o.on_notice(notice));
    }

    pub(crate) fn is_signed_in(&self) -> bool {
        self.signed_in.load(Ordering::Relaxed)
    }

    pub(crate) fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::Acquire)
    }

    /// An ending actor dropped its pending browser login.
    pub(crate) fn set_browser_dropped(&self) {
        self.browser_dropped.store(true, Ordering::Release);
    }

    /// Whether the last actor ended with a browser login pending; resets it.
    pub(crate) fn take_browser_dropped(&self) -> bool {
        self.browser_dropped.swap(false, Ordering::AcqRel)
    }

    /// The actor of `generation` panicked: publishes `Failed` and refuses
    /// later commands, unless a newer actor already runs. Returns whether it
    /// published.
    pub(crate) fn mark_stopped(&self, generation: u64) -> bool {
        let link = self.link();
        if link.generation != generation {
            return false;
        }
        self.stopped.store(true, Ordering::Release);
        let mut snapshot = self.state.get().unwrap_or_else(|| self.initial_state());
        snapshot.phase = AccountPhase::Failed {
            error: FfiError::AccountStopped.into(),
        };
        snapshot.connection = Connection::Offline;
        snapshot.sync = SyncStatus::Idle;
        snapshot.login = None;
        snapshot.uploads_active = 0;
        self.edit_uploads(UploadsSummary::stop);
        self.publish_state(snapshot);
        drop(link);
        true
    }

    /// The state before the actor published one.
    fn initial_state(&self) -> AccountSnapshot {
        AccountSnapshot {
            revision: 0,
            server_id: self.server_id.as_str().to_owned(),
            phase: AccountPhase::SignedOut { reason: None },
            connection: Connection::Offline,
            sync: SyncStatus::Idle,
            me: None,
            login: None,
            abilities: Abilities::default(),
            saved_data: None,
            encryption: crate::dto::account::Encryption::Off,
            insecure: false,
            push: crate::dto::push::PushState::default(),
            uploads_active: 0,
            kept_revision: 0,
        }
    }
}

/// The handle of one configured server: its state, the room list and the
/// login. Every call returns at once or awaits a reply from the account's
/// actor; a caller that stops waiting never stops the work.
#[derive(uniffi::Object)]
pub struct Account {
    pub(crate) server_id: ServerId,
    pub(crate) app: Weak<AppShared>,
    pub(crate) shared: Arc<AccountShared>,
}

impl Account {
    /// Starts the actor of `sid` (configured in `app`) and returns its handle.
    /// Only `AppShared::spawn_account` may call it: it puts the account in the
    /// map under the map's lock, so that every actor ends with the `Rustket`.
    pub(crate) fn spawn(
        app: &Arc<AppShared>,
        sid: ServerId,
        mode: StartMode,
    ) -> Result<Arc<Self>, FfiError> {
        let shared = AccountShared::new(sid.clone(), app.notifier.handle());
        // A new account has no previous actor: nothing to drop.
        let old = shared.start_actor(&mut shared.link(), app, mode)?;
        drop(old);
        Ok(Arc::new(Self {
            server_id: sid,
            app: Arc::downgrade(app),
            shared,
        }))
    }

    /// Sends `cmd` to the actor; `AccountStopped` when it is gone.
    pub(crate) fn send(&self, cmd: Cmd) -> Result<(), FfiError> {
        self.shared.send(cmd)
    }

    /// Sends the command `make` builds and waits for its reply. Only the wait
    /// stops when the caller stops waiting; the work goes on in the actor.
    pub(crate) async fn ask<T: Send + 'static>(
        &self,
        make: impl FnOnce(Reply<T>) -> Cmd,
    ) -> Result<T, FfiError> {
        self.ask_claimed(make, |_| {}).await
    }

    /// [`ask`](Self::ask) for a login outcome: one the caller stopped waiting
    /// for is a notice (`login::settle` when the reply cannot be sent, the
    /// wait's drop when it was sent but not read). A refusal answered just
    /// before the caller left is a notice too.
    pub(crate) async fn ask_login(
        &self,
        make: impl FnOnce(Reply<LoginOutcome>) -> Cmd,
    ) -> Result<LoginOutcome, FfiError> {
        let shared = &self.shared;
        self.ask_claimed(make, move |outcome| {
            // An unread `Cancelled` is no notice: a cancel, a newer login, a
            // sign-in or sign-out, or the end of its browser login ended the
            // login, which the state or another notice shows.
            if !matches!(outcome, Err(FfiError::Cancelled)) {
                login::unclaimed(shared, outcome);
            }
        })
        .await
    }

    /// The reply is awaited in the caller's future (`runtime::Claim`), not in
    /// a runtime task, so the actor sees at once that the caller left.
    async fn ask_claimed<T: Send + 'static>(
        &self,
        make: impl FnOnce(Reply<T>) -> Cmd,
        unread: impl FnOnce(Result<T, FfiError>) + Send + Unpin,
    ) -> Result<T, FfiError> {
        let (reply, rx) = oneshot::channel();
        self.send(make(reply))?;
        runtime::Claim::new(rx, unread)
            .await
            .map_err(|_| FfiError::AccountStopped)?
    }
}

#[uniffi::export]
impl Account {
    /// The id of the server in the config; stable across restarts.
    pub fn server_id(&self) -> String {
        self.server_id.as_str().to_owned()
    }

    /// The server as configured, and its version once the account knows it
    /// (`server_version`). Once the `Rustket` is gone or the server is
    /// removed (`Rustket.remove_server`), only `server_id` and `signed_in`
    /// are filled in (`url` and `name` empty, `username` and
    /// `server_version` null).
    pub fn info(&self) -> AccountInfo {
        let signed_in = self.shared.is_signed_in();
        self.app
            .upgrade()
            .and_then(|app| app.account_info(&self.server_id))
            .map(|info| AccountInfo {
                signed_in,
                server_version: self.shared.server_version(),
                ..info
            })
            .unwrap_or_else(|| AccountInfo {
                server_id: self.server_id(),
                url: String::new(),
                name: String::new(),
                username: None,
                signed_in,
                server_version: None,
            })
    }

    /// The latest state, as last published to the observer.
    pub fn state(&self) -> AccountSnapshot {
        self.shared
            .state
            .get()
            .unwrap_or_else(|| self.shared.initial_state())
    }

    /// Replaces the observer; `None` removes it. A new observer gets the
    /// current state and room list at once. The old one is released without
    /// any lock held, so its deinit or finalizer may call back in.
    pub fn set_observer(&self, observer: Option<Arc<dyn AccountObserver>>) {
        let set = observer.is_some();
        self.shared.observer.set(observer);
        if set {
            self.shared.state.redeliver();
            self.shared.room_list.redeliver();
        }
        // The room list is computed only while an observer is set.
        let _ = self.send(Cmd::View(view::ViewCmd::ObserverChanged));
    }

    /// Signs in with a user name (or e-mail) and password, through LDAP when
    /// the server uses it. Needs the login options (`LoginScreen.options`):
    /// without them it fails with `NotConnected` and fetches them again
    /// (`reload_login_options` waits for them). `TwoFactorRequired` asks for
    /// a code: pass it to `submit_two_factor_code`. Wrong credentials are
    /// `Unauthorized`. A newer login (`login_password`,
    /// `begin_browser_login`, a link passed to `Rustket.handle_url` that
    /// sends a login request: a legacy OAuth or SAML return, a SAML link),
    /// `cancel_login`, an accepted `confirm_account` or a sign-in from the
    /// stored token cancels this one (`Cancelled`) and ends its two-factor
    /// round. Started during the request or the two-factor prompt of a SAML
    /// link, it ends that browser login too (`BrowserLoginEnded`). Works
    /// also while the account is `Restoring` or `WaitingForSecrets`; signing
    /// in wins over a token read later. When it
    /// resolves, `state()` already shows the outcome, except for
    /// `AccountStopped`; when the caller stopped waiting, the outcome arrives
    /// as a notice (`LoginProgress`, `LoginFailed`).
    pub async fn login_password(
        &self,
        user: String,
        password: String,
    ) -> Result<LoginOutcome, FfiError> {
        self.ask_login(|reply| {
            Cmd::Login(login::LoginCmd::Password {
                user,
                password,
                reply,
            })
        })
        .await
    }

    /// Reconnects now. Signed in: reconnects the live session and catches up
    /// with a delta sync, or starts a new session when there is none (the
    /// retry after `Connection.Failed`). While a try runs (`Connecting`, or
    /// `Reconnecting` without `retry_in_ms`) it does nothing: that try goes
    /// on, so that a slow server is reached however often this is called. A
    /// try that hangs ends by its own limits: 20 s until the live connection
    /// stands, 40 s without a sign of life after that, 60 s for each answer
    /// (a new session's subscriptions 30 s, at most 35 s in all, beside them
    /// the read of its settings, 60 s); a network change starts it anew.
    /// Signed out, `Restoring` or
    /// `WaitingForSecrets`: fetches the login options again when they are
    /// missing or their last fetch failed. `WaitingForSecrets`: also asks the
    /// secret store again, like `Rustket.secrets_status()`, so a retry button
    /// on the waiting screen can call this; once the store is usable the
    /// account reads its token. A stopped account (`Failed`) restarts, unless
    /// the `Rustket` is gone. Does nothing once the server is removed. While
    /// the app is suspended (`Rustket.suspend`) no session starts.
    pub fn reconnect(&self) {
        let mut link = self.shared.link();
        if link.removed {
            return;
        }
        if link.is_live() {
            if let Some(tx) = &link.tx {
                let _ = tx.send(Cmd::Life(lifecycle::LifeCmd::Reconnect));
            }
            return;
        }
        // The actor is gone, possibly still unwinding: one new actor, started
        // under the link's lock.
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let result = if app.is_closed() {
            Ok(None)
        } else {
            let mode = restore::restart_mode(&app, &self.server_id);
            self.shared.start_actor(&mut link, &app, mode)
        };
        // The link first: the old sender may free a command holding a foreign
        // object, and `app` may be the last reference to the shared state,
        // whose drop joins the config writer and frees the host's secret store.
        drop(link);
        let result = result.map(drop);
        drop(app);
        if let Err(e) = result {
            tracing::debug!(server = %self.server_id, error = %e, "cannot restart the account");
        }
    }

    /// The latest room list. Computed only while an observer is set: without
    /// one this is the list as it was when the observer was removed.
    pub fn room_list(&self) -> RoomListSnapshot {
        self.shared
            .room_list
            .get()
            .unwrap_or_else(RoomListSnapshot::empty)
    }

    /// Filters the room list by name (case-insensitive); empty shows all.
    pub fn set_room_filter(&self, filter: String) {
        let _ = self.send(Cmd::View(view::ViewCmd::Filter(filter)));
    }
}

/// Stops the actor of every account in `accounts` (the `Rustket` is going).
pub(crate) fn shutdown_all(accounts: impl IntoIterator<Item = Arc<Account>>) {
    for a in accounts {
        a.shared.shutdown();
    }
}

/// Wakes every account after the room-list settings changed.
pub(crate) fn prefs_changed(accounts: impl IntoIterator<Item = Arc<Account>>) {
    for a in accounts {
        let _ = a.send(Cmd::View(view::ViewCmd::PrefsChanged));
    }
}
