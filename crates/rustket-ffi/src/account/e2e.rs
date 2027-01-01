//! The account's end-to-end encryption keys (`docs/mobile.md`, "End-to-end
//! encryption"): the core's `E2eManager` driven as the desktop's
//! `crates/rustket/src/e2e/mod.rs` drives it.
//!
//! One manager per session: made in the first step of `Actor::after_batch`
//! ([`after_batch`]) once the account is signed in, the session is up (its
//! handle, so its REST client: no new path from an address to traffic), the
//! first sync is in and the secret store is open; stopped wherever the
//! session stops (`session::stop`: suspension, sign-out, shutdown, a new
//! session) and when the session's handle goes. A resume starts a session
//! and with it a fresh manager. Nothing of a stopped manager runs on: its
//! worker and event tasks are aborted, its distribution loop ends with
//! `E2eManager::stop`, its in-flight operations end at the manager's checks.
//!
//! The actor never awaits the manager: one worker task per manager takes its
//! inputs in order (rooms, subscriptions, settings, key requests, starts),
//! a second forwards its events; both post [`E2eDone`]s tagged with the
//! manager's generation, and a result of an older manager is dropped. The
//! calls (`Account.encryption_*`) run their key operation in a task of
//! their own and are answered once the state that shows the outcome is
//! published (`rooms::answer`).
//!
//! Reading ([`decrypt`]): in the same step, after the manager is fed and
//! before the offline cache's pass and anything is published, the encrypted
//! messages of the rooms the batch changed, and of the rooms that still
//! wait (their keys changed, a quote they want arrived, every room with
//! encrypted messages when the account's state changed), are decrypted in
//! place through the account's one [`Shown`], kept for the actor's life (a
//! resume does not make the rows of before unverified). It keeps the texts it
//! opened, in memory only: a copy of an open message that arrives while the
//! keys are away (a resume's catch-up) opens again; a message it could not
//! open says so meanwhile. So the cache stores ciphertext only, rows are
//! built from decrypted messages and a held caller is answered after the
//! state that shows them. A message is decrypted once per version (the record
//! of `Shown`); a pass visits only the rooms it is given. Quotes found
//! nowhere are fetched as the desktop fetches them (at most 6 at once, a
//! failed one again after a minute, 1024 kept), only while a manager runs
//! (the session's client).
//!
//! Secrets: the manager writes the private key and a generated passphrase
//! through [`GuardedStore`], which holds `AppShared::secret_writes` around
//! each write and delete and, once the account signed out since the manager
//! was made, refuses a write (the rule of `login::store_token`) and skips a
//! delete (the sign-out's marks delete what it must). A typed passphrase is a
//! `Zeroizing` value from the call on and dropped at the end of its task;
//! the generated one reaches the host only as the answer of
//! `encryption_passphrase`. No passphrase or key in a log line, an error
//! text or a snapshot: failures are kinds.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use rocketchat::e2e::{RoomE2eKeyRequest, Zeroizing};
use rocketchat::models::{Message, Room, RoomType, Setting, Subscription};
use rocketchat::session::ChangeKind;
use rocketchat::{RcDate, SessionEvent};
use rustket_core::cleartext::insecure_url;
use rustket_core::e2e::shown::{Shown, WantedQuote};
use rustket_core::e2e::status::{self, PendingPassphrase};
use rustket_core::e2e::{
    AccountE2eState, E2E_SETTING_IDS, E2eConfig, E2eEvent, E2eFailureKind, E2eManager,
    E2eManagerError, E2eSecrets, E2eSettings,
};
use rustket_core::secrets::{SecretBackend, SecretError, SecretStore, SwitchableStore};
use tokio::sync::mpsc;
use tokio::task::AbortHandle;

pub(in crate::account) mod files;

use super::Account;
use super::actor::{Actor, Cmd, Done, Reply};
use super::lifecycle;
use super::rooms::answer;
use crate::FfiError;
use crate::dto::account::{Encryption, EncryptionFailure};
use crate::dto::text::MAX_ID_LEN;
use crate::error::Refusal;

pub(super) mod keys;

/// Commands of the encryption calls. No `Debug`: `Unlock` carries a
/// passphrase.
pub(crate) enum E2eCmd {
    /// `Account.encryption_unlock`.
    Unlock {
        passphrase: Zeroizing<String>,
        reply: Reply<()>,
    },
    /// `Account.encryption_passphrase`.
    Passphrase { reply: Reply<String> },
    /// `Account.encryption_passphrase_saved`.
    Saved { reply: Reply<()> },
    /// `Account.encryption_retry`.
    Retry { reply: Reply<()> },
    /// `Account.encryption_pending_passphrase`.
    Pending { reply: Reply<bool> },
    /// The key calls (`keys`).
    Keys(keys::KeysCmd),
    /// The registry dropped the key of a marked file address that was asked
    /// for (`files`): the message it belongs to.
    FileKeyMissing(rustket_core::e2e::files::FileOwner),
}

/// Results of the manager's tasks, tagged with its generation.
pub(crate) enum E2eDone {
    /// A start ended; the failure's kind, if it failed.
    Started {
        generation: u64,
        failure: Option<StartFailure>,
    },
    /// The manager's state changed (`None`: events were lost; the state is
    /// read again all the same).
    Event {
        generation: u64,
        event: Option<E2eEvent>,
    },
    /// `submit_password` ended; its caller waits in `E2eState::unlocks`
    /// under `id`.
    Unlocked {
        generation: u64,
        id: u64,
        result: Result<(), KeyError>,
    },
    /// `confirm_passphrase_saved` ended. A local deletion: answered by its
    /// result, also after the manager stopped.
    Saved {
        result: Result<(), KeyError>,
        reply: Reply<()>,
    },
    /// The manager's worker ended (it is never expected to while its
    /// manager runs: a panic of the core).
    WorkerEnded { generation: u64 },
    /// The backoff of an automatic retry ran out.
    AutoRetry { generation: u64 },
    /// The E2E settings were fetched again (they were missing); `seq`
    /// numbers the fetch.
    Settings {
        epoch: u64,
        seq: u64,
        result: rocketchat::Result<Vec<Setting>>,
    },
    /// A quoted message found nowhere was fetched (`chat.getMessage`).
    Quote {
        generation: u64,
        id: String,
        result: Box<rocketchat::Result<Message>>,
    },
    /// A key operation of `keys` ended.
    Keys(keys::KeysDone),
}

/// A failed start: its kind, and whether it is retried by itself (a
/// failure of the secret store is not: each attempt may ask the person to
/// unlock the device's storage again).
#[derive(Debug, Clone, Copy)]
pub(crate) struct StartFailure {
    kind: E2eFailureKind,
    auto_retry: bool,
}

/// How a key operation ended, without any text of the error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum KeyError {
    WrongPassphrase,
    /// The manager's state did not fit (it changed meanwhile).
    NotWaiting,
    /// The manager stopped meanwhile.
    Cancelled,
    Failed(E2eFailureKind),
}

impl From<E2eManagerError> for KeyError {
    fn from(e: E2eManagerError) -> Self {
        match e {
            E2eManagerError::WrongPassword
            | E2eManagerError::Crypto(rocketchat::e2e::E2eError::WrongPassword) => {
                Self::WrongPassphrase
            }
            E2eManagerError::NotReady => Self::NotWaiting,
            E2eManagerError::Cancelled => Self::Cancelled,
            other => Self::Failed(other.failure_kind()),
        }
    }
}

/// Work for the manager, taken in order by its worker.
enum Input {
    Load(Vec<Room>, Vec<Subscription>),
    Start,
    Room(Box<Room>),
    Sub(Box<Subscription>),
    Forget(String),
    Event(Box<SessionEvent>),
    Settings(E2eSettings),
}

/// The manager of the running session.
struct Running {
    mgr: E2eManager,
    input: mpsc::UnboundedSender<Input>,
    /// The worker and the event forwarder.
    tasks: [AbortHandle; 2],
    /// `SessionState::generation` of the session it was made for.
    session: u64,
}

/// The encryption part of the actor.
#[derive(Default)]
pub(super) struct E2eState {
    running: Option<Running>,
    /// Grows with every manager made and stopped: results of an older one
    /// are dropped.
    generation: u64,
    /// The settings last given to the manager.
    settings: Option<E2eSettings>,
    /// `Workspace::last_sync` seen by the last batch (a resync retries a
    /// failed start).
    seen_sync: Option<RcDate>,
    /// Failed starts in a row (backoff of the automatic retry).
    start_failures: u32,
    /// The timer of the automatic retry of a failed start.
    retry: Option<AbortHandle>,
    /// The last start failed on the secret store: only `encryption_retry`
    /// starts again.
    manual_retry_only: bool,
    /// Starts queued for the worker and starts it finished.
    starts_queued: u64,
    starts_done: u64,
    /// The start the automatic retry queued last, by its number: until it
    /// ended the snapshot says `retrying`, as while the timer runs.
    auto_start: Option<u64>,
    /// `encryption_retry` callers, answered once the start they queued, or
    /// found under way (by its number), ended.
    retry_waiters: Vec<(u64, Reply<()>)>,
    /// Unlocks running, with their callers: aborted and answered at a stop
    /// (the passphrase goes with the aborted task).
    unlocks: Vec<PendingUnlock>,
    next_unlock: u64,
    /// The fetch of the E2E settings while they are unknown, by its number.
    settings_fetch: Option<(u64, AbortHandle)>,
    settings_seq: u64,
    settings_failures: u32,
    /// The workspace epoch in which the server answered the settings'
    /// fetch without `E2E_Enable`: it does not publish them, and the
    /// account's encryption shows `Off` instead of `Loading`.
    settings_absent: Option<u64>,
    /// The account's decryption of shown messages and its record, for the
    /// actor's life; the texts it keeps go with the workspace
    /// (`Actor::reset_workspace`).
    pub(super) shown: Shown,
    /// Rooms whose messages are processed again in the next batch.
    waiting: BTreeSet<String>,
    /// The next batch processes every room with encrypted messages.
    all: bool,
    /// Grows with every change of the manager or its state, and when the
    /// memory of encrypted rooms was read: snapshots that show the encryption
    /// (a room's header) are built again.
    pub(super) rev: u64,
    quotes: QuoteFetches,
    /// The key operations running.
    keys: keys::KeysState,
}

impl E2eState {
    pub(super) fn new() -> Self {
        Self {
            // One instance per account.
            shown: Shown::keeping_texts(),
            ..Self::default()
        }
    }

    /// Whether a failed start is tried again by itself: from the timer's
    /// start to the end of the attempt it queued.
    fn retrying(&self) -> bool {
        self.retry.is_some() || self.auto_start.is_some_and(|n| n > self.starts_done)
    }
}

/// An `encryption_unlock` in its task.
struct PendingUnlock {
    id: u64,
    task: AbortHandle,
    reply: Reply<()>,
}

/// Quoted messages found nowhere: fetched, kept for the passes.
///
/// A pass names the ids it wants; they wait in `queue` (at most
/// [`MAX_QUOTE_QUEUE`]) and are fetched [`MAX_QUOTE_FETCHES`] at a time, the
/// next one as soon as a slot frees. A failed fetch changes nothing a pass
/// could use: nothing is processed again for it. An id that did not fit in
/// the queue, or that failed (once its [`QUOTE_RETRY`] is over), is named
/// again only when its message is processed again: after the next change of
/// keys (an epoch bump: a revisit after a successful fetch, a key event, a
/// new manager) and a visit of its room; a pass skips what it already
/// processed in the current epoch. Once the queue has drained and a
/// fetch succeeded, the rooms that quote the fetched messages are
/// processed once (one epoch bump for all of them), so that a room full of
/// quotes costs one more pass, not one per answer.
#[derive(Default)]
struct QuoteFetches {
    /// Fetched messages by id, oldest first in `order`, at most
    /// [`MAX_QUOTE_CACHE`] of them and [`MAX_QUOTE_BYTES`] in all.
    cache: HashMap<String, Message>,
    order: std::collections::VecDeque<(String, usize)>,
    bytes: usize,
    /// Ids in flight, with the rooms whose messages quote them.
    asked: HashMap<String, Vec<String>>,
    /// Ids waiting for a slot, in order, with their rooms.
    queue: std::collections::VecDeque<String>,
    queued: HashMap<String, Vec<String>>,
    /// Ids fetched (or failed) lately, and when: not asked again within
    /// [`QUOTE_RETRY`].
    tried: HashMap<String, Instant>,
    /// Rooms that quote a message fetched since the last revisit.
    revisit: BTreeSet<String>,
    tasks: Vec<AbortHandle>,
}

/// Quote fetches running at once (the desktop's).
const MAX_QUOTE_FETCHES: usize = 6;
/// What a fetched message is counted for in [`MAX_QUOTE_BYTES`]: its text
/// twice (with its parsed form), its envelope, the texts of its
/// attachments and a share for the rest (an estimate in the sizes of what a
/// message holds most).
fn quote_weight(m: &Message) -> usize {
    let len = |s: &Option<String>| s.as_deref().map_or(0, str::len);
    let content = m.content.as_ref().map_or(0, |v| {
        usize::try_from(rocketchat::bound::value_weight(v)).unwrap_or(usize::MAX)
    });
    let attachments = m
        .attachments
        .iter()
        .flatten()
        .map(|a| len(&a.text) + len(&a.description) + len(&a.title) + 256)
        .fold(0usize, usize::saturating_add);
    (2 * m.msg.len())
        .saturating_add(content)
        .saturating_add(attachments)
        .saturating_add(1024)
}

/// Delay before a quote fetched or failed is asked again.
const QUOTE_RETRY: Duration = Duration::from_secs(60);
/// Fetched quotes kept (the desktop's), and ids remembered as tried.
const MAX_QUOTE_CACHE: usize = 1024;
/// The fetched quotes kept, in bytes of their JSON (a phone's share; one
/// message may weigh about 2 MiB at the gate's limits).
const MAX_QUOTE_BYTES: usize = 16 << 20;
/// Wanted ids waiting for a fetch slot: the quotes of about a hundred
/// loaded rows, each quoting the most a message may (5).
const MAX_QUOTE_QUEUE: usize = 512;

impl QuoteFetches {
    /// Keeps fetched message `m`, dropping the oldest beyond the limits; a
    /// message heavier than the whole budget is not kept.
    fn keep(&mut self, id: String, m: Message) {
        let weight = quote_weight(&m);
        if weight > MAX_QUOTE_BYTES {
            return;
        }
        if self.cache.remove(&id).is_some()
            && let Some(i) = self.order.iter().position(|(o, _)| *o == id)
            && let Some((_, w)) = self.order.remove(i)
        {
            self.bytes -= w;
        }
        while self.cache.len() >= MAX_QUOTE_CACHE || self.bytes + weight > MAX_QUOTE_BYTES {
            let Some((old, w)) = self.order.pop_front() else {
                break;
            };
            self.cache.remove(&old);
            self.bytes -= w;
        }
        self.order.push_back((id.clone(), weight));
        self.bytes += weight;
        self.cache.insert(id, m);
    }

    /// Remembers that `id` was asked now.
    fn tried(&mut self, id: String, now: Instant) {
        if self.tried.len() >= MAX_QUOTE_CACHE {
            self.tried
                .retain(|_, t| now.duration_since(*t) < QUOTE_RETRY);
            if self.tried.len() >= MAX_QUOTE_CACHE {
                self.tried.clear();
            }
        }
        self.tried.insert(id, now);
    }
}

/// The secret store the manager writes through: `set` and `delete` hold the
/// app's `secret_writes` (on the blocking thread `E2eSecrets` runs them on,
/// with no other lock held). Once the account has signed out since the
/// manager was made, `set` is refused, so that a purge never leaves a key
/// written after it read its list (`login::store_token`'s rule), and
/// `delete` does nothing: the entries may be a later session's of the same
/// user (a reset's answer that comes after a sign-out and a new sign-in),
/// and every sign-out marks for deletion what it deletes
/// (`signout::mark_secrets`, `keys_reset`, the removal). Reads pass
/// through.
pub(crate) struct GuardedStore {
    store: Arc<SwitchableStore>,
    writes: Arc<tokio::sync::Mutex<()>>,
    signouts: Arc<AtomicU64>,
    seen: u64,
}

impl GuardedStore {
    pub(crate) fn new(
        store: Arc<SwitchableStore>,
        writes: Arc<tokio::sync::Mutex<()>>,
        signouts: Arc<AtomicU64>,
    ) -> Self {
        let seen = signouts.load(Ordering::SeqCst);
        Self {
            store,
            writes,
            signouts,
            seen,
        }
    }
}

impl SecretStore for GuardedStore {
    fn get(&self, key: &str) -> rustket_core::secrets::Result<Option<String>> {
        self.store.get(key)
    }

    fn set(&self, key: &str, value: &str) -> rustket_core::secrets::Result<()> {
        // A blocking thread (`E2eSecrets`): the async lock is waited for here.
        let _writing = self.writes.blocking_lock();
        if self.signouts.load(Ordering::SeqCst) != self.seen {
            return Err(SecretError::Keyring(
                "the account signed out; the secret is not stored".to_owned(),
            ));
        }
        self.store.set(key, value)
    }

    fn delete(&self, key: &str) -> rustket_core::secrets::Result<()> {
        // A blocking thread (`E2eSecrets`), as for `set`.
        let _writing = self.writes.blocking_lock();
        if self.signouts.load(Ordering::SeqCst) != self.seen {
            return Ok(());
        }
        self.store.delete(key)
    }

    fn list_entries(
        &self,
    ) -> rustket_core::secrets::Result<Option<std::collections::BTreeMap<String, String>>> {
        self.store.list_entries()
    }
}

/// Delay before the next automatic attempt after `failures` failures in a
/// row: 5 s, doubling, at most 5 min (the desktop's).
fn backoff(failures: u32) -> Duration {
    let secs = 5u64.saturating_mul(1 << failures.min(6));
    Duration::from_secs(secs.min(300))
}

/// The first step of `Actor::after_batch`: a manager whose session is gone
/// stops; one is made once everything it needs is there; a running one is
/// fed with the batch's changed rooms and settings. Then the E2E settings
/// are fetched again while unknown.
pub(super) fn after_batch(actor: &mut Actor) {
    let stale = actor.e2e.running.as_ref().is_some_and(|r| {
        !actor.is_signed_in()
            || actor.session.handle.is_none()
            || r.session != actor.session.generation
    });
    if stale {
        stop(actor);
    }
    if actor.e2e.running.is_some() {
        feed(actor);
    } else {
        start(actor);
    }
    actor.e2e.seen_sync = actor.ws.last_sync();
    fetch_settings(actor);
    decrypt(actor);
}

/// Decrypts in place the encrypted messages of the rooms this batch
/// changed (rooms, timelines, threads) and of the rooms that wait; quotes
/// found nowhere are fetched; the thread lists of the rooms that waited
/// read their undecrypted parents again. No pass over every room unless the
/// account's state changed.
fn decrypt(actor: &mut Actor) {
    let all = std::mem::take(&mut actor.e2e.all);
    let waited = std::mem::take(&mut actor.e2e.waiting);
    let mut rooms = waited.clone();
    if all {
        let ws = &actor.ws;
        rooms.extend(ws.rooms_with_timelines());
        rooms.extend(ws.rooms().iter().filter_map(|(rid, e)| {
            let last = e.room.as_ref()?.last_message.as_deref()?;
            (last.is_encrypted() || last.t.as_deref() == Some("message_pinned_e2e"))
                .then(|| rid.clone())
        }));
    }
    // Before the rooms the batch changed: how the server's events fall into
    // batches depends on the machine's speed.
    actor
        .shared
        .e2e_room_revisits
        .fetch_add(rooms.len() as u64, Ordering::Relaxed);
    {
        let ws = &actor.ws;
        let changes = ws.pending_changes();
        rooms.extend(changes.rooms.iter().cloned());
        rooms.extend(changes.timelines.iter().cloned());
        rooms.extend(
            changes
                .threads
                .iter()
                .filter_map(|t| ws.thread(t).map(|th| th.rid().to_owned())),
        );
    }
    if rooms.is_empty() {
        return;
    }
    let rooms: Vec<String> = rooms.into_iter().collect();
    let wanted = {
        let st = &actor.e2e;
        let mark = crate::dto::encryption::marker(&actor.shared.e2e_files);
        st.shown
            .process_rooms(
                &mut actor.ws,
                &actor.url,
                &st.quotes.cache,
                crate::dto::encryption::hooks(&mark),
                &rooms,
            )
            .1
    };
    fetch_quotes(actor, wanted);
    if all {
        super::rooms::lists_reread(actor, None);
    } else if !waited.is_empty() {
        super::rooms::lists_reread(actor, Some(&waited));
    }
}

/// Queues the quotes a pass found nowhere ([`QuoteFetches`]): only ids an
/// address may carry, none asked within [`QUOTE_RETRY`], at most
/// [`MAX_QUOTE_QUEUE`] waiting; then starts what the free slots allow. Only
/// while a manager runs (the session's client: none while suspended).
fn fetch_quotes(actor: &mut Actor, wanted: Vec<WantedQuote>) {
    if wanted.is_empty() || actor.e2e.running.is_none() {
        return;
    }
    let now = Instant::now();
    let q = &mut actor.e2e.quotes;
    let merge = |rooms: &mut Vec<String>, new: Vec<String>| {
        for r in new {
            if !rooms.contains(&r) {
                rooms.push(r);
            }
        }
    };
    for w in wanted {
        if w.id.is_empty() || w.id.len() > MAX_ID_LEN {
            continue;
        }
        if let Some(rooms) = q.asked.get_mut(&w.id) {
            merge(rooms, w.rooms);
            continue;
        }
        if let Some(rooms) = q.queued.get_mut(&w.id) {
            merge(rooms, w.rooms);
            continue;
        }
        if q.tried
            .get(&w.id)
            .is_some_and(|t| now.duration_since(*t) < QUOTE_RETRY)
        {
            continue;
        }
        if q.queue.len() >= MAX_QUOTE_QUEUE {
            // Named again only after the next epoch bump (see `QuoteFetches`).
            continue;
        }
        q.queue.push_back(w.id.clone());
        q.queued.insert(w.id, w.rooms);
    }
    fill_quote_slots(actor);
}

/// Starts queued quote fetches while a slot is free.
fn fill_quote_slots(actor: &mut Actor) {
    if actor.e2e.running.is_none() {
        return;
    }
    let Some(rest) = actor.session.handle.as_ref().map(|h| h.rest().clone()) else {
        return;
    };
    let (tx, generation) = (actor.done_tx.clone(), actor.e2e.generation);
    let now = Instant::now();
    let q = &mut actor.e2e.quotes;
    q.tasks.retain(|t| !t.is_finished());
    while q.asked.len() < MAX_QUOTE_FETCHES {
        let Some(id) = q.queue.pop_front() else {
            break;
        };
        let rooms = q.queued.remove(&id).unwrap_or_default();
        q.tried(id.clone(), now);
        q.asked.insert(id.clone(), rooms);
        let (rest, tx) = (rest.clone(), tx.clone());
        let task = tokio::spawn(async move {
            let result = Box::new(rest.get_message(&id).await);
            let _ = tx.send(Done::E2e(E2eDone::Quote {
                generation,
                id,
                result,
            }));
        });
        q.tasks.push(task.abort_handle());
    }
}

/// A quote fetch ended: a fetched message is kept for the passes, the next
/// queued id is fetched, and once the queue has drained the rooms quoting
/// what was fetched are processed again, once. A failure changes nothing a
/// pass could use.
fn quote_fetched(actor: &mut Actor, id: String, result: rocketchat::Result<Message>) {
    let q = &mut actor.e2e.quotes;
    let Some(rooms) = q.asked.remove(&id) else {
        return;
    };
    match result {
        Ok(m) => {
            q.keep(id, m);
            q.revisit.extend(rooms);
        }
        Err(_) => {
            // Neither the id nor the server's words.
            tracing::debug!(server = %actor.sid, "a quoted message is not available");
        }
    }
    fill_quote_slots(actor);
    let q = &mut actor.e2e.quotes;
    if q.asked.is_empty() && q.queue.is_empty() && !q.revisit.is_empty() {
        let rooms = std::mem::take(&mut q.revisit);
        actor.e2e.shown.keys_changed();
        actor.e2e.waiting.extend(rooms);
    }
}

/// Makes the manager when the account is signed in, the session is up, the
/// first sync is in, the app is not suspended and the secret store is open.
fn start(actor: &mut Actor) {
    let Some(uid) = actor.credentials.as_ref().map(|c| c.user_id.clone()) else {
        return;
    };
    let Some(rest) = actor.session.handle.as_ref().map(|h| h.rest().clone()) else {
        return;
    };
    if actor.ws.last_sync().is_none() || lifecycle::is_suspended(actor) {
        return;
    }
    let Some((store, writes)) = actor
        .with_app(|app| app.secrets.store().map(|s| (s, app.secret_writes.clone())))
        .flatten()
    else {
        return;
    };
    let store: Arc<dyn SecretStore> = Arc::new(GuardedStore::new(
        store,
        writes,
        actor.shared.signouts.clone(),
    ));
    let settings = E2eSettings::from_settings(actor.ws.settings());
    let mgr = E2eManager::new(
        rest,
        store,
        &actor.sid,
        &uid,
        settings.clone(),
        E2eConfig {
            server_url: Some(actor.url.clone()),
            ..Default::default()
        },
    );
    actor.ws.set_e2e(Some(mgr.clone()));
    let (rooms, subs): (Vec<Room>, Vec<Subscription>) = {
        let entries = || actor.ws.rooms().values().filter(|e| !e.is_service_room());
        (
            entries().filter_map(|e| e.room.clone()).collect(),
            entries().filter_map(|e| e.sub.clone()).collect(),
        )
    };
    let (input, rx) = mpsc::unbounded_channel();
    let _ = input.send(Input::Load(rooms, subs));
    let st = &mut actor.e2e;
    st.generation += 1;
    st.settings = Some(settings);
    let generation = st.generation;
    // Subscribed before the first input is taken: no event is missed.
    let events = mgr.subscribe();
    let worker =
        tokio::spawn(work(mgr.clone(), rx, actor.done_tx.clone(), generation)).abort_handle();
    let forward = tokio::spawn(forward(events, actor.done_tx.clone(), generation)).abort_handle();
    st.running = Some(Running {
        mgr,
        input,
        tasks: [worker, forward],
        session: actor.session.generation,
    });
    st.rev += 1;
    let _ = queue_start(actor);
    tracing::debug!(server = %actor.sid, "end-to-end encryption started");
}

/// Feeds the running manager: settings that changed (a start when
/// `E2E_Enable` turned on), a start again after a resync while it failed,
/// and every room and subscription the batch changed or removed.
fn feed(actor: &mut Actor) {
    let now = E2eSettings::from_settings(actor.ws.settings());
    let mut starts = 0;
    if actor.e2e.settings.as_ref() != Some(&now) {
        let was_enabled = actor.e2e.settings.as_ref().is_some_and(|s| s.enabled);
        send(actor, Input::Settings(now.clone()));
        if now.enabled && !was_enabled {
            // Turned on at runtime (§11.12): load or create the keys.
            starts += 1;
        }
        actor.e2e.settings = Some(now);
    }
    let failed = actor
        .e2e
        .running
        .as_ref()
        .is_some_and(|r| matches!(r.mgr.account_state(), AccountE2eState::Error(_)));
    if failed && !actor.e2e.manual_retry_only && actor.ws.last_sync() != actor.e2e.seen_sync {
        starts += 1;
    }
    let changed: Vec<String> = actor.ws.pending_changes().rooms.iter().cloned().collect();
    for rid in changed {
        let input = match actor.ws.room(&rid) {
            // Rustket's service room holds no messages: no keys.
            Some(e) if e.is_service_room() => continue,
            Some(e) => {
                if let Some(r) = &e.room {
                    let r = Input::Room(Box::new(r.clone()));
                    send(actor, r);
                }
                match &actor.ws.room(&rid).and_then(|e| e.sub.clone()) {
                    Some(sub) => Input::Sub(Box::new(sub.clone())),
                    None => continue,
                }
            }
            None => Input::Forget(rid),
        };
        send(actor, input);
    }
    if starts > 0 {
        let _ = queue_start(actor);
    }
}

fn send(actor: &Actor, input: Input) {
    if let Some(r) = &actor.e2e.running {
        let _ = r.input.send(input);
    }
}

/// Queues a start of the running manager; its number, or `None` when no
/// manager runs or its worker has ended (no start would ever end).
fn queue_start(actor: &mut Actor) -> Option<u64> {
    let r = actor.e2e.running.as_ref()?;
    r.input.send(Input::Start).ok()?;
    actor.e2e.starts_queued += 1;
    Some(actor.e2e.starts_queued)
}

/// The start of an `encryption_retry`, by its number: at once in place of the
/// automatic retry's timer; the attempt which that retry has already queued is
/// not doubled.
fn start_now(actor: &mut Actor) -> Option<u64> {
    let st = &mut actor.e2e;
    st.start_failures = 0;
    st.manual_retry_only = false;
    if let Some(t) = st.retry.take() {
        t.abort();
    }
    let under_way = st.auto_start.filter(|n| *n > st.starts_done);
    under_way.or_else(|| queue_start(actor))
}

/// A room key request of the session (`{rid}/e2e.keyRequest`): the manager
/// hands the room's key to the members waiting for it.
pub(super) fn key_request(actor: &Actor, ev: &SessionEvent) {
    if RoomE2eKeyRequest::from_event(ev).is_some() {
        send(actor, Input::Event(Box::new(ev.clone())));
    }
}

/// Stops the manager (`session::stop`, a sign-out before it marks the
/// secrets, and after the session's handle went): in-flight operations end
/// at the manager's checks, its tasks and the unlocks are aborted, a
/// scheduled retry and the settings fetch stop, and the callers of
/// `encryption_unlock` and `encryption_retry` still waiting get
/// `NotConnected` (`NotSignedIn` once signed out).
pub(super) fn stop(actor: &mut Actor) {
    let st = &mut actor.e2e;
    let had = stop_running(st);
    if had {
        actor.ws.set_e2e(None);
        tracing::debug!(server = %actor.sid, "end-to-end encryption stopped");
    }
    let st = &mut actor.e2e;
    if let Some((_, t)) = st.settings_fetch.take() {
        t.abort();
    }
    st.rev += 1;
    st.settings = None;
    st.start_failures = 0;
    st.manual_retry_only = false;
    st.starts_queued = 0;
    st.starts_done = 0;
    st.auto_start = None;
    st.settings_failures = 0;
    let waiters = std::mem::take(&mut st.retry_waiters);
    let unlocks = std::mem::take(&mut st.unlocks);
    let e = gone(actor);
    for (_, reply) in waiters {
        answer(actor, reply, Err(e.clone()));
    }
    for u in unlocks {
        answer(actor, u.reply, Err(e.clone()));
    }
}

/// Whether a manager runs (a sign-out stops it before it marks the
/// secrets).
pub(super) fn is_running(actor: &Actor) -> bool {
    actor.e2e.running.is_some()
}

/// Stops the running manager and its tasks, and aborts the unlocks (their
/// passphrases are dropped with them); whether a manager ran. No await, no
/// log: also the actor's destructor.
fn stop_running(st: &mut E2eState) -> bool {
    if let Some(t) = st.retry.take() {
        t.abort();
    }
    for u in &st.unlocks {
        u.task.abort();
    }
    let Some(r) = st.running.take() else {
        return false;
    };
    // The event that says so may still be on its way, and is dropped then.
    if matches!(r.mgr.account_state(), AccountE2eState::EnterPassword { .. }) {
        st.shown.forget_refusals();
    }
    r.mgr.stop();
    for t in r.tasks {
        t.abort();
    }
    // Quote fetches are traffic of the session: they end with it.
    for t in std::mem::take(&mut st.quotes).tasks {
        t.abort();
    }
    st.generation += 1;
    true
}

/// The actor ends: the manager stops (its store is the core's `Arc`; no
/// foreign object is dropped here); the callers still waiting get
/// `AccountStopped` (their replies go with the actor).
pub(super) fn on_drop(st: &mut E2eState) {
    stop_running(st);
    if let Some((_, t)) = st.settings_fetch.take() {
        t.abort();
    }
}

/// The error of a call made while no manager runs.
fn gone(actor: &Actor) -> FfiError {
    if actor.is_signed_in() {
        FfiError::NotConnected
    } else {
        FfiError::NotSignedIn
    }
}

/// The running manager, or why a call cannot be made now.
fn manager(actor: &Actor) -> Result<E2eManager, FfiError> {
    actor
        .e2e
        .running
        .as_ref()
        .map(|r| r.mgr.clone())
        .ok_or_else(|| gone(actor))
}

fn not_waiting() -> FfiError {
    FfiError::Refused {
        refusal: Refusal::EncryptionNotWaiting,
    }
}

/// A failure as an error of a call: its kind, never the error's text.
fn failure_error(kind: E2eFailureKind) -> FfiError {
    match kind {
        E2eFailureKind::Network => FfiError::Network {
            reason: "the server could not be reached".to_owned(),
        },
        E2eFailureKind::Server => FfiError::Server {
            reason: "the server did not accept the request".to_owned(),
        },
        E2eFailureKind::Storage => FfiError::internal("the secure storage failed"),
        E2eFailureKind::KeysUnusable => FfiError::internal("the encryption keys cannot be used"),
        E2eFailureKind::Internal => FfiError::internal("end-to-end encryption failed"),
    }
}

fn key_result(r: Result<(), KeyError>) -> Result<(), FfiError> {
    match r {
        Ok(()) => Ok(()),
        Err(KeyError::WrongPassphrase) => Err(FfiError::Refused {
            refusal: Refusal::EncryptionPassphraseWrong,
        }),
        Err(KeyError::NotWaiting) => Err(not_waiting()),
        Err(KeyError::Cancelled) => Err(FfiError::Cancelled),
        Err(KeyError::Failed(kind)) => Err(failure_error(kind)),
    }
}

/// A call that needs the snapshot's encryption to be `want`: the running
/// manager, or why not (the calls agree with the snapshot, [`encryption`]).
fn manager_in(actor: &Actor, want: fn(&Encryption) -> bool) -> Result<E2eManager, FfiError> {
    let mgr = manager(actor)?;
    if !want(&encryption(actor)) {
        return Err(not_waiting());
    }
    Ok(mgr)
}

pub(super) fn handle(actor: &mut Actor, cmd: E2eCmd) {
    match cmd {
        E2eCmd::Unlock { passphrase, reply } => {
            let mgr = match manager_in(actor, |e| matches!(e, Encryption::PassphraseNeeded { .. }))
            {
                Ok(m) => m,
                Err(e) => return answer(actor, reply, Err(e)),
            };
            let (tx, generation) = (actor.done_tx.clone(), actor.e2e.generation);
            actor.e2e.next_unlock += 1;
            let id = actor.e2e.next_unlock;
            // A task of its own: a caller that leaves never stops it; a stop
            // of the manager aborts it (and answers the caller).
            let task = tokio::spawn(async move {
                let result = mgr.submit_password(&passphrase).await;
                drop(passphrase);
                let result = result.map_err(KeyError::from);
                let _ = tx.send(Done::E2e(E2eDone::Unlocked {
                    generation,
                    id,
                    result,
                }));
            });
            actor.e2e.unlocks.push(PendingUnlock {
                id,
                task: task.abort_handle(),
                reply,
            });
        }
        E2eCmd::Passphrase { reply } => {
            let r = manager_in(actor, |e| *e == Encryption::PassphraseToSave).and_then(|mgr| {
                mgr.pending_passphrase()
                    .map(|p| p.as_str().to_owned())
                    .ok_or_else(not_waiting)
            });
            answer(actor, reply, r);
        }
        E2eCmd::Saved { reply } => {
            let mgr = match manager_in(actor, |e| *e == Encryption::PassphraseToSave) {
                Ok(m) => m,
                Err(e) => return answer(actor, reply, Err(e)),
            };
            let tx = actor.done_tx.clone();
            tokio::spawn(async move {
                let result = mgr.confirm_passphrase_saved().await.map_err(KeyError::from);
                let _ = tx.send(Done::E2e(E2eDone::Saved { result, reply }));
            });
        }
        E2eCmd::Retry { reply } => {
            if let Err(e) = manager_in(actor, |e| matches!(e, Encryption::Failed { .. })) {
                return answer(actor, reply, Err(e));
            }
            match start_now(actor) {
                Some(n) => actor.e2e.retry_waiters.push((n, reply)),
                None => answer(actor, reply, Err(failure_error(E2eFailureKind::Internal))),
            }
        }
        E2eCmd::Pending { reply } => pending(actor, reply),
        E2eCmd::Keys(cmd) => keys::handle(actor, cmd),
        E2eCmd::FileKeyMissing(owner) => files::key_missing(actor, owner),
    }
}

/// `encryption_pending_passphrase`: whether a passphrase that the removal
/// of the server would delete waits to be saved. Signed in, the passphrase
/// the manager holds answers at once; otherwise (and in every phase) the
/// stored entries of the users the removal deletes
/// (`signout::removal_passphrase_users`: the saved or signed-in user and
/// every kept one); `false` when there is none. Each read on a blocking
/// thread, in a task of its own; a read error counts as waiting, so that
/// the host warns.
fn pending(actor: &mut Actor, reply: Reply<bool>) {
    if actor.is_signed_in() {
        let in_memory = actor
            .e2e
            .running
            .as_ref()
            .and_then(|r| r.mgr.pending_passphrase());
        // Without a passphrase in memory the stored entries decide (as the
        // desktop's sign-out check), whatever state the manager is in.
        if let PendingPassphrase::Waiting(_) =
            status::pending_passphrase::<_, SecretError>(in_memory, None)
        {
            return answer(actor, reply, Ok(true));
        }
    }
    let sid = &actor.sid;
    let mut uids: Vec<String> = actor
        .with_app(|app| {
            app.config
                .read(|c| {
                    c.server(sid)
                        .map(super::signout::removal_passphrase_users)
                        .unwrap_or_default()
                })
                .unwrap_or_default()
        })
        .unwrap_or_default();
    if let Some(c) = &actor.credentials
        && !uids.contains(&c.user_id)
    {
        uids.push(c.user_id.clone());
    }
    if uids.is_empty() {
        return answer(actor, reply, Ok(false));
    }
    let store = actor.with_app(|app| app.secrets.store()).flatten();
    // Not open, or the platform store failed and secrets are kept in memory
    // meanwhile: the entry cannot be read, so it counts as waiting.
    let Some(store) = store.filter(|s| !matches!(s.backend(), SecretBackend::MemoryForced)) else {
        return answer(actor, reply, Ok(true));
    };
    let store: Arc<dyn SecretStore> = store;
    let secrets: Vec<E2eSecrets> = uids
        .iter()
        .map(|uid| E2eSecrets::new(store.clone(), &actor.sid, uid))
        .collect();
    tokio::spawn(async move {
        for s in secrets {
            let stored = s.pending_passphrase().await;
            if !matches!(
                status::pending_passphrase(None, Some(stored)),
                PendingPassphrase::None
            ) {
                let _ = reply.send(Ok(true));
                return;
            }
        }
        let _ = reply.send(Ok(false));
    });
}

pub(super) fn done(actor: &mut Actor, done: E2eDone) {
    match done {
        E2eDone::Started {
            generation,
            failure,
        } => {
            if generation != actor.e2e.generation {
                return;
            }
            started(actor, failure);
        }
        // The account's state is read from the manager when it is
        // published; what may decrypt now is processed again in this batch:
        // every room with encrypted messages after a change of the
        // account's state (or lost events), a room after its keys changed.
        E2eDone::Event { generation, event } => {
            if generation != actor.e2e.generation {
                return;
            }
            let st = &mut actor.e2e;
            st.rev += 1;
            st.shown.keys_changed();
            match event {
                Some(E2eEvent::AccountState(state)) => {
                    // Also when no row waits for a pass.
                    if matches!(state, AccountE2eState::EnterPassword { .. }) {
                        st.shown.forget_refusals();
                    }
                    st.all = true;
                }
                None => st.all = true,
                Some(E2eEvent::RoomState { rid, .. } | E2eEvent::KeysChanged { rid, .. }) => {
                    st.waiting.insert(rid);
                }
            }
        }
        E2eDone::Quote {
            generation,
            id,
            result,
        } => {
            if generation == actor.e2e.generation {
                quote_fetched(actor, id, *result);
            }
        }
        E2eDone::Unlocked {
            generation,
            id,
            result,
        } => {
            // Not there: the stop that aborted it answered its caller.
            let Some(i) = actor.e2e.unlocks.iter().position(|u| u.id == id) else {
                return;
            };
            let u = actor.e2e.unlocks.swap_remove(i);
            let r = if generation == actor.e2e.generation {
                key_result(result)
            } else {
                Err(gone(actor))
            };
            answer(actor, u.reply, r);
        }
        E2eDone::Saved { result, reply } => answer(actor, reply, key_result(result)),
        E2eDone::WorkerEnded { generation } => {
            if generation != actor.e2e.generation {
                return;
            }
            // No start will end any more: the retries waiting fail now, and
            // later ones at once (`queue_start`).
            actor.e2e.auto_start = None;
            tracing::warn!(server = %actor.sid, "the end-to-end encryption worker ended");
            for (_, reply) in std::mem::take(&mut actor.e2e.retry_waiters) {
                answer(actor, reply, Err(failure_error(E2eFailureKind::Internal)));
            }
        }
        E2eDone::AutoRetry { generation } => {
            if generation != actor.e2e.generation {
                return;
            }
            actor.e2e.retry = None;
            let failed = actor
                .e2e
                .running
                .as_ref()
                .is_some_and(|r| matches!(r.mgr.account_state(), AccountE2eState::Error(_)));
            if failed && !actor.e2e.manual_retry_only {
                actor.e2e.auto_start = queue_start(actor);
            }
        }
        E2eDone::Settings { epoch, seq, result } => {
            // Only the fetch whose handle is kept: a stale one (it finished
            // as it was aborted) neither clears a newer one's handle nor
            // counts.
            if actor.e2e.settings_fetch.as_ref().map(|(s, _)| *s) != Some(seq) {
                return;
            }
            actor.e2e.settings_fetch = None;
            if epoch != actor.epoch {
                return;
            }
            match result {
                Ok(list) => {
                    for setting in list {
                        actor
                            .ws
                            .apply_setting(rustket_core::Change::Updated, setting);
                    }
                    if E2eSettings::loaded(actor.ws.settings()) {
                        actor.e2e.settings_failures = 0;
                    } else {
                        // The server answered without them: it does not
                        // publish them, asked again in the next workspace.
                        actor.e2e.settings_absent = Some(actor.epoch);
                        actor.e2e.rev += 1;
                    }
                }
                Err(_) => {
                    tracing::debug!(server = %actor.sid, "E2E settings not available");
                    actor.e2e.settings_failures = actor.e2e.settings_failures.saturating_add(1);
                }
            }
        }
        E2eDone::Keys(done) => keys::done(actor, done),
    }
}

/// A start ended: a failure is retried with backoff unless the secret store
/// failed; one that found encryption off and no key forgets the refusals; the
/// `encryption_retry` callers of the starts done are answered.
fn started(actor: &mut Actor, failure: Option<StartFailure>) {
    actor.e2e.starts_done += 1;
    actor.e2e.rev += 1;
    let failed = actor
        .e2e
        .running
        .as_ref()
        .is_some_and(|r| matches!(r.mgr.account_state(), AccountE2eState::Error(_)));
    match failure {
        Some(f) if failed => {
            tracing::warn!(server = %actor.sid, kind = ?f.kind, "end-to-end encryption failed to start");
            actor.e2e.manual_retry_only = !f.auto_retry;
            if f.auto_retry {
                schedule_retry(actor);
            }
        }
        Some(_) => {}
        None => {
            actor.e2e.start_failures = 0;
            actor.e2e.manual_retry_only = false;
            let st = &mut actor.e2e;
            // Encryption is off and no key is here: none is to come.
            if (st.running.as_ref())
                .is_some_and(|r| r.mgr.account_state() == AccountE2eState::Disabled)
            {
                st.shown.forget_refusals();
                st.shown.keys_changed();
                st.all = true;
            }
        }
    }
    let done = actor.e2e.starts_done;
    let (ready, waiting): (Vec<_>, Vec<_>) = std::mem::take(&mut actor.e2e.retry_waiters)
        .into_iter()
        .partition(|(n, _)| *n <= done);
    actor.e2e.retry_waiters = waiting;
    for (_, reply) in ready {
        answer(actor, reply, Ok(()));
    }
}

fn schedule_retry(actor: &mut Actor) {
    if actor.e2e.retry.is_some() {
        return;
    }
    let delay = backoff(actor.e2e.start_failures);
    actor.e2e.start_failures = actor.e2e.start_failures.saturating_add(1);
    let (tx, generation) = (actor.done_tx.clone(), actor.e2e.generation);
    let timer = actor.timers.spawn(async move {
        tokio::time::sleep(delay).await;
        let _ = tx.send(Done::E2e(E2eDone::AutoRetry { generation }));
    });
    actor.e2e.retry = Some(timer);
}

/// While the E2E settings are unknown (`settings.public` failed during the
/// load, or the server does not publish them) and a manager runs, they are
/// fetched again with the desktop's backoff over the session's client.
fn fetch_settings(actor: &mut Actor) {
    if actor.e2e.running.is_none()
        || actor.e2e.settings_fetch.is_some()
        || settings_absent(actor)
        || E2eSettings::loaded(actor.ws.settings())
    {
        return;
    }
    let Some(rest) = actor.session.handle.as_ref().map(|h| h.rest().clone()) else {
        return;
    };
    let delay = backoff(actor.e2e.settings_failures);
    let (tx, epoch) = (actor.done_tx.clone(), actor.epoch);
    actor.e2e.settings_seq += 1;
    let seq = actor.e2e.settings_seq;
    let task = tokio::spawn(async move {
        tokio::time::sleep(delay).await;
        let result = rest.settings_public_by_ids(&E2E_SETTING_IDS).await;
        let _ = tx.send(Done::E2e(E2eDone::Settings { epoch, seq, result }));
    });
    actor.e2e.settings_fetch = Some((seq, task.abort_handle()));
}

/// The server answered the settings' fetch of this workspace without
/// `E2E_Enable`.
fn settings_absent(actor: &Actor) -> bool {
    actor.e2e.settings_absent == Some(actor.epoch)
}

/// The manager's worker: takes its inputs in order and awaits the manager.
async fn work(
    mgr: E2eManager,
    mut rx: mpsc::UnboundedReceiver<Input>,
    tx: mpsc::UnboundedSender<Done>,
    generation: u64,
) {
    // Says so when the worker ends, also by a panic (an abort's is stale).
    let _ended = WorkerEnd {
        tx: tx.clone(),
        generation,
    };
    while let Some(input) = rx.recv().await {
        match input {
            Input::Load(rooms, subs) => mgr.load(&rooms, &subs).await,
            Input::Start => {
                let failure = mgr.start().await.err().map(|e| StartFailure {
                    kind: e.failure_kind(),
                    auto_retry: !matches!(e, E2eManagerError::Secret(_)),
                });
                let _ = tx.send(Done::E2e(E2eDone::Started {
                    generation,
                    failure,
                }));
            }
            Input::Room(r) => mgr.update_room(&r).await,
            Input::Sub(s) => mgr.update_subscription(&s).await,
            Input::Forget(rid) => {
                let room = Room {
                    id: rid,
                    t: RoomType::Private,
                    ..Default::default()
                };
                mgr.handle_event(&SessionEvent::RoomChanged {
                    kind: ChangeKind::Removed,
                    room: Box::new(room),
                })
                .await;
            }
            Input::Event(ev) => {
                mgr.handle_event(&ev).await;
            }
            Input::Settings(s) => mgr.set_settings(s),
        }
    }
}

/// Posts [`E2eDone::WorkerEnded`] when dropped.
struct WorkerEnd {
    tx: mpsc::UnboundedSender<Done>,
    generation: u64,
}

impl Drop for WorkerEnd {
    fn drop(&mut self) {
        let generation = self.generation;
        let _ = self.tx.send(Done::E2e(E2eDone::WorkerEnded { generation }));
    }
}

/// Forwards the manager's events to the actor (which then publishes).
async fn forward(
    mut events: tokio::sync::broadcast::Receiver<E2eEvent>,
    tx: mpsc::UnboundedSender<Done>,
    generation: u64,
) {
    use tokio::sync::broadcast::error::RecvError;
    loop {
        let event = match events.recv().await {
            Ok(e) => Some(e),
            Err(RecvError::Lagged(_)) => None,
            Err(RecvError::Closed) => return,
        };
        if tx
            .send(Done::E2e(E2eDone::Event { generation, event }))
            .is_err()
        {
            return;
        }
    }
}

/// What the account knows of the server's `E2E_Enable`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SettingSeen {
    /// Not loaded yet (asked again while a manager runs).
    Unknown,
    On,
    /// Off, or the server answered without it (it does not publish it).
    Off,
}

/// The account's encryption as the snapshot shows it; the calls agree
/// with it ([`manager_in`]).
pub(super) fn encryption(actor: &Actor) -> Encryption {
    if !actor.is_signed_in() {
        return Encryption::Off;
    }
    let setting = if E2eSettings::loaded(actor.ws.settings()) {
        if E2eSettings::from_settings(actor.ws.settings()).enabled {
            SettingSeen::On
        } else {
            SettingSeen::Off
        }
    } else if settings_absent(actor) {
        SettingSeen::Off
    } else {
        SettingSeen::Unknown
    };
    let state = actor
        .e2e
        .running
        .as_ref()
        .map(|r| r.mgr.account_state_with_failure());
    let (state, kind) = match &state {
        Some((s, k)) => (Some(s), *k),
        None => (None, None),
    };
    encryption_of(state, kind, setting, actor.e2e.retrying())
}

/// The snapshot's encryption for the manager's `state` (`None`: no
/// manager) and what is known of `E2E_Enable`. Where the setting is off the
/// mapping follows the desktop's banner (`e2e::status::banner`): keys held
/// show `ReadOnly` (its "disabled by the administrator"), nothing else is
/// asked of the person (`Off`). A manager past `Disabled` with the setting
/// unknown does not occur (it starts loading keys only with the setting
/// on): shown as with it on.
fn encryption_of(
    state: Option<&AccountE2eState>,
    kind: Option<E2eFailureKind>,
    setting: SettingSeen,
    retrying: bool,
) -> Encryption {
    let off = setting == SettingSeen::Off;
    let Some(state) = state else {
        return if off {
            Encryption::Off
        } else {
            Encryption::Loading
        };
    };
    match state {
        AccountE2eState::Disabled if off => Encryption::Off,
        AccountE2eState::Disabled | AccountE2eState::LoadingKeys => Encryption::Loading,
        AccountE2eState::DisabledReadOnly => Encryption::ReadOnly,
        AccountE2eState::EnterPassword { .. } if off => Encryption::Off,
        AccountE2eState::EnterPassword { failed } => Encryption::PassphraseNeeded {
            last_wrong: *failed,
        },
        AccountE2eState::SavePassword | AccountE2eState::Ready if off => Encryption::ReadOnly,
        AccountE2eState::SavePassword => Encryption::PassphraseToSave,
        AccountE2eState::Ready => Encryption::Ready,
        AccountE2eState::Error(_) if off => Encryption::Off,
        AccountE2eState::Error(_) => Encryption::Failed {
            failure: match kind.unwrap_or(E2eFailureKind::Internal) {
                E2eFailureKind::Network => EncryptionFailure::Network,
                E2eFailureKind::Server => EncryptionFailure::Server,
                E2eFailureKind::Storage => EncryptionFailure::Storage,
                E2eFailureKind::KeysUnusable => EncryptionFailure::KeysUnusable,
                E2eFailureKind::Internal => EncryptionFailure::Internal,
            },
            retrying,
        },
    }
}

/// Whether the snapshot warns of an unprotected connection.
pub(super) fn insecure(actor: &Actor, encryption: Encryption) -> bool {
    encryption != Encryption::Off && insecure_url(&actor.url)
}

/// For the facade's own tests (Rust only, not exported to the apps).
impl Account {
    /// How many rooms the passes that decrypt shown messages have visited
    /// so far because the rooms waited for one (fetched quotes, keys), not
    /// because the batch changed them. A pass costs at most one decryption
    /// per message of a room it visits.
    #[doc(hidden)]
    pub fn encrypted_room_revisits_for_tests(&self) -> u64 {
        self.shared.e2e_room_revisits.load(Ordering::Relaxed)
    }
}

#[uniffi::export]
impl Account {
    /// Unlocks the account's encryption keys with the person's encryption
    /// passphrase, while `AccountSnapshot.encryption` is `PassphraseNeeded`.
    /// Returns once the keys are unlocked and `state()` shows `Ready`. A
    /// wrong passphrase is `Refused { EncryptionPassphraseWrong }`, with the
    /// state already `PassphraseNeeded { last_wrong: true }`. In another
    /// state `Refused { EncryptionNotWaiting }`; `NotSignedIn`; `NotConnected`
    /// while no session runs (suspended, offline, starting), and when the
    /// session stopped meanwhile (the unlock is abandoned with its
    /// passphrase; `NotSignedIn` after a sign-out): ask again once it is
    /// back; `Network`, `Server` or `Internal` when the unlock failed
    /// otherwise (fixed texts). The unlock runs to its end even when the
    /// caller stops waiting. The passphrase is never stored, logged or shown.
    pub async fn encryption_unlock(&self, passphrase: String) -> Result<(), FfiError> {
        let passphrase = Zeroizing::new(passphrase);
        self.ask(|reply| Cmd::E2e(E2eCmd::Unlock { passphrase, reply }))
            .await
    }

    /// The passphrase generated for the person's new keys, while
    /// `AccountSnapshot.encryption` is `PassphraseToSave`: show it once for
    /// the person to save, keep it only while it is shown, and copy it only
    /// as sensitive. `Refused { EncryptionNotWaiting }` in another state
    /// (also `ReadOnly`, where a passphrase may wait but is not offered);
    /// `NotSignedIn`; `NotConnected` while no session runs.
    pub async fn encryption_passphrase(&self) -> Result<String, FfiError> {
        self.ask(|reply| Cmd::E2e(E2eCmd::Passphrase { reply }))
            .await
    }

    /// The person saved the generated passphrase: this device forgets it
    /// and the state becomes `Ready`. Returns once `state()` shows it.
    /// `Refused { EncryptionNotWaiting }` unless the state is
    /// `PassphraseToSave`; `NotSignedIn`; `NotConnected`; `Internal` when
    /// the secure storage could not delete it (the state stays). Runs to
    /// its end, and answers by its outcome, even when the caller stops
    /// waiting or the session stops meanwhile.
    pub async fn encryption_passphrase_saved(&self) -> Result<(), FfiError> {
        self.ask(|reply| Cmd::E2e(E2eCmd::Saved { reply })).await
    }

    /// Loads the keys again after `Failed`: returns once that attempt ended
    /// and `state()` shows how (`Failed` again, or the state it reached).
    /// It runs at once in place of a scheduled one, and an attempt that
    /// already runs by itself is not doubled.
    /// `Refused { EncryptionNotWaiting }` in another state; `NotSignedIn`;
    /// `NotConnected` while no session runs (also when the session stops
    /// before the attempt ended); `Internal` when the keys' worker ended.
    pub async fn encryption_retry(&self) -> Result<(), FfiError> {
        self.ask(|reply| Cmd::E2e(E2eCmd::Retry { reply })).await
    }

    /// Whether a generated passphrase still waits to be saved: ask before
    /// `logout` or `Rustket.remove_server`, which delete it with the keys
    /// (warn first, and show it with `encryption_passphrase` while the state
    /// is `PassphraseToSave`). In every phase it covers everything the
    /// removal of the server deletes: the signed-in or saved user's (from
    /// the keys in memory while signed in, else the device's secure
    /// storage) and those a sign-out the server ended or another user's
    /// sign-in kept, so after a sign-out it may still be `true` for a kept
    /// user; `false` when there is none. `true` when an entry cannot be read.
    pub async fn encryption_pending_passphrase(&self) -> Result<bool, FfiError> {
        self.ask(|reply| Cmd::E2e(E2eCmd::Pending { reply })).await
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use rustket_core::e2e::shown::State;
    use rustket_core::secrets::{MemoryStore, SecretBackend};

    fn guarded() -> (GuardedStore, Arc<AtomicU64>, Arc<tokio::sync::Mutex<()>>) {
        let store = Arc::new(SwitchableStore::new(
            Box::new(MemoryStore::new()),
            SecretBackend::Memory,
            None,
        ));
        let (signouts, writes) = (Arc::new(AtomicU64::new(3)), Arc::default());
        let g = GuardedStore::new(store, Arc::clone(&writes), signouts.clone());
        (g, signouts, writes)
    }

    /// A write after a sign-out since the store was made stores nothing and
    /// a delete deletes nothing (the entry may be a later session's: the
    /// sign-out's marks delete what it must); reads still pass. Before the
    /// sign-out a delete deletes.
    #[test]
    fn a_write_after_a_sign_out_is_refused() {
        let (g, signouts, _) = guarded();
        g.set("k", "v1").unwrap();
        g.set("gone", "v0").unwrap();
        g.delete("gone").unwrap();
        assert_eq!(g.get("gone").unwrap(), None);
        assert_eq!(g.get("k").unwrap().as_deref(), Some("v1"));
        signouts.fetch_add(1, Ordering::SeqCst);
        assert!(g.set("k2", "v2").is_err());
        assert_eq!(g.get("k2").unwrap(), None);
        g.delete("k").unwrap();
        assert_eq!(g.get("k").unwrap().as_deref(), Some("v1"));
    }

    /// A write waits while `secret_writes` is held (a purge reading its list
    /// and deleting), and a sign-out counted meanwhile refuses it.
    #[test]
    fn a_write_waits_for_the_purge_and_sees_its_sign_out() {
        let (g, signouts, writes) = guarded();
        let held = writes.clone().try_lock_owned().unwrap();
        let g = Arc::new(g);
        let writer = {
            let g = g.clone();
            std::thread::spawn(move || g.set("k", "v"))
        };
        // A fixed wait only bounds the window in which the write must not
        // happen.
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(g.get("k").unwrap(), None, "written past the lock");
        signouts.fetch_add(1, Ordering::SeqCst);
        drop(held);
        assert!(writer.join().unwrap().is_err());
        assert_eq!(g.get("k").unwrap(), None);
    }

    use super::super::actor::tests::{app, bare_actor};
    use rustket_core::ServerId;
    use tokio::sync::oneshot;

    /// A bare actor of server `url` (not running), signed out.
    fn actor_at(url: &str) -> (Actor, Arc<crate::Rustket>) {
        let (rk, app, _listener) = app();
        let (actor, _cmds) = bare_actor(&app, ServerId::new_random(), url);
        (actor, rk)
    }

    /// Gives `actor` a manager whose worker is `alive` or ended; returns
    /// the worker's input when alive.
    fn with_manager(actor: &mut Actor, alive: bool) -> Option<mpsc::UnboundedReceiver<Input>> {
        let rt = crate::runtime::runtime().unwrap();
        let _rt = rt.enter();
        let rest = rocketchat::RestClient::new(
            actor.url.clone(),
            &rustket_core::session::tls_for(&[]).unwrap(),
        )
        .unwrap();
        let store: Arc<dyn SecretStore> = Arc::new(MemoryStore::new());
        let mgr = E2eManager::new(
            rest,
            store,
            &actor.sid,
            "u1",
            E2eSettings::default(),
            E2eConfig::default(),
        );
        let (input, rx) = mpsc::unbounded_channel();
        let tasks = [
            rt.spawn(async {}).abort_handle(),
            rt.spawn(async {}).abort_handle(),
        ];
        actor.e2e.running = Some(Running {
            mgr,
            input,
            tasks,
            session: actor.session.generation,
        });
        alive.then_some(rx)
    }

    /// The table of the snapshot's encryption: every manager state under
    /// each knowledge of `E2E_Enable` (keys held: `DisabledReadOnly`,
    /// `SavePassword`, `Ready`). Off follows the desktop's banner.
    #[test]
    fn encryption_follows_the_state_and_the_setting() {
        use AccountE2eState as S;
        use Encryption as E;
        use SettingSeen::{Off, On, Unknown};
        let failed = E::Failed {
            failure: EncryptionFailure::Server,
            retrying: true,
        };
        let need = E::PassphraseNeeded { last_wrong: true };
        let rows: [(Option<S>, [E; 3]); 9] = [
            (None, [E::Loading, E::Loading, E::Off]),
            (Some(S::Disabled), [E::Loading, E::Loading, E::Off]),
            (
                Some(S::DisabledReadOnly),
                [E::ReadOnly, E::ReadOnly, E::ReadOnly],
            ),
            (Some(S::LoadingKeys), [E::Loading, E::Loading, E::Loading]),
            (
                Some(S::EnterPassword { failed: true }),
                [need, need, E::Off],
            ),
            (
                Some(S::SavePassword),
                [E::PassphraseToSave, E::PassphraseToSave, E::ReadOnly],
            ),
            (Some(S::Ready), [E::Ready, E::Ready, E::ReadOnly]),
            (Some(S::Error("x".into())), [failed, failed, E::Off]),
            (Some(S::Error(String::new())), [failed, failed, E::Off]),
        ];
        for (state, want) in rows {
            for (setting, want) in [Unknown, On, Off].into_iter().zip(want) {
                let got =
                    encryption_of(state.as_ref(), Some(E2eFailureKind::Server), setting, true);
                assert_eq!(got, want, "{state:?} with {setting:?}");
            }
        }
    }

    /// `insecure` warns of a plain `http` server that is not this device,
    /// and only while encryption is not off.
    #[test]
    fn insecure_is_plain_http_to_another_host() {
        for (url, want) in [
            ("http://chat.example.com", true),
            ("https://chat.example.com", false),
            ("http://127.0.0.1:3000", false),
            ("http://localhost:3000", false),
        ] {
            let (actor, _rk) = actor_at(url);
            assert_eq!(insecure(&actor, Encryption::Ready), want, "{url}");
            assert_eq!(
                insecure(&actor, Encryption::PassphraseNeeded { last_wrong: false }),
                want,
                "{url}"
            );
            assert!(!insecure(&actor, Encryption::Off), "{url}");
        }
    }

    /// The answers of `encryption_unlock` and `encryption_passphrase_saved`
    /// wait for the batch's publish: nothing reaches the caller while the
    /// result is handled, both do once the batch is published.
    #[test]
    fn unlock_and_saved_are_answered_after_the_publish() {
        let (mut actor, _rk) = actor_at("http://127.0.0.1:1");
        let rt = crate::runtime::runtime().unwrap();
        let _rt = rt.enter();
        let (reply, mut unlocked) = oneshot::channel();
        actor.e2e.unlocks.push(PendingUnlock {
            id: 7,
            task: rt.spawn(async {}).abort_handle(),
            reply,
        });
        let generation = actor.e2e.generation;
        done(
            &mut actor,
            E2eDone::Unlocked {
                generation,
                id: 7,
                result: Ok(()),
            },
        );
        let (reply, mut saved) = oneshot::channel();
        done(
            &mut actor,
            E2eDone::Saved {
                result: Ok(()),
                reply,
            },
        );
        assert!(unlocked.try_recv().is_err(), "answered before the publish");
        assert!(saved.try_recv().is_err(), "answered before the publish");
        assert!(actor.shared.state.get().is_none());
        actor.after_batch();
        assert!(actor.shared.state.get().is_some(), "no state published");
        assert_eq!(unlocked.try_recv(), Ok(Ok(())));
        assert_eq!(saved.try_recv(), Ok(Ok(())));
    }

    /// A stop aborts a running unlock (its passphrase goes with the task)
    /// and answers its caller; its late result answers nobody.
    #[test]
    fn a_stop_aborts_the_unlock_and_answers_it() {
        let (mut actor, _rk) = actor_at("http://127.0.0.1:1");
        let rt = crate::runtime::runtime().unwrap();
        let _rt = rt.enter();
        let passphrase = Zeroizing::new("p".to_owned());
        let task = rt.spawn(async move {
            std::future::pending::<()>().await;
            drop(passphrase);
        });
        let (reply, mut answer_rx) = oneshot::channel();
        actor.e2e.unlocks.push(PendingUnlock {
            id: 1,
            task: task.abort_handle(),
            reply,
        });
        stop(&mut actor);
        super::super::rooms::flush(&mut actor);
        assert_eq!(answer_rx.try_recv(), Ok(Err(FfiError::NotSignedIn)));
        let joined =
            rt.block_on(async { tokio::time::timeout(Duration::from_secs(10), task).await });
        assert!(joined.unwrap().unwrap_err().is_cancelled());
        let generation = actor.e2e.generation;
        done(
            &mut actor,
            E2eDone::Unlocked {
                generation,
                id: 1,
                result: Ok(()),
            },
        );
        assert!(actor.e2e.unlocks.is_empty());
    }

    /// The interop key pair, its backup and a room key wrapped for it.
    fn interop() -> serde_json::Value {
        serde_json::from_str(include_str!(
            "../../../rocketchat/tests/fixtures/e2e/webcrypto_interop.json"
        ))
        .unwrap()
    }

    /// A manager of `u1` that talks to `url`, not started.
    fn manager_at(
        actor: &Actor,
        url: &str,
        store: Arc<MemoryStore>,
        settings: E2eSettings,
    ) -> E2eManager {
        let tls = rustket_core::session::tls_for(&[]).unwrap();
        let url = rocketchat::ServerUrl::parse(url).unwrap();
        let rest = rocketchat::RestClient::new(url, &tls).unwrap();
        E2eManager::new(
            rest,
            store,
            &actor.sid,
            "u1",
            settings,
            E2eConfig::default(),
        )
    }

    /// An actor without a manager that remembers a refusal of the message
    /// [`lost_state`] looks at.
    fn with_refusal() -> (Actor, Arc<crate::Rustket>, Message) {
        use rocketchat::e2e::RoomKey;
        use serde_json::json;

        let keys = interop();
        let (mut actor, rk) = actor_at("http://127.0.0.1:1");
        // Read-only with the cached key: the server is not reached.
        let store = Arc::new(MemoryStore::new());
        let private = rustket_core::e2e::private_key_secret(&actor.sid, "u1");
        store
            .set(&private, keys["private_key"].as_str().unwrap())
            .unwrap();
        let rt = crate::runtime::runtime().unwrap();
        let _rt = rt.enter();
        let mgr = manager_at(&actor, "http://127.0.0.1:1", store, E2eSettings::default());
        rt.block_on(async {
            mgr.start().await.unwrap();
            let room = json!({"_id": "r1", "t": "p", "encrypted": true,
                "e2eKeyId": keys["room_kid"]});
            mgr.update_room(&serde_json::from_value(room).unwrap())
                .await;
            let sub = json!({"_id": "s1", "rid": "r1", "t": "p", "E2EKey": keys["node_wrapped"]});
            mgr.update_subscription(&serde_json::from_value(sub).unwrap())
                .await;
        });
        let sealed = RoomKey::generate()
            .encrypt_json(&json!({"msg": "lost"}))
            .unwrap();
        let raw: Message = serde_json::from_value(json!({"_id": "m1", "rid": "r1", "t": "e2e",
            "msg": "", "u": {"_id": "u2"}, "content": sealed.to_json()}))
        .unwrap();
        actor.ws.set_e2e(Some(mgr));
        assert_eq!(lost_state(&actor, &raw), Some(State::NoKey));
        actor.ws.set_e2e(None);
        assert_eq!(lost_state(&actor, &raw), Some(State::NoKey), "remembered");
        (actor, rk, raw)
    }

    /// How a fresh copy of `raw` is shown now.
    fn lost_state(actor: &Actor, raw: &Message) -> Option<State> {
        let mut list = [raw.clone()];
        let hooks = rustket_core::e2e::shown::Hooks::default();
        let shown = &actor.e2e.shown;
        shown.process_list(&actor.ws, &actor.url, &mut list, hooks);
        shown.state(&list[0])
    }

    /// The account's wait for its passphrase forgets what was refused, also
    /// when no row is looked at meanwhile.
    #[test]
    fn a_wait_for_the_passphrase_forgets_the_refusals() {
        let (mut actor, _rk, raw) = with_refusal();
        let generation = actor.e2e.generation;
        let waits = E2eEvent::AccountState(AccountE2eState::EnterPassword { failed: false });
        let event = Some(waits);
        done(&mut actor, E2eDone::Event { generation, event });
        assert_eq!(lost_state(&actor, &raw), Some(State::Locked));
    }

    /// The same when the manager is stopped before its event is handled.
    #[test]
    fn a_stop_while_the_passphrase_is_asked_for_forgets_the_refusals() {
        use std::io::{Read, Write};

        let (mut actor, _rk, raw) = with_refusal();
        // The server has keys, the device has none.
        let keys = interop();
        let body = serde_json::json!({"public_key": keys["public_key"],
            "private_key": keys["node_backup"], "success": true})
        .to_string();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for mut s in listener.incoming().flatten() {
                let (mut head, mut buf) = (Vec::new(), [0; 1024]);
                while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                    match s.read(&mut buf) {
                        Ok(n) if n > 0 => head.extend_from_slice(&buf[..n]),
                        _ => break,
                    }
                }
                let _ = write!(
                    s,
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\n\
                     content-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        let _rx = with_manager(&mut actor, true);
        let settings = E2eSettings {
            enabled: true,
            ..Default::default()
        };
        let rt = crate::runtime::runtime().unwrap();
        let _rt = rt.enter();
        let mgr = manager_at(&actor, &url, Arc::new(MemoryStore::new()), settings);
        rt.block_on(mgr.start()).unwrap();
        assert!(matches!(
            mgr.account_state(),
            AccountE2eState::EnterPassword { .. }
        ));
        actor.e2e.running.as_mut().unwrap().mgr = mgr;
        stop(&mut actor);
        assert_eq!(lost_state(&actor, &raw), Some(State::Locked));
    }

    /// A start that ends without keys (encryption off, none cached) is the
    /// last word: the row is locked, and looked at again.
    #[test]
    fn a_start_without_keys_forgets_the_refusals() {
        let (mut actor, _rk, raw) = with_refusal();
        let _rx = with_manager(&mut actor, true);
        let mgr = actor.e2e.running.as_ref().unwrap().mgr.clone();
        assert_eq!(mgr.account_state(), AccountE2eState::Disabled);
        actor.ws.set_e2e(Some(mgr));
        assert_eq!(lost_state(&actor, &raw), Some(State::NoKey), "not started");
        let (generation, epoch) = (actor.e2e.generation, actor.e2e.shown.epoch());
        actor.e2e.all = false;
        let failure = None;
        done(
            &mut actor,
            E2eDone::Started {
                generation,
                failure,
            },
        );
        assert!(actor.e2e.all && actor.e2e.shown.epoch() > epoch);
        assert_eq!(lost_state(&actor, &raw), Some(State::Locked));
    }

    /// A retry whose manager's worker has ended fails at once, and the
    /// retries waiting when it ends fail then: none waits for a start that
    /// never ends.
    #[test]
    fn a_retry_never_waits_for_an_ended_worker() {
        let (mut actor, _rk) = actor_at("http://127.0.0.1:1");
        let rx = with_manager(&mut actor, true).unwrap();
        let n = queue_start(&mut actor).unwrap();
        let (reply, mut waiting) = oneshot::channel();
        actor.e2e.retry_waiters.push((n, reply));
        drop(rx);
        assert_eq!(queue_start(&mut actor), None);
        let generation = actor.e2e.generation;
        done(&mut actor, E2eDone::WorkerEnded { generation });
        super::super::rooms::flush(&mut actor);
        assert!(matches!(
            waiting.try_recv(),
            Ok(Err(FfiError::Internal { .. }))
        ));
        assert!(actor.e2e.retry_waiters.is_empty());
        stop(&mut actor);
    }

    /// `retrying` holds from the timer to the end of the start it queued, not
    /// to that of a start before it, and never for a person's start; a worker
    /// that ended and a stop end it.
    #[test]
    fn an_automatic_retry_counts_until_its_start_ended() {
        let (mut actor, _rk) = actor_at("http://127.0.0.1:1");
        let rx = with_manager(&mut actor, true).unwrap();
        let _ = queue_start(&mut actor).unwrap();
        assert!(!actor.e2e.retrying(), "a person's start");
        actor.e2e.auto_start = queue_start(&mut actor);
        assert!(actor.e2e.retrying());
        started(&mut actor, None);
        assert!(actor.e2e.retrying(), "the start before it");
        started(&mut actor, None);
        assert!(!actor.e2e.retrying());
        actor.e2e.auto_start = queue_start(&mut actor);
        let generation = actor.e2e.generation;
        drop(rx);
        done(&mut actor, E2eDone::WorkerEnded { generation });
        assert!(!actor.e2e.retrying());
        let _rx = with_manager(&mut actor, true).unwrap();
        actor.e2e.auto_start = queue_start(&mut actor);
        assert!(actor.e2e.retrying());
        stop(&mut actor);
        assert!(!actor.e2e.retrying());
    }

    /// A person's retry starts at once in place of the timer; while an
    /// automatic attempt runs it waits for that one and starts no other.
    #[test]
    fn a_retry_takes_the_place_of_the_automatic_one() {
        let (mut actor, _rk) = actor_at("http://127.0.0.1:1");
        let mut rx = with_manager(&mut actor, true).unwrap();
        let mut starts = move || {
            let mut n = 0;
            while let Ok(input) = rx.try_recv() {
                n += usize::from(matches!(input, Input::Start));
            }
            n
        };
        let _rt = crate::runtime::runtime().unwrap().enter();
        actor.e2e.start_failures = 6;
        schedule_retry(&mut actor);
        assert!(actor.e2e.retrying());
        assert_eq!(start_now(&mut actor), Some(1));
        assert_eq!(starts(), 1, "at once");
        assert!(actor.e2e.retry.is_none(), "in place of the timer");
        assert_eq!(actor.e2e.start_failures, 0, "the pauses begin anew");
        started(&mut actor, None);

        actor.e2e.auto_start = queue_start(&mut actor);
        assert_eq!(starts(), 1);
        assert_eq!(start_now(&mut actor), Some(2));
        assert_eq!(starts(), 0, "that one is under way");
        started(&mut actor, None);
        assert_eq!(start_now(&mut actor), Some(3));
        assert_eq!(starts(), 1, "it has ended");
        stop(&mut actor);
    }

    fn api_error() -> rocketchat::Error {
        rocketchat::Error::Api {
            status: 400,
            error: None,
            error_type: None,
            message: None,
            details: None,
        }
    }

    /// Only the settings' fetch whose handle is kept counts: a stale
    /// result leaves the newer fetch's handle. An answer without
    /// `E2E_Enable` means the server does not publish it: no more fetches
    /// in this workspace.
    #[test]
    fn a_stale_settings_fetch_keeps_the_newer_one() {
        let (mut actor, _rk) = actor_at("http://127.0.0.1:1");
        let rt = crate::runtime::runtime().unwrap();
        let _rt = rt.enter();
        let newer = rt.spawn(std::future::pending::<()>());
        actor.e2e.settings_fetch = Some((2, newer.abort_handle()));
        let epoch = actor.epoch;
        done(
            &mut actor,
            E2eDone::Settings {
                epoch,
                seq: 1,
                result: Err(api_error()),
            },
        );
        assert_eq!(actor.e2e.settings_fetch.as_ref().map(|(s, _)| *s), Some(2));
        assert_eq!(actor.e2e.settings_failures, 0);
        done(
            &mut actor,
            E2eDone::Settings {
                epoch,
                seq: 2,
                result: Ok(Vec::new()),
            },
        );
        assert!(actor.e2e.settings_fetch.is_none());
        assert!(settings_absent(&actor));
        newer.abort();
    }

    fn wanted(id: &str, room: &str) -> WantedQuote {
        WantedQuote {
            id: id.to_owned(),
            rooms: vec![room.to_owned()],
        }
    }

    /// Wanted quotes wait in a bounded queue; ids an address may not carry,
    /// and ids asked within the minute, are not queued. A failed fetch
    /// queues no room and changes no epoch; fetched ones make their rooms
    /// wait once, when the queue has drained.
    #[test]
    fn quote_fetches_queue_and_revisit_once() {
        let (mut actor, _rk) = actor_at("http://127.0.0.1:1");
        // No session handle: nothing starts, everything queues.
        let _rx = with_manager(&mut actor, true);
        let mut list: Vec<WantedQuote> = (0..MAX_QUOTE_QUEUE + 10)
            .map(|i| wanted(&format!("q-{i}"), "r"))
            .collect();
        list.push(wanted(&"x".repeat(MAX_ID_LEN + 1), "r"));
        list.push(wanted("", "r"));
        fetch_quotes(&mut actor, list);
        let q = &actor.e2e.quotes;
        assert_eq!(q.queue.len(), MAX_QUOTE_QUEUE);
        assert!(q.asked.is_empty());
        assert!(!q.queued.contains_key(""));
        assert!(!q.queued.keys().any(|k| k.len() > MAX_ID_LEN));
        actor.e2e.quotes.queue.clear();
        actor.e2e.quotes.queued.clear();
        actor.e2e.quotes.tried("q-0".to_owned(), Instant::now());
        fetch_quotes(&mut actor, vec![wanted("q-0", "r")]);
        assert!(actor.e2e.quotes.queue.is_empty(), "asked again at once");

        // Three in flight: a failure, then two fetched.
        for (id, room) in [("a", "r1"), ("b", "r2"), ("c", "r3")] {
            actor
                .e2e
                .quotes
                .asked
                .insert(id.to_owned(), vec![room.to_owned()]);
        }
        let epoch = actor.e2e.shown.epoch();
        quote_fetched(&mut actor, "a".into(), Err(api_error()));
        quote_fetched(&mut actor, "b".into(), Ok(Message::default()));
        assert_eq!(actor.e2e.shown.epoch(), epoch);
        assert!(actor.e2e.waiting.is_empty(), "visited before the drain");
        quote_fetched(&mut actor, "c".into(), Ok(Message::default()));
        assert_eq!(actor.e2e.shown.epoch(), epoch + 1);
        assert_eq!(
            actor.e2e.waiting.iter().collect::<Vec<_>>(),
            ["r2", "r3"],
            "only the rooms of what was fetched"
        );
        assert!(actor.e2e.quotes.cache.contains_key("b"));
        stop(&mut actor);
    }

    fn sized(len: usize) -> Message {
        Message {
            msg: "m".repeat(len),
            ..Default::default()
        }
    }

    /// The quote cache holds at most [`MAX_QUOTE_CACHE`] messages and
    /// [`MAX_QUOTE_BYTES`] by their weight, dropping the oldest; a message
    /// heavier than the budget is not kept.
    #[test]
    fn the_quote_cache_is_bounded_by_count_and_weight() {
        let mut q = QuoteFetches::default();
        for i in 0..=MAX_QUOTE_CACHE {
            q.keep(format!("m-{i}"), sized(1));
        }
        assert_eq!(q.cache.len(), MAX_QUOTE_CACHE);
        assert!(!q.cache.contains_key("m-0"));
        assert!(q.cache.contains_key(&format!("m-{MAX_QUOTE_CACHE}")));

        let mut q = QuoteFetches::default();
        let third = MAX_QUOTE_BYTES / 6;
        for i in 0..4 {
            q.keep(format!("big-{i}"), sized(third));
        }
        assert!(q.bytes <= MAX_QUOTE_BYTES);
        assert!(!q.cache.contains_key("big-0"));
        assert!(q.cache.contains_key("big-3"));
        q.keep("huge".into(), sized(MAX_QUOTE_BYTES));
        assert!(!q.cache.contains_key("huge"));
        assert!(q.cache.contains_key("big-3"));
    }

    #[test]
    fn backoff_grows_to_five_minutes() {
        assert_eq!(backoff(0), Duration::from_secs(5));
        assert_eq!(backoff(1), Duration::from_secs(10));
        assert_eq!(backoff(30), Duration::from_secs(300));
    }

    #[test]
    fn key_errors_carry_no_text() {
        let e = KeyError::from(E2eManagerError::Rest(rocketchat::Error::Api {
            status: 400,
            error: Some("server words".into()),
            error_type: None,
            message: Some("server words".into()),
            details: None,
        }));
        assert_eq!(e, KeyError::Failed(E2eFailureKind::Server));
        let ffi = key_result(Err(e)).unwrap_err();
        assert!(!format!("{ffi:?} {ffi}").contains("server words"));
        assert_eq!(
            KeyError::from(E2eManagerError::WrongPassword),
            KeyError::WrongPassphrase
        );
    }
}
