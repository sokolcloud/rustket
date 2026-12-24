//! Offline cache glue (`rustket_core::cache`). Owner: cache agent.
//! Strings: `locales/cache.yml` (`cache.*`).
//!
//! - Opening: each logged-in server opens its cache (worker thread) as soon
//!   as its credentials are known. A workspace with no server data yet shows
//!   the cached one right away (`Workspace::apply_cached`), together with the
//!   last room and its cached messages, until the server's initial load
//!   replaces it (cached rooms the server no longer lists disappear, the
//!   server wins every tie). Automatic read marks wait for that
//!   (`Workspace::from_cache`); cached data never notifies.
//! - Writing: only data the server delivered in this session (after the
//!   initial load) is written: documents of changed areas, room entries of
//!   changed rooms and the newest messages of loaded timelines; the storage
//!   layer keeps E2E messages as ciphertext only. The sidebar's thread data
//!   (followed sets, parents rows refer to) is written at most every
//!   minute and when quitting; after a restart only rooms with replies
//!   since are loaded again (`workspace::threads`).
//! - Offline reading: while the server is unreachable (or the cache is
//!   shown), an opened room or thread without its first page gets its
//!   cached messages (`Workspace::seed_cached_messages`); the first page from
//!   the server replaces them.
//! - Outbox: pending text messages are persisted with their client ids
//!   (only those of rooms known to be unencrypted, see `docs/e2e.md`).
//!   Messages written offline, those whose send failed in passing (a broken
//!   connection, no answer, a server error) and those still sending when the
//!   app quit are sent once the server is back and the rooms are up to date:
//!   one at a time in each room, oldest first, also behind one the composer is
//!   sending (the server stamps `ts` on arrival); one written behind it goes
//!   out as soon as it is sent. A message that waits is
//!   `DeliveryState::Failed { waiting: Some(_) }`. The server rejects a second
//!   message with the same id; a failed resend checks whether the message
//!   exists, and a message that may have been delivered before is first looked
//!   up, and dropped when it was deleted meanwhile. A send still without an
//!   answer once the connection was made anew and the rooms are up to date is
//!   given up and counts as such a one (`give_up_sends`). Messages of encrypted
//!   rooms wait until the E2E manager can encrypt them (never sent as
//!   plaintext, `Workspace::is_sealed`); one that may have been delivered is
//!   looked up only then, or on the user's word. Refused ones, and those that failed
//!   too often, stay for retry (through the queue too) or discard.
//!   Uploads are not persisted: one interrupted by quitting is reported on
//!   the next start.
//! - Scheduled messages (`rustket_core::scheduled`) are outbox entries with a
//!   send time, persisted like pending ones (same rooms only) but kept out
//!   of the timelines; once due they become queued entries
//!   ([`enqueue_scheduled`]) and go out on the path above.
//! - Composer drafts (`rustket_core::cache::drafts`): given back when the
//!   cache opens and written with the outbox whenever a composer stored its
//!   text (a pause in typing, a room left, quitting), offline too, so a text
//!   is on disk as a draft or as a message, never both. Those of encrypted
//!   rooms are not kept.
//! - Cleanup: logout, a rejected token and server removal delete the
//!   server's cache; Settings → Storage clears every cache (unsent messages
//!   and drafts stay).

pub mod view;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::i18n::t;
use iced::Task;
use rocketchat::models::{Message as RcMessage, OutgoingMessage};
use rocketchat::{RcDate, RestClient};
pub use rustket_core::cache::account::cached_later;
use rustket_core::cache::account::{
    AccountCache, Epoch, OpenOutcome, Pass, PurgeJob, PurgedDirs, Restored, SeedAsk, apply_seed,
    live,
};
pub(crate) use rustket_core::cache::drafts::{plain_room, room_plaintext_on_disk};
use rustket_core::cache::{
    Batch, CacheHandle, CachedTimeline, Opened, OutboxEntry, TimelineKey, server_dir,
};
use rustket_core::e2e::OutgoingEncrypted;
use rustket_core::timeline::{DeliveryState, TimelineItem, WaitFor};
use rustket_core::workspace::{ConnectionState, DraftKey};
use rustket_core::{ServerId, Workspace};
use rustket_ui::widget::BannerKind;

use crate::app::App;
use crate::app::drafts::Lost;
use crate::e2e::outgoing::Mode;
use crate::error::Failure;
use crate::message::Message;
use crate::workspace::ServerState;

/// Longest wait for queued writes when the app quits; the tests look at what
/// was written, however busy the disk is.
const QUIT_FLUSH: Duration = Duration::from_secs(if cfg!(test) { 60 } else { 2 });
/// How far before a message's local time deletions are looked up (clock
/// differences between the client and the server).
const DELETED_LOOKBACK_MS: i64 = 15 * 60 * 1000;
/// Tries of a queued message failing in passing (network, 5xx, rate limit)
/// while connected before it is left failed: these go out with nobody
/// watching.
const MAX_SEND_TRIES: u32 = 5;

/// Longest wait an answer's `Retry-After` is given: a proxy may ask for hours.
pub(crate) const MAX_RETRY_AFTER: Duration = Duration::from_secs(600);

/// First wait of a queued message that failed in passing.
const RETRY_FIRST_MS: i64 = 15_000;
/// Longest wait for the next try once the connection was made anew.
const RETRY_RECONNECTED_MS: i64 = 3_000;
/// Rooms whose queued messages are sent at the same time by themselves (the
/// server takes five messages a second of a user).
const MAX_SENDING: usize = 4;

/// Wait before the next try of a queued message after `tries` transient
/// failures: 15 s doubling, at most 5 min (at least what a rate limit asks,
/// up to [`MAX_RETRY_AFTER`]).
pub(crate) fn retry_delay_ms(tries: u32, e: &rocketchat::Error) -> i64 {
    let backoff = (RETRY_FIRST_MS << tries.saturating_sub(1).min(5)).min(300_000);
    match e {
        rocketchat::Error::RateLimited {
            retry_after: Some(d),
            ..
        } => backoff.max(i64::try_from((*d).min(MAX_RETRY_AFTER).as_millis()).unwrap_or(i64::MAX)),
        _ => backoff,
    }
}

/// Whether a queued message whose send failed with `e` while connected
/// waits for another try, after `tries` failed tries before.
fn retries(e: &rocketchat::Error, tries: u32) -> bool {
    e.is_passing() && tries < MAX_SEND_TRIES
}

/// An outbox entry as last written: id, queued, maybe sent, error, send
/// time, a hash of the text (scheduled texts can be edited) and the
/// reactions to add once sent.
type OutboxSig = (
    String,
    bool,
    bool,
    Option<String>,
    Option<i64>,
    u64,
    Vec<String>,
);

/// App-wide cache state.
#[derive(Debug, Default)]
pub struct Caches {
    /// Base directory (`None`: caching is off, e.g. tests and snapshots).
    base: Option<PathBuf>,
    /// Bytes on disk of every server's cache (Settings → Storage).
    pub size: Option<u64>,
    pub clearing: bool,
    /// Directories the running "Clear" deletes itself (busy in `purged`
    /// until `Msg::Cleared`).
    clearing_dirs: Vec<PathBuf>,
    /// Directories busy with a deletion: none of them is opened meanwhile.
    purged: PurgedDirs,
    /// Accounts the server signed out while their cache was being opened:
    /// what it held and was not sent is told when the open arrives.
    untold: HashSet<ServerId>,
}

impl Caches {
    pub fn new(base: Option<PathBuf>) -> Self {
        Self {
            base,
            size: None,
            clearing: false,
            clearing_dirs: Vec::new(),
            purged: PurgedDirs::default(),
            untold: HashSet::new(),
        }
    }

    pub fn enabled(&self) -> bool {
        self.base.is_some()
    }
}

/// The default base directory (the binary passes it in `Flags::offline_cache`).
pub fn default_base() -> Option<PathBuf> {
    rustket_core::cache::default_base()
}

/// Per-server cache state (`ServerState::cache`).
#[derive(Debug, Default)]
pub struct ServerCache {
    /// The write, seed and open rules (`rustket_core::cache::account`).
    core: AccountCache,
    /// The persisted outbox was put back into the workspace.
    outbox_restored: bool,
    /// What the outbox looked like when last written.
    outbox_sig: Option<Vec<OutboxSig>>,
    /// Outbox ids read from disk (kept on disk while their room is not
    /// known yet).
    restored: HashSet<String>,
    /// Ids sent without an answer, also by an earlier run (possibly
    /// delivered, possibly deleted since).
    unconfirmed: HashSet<String>,
    /// Outbox ids seen so far.
    known: HashSet<String>,
    /// Outbox ids to send once the server is reachable.
    queued: HashSet<String>,
    /// Queued ids written while the message before them (its id) was being
    /// sent: once that one is sent they go out as from the composer. If it
    /// was not, they are ordinary queued ones.
    after: HashMap<String, String>,
    /// Queued ids the user wants sent now: they wait neither for `retry`
    /// nor for the realtime connection. `true`: the row said that it goes out
    /// unencrypted.
    now: HashMap<String, bool>,
    /// Outbox ids being sent by this module, with their tasks
    /// ([`abort_sends`]).
    sending: HashMap<String, iced::task::Handle>,
    /// Queued ids that came from the scheduled queue (a final failure is
    /// announced: nobody watches them go out).
    scheduled: HashSet<String>,
    /// Failures in passing per queued id.
    tries: HashMap<String, u32>,
    /// When a queued id that failed in passing is tried again (UTC ms).
    retry: HashMap<String, i64>,
    /// No queued message is sent before this (UTC ms): the rate limit.
    paused: Option<i64>,
    /// The connection (`Workspace::connection_number`) whose resync was last
    /// seen to have arrived.
    caught_up: u64,
}

impl ServerCache {
    /// Stops the running sends of queued messages of `server`: no further
    /// queued message is posted with the session's credentials ([`close`],
    /// [`purge`]). No result comes for them.
    fn abort_sends(&mut self, server: &ServerId) {
        for (id, h) in self.sending.drain() {
            h.abort();
            crate::room::composer::outbox_forget(server, &id);
        }
    }

    /// When queued message `id` may go out by itself (UTC ms).
    fn due(&self, id: &str) -> Option<i64> {
        self.retry.get(id).copied().max(self.paused)
    }

    /// A queued message was sent, dropped or given up.
    fn forget_queued(&mut self, id: &str) {
        self.queued.remove(id);
        self.after.remove(id);
        self.now.remove(id);
        self.scheduled.remove(id);
        self.tries.remove(id);
        self.retry.remove(id);
    }

    /// The next pass writes everything shown, as if nothing was written.
    fn write_all_again(&mut self) {
        self.core.rewrite_all();
        self.outbox_sig = None;
    }

    /// The open cache (searches read it).
    pub fn handle(&self) -> Option<&CacheHandle> {
        self.core.handle()
    }

    pub fn is_open(&self) -> bool {
        self.core.is_open()
    }

    /// Whether the cache is being opened for an account.
    pub fn is_opening(&self) -> bool {
        self.core.is_opening()
    }

    /// When the shown cache was written (Unix ms).
    pub fn saved_at(&self) -> Option<i64> {
        self.core.saved_at()
    }

    /// Whether the outbox (and scheduled messages) of this account are kept
    /// on disk: caching is on and opening did not fail.
    pub fn persists(&self, caches: &Caches) -> bool {
        caches.enabled() && !self.core.open_failed()
    }

    /// The composer drafts that are kept on disk.
    pub fn kept_drafts(&self, ws: &Workspace) -> HashSet<DraftKey> {
        self.core.kept_drafts(ws)
    }

    /// Whether a message waits to be sent automatically.
    pub fn is_queued(&self, id: &str) -> bool {
        self.queued.contains(id)
    }

    /// When the next queued message is tried again after a transient failure
    /// (UTC ms, after `now`), for the app's timer.
    pub fn retry_at(&self, now: i64) -> Option<i64> {
        self.queued
            .iter()
            .filter_map(|id| self.due(id))
            .filter(|at| *at > now)
            .min()
    }
}

#[derive(Debug, Clone)]
pub enum Msg {
    Opened(ServerId, String, Box<Result<Opened, String>>),
    Timeline(ServerId, TimelineKey, Epoch, Option<Box<CachedTimeline>>),
    /// A queued message was handled: server, session generation, result.
    Sent(ServerId, u64, Box<Sent>),
    Size(u64),
    /// "Clear" finished (the first error, if any).
    Cleared(Result<(), String>),
    /// A deletion of a cache directory ended (logout, removal, a late open
    /// of a purged directory).
    Deleted(PathBuf, Result<(), String>),
}

/// A queued message to send.
#[derive(Debug)]
pub struct QueuedSend {
    pub message: RcMessage,
    /// The encrypted form (encrypted rooms).
    pub enc: Option<Result<OutgoingEncrypted, rocketchat::Error>>,
    /// It may have been delivered (and deleted) before.
    pub check_deleted: bool,
    /// Sent on the user's word.
    pub by_user: bool,
}

/// What became of a queued message.
#[derive(Debug, Clone)]
pub struct Sent {
    pub id: String,
    pub rid: String,
    pub tmid: Option<String>,
    pub outcome: Outcome,
}

#[derive(Debug, Clone)]
pub enum Outcome {
    Sent(Box<RcMessage>),
    /// It was delivered before and deleted since: dropped.
    Deleted,
    Failed(Failure),
}

fn wrap(m: Msg) -> Message {
    Message::Cache(m)
}

/// The server answers (realtime up, initial load in).
pub(crate) fn online(s: &ServerState) -> bool {
    s.session.is_some()
        && s.workspace.last_sync().is_some()
        && !s.workspace.from_cache()
        && *s.workspace.connection() == ConnectionState::Connected
}

/// Pending messages hold the plaintext until they are encrypted at send
/// time, so only those of rooms known to be unencrypted are persisted, and none
/// written for an encrypted one. One that is on the disk stays while its room
/// is not known yet (the cached rooms were cleared, the initial load is not in)
/// or only may have been encrypted; a room holding a room key counts as
/// encrypted.
fn persistable(ws: &Workspace, m: &RcMessage, on_disk: bool) -> bool {
    // It is not lost by a sign, or because the memory cannot tell.
    let stays = on_disk && !ws.encryption_memory().rooms().contains(&m.rid);
    if m.is_encrypted()
        || m.e2e.is_some()
        || ws.is_sealed(&m.id)
        || (ws.asks_before_plain(&m.id) && !(stays && ws.waits_for_answer(&m.id)))
    {
        return false;
    }
    let known = if stays {
        plain_room(ws, &m.rid)
    } else {
        room_plaintext_on_disk(ws, &m.rid)
    };
    known.unwrap_or(on_disk && !live(ws))
}

/// After every update (before the changes are taken): opens the cache,
/// writes changes, persists the outbox, seeds opened timelines while
/// offline and sends queued messages once the server is back.
pub fn after_update(
    s: &mut ServerState,
    caches: &Caches,
    last_room: Option<&str>,
) -> Task<Message> {
    let Some(base) = caches.base.as_ref() else {
        // No cache: queued messages still go out.
        follow_outbox(s);
        return send_queued(s);
    };
    let user = s.credentials.as_ref().map(|c| c.user_id.clone());
    match s
        .cache
        .core
        .pass(base, &s.id, user.as_deref(), last_room, &caches.purged)
    {
        Pass::SignedOut | Pass::Opening => return Task::none(),
        Pass::Failed => {
            follow_outbox(s);
            return send_queued(s);
        }
        Pass::Open(req) => {
            // Another account (or the first pass): nothing of the old state
            // is kept, the outbox's either.
            s.cache.abort_sends(&s.id);
            let core = std::mem::take(&mut s.cache.core);
            s.cache = ServerCache {
                core,
                ..Default::default()
            };
            let sid = s.id.clone();
            let user = req.user.clone();
            return Task::perform(
                CacheHandle::open(req.dir, req.user, req.preload),
                move |r| {
                    wrap(Msg::Opened(
                        sid.clone(),
                        user.clone(),
                        Box::new(r.map_err(|e| e.to_string())),
                    ))
                },
            );
        }
        Pass::Ready { rewrote } => {
            if rewrote {
                // A dropped batch: the outbox is written again too.
                s.cache.outbox_sig = None;
            }
        }
    }
    follow_outbox(s);
    let batch = changed_batch(s);
    s.cache.core.write(batch);
    let seeds = ask_seeds(s);
    let sends = send_queued(s);
    Task::batch([seeds, sends])
}

/// Brings the queue in step with the outbox: a waiting message is in it, one
/// left for the user is not. Takes the composers' notes.
fn follow_outbox(s: &mut ServerState) {
    let notes = s.workspace.take_send_notes();
    let c = &mut s.cache;
    c.unconfirmed.extend(notes.unanswered);
    c.paused = c.paused.max(notes.not_before);
    c.after.extend(notes.after);
    for (id, plain) in notes.now {
        // The user's word starts the count again.
        c.tries.remove(&id);
        c.now.insert(id, plain);
    }
    let mut ids = HashSet::new();
    for i in s.workspace.outbox_items() {
        let id = i.message.id.as_str();
        ids.insert(id);
        if i.is_waiting() {
            if !c.queued.contains(id) {
                c.queued.insert(id.to_owned());
            }
        } else if i.is_unsent() {
            c.forget_queued(id);
        }
    }
    c.queued.retain(|id| ids.contains(id.as_str()));
    c.after.retain(|id, _| ids.contains(id.as_str()));
    c.now.retain(|id, _| ids.contains(id.as_str()));
    c.retry.retain(|id, _| ids.contains(id.as_str()));
    c.tries.retain(|id, _| ids.contains(id.as_str()));
    c.unconfirmed.retain(|id| ids.contains(id.as_str()));
}

/// What a pass writes, all of it in one transaction: a text that turns from
/// a draft into a message is never both or neither.
fn changed_batch(s: &mut ServerState) -> Batch {
    let threads = |ws: &Workspace| crate::workspace::threads::cached_threads(ws, &s.threads);
    let mut batch = s
        .cache
        .core
        .collect(&s.workspace, Instant::now(), Some(&threads));
    collect_outbox(s, &mut batch);
    s.cache.core.collect_drafts(&s.workspace, &mut batch);
    batch
}

/// Persists the outbox when it changed. Messages that appear while the
/// server is not reachable are queued for sending.
fn collect_outbox(s: &mut ServerState, batch: &mut Batch) {
    if !s.cache.outbox_restored {
        return;
    }
    let up = online(s);
    let ws = &s.workspace;
    let c = &mut s.cache;
    let mut items: Vec<_> = ws.outbox_items().collect();
    items.sort_by(|a, b| (a.message.ts, &a.message.id).cmp(&(b.message.ts, &b.message.id)));
    let ids: HashSet<&str> = items.iter().map(|i| i.message.id.as_str()).collect();
    c.known.retain(|id| ids.contains(id.as_str()));
    for i in &items {
        if c.known.insert(i.message.id.clone()) && !up && !i.is_unsent() {
            c.queued.insert(i.message.id.clone());
        }
    }
    let scheduled = ws.scheduled().sorted();
    let ids: HashSet<&str> = ids
        .into_iter()
        .chain(scheduled.iter().map(|s| s.id()))
        .collect();
    c.restored.retain(|id| ids.contains(id.as_str()));
    let on_disk: HashSet<&str> = c
        .outbox_sig
        .iter()
        .flatten()
        .map(|e| e.0.as_str())
        .chain(c.restored.iter().map(String::as_str))
        .collect();
    let mut entries: Vec<OutboxEntry> = items
        .iter()
        .filter(|i| persistable(ws, &i.message, on_disk.contains(i.message.id.as_str())))
        .map(|i| {
            let sending = i.state == DeliveryState::Sending;
            OutboxEntry {
                message: i.message.clone(),
                queued: c.queued.contains(&i.message.id) || sending,
                maybe_sent: sending || c.unconfirmed.contains(&i.message.id),
                error: match &i.state {
                    DeliveryState::Failed {
                        error,
                        waiting: None,
                    } => Some(error.clone()),
                    _ => None,
                },
                send_at: None,
                scheduled: c.scheduled.contains(&i.message.id),
                reactions: crate::room::composer::poll_reactions_peek(&s.id, &i.message.id),
            }
        })
        .collect();
    // Scheduled messages: only those of rooms known to be unencrypted, like
    // pending ones (the text is never logged nor synced).
    entries.extend(
        scheduled
            .iter()
            .filter(|e| persistable(ws, &e.message, on_disk.contains(e.id())))
            .map(|e| OutboxEntry {
                message: e.message.clone(),
                queued: false,
                maybe_sent: false,
                error: None,
                send_at: Some(e.send_at),
                scheduled: false,
                reactions: crate::room::composer::poll_reactions_peek(&s.id, e.id()),
            }),
    );
    let sig: Vec<OutboxSig> = entries
        .iter()
        .map(|e| {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            e.message.msg.hash(&mut h);
            (
                e.message.id.clone(),
                e.queued,
                e.maybe_sent,
                e.error.clone(),
                e.send_at,
                h.finish(),
                e.reactions.clone(),
            )
        })
        .collect();
    if c.outbox_sig.as_ref() != Some(&sig) {
        // Still waiting, but no longer to be on the disk.
        let written: HashSet<&str> = sig.iter().map(|e| e.0.as_str()).collect();
        batch.scrub |= on_disk
            .iter()
            .any(|id| ids.contains(id) && !written.contains(id));
        c.outbox_sig = Some(sig);
        batch.outbox = Some(entries);
    }
}

/// While the server is not reachable (or the cache is shown), timelines
/// opened without their first page get their cached messages.
fn ask_seeds(s: &mut ServerState) -> Task<Message> {
    let Some(handle) = s.cache.core.handle().cloned() else {
        return Task::none();
    };
    let mut tasks = Vec::new();
    for SeedAsk { key, epoch } in s.cache.core.seeds_wanted(&s.workspace) {
        let (h, sid) = (handle.clone(), s.id.clone());
        let k = key.clone();
        tasks.push(Task::perform(
            async move { h.timeline(k).await },
            move |t| {
                wrap(Msg::Timeline(
                    sid.clone(),
                    key.clone(),
                    epoch,
                    t.map(Box::new),
                ))
            },
        ));
    }
    Task::batch(tasks)
}

/// The connection was made anew and the rooms are up to date (`send_queued`
/// calls it then): the sends that began on an earlier connection, the
/// composers' and the queue's, are given up where no answer came. It may
/// never come: the REST client got new connections, and a request under way
/// stays on its old one until it times out. They may have arrived, so each is
/// looked up like any unanswered one when its turn comes, in most cases in
/// this very pass: its row goes on saying that it is being sent. Not at the
/// loss itself: nothing goes out by itself before the resync, and until then
/// a REST connection that is well still brings its answer.
fn give_up_sends(s: &mut ServerState) {
    let connection = s.workspace.connection_number();
    for id in crate::room::composer::outbox_give_up(&s.id, connection) {
        s.cache.sending.remove(&id);
        let pending = s
            .workspace
            .outbox_items()
            .find(|i| i.message.id == id)
            .map(|i| (i.message.rid.clone(), i.message.tmid.clone()));
        let Some((rid, tmid)) = pending else {
            // The stream or the resync brought the message itself.
            s.cache.forget_queued(&id);
            continue;
        };
        tracing::debug!(server = %s.id, "a send of an earlier connection is given up");
        s.workspace
            .mark_pending_waiting(&rid, tmid.as_deref(), &id, WaitFor::Connection);
        s.cache.retry.remove(&id);
        s.cache.unconfirmed.insert(id.clone());
        s.cache.queued.insert(id);
    }
}

/// Polls that arrived without their send saying so (the stream, the resync or
/// a page brought the message after a send that failed, was given up or is
/// still being looked up) get their option reactions: those stored for a
/// message that is neither unsent nor scheduled any more. One whose send still
/// runs gets them from its answer: the composer also says when that failed.
fn add_owed_reactions(s: &ServerState) -> Task<Message> {
    let ids = crate::room::composer::poll_reactions_ids(&s.id);
    let ws = &s.workspace;
    let arrived = ids.into_iter().filter(|id| {
        ws.scheduled().get(id).is_none()
            && !ws.outbox_items().any(|i| i.message.id == *id)
            && !crate::room::composer::outbox_sending(&s.id, id)
    });
    Task::batch(arrived.filter_map(|id| add_poll_reactions(s, id)))
}

/// Adds the option reactions of poll `id`, which is sent now (once).
fn add_poll_reactions(s: &ServerState, id: String) -> Option<Task<Message>> {
    let rest = s.session.as_ref()?.rest().clone();
    let list = crate::room::composer::poll_reactions_take(&s.id, &id)?;
    let add = crate::room::composer::add_reactions(rest, id, list);
    let task = Task::perform(add, |r| {
        if let Err(e) = r {
            tracing::warn!(error = %e, "poll reactions not added");
        }
    });
    Some(task.discard())
}

/// The first pass after the resync of a new connection: what kept the server
/// from taking the queued messages may be over, so their count starts again
/// and none waits long. The rate limit's pause stays.
fn after_reconnect(s: &mut ServerState) {
    let connection = s.workspace.connection_number();
    let c = &mut s.cache;
    if std::mem::replace(&mut c.caught_up, connection) == connection {
        return;
    }
    c.tries.clear();
    let soon = chrono::Utc::now().timestamp_millis() + RETRY_RECONNECTED_MS;
    for at in c.retry.values_mut() {
        *at = soon.min(*at);
    }
}

/// Sends the queued messages that may go now, the oldest of each room, and
/// says on the others what they wait for ([`WaitFor`]). One message of a room
/// is on its way at a time, a new one of the composer included, so that the
/// server keeps their order, and each is encrypted (or not) as its room asks
/// when its turn comes. By themselves they go out while connected, with the
/// rooms' state brought up to date since; those the user wants now wait for
/// neither, nor for a retry, only for an earlier one of their room that this
/// queue is sending; those written behind one that was being sent, once it is
/// sent, for neither as well. One that goes out only encrypted
/// (`Workspace::is_sealed`) waits until its room encrypts. Nothing goes out on
/// cached data, which may not know that the room was encrypted since, and the
/// user's word is not kept for later.
fn send_queued(s: &mut ServerState) -> Task<Message> {
    let connected = online(s) && s.workspace.is_up_to_date();
    let mut tasks = Vec::new();
    if connected {
        after_reconnect(s);
        give_up_sends(s);
        tasks.push(add_owed_reactions(s));
    }
    if s.cache.queued.is_empty() {
        return Task::batch(tasks);
    }
    let live = s.workspace.last_sync().is_some() && !s.workspace.from_cache();
    let rest = s
        .session
        .as_ref()
        .filter(|_| live)
        .map(|h| h.rest().clone());
    if rest.is_none() {
        s.cache.now.clear();
    }
    let time = chrono::Utc::now().timestamp_millis();
    let mut items: Vec<TimelineItem> = s.workspace.outbox_items().cloned().collect();
    items.sort_by(|a, b| (a.message.ts, &a.message.id).cmp(&(b.message.ts, &b.message.id)));
    // Messages not on their way: one written behind such a one is an ordinary
    // queued one from now on.
    let mut stays: HashSet<String> = items
        .iter()
        .filter(|i| i.is_unsent())
        .map(|i| i.message.id.clone())
        .collect();
    // What the later messages of a room wait for.
    let mut ahead: HashMap<String, WaitFor> = HashMap::new();
    // Rooms with an earlier message this queue is sending.
    let mut resending: HashSet<String> = HashSet::new();
    for item in items {
        let m = item.message;
        let id = m.id.as_str();
        if item.state == DeliveryState::Sending {
            if s.cache.sending.contains_key(id) {
                resending.insert(m.rid.clone());
                ahead.insert(m.rid, WaitFor::InFlight);
            } else if crate::room::composer::outbox_sending(&s.id, id) {
                ahead.insert(m.rid, WaitFor::InFlight);
            }
            continue;
        }
        let DeliveryState::Failed {
            waiting: Some(shown),
            ..
        } = item.state
        else {
            continue;
        };
        if !s.cache.queued.contains(id) {
            continue;
        }
        if s.cache.after.get(id).is_some_and(|a| stays.contains(a)) {
            s.cache.after.remove(id);
        }
        let word = s.cache.now.get(id).copied();
        let mode = live.then(|| crate::e2e::outgoing::message_mode(&s.workspace, &m));
        let why = match mode {
            None => Some(WaitFor::Connection),
            // Not ready to encrypt (keys loading, room key missing, room
            // state unknown, encryption off for one that needs it): never
            // downgraded.
            Some(Mode::Blocked) => {
                s.cache.now.remove(id);
                Some(crate::e2e::outgoing::held_for(&s.workspace, &m))
            }
            // The server allows plaintext: as the composer, but only on the
            // word of a user whom the row told so.
            Some(Mode::Unencrypted) if word != Some(true) => {
                s.cache.now.remove(id);
                Some(if crate::e2e::outgoing::held_by_seal(&s.workspace, &m) {
                    WaitFor::Consent
                } else {
                    WaitFor::RoomKey
                })
            }
            Some(_) if word.is_some() => resending.contains(&m.rid).then_some(WaitFor::InFlight),
            Some(_) if s.cache.after.contains_key(id) => ahead.get(&m.rid).copied(),
            Some(_) if !connected => Some(WaitFor::Connection),
            Some(_) => ahead
                .get(&m.rid)
                .copied()
                .or_else(|| (s.cache.due(id) > Some(time)).then_some(WaitFor::NextTry))
                .or_else(|| (s.cache.sending.len() >= MAX_SENDING).then_some(WaitFor::InFlight)),
        };
        let rest = match (why, &rest) {
            (None, Some(rest)) => rest.clone(),
            (why, _) => {
                let why = why.unwrap_or(WaitFor::Connection);
                if why != WaitFor::InFlight {
                    s.cache.after.remove(id);
                    stays.insert(id.to_owned());
                }
                if why != shown {
                    s.workspace
                        .mark_pending_waiting(&m.rid, m.tmid.as_deref(), id, why);
                }
                if !crate::e2e::outgoing::held_by_seal(&s.workspace, &m) {
                    ahead.entry(m.rid).or_insert(WaitFor::Earlier);
                }
                continue;
            }
        };
        s.cache.now.remove(id);
        s.cache.after.remove(id);
        s.workspace
            .mark_pending_sending(&m.rid, m.tmid.as_deref(), id);
        // The composer must not take it for a lost send.
        let connection = s.workspace.connection_number();
        let number = crate::room::composer::outbox_start(&s.id, &m.rid, id, connection);
        resending.insert(m.rid.clone());
        ahead.insert(m.rid.clone(), WaitFor::InFlight);
        let id = m.id.clone();
        let send = send_one(
            rest,
            QueuedSend {
                enc: crate::e2e::outgoing::prepare_send(&s.workspace, &m),
                check_deleted: s.cache.unconfirmed.contains(&id),
                by_user: word.is_some(),
                message: m,
            },
        );
        let (sid, generation) = (s.id.clone(), s.generation);
        let (task, handle) = Task::perform(send, move |r| {
            crate::room::composer::outbox_finish(&sid, &r.id, number, None)
                .then(|| wrap(Msg::Sent(sid, generation, Box::new(r))))
        })
        .abortable();
        crate::room::composer::outbox_task(&s.id, &id, number, handle.clone());
        s.cache.sending.insert(id, handle);
        tasks.push(task.then(|m| m.map_or_else(Task::none, Task::done)));
    }
    Task::batch(tasks)
}

/// Sends one queued message, after looking up whether it is there already.
pub async fn send_one(rest: RestClient, q: QueuedSend) -> Sent {
    let (id, rid, tmid) = (
        q.message.id.clone(),
        q.message.rid.clone(),
        q.message.tmid.clone(),
    );
    Sent {
        id,
        rid,
        tmid,
        outcome: outcome_of(&rest, q).await,
    }
}

/// The message as the server has it; a hidden one was deleted (a server that
/// keeps deleted messages).
fn found(m: RcMessage) -> Outcome {
    if m.hidden == Some(true) {
        Outcome::Deleted
    } else {
        Outcome::Sent(Box::new(m))
    }
}

async fn outcome_of(rest: &RestClient, q: QueuedSend) -> Outcome {
    let QueuedSend {
        message: m,
        enc,
        check_deleted,
        by_user,
    } = q;
    let enc = match enc {
        Some(Err(e)) => return Outcome::Failed(e.into()),
        other => other,
    };
    if check_deleted {
        // Possibly delivered before: sending the id again after a deletion
        // would bring the message back.
        match rest.get_message(&m.id).await {
            Ok(there) if there.rid == m.rid => return found(there),
            // Not known yet: looked up again at the next try.
            Err(e) if e.is_passing() => return Outcome::Failed(e.into()),
            _ => {}
        }
        let since =
            m.ts.map(|t| t.timestamp_millis() - DELETED_LOOKBACK_MS)
                .and_then(RcDate::from_millis)
                .or_else(|| RcDate::from_millis(0));
        if let Some(since) = since {
            match rest.chat_sync_messages(&m.rid, since).await {
                Ok(sync) if sync.deleted.iter().any(|d| d.id == m.id) => return Outcome::Deleted,
                Ok(_) => {}
                // In a busy room this can fail each time: the user's word
                // is enough, the server refuses an id it has.
                Err(_) if by_user => {}
                Err(e) => return Outcome::Failed(e.into()),
            }
        }
    }
    let (id, rid) = (m.id.clone(), m.rid.clone());
    let out = OutgoingMessage {
        id: Some(m.id),
        rid: m.rid,
        msg: m.msg,
        tmid: m.tmid,
        tshow: m.tshow,
        ..Default::default()
    };
    match crate::e2e::outgoing::send_outgoing(rest.clone(), out, enc).await {
        Ok(m) => Outcome::Sent(Box::new(m)),
        // Sent before (nobody heard back): the server keeps the first
        // message with this id.
        Err(e) => match rest.get_message(&id).await {
            Ok(there) if there.rid == rid => found(there),
            _ => Outcome::Failed(e.into()),
        },
    }
}

pub fn update(app: &mut App, msg: Msg) -> Task<Message> {
    match msg {
        Msg::Opened(sid, user, r) => on_opened(app, sid, user, *r),
        Msg::Timeline(sid, key, epoch, t) => {
            let Some(t) = t else {
                return Task::none();
            };
            let Some(s) = app.servers.get_mut(&sid) else {
                return Task::none();
            };
            apply_seed(&mut s.workspace, &SeedAsk { key, epoch }, *t);
            Task::none()
        }
        Msg::Sent(sid, generation, r) => {
            crate::room::composer::outbox_forget(&sid, &r.id);
            let Some(s) = app.servers.get_mut(&sid) else {
                return Task::none();
            };
            s.cache.sending.remove(&r.id);
            if s.generation != generation {
                // Of an older session: looked up before it goes out again.
                if s.workspace.outbox_items().any(|i| i.message.id == r.id) {
                    s.cache.unconfirmed.insert(r.id.clone());
                    s.workspace.mark_pending_waiting(
                        &r.rid,
                        r.tmid.as_deref(),
                        &r.id,
                        WaitFor::Connection,
                    );
                }
                return Task::none();
            }
            let Sent {
                id,
                rid,
                tmid,
                outcome,
            } = *r;
            let tmid = tmid.as_deref();
            match outcome {
                Outcome::Sent(m) => {
                    s.cache.forget_queued(&id);
                    // The server answers: the others need not wait long (one
                    // of them may be what it fails on).
                    s.cache.paused = None;
                    let soon = chrono::Utc::now().timestamp_millis() + RETRY_FIRST_MS;
                    for at in s.cache.retry.values_mut() {
                        *at = soon.min(*at);
                    }
                    s.cache.unconfirmed.remove(&id);
                    s.workspace.apply_message(*m);
                    // A poll queued offline: its option reactions now.
                    if let Some(task) = add_poll_reactions(s, id) {
                        return task;
                    }
                }
                Outcome::Deleted => {
                    s.cache.forget_queued(&id);
                    s.workspace.discard_pending(&rid, tmid, &id);
                    crate::room::composer::poll_reactions_forget(&sid, &id);
                }
                Outcome::Failed(e) => {
                    tracing::warn!(error = %e, "queued message not sent");
                    if e.error().may_have_arrived() {
                        s.cache.unconfirmed.insert(id.clone());
                    }
                    let tries = s.cache.tries.get(&id).copied().unwrap_or(0);
                    if e.error().is_passing()
                        && *s.workspace.connection() != ConnectionState::Connected
                    {
                        // The connection went away meanwhile: it waits.
                        s.workspace
                            .mark_pending_waiting(&rid, tmid, &id, WaitFor::Connection);
                    } else if retries(e.error(), tries) {
                        // A blip (network, server overloaded): tried again
                        // later, as it goes out with nobody watching.
                        s.cache.tries.insert(id.clone(), tries + 1);
                        let at = chrono::Utc::now().timestamp_millis()
                            + retry_delay_ms(tries + 1, e.error());
                        if matches!(e.error(), rocketchat::Error::RateLimited { .. }) {
                            s.cache.paused = s.cache.paused.max(Some(at));
                        }
                        s.cache.retry.insert(id.clone(), at);
                        s.workspace
                            .mark_pending_waiting(&rid, tmid, &id, WaitFor::Connection);
                    } else {
                        let scheduled = s.cache.scheduled.contains(&id);
                        s.cache.forget_queued(&id);
                        let error = e.send_text();
                        let pending = scheduled
                            .then(|| {
                                s.workspace
                                    .outbox_items()
                                    .find(|i| i.message.id == id)
                                    .map(|i| i.message.clone())
                            })
                            .flatten();
                        let Some(m) = pending else {
                            s.workspace.mark_pending_failed(&rid, tmid, &id, &error);
                            return Task::none();
                        };
                        // Nobody may be watching it go out: it goes back to
                        // Drafts & scheduled as a missed entry (kept on disk,
                        // listed by the "not sent" dialog until the user
                        // decides), not a failed row in a room.
                        s.workspace.return_failed_scheduled(m, &error);
                        let room = s
                            .workspace
                            .room(&rid)
                            .map(|r| r.fname().unwrap_or(r.name()).to_owned())
                            .unwrap_or_default();
                        app.missed_scheduled();
                        return app.toast(
                            BannerKind::Error,
                            t!("scheduled.failed_title"),
                            t!("scheduled.failed_body", room = room, error = error),
                        );
                    }
                }
            }
            Task::none()
        }
        Msg::Size(n) => {
            app.offline.size = Some(n);
            Task::none()
        }
        Msg::Cleared(r) => {
            app.offline.clearing = false;
            for dir in std::mem::take(&mut app.offline.clearing_dirs) {
                app.offline.purged.deleted(&dir);
            }
            // What is shown is written again in full (the outbox too), after
            // the clear on each writer's queue; also after a partial failure.
            for s in app.servers.values_mut() {
                if s.cache.is_open() {
                    s.cache.write_all_again();
                }
            }
            let toast = match r {
                Ok(()) => app.toast(BannerKind::Success, t!("cache.cleared"), String::new()),
                Err(e) => app.toast(BannerKind::Error, t!("cache.clear_failed"), e),
            };
            Task::batch([toast, size_task(app)])
        }
        Msg::Deleted(dir, r) => {
            if let Err(e) = r {
                tracing::warn!(error = %e, "cannot delete the offline cache");
            }
            app.offline.purged.deleted(&dir);
            Task::none()
        }
    }
}

fn on_opened(
    app: &mut App,
    sid: ServerId,
    user: String,
    r: Result<Opened, String>,
) -> Task<Message> {
    let last_room = app.config.server(&sid).and_then(|e| e.last_room.clone());
    let active = app.active.as_ref() == Some(&sid);
    let dir = app.offline.base.as_ref().map(|b| server_dir(b, &sid));
    let lost = app
        .offline
        .untold
        .remove(&sid)
        .then(|| r.as_ref().ok().map(lost_with))
        .flatten();
    let outcome = match app.servers.get_mut(&sid) {
        Some(s) => {
            let signed_in = s.credentials.as_ref().map(|c| c.user_id.clone());
            s.cache.core.opened(
                &mut s.workspace,
                user,
                signed_in.as_deref(),
                r,
                dir.as_deref(),
                &mut app.offline.purged,
            )
        }
        // Removed meanwhile.
        None => OpenOutcome::Stale {
            destroy: app.offline.purged.stale_open(dir.as_deref(), r),
        },
    };
    let restored = match outcome {
        // Signed out, removed or another account meanwhile: the handle is
        // dropped; a cache purged while it was opening is deleted again
        // (the open may have recreated it).
        OpenOutcome::Stale { destroy: Some(job) } => {
            let told = app.tell_lost(&sid, lost.unwrap_or_default());
            return Task::batch([told, run_purge(job)]);
        }
        OpenOutcome::Stale { destroy: None } => return Task::none(),
        OpenOutcome::Failed(e) => {
            tracing::warn!(server = %sid, error = %e, "offline cache unavailable");
            return Task::none();
        }
        OpenOutcome::Ready(r) => *r,
    };
    if let Some(path) = &restored.moved_aside {
        tracing::warn!(path = %path.display(), "unusable offline cache moved aside");
    }
    let Restored {
        shown,
        outbox,
        drafts,
        interrupted_uploads,
        preloaded,
        moved_aside: _,
    } = restored;
    let Some(s) = app.servers.get_mut(&sid) else {
        return Task::none();
    };
    restore_outbox(s, outbox);
    // Before the last room opens. A room the initial load opened first shows
    // its draft now, unless something was typed there meanwhile.
    for rv in s.rooms.values() {
        rv.store_drafts(&mut s.workspace);
    }
    s.cache.core.restore_drafts(&mut s.workspace, drafts);
    for rv in s.rooms.values_mut() {
        rv.show_drafts(&s.workspace);
    }
    let mut tasks = Vec::new();
    if !interrupted_uploads.is_empty() {
        let names = interrupted_uploads.join(", ");
        tasks.push(app.toast(
            BannerKind::Warning,
            t!("cache.uploads_interrupted"),
            t!("cache.uploads_interrupted_body", names = names),
        ));
    }
    if !shown {
        return Task::batch(tasks);
    }
    let Some(s) = app.servers.get(&sid) else {
        return Task::batch(tasks);
    };
    if active
        && s.active_room.is_none()
        && s.pending_room.is_none()
        && let Some(rid) = last_room.filter(|r| s.workspace.room(r).is_some())
    {
        tasks.push(app.open_room(&sid, &rid));
        if let Some(t) = preloaded.filter(|t| t.key.rid == rid && t.key.tmid.is_none())
            && let Some(s) = app.servers.get_mut(&sid)
        {
            s.workspace
                .seed_cached_messages(&rid, None, None, t.messages);
        }
    }
    Task::batch(tasks)
}

/// Puts the persisted outbox back: queued messages wait for the connection
/// and are sent automatically, the others stay failed.
fn restore_outbox(s: &mut ServerState, outbox: Vec<OutboxEntry>) {
    let present: HashSet<String> = s
        .workspace
        .outbox_items()
        .map(|i| i.message.id.clone())
        .collect();
    for e in outbox {
        let m = e.message;
        if present.contains(&m.id) {
            continue;
        }
        // A poll queued offline adds its option reactions once sent, after
        // a restart too.
        crate::room::composer::poll_reactions_restore(&s.id, &m.id, &e.reactions);
        if let Some(at) = e.send_at {
            s.cache.restored.insert(m.id.clone());
            s.workspace
                .restore_scheduled(rustket_core::scheduled::Scheduled::new(m, at));
            continue;
        }
        let (id, rid, tmid) = (m.id.clone(), m.rid.clone(), m.tmid.clone());
        s.workspace.add_pending(m);
        if e.queued {
            s.workspace
                .mark_pending_waiting(&rid, tmid.as_deref(), &id, WaitFor::Connection);
        } else {
            let error = e
                .error
                .unwrap_or_else(|| t!("room_composer.not_delivered").into_owned());
            s.workspace
                .mark_pending_failed(&rid, tmid.as_deref(), &id, &error);
        }
        s.cache.known.insert(id.clone());
        s.cache.restored.insert(id.clone());
        if e.maybe_sent {
            s.cache.unconfirmed.insert(id.clone());
        }
        if e.queued && e.scheduled {
            s.cache.scheduled.insert(id.clone());
        }
        if e.queued {
            s.cache.queued.insert(id);
        }
    }
    s.cache.outbox_restored = true;
}

/// Puts a scheduled message whose time came (or that the user sends now)
/// into the outbox as a queued entry: it goes out like a message written
/// offline (`send_queued`), and a failure leaves a failed entry to retry or
/// discard.
pub fn enqueue_scheduled(s: &mut ServerState, m: RcMessage) {
    let (id, rid, tmid) = (m.id.clone(), m.rid.clone(), m.tmid.clone());
    s.workspace.add_pending(m);
    s.workspace
        .mark_pending_waiting(&rid, tmid.as_deref(), &id, WaitFor::Connection);
    s.cache.known.insert(id.clone());
    s.cache.scheduled.insert(id.clone());
    s.cache.queued.insert(id);
}

/// Scheduled messages of server `s` whose time came go into the outbox
/// while the server answers and the rooms are up to date (how a message goes
/// out is judged by them); returns the ones that turned out missed (their
/// time passed while they could not be sent, or they cannot go out as they
/// are, [`send_scheduled`]). One whose time came while the rooms were being
/// brought up to date is not missed: it goes out after that, and waits in the
/// outbox once that takes longer than the grace time.
pub fn tick_scheduled(s: &mut ServerState, now_ms: i64) -> Vec<String> {
    if s.workspace.scheduled().is_empty() || !s.is_logged_in() {
        return Vec::new();
    }
    let online = online(s);
    let up = online && s.workspace.is_up_to_date();
    if !up {
        s.workspace.scheduled_catching_up(now_ms, online);
    }
    let due = s.workspace.take_due_scheduled(now_ms, up);
    if up {
        s.workspace.scheduled_catching_up(now_ms, false);
    }
    let mut missed = due.missed;
    for e in due.send {
        let id = e.message.id.clone();
        if !up {
            // `send_queued` judges it once the rooms are up to date.
            enqueue_scheduled(s, e.message);
        } else if !send_scheduled(s, e.message) {
            missed.push(id);
        }
    }
    missed
}

/// [`enqueue_scheduled`], except for a message that goes out only encrypted
/// while encryption is off: it stays with the scheduled ones as missed, with
/// the reason (`false`).
pub fn send_scheduled(s: &mut ServerState, m: RcMessage) -> bool {
    use crate::e2e::outgoing::{held_for, message_mode};
    let held = live(&s.workspace)
        && matches!(message_mode(&s.workspace, &m), Mode::Blocked)
        && held_for(&s.workspace, &m) == WaitFor::Encryption;
    if held {
        s.workspace
            .return_failed_scheduled(m, &t!("cache.waiting_encryption"));
    } else {
        enqueue_scheduled(s, m);
    }
    !held
}

/// The server signed account `sid` out and its cache is about to be deleted:
/// one still being opened tells then what it held ([`Lost`]).
pub fn tell_when_opened(app: &mut App, sid: &ServerId) {
    if app.servers.get(sid).is_some_and(|s| s.cache.is_opening()) {
        app.offline.untold.insert(sid.clone());
    }
}

fn lost_with(o: &Opened) -> Lost {
    let scheduled = o.outbox.iter().filter(|e| e.send_at.is_some()).count();
    // As the drafts list: rooms that are known. None is after a "Clear".
    let (subs, rooms) = (&o.state.subscriptions, &o.state.rooms);
    let known: HashSet<&str> = subs
        .iter()
        .map(|s| s.rid.as_str())
        .chain(rooms.iter().map(|r| r.id.as_str()))
        .collect();
    let listed = |rid: &String| known.is_empty() || known.contains(rid.as_str());
    Lost {
        messages: o.outbox.len() - scheduled,
        scheduled,
        drafts: o.drafts.iter().filter(|d| listed(&d.rid)).count(),
    }
}

/// Deletes a server's cache (logout, rejected token, server removal).
pub fn purge(app: &mut App, sid: &ServerId) -> Task<Message> {
    // Also a token that is only forgotten sends nothing more.
    if let Some(s) = app.servers.get_mut(sid) {
        s.cache.abort_sends(&s.id);
    }
    // A composer's send goes on, but its result is not used.
    crate::room::composer::outbox_forget_all(sid);
    crate::room::composer::poll_reactions_forget_all(sid);
    let Some(base) = app.offline.base.clone() else {
        return Task::none();
    };
    let dir = server_dir(&base, sid);
    let cache = app
        .servers
        .get_mut(sid)
        .map(|s| std::mem::take(&mut s.cache))
        .unwrap_or_default();
    let job = cache.core.into_purge(dir, &mut app.offline.purged);
    run_purge(job)
}

/// Runs a deletion; its end is reported (`Msg::Deleted`) whatever the
/// result, which frees the directory for the next open.
fn run_purge(job: PurgeJob) -> Task<Message> {
    Task::perform(job.run(), |(dir, r)| {
        wrap(Msg::Deleted(dir, r.map_err(|e| e.to_string())))
    })
}

/// Settings → Storage → "Clear": every server's cached data (unsent
/// messages and drafts stay, also of a server whose cache is not open).
/// What is shown stays shown and is written again as it changes.
pub fn clear_all(app: &mut App) -> Task<Message> {
    let Some(base) = app.offline.base.clone() else {
        return Task::none();
    };
    // A Clear in flight: as the disabled button (two clicks can reach
    // `update` in one event batch).
    if app.offline.clearing {
        return Task::none();
    }
    app.offline.clearing = true;
    let mut handles = Vec::new();
    let mut closed = Vec::new();
    for s in app.servers.values_mut() {
        match s.cache.handle().cloned() {
            // Written again in full once cleared (`Msg::Cleared`): a full
            // write queued now would land before the clear.
            Some(h) => handles.push(h),
            None if !s.cache.is_opening() => {
                let entry = app.config.server(&s.id);
                let user = entry.and_then(|e| e.user_id.clone());
                closed.push((server_dir(&base, &s.id), user));
            }
            None => {}
        }
    }
    // Busy until `Msg::Cleared`: none of them is opened meanwhile.
    for (dir, _) in &closed {
        app.offline.purged.deleting(dir.clone());
    }
    app.offline
        .clearing_dirs
        .extend(closed.iter().map(|(dir, _)| dir.clone()));
    Task::perform(
        async move {
            let mut first: Result<(), String> = Ok(());
            for h in handles {
                if let Err(e) = h.clear().await {
                    tracing::warn!(error = %e, "cannot clear the offline cache");
                    first = first.and(Err(e.to_string()));
                }
            }
            let closed = tokio::task::spawn_blocking(move || {
                // One that fails does not keep the others from being cleared.
                let mut first = None;
                for (dir, user) in &closed {
                    if let Err(e) = rustket_core::cache::clear_closed(dir, user.as_deref()) {
                        tracing::warn!(error = %e, "cannot clear a closed offline cache");
                        first.get_or_insert(e);
                    }
                }
                first
            })
            .await;
            match closed {
                Ok(Some(e)) => first.and(Err(e.to_string())),
                Err(e) => first.and(Err(e.to_string())),
                Ok(None) => first,
            }
        },
        |r| wrap(Msg::Cleared(r)),
    )
}

/// Bytes on disk of every server's cache.
pub fn size_task(app: &App) -> Task<Message> {
    let Some(base) = app.offline.base.clone() else {
        return Task::none();
    };
    let dirs: Vec<PathBuf> = app
        .servers
        .keys()
        .map(|sid| server_dir(&base, sid))
        .collect();
    Task::perform(
        async move {
            tokio::task::spawn_blocking(move || {
                dirs.iter().map(|d| rustket_core::cache::dir_size(d)).sum()
            })
            .await
            .unwrap_or(0)
        },
        |n| wrap(Msg::Size(n)),
    )
}

/// What quitting writes: running uploads and the latest thread data (data
/// kept current live is current now).
fn quit_batch(s: &ServerState) -> Batch {
    let names = crate::room::upload::running_names_for_disk(&s.workspace, s.id.as_str());
    Batch {
        interrupted_uploads: (!names.is_empty()).then_some(names),
        ..suspend_batch(s)
    }
}

/// What a suspension writes (`AccountCache::close`): what quitting writes,
/// without the running uploads (the app names them at once; they were not
/// cut by a quit).
fn suspend_batch(s: &ServerState) -> Batch {
    let threads = |ws: &Workspace| crate::workspace::threads::cached_threads(ws, &s.threads);
    AccountCache::final_batch(&s.workspace, Some(&threads))
}

/// Closes a server's cache without deleting it (the policy suspended the
/// server): what quitting writes, minus the running uploads, is queued, and
/// the worker stops after its queued writes once the handle is dropped
/// here. The next start of the account opens it again, outbox included.
pub fn close(s: &mut ServerState) {
    let mut cache = std::mem::take(&mut s.cache);
    cache.abort_sends(&s.id);
    let mut batch = Batch::default();
    cache.core.collect_drafts(&s.workspace, &mut batch);
    cache.core.write(batch);
    let threads = |ws: &Workspace| crate::workspace::threads::cached_threads(ws, &s.threads);
    cache.core.close(&s.workspace, Some(&threads));
}

/// Takes in the composers' texts as they are now. The app does it also when
/// its window loses the focus: a session's end or a killed process then
/// finds them written.
pub fn store_drafts(app: &mut App) {
    for s in app.servers.values_mut() {
        for rv in s.rooms.values() {
            rv.store_drafts(&mut s.workspace);
        }
    }
}

/// The app quits: the composers' texts are taken in as they are now, running
/// uploads are recorded (reported on the next start), the thread data is
/// written and queued writes are flushed (bounded wait).
pub fn on_quit(app: &mut App) {
    store_drafts(app);
    for s in app.servers.values_mut() {
        let mut batch = quit_batch(s);
        s.cache.core.collect_drafts(&s.workspace, &mut batch);
        let Some(h) = s.cache.handle() else { continue };
        h.write(batch);
        if !h.flush_blocking(QUIT_FLUSH) {
            tracing::warn!(server = %s.id, "offline cache not flushed before quitting");
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;
