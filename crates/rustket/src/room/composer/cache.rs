//! Process-wide caches of the composer: room members and slash commands for
//! autocomplete, DM partners' UTC offsets, and the outbox registry of
//! running sends.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use rocketchat::models::{SlashCommand, UserSummary};
use rustket_core::ServerId;
use rustket_core::compose::suggest::{
    COMMANDS_RETRY, COMMANDS_TTL, MEMBERS_MAX_ROOMS, MEMBERS_TTL,
};

use crate::error::Res;

type MemberCache = HashMap<(String, String), (Instant, Arc<Vec<UserSummary>>)>;

/// DM partners' offsets are refetched after this long.
const PEER_TTL: Duration = Duration::from_secs(3600);
/// At most this many users keep a cached offset.
const PEER_MAX: usize = 256;

/// A DM partner's UTC offset (hours) and real name, when known.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct PeerInfo {
    pub offset: Option<f64>,
    pub name: Option<String>,
}

type PeerCache = HashMap<(String, String), (Instant, PeerInfo)>;

/// `users.info` answers per (server, username), so switching DMs does not
/// refetch them.
static PEERS: LazyLock<Mutex<PeerCache>> = LazyLock::new(|| Mutex::new(HashMap::new()));

pub(super) fn cached_peer(server: &ServerId, username: &str) -> Option<PeerInfo> {
    let key = (server.as_str().to_owned(), username.to_owned());
    PEERS
        .lock()
        .ok()?
        .get(&key)
        .filter(|(at, _)| at.elapsed() < PEER_TTL)
        .map(|(_, p)| p.clone())
}

pub(super) fn store_peer(server: &ServerId, username: &str, info: PeerInfo) {
    if let Ok(mut map) = PEERS.lock() {
        map.retain(|_, (at, _)| at.elapsed() < PEER_TTL);
        if map.len() >= PEER_MAX
            && let Some(oldest) = map
                .iter()
                .min_by_key(|(_, (at, _))| *at)
                .map(|(k, _)| k.clone())
        {
            map.remove(&oldest);
        }
        map.insert(
            (server.as_str().to_owned(), username.to_owned()),
            (Instant::now(), info),
        );
    }
}

/// Room members per (server, room) for `@` completion.
static MEMBERS: LazyLock<Mutex<MemberCache>> = LazyLock::new(|| Mutex::new(HashMap::new()));

#[derive(Default)]
struct CommandCache {
    lists: HashMap<String, (Instant, Arc<Vec<SlashCommand>>)>,
    failed: HashMap<String, Instant>,
}

/// `commands.list` per server.
static COMMANDS: LazyLock<Mutex<CommandCache>> =
    LazyLock::new(|| Mutex::new(CommandCache::default()));

pub(super) fn cached_members(server: &ServerId, rid: &str) -> Option<Arc<Vec<UserSummary>>> {
    let key = (server.as_str().to_owned(), rid.to_owned());
    let map = MEMBERS.lock().ok()?;
    map.get(&key)
        .filter(|(at, _)| at.elapsed() < MEMBERS_TTL)
        .map(|(_, m)| m.clone())
}

pub(super) fn store_members(server: &ServerId, rid: &str, list: Vec<UserSummary>) {
    if let Ok(mut map) = MEMBERS.lock() {
        map.retain(|_, (at, _)| at.elapsed() < MEMBERS_TTL);
        if map.len() >= MEMBERS_MAX_ROOMS
            && let Some(oldest) = map
                .iter()
                .min_by_key(|(_, (at, _))| *at)
                .map(|(k, _)| k.clone())
        {
            map.remove(&oldest);
        }
        map.insert(
            (server.as_str().to_owned(), rid.to_owned()),
            (Instant::now(), Arc::new(list)),
        );
    }
}

pub(super) fn cached_commands(server: &ServerId) -> Option<Arc<Vec<SlashCommand>>> {
    COMMANDS
        .lock()
        .ok()?
        .lists
        .get(server.as_str())
        .filter(|(at, _)| at.elapsed() < COMMANDS_TTL)
        .map(|(_, l)| l.clone())
}

/// Caches a non-empty list. The server answers an empty list while its
/// Apps-Engine is still loading: that counts as a failure.
pub(super) fn store_commands(server: &ServerId, list: Vec<SlashCommand>) -> bool {
    let Ok(mut c) = COMMANDS.lock() else {
        return false;
    };
    if list.is_empty() {
        c.failed.insert(server.as_str().to_owned(), Instant::now());
        return false;
    }
    c.failed.remove(server.as_str());
    c.lists
        .insert(server.as_str().to_owned(), (Instant::now(), Arc::new(list)));
    true
}

pub(super) fn commands_failed(server: &ServerId) {
    if let Ok(mut c) = COMMANDS.lock() {
        c.failed.insert(server.as_str().to_owned(), Instant::now());
    }
}

/// Drops the cached `commands.list` of `server` (apps added or removed
/// commands, `crate::uikit`).
pub fn forget_commands(server: &ServerId) {
    if let Ok(mut c) = COMMANDS.lock() {
        c.lists.remove(server.as_str());
        c.failed.remove(server.as_str());
    }
}

/// `commands.list` failed a moment ago: do not ask again yet.
pub(super) fn commands_recently_failed(server: &ServerId) -> bool {
    COMMANDS.lock().ok().is_some_and(|c| {
        c.failed
            .get(server.as_str())
            .is_some_and(|at| at.elapsed() < COMMANDS_RETRY)
    })
}

/// Option reactions of polls not sent yet, by (server, message id): kept
/// through failed sends, retries and closed views, and added by whichever
/// path delivers the message (the composer, a composer gone meanwhile,
/// the offline queue).
type PollReactions = HashMap<(String, String), Vec<&'static str>>;

static POLL_REACTIONS: LazyLock<Mutex<PollReactions>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

pub(super) fn poll_reactions_set(server: &ServerId, id: &str, reactions: Vec<&'static str>) {
    if let Ok(mut map) = POLL_REACTIONS.lock() {
        map.insert((server.as_str().to_owned(), id.to_owned()), reactions);
    }
}

/// The reactions to add now that message `id` is sent (taken once).
pub(crate) fn poll_reactions_take(server: &ServerId, id: &str) -> Option<Vec<&'static str>> {
    POLL_REACTIONS
        .lock()
        .ok()?
        .remove(&(server.as_str().to_owned(), id.to_owned()))
        .filter(|l| !l.is_empty())
}

/// The reactions waiting for message `id`, as stored with the outbox.
pub(crate) fn poll_reactions_peek(server: &ServerId, id: &str) -> Vec<String> {
    POLL_REACTIONS
        .lock()
        .ok()
        .and_then(|map| {
            map.get(&(server.as_str().to_owned(), id.to_owned()))
                .map(|l| l.iter().map(|r| (*r).to_owned()).collect())
        })
        .unwrap_or_default()
}

/// The messages of `server` with stored reactions.
pub(crate) fn poll_reactions_ids(server: &ServerId) -> Vec<String> {
    POLL_REACTIONS.lock().map_or_else(
        |_| Vec::new(),
        |map| {
            map.keys()
                .filter(|(s, _)| s == server.as_str())
                .map(|(_, id)| id.clone())
                .collect()
        },
    )
}

/// Puts back the reactions of a message restored from the persisted
/// outbox; only a poll's option reactions are taken.
pub(crate) fn poll_reactions_restore(server: &ServerId, id: &str, stored: &[String]) {
    let list: Vec<&'static str> = stored
        .iter()
        .filter_map(|s| {
            (0..rustket_core::poll::MAX_OPTIONS)
                .filter_map(rustket_core::poll::reaction)
                .find(|r| r == s)
        })
        .collect();
    if !list.is_empty() {
        poll_reactions_set(server, id, list);
    }
}

/// The account's unsent messages are deleted.
pub(crate) fn poll_reactions_forget_all(server: &ServerId) {
    if let Ok(mut map) = POLL_REACTIONS.lock() {
        map.retain(|(s, _), _| s != server.as_str());
    }
}

/// The message will not be sent (discarded), or was deleted.
pub(crate) fn poll_reactions_forget(server: &ServerId, id: &str) {
    if let Ok(mut map) = POLL_REACTIONS.lock() {
        map.remove(&(server.as_str().to_owned(), id.to_owned()));
    }
}

/// Outbox sends by (server, message id). Results are recorded here as soon as
/// the request finishes, so a result that arrives while the room is closed
/// (its message is then dropped) is applied when the room opens again.
enum Outcome {
    /// The task to abort when the send is given up ([`outbox_give_up`]).
    InFlight(Option<iced::task::Handle>),
    Done(Res<Box<rocketchat::models::Message>>),
    /// A send of the queue (`crate::cache`) ended; its message brings the
    /// result.
    Ended,
}

struct OutboxEntry {
    rid: String,
    /// Tells this send from an earlier one of the same message.
    number: u64,
    /// The connection it began on (`Workspace::connection_number`).
    connection: u64,
    outcome: Outcome,
}

static OUTBOX: LazyLock<Mutex<HashMap<(String, String), OutboxEntry>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Message `id` is being sent from now on, over connection number
/// `connection`. Returns the number of this send.
pub(crate) fn outbox_start(server: &ServerId, rid: &str, id: &str, connection: u64) -> u64 {
    static NUMBER: AtomicU64 = AtomicU64::new(0);
    let number = NUMBER.fetch_add(1, Ordering::Relaxed);
    if let Ok(mut map) = OUTBOX.lock() {
        map.insert(
            (server.as_str().to_owned(), id.to_owned()),
            OutboxEntry {
                rid: rid.to_owned(),
                number,
                connection,
                outcome: Outcome::InFlight(None),
            },
        );
    }
    number
}

/// The task that runs send `number` of message `id`.
pub(crate) fn outbox_task(server: &ServerId, id: &str, number: u64, task: iced::task::Handle) {
    if let Ok(mut map) = OUTBOX.lock()
        && let Some(e) = map.get_mut(&(server.as_str().to_owned(), id.to_owned()))
        && e.number == number
        && let Outcome::InFlight(t) = &mut e.outcome
    {
        *t = Some(task);
    }
}

/// Send `number` of message `id` ended, with `r` when the composer sent it.
/// `false`: it was given up before, and its result must not be used.
pub(crate) fn outbox_finish(
    server: &ServerId,
    id: &str,
    number: u64,
    r: Option<&Res<Box<rocketchat::models::Message>>>,
) -> bool {
    let Ok(mut map) = OUTBOX.lock() else {
        return true;
    };
    match map.get_mut(&(server.as_str().to_owned(), id.to_owned())) {
        Some(e) if e.number == number => {
            e.outcome = r.map_or(Outcome::Ended, |r| Outcome::Done(r.clone()));
            true
        }
        _ => false,
    }
}

/// Gives up the sends of `server` that began on another connection than
/// `connection` and got no answer yet, and returns their message ids. An
/// answer is either here before, and used, or never used
/// ([`outbox_finish`]).
pub(crate) fn outbox_give_up(server: &ServerId, connection: u64) -> Vec<String> {
    let Ok(mut map) = OUTBOX.lock() else {
        return Vec::new();
    };
    let old: Vec<(String, String)> = map
        .iter()
        .filter(|((s, _), e)| {
            s == server.as_str()
                && e.connection != connection
                && matches!(e.outcome, Outcome::InFlight(_))
        })
        .map(|(k, _)| k.clone())
        .collect();
    let mut ids = Vec::new();
    let mut tasks = Vec::new();
    for k in old {
        if let Some(e) = map.remove(&k) {
            ids.push(k.1);
            if let Outcome::InFlight(Some(task)) = e.outcome {
                tasks.push(task);
            }
        }
    }
    drop(map);
    for task in tasks {
        task.abort();
    }
    ids
}

pub(crate) fn outbox_forget(server: &ServerId, id: &str) {
    if let Ok(mut map) = OUTBOX.lock() {
        map.remove(&(server.as_str().to_owned(), id.to_owned()));
    }
}

/// The account is signed out: nothing waits for its sends any more. What runs
/// is not aborted here, and its result is not used.
pub(crate) fn outbox_forget_all(server: &ServerId) {
    if let Ok(mut map) = OUTBOX.lock() {
        map.retain(|(s, _), _| s != server.as_str());
    }
}

/// Drops the result of message `id`, which is no longer unsent; a send that
/// still runs stays.
pub(crate) fn outbox_forget_done(server: &ServerId, id: &str) {
    let key = (server.as_str().to_owned(), id.to_owned());
    if let Ok(mut map) = OUTBOX.lock()
        && map
            .get(&key)
            .is_some_and(|e| matches!(e.outcome, Outcome::Done(_)))
    {
        map.remove(&key);
    }
}

pub(super) fn outbox_in_flight(server: &ServerId, id: &str) -> bool {
    OUTBOX.lock().ok().is_some_and(|m| {
        m.get(&(server.as_str().to_owned(), id.to_owned()))
            .is_some_and(|e| !matches!(e.outcome, Outcome::Done(_)))
    })
}

/// Whether message `id` is being sent, or its result is not applied yet.
pub(crate) fn outbox_sending(server: &ServerId, id: &str) -> bool {
    OUTBOX
        .lock()
        .ok()
        .is_some_and(|m| m.contains_key(&(server.as_str().to_owned(), id.to_owned())))
}

/// Takes the finished sends of room `rid`.
pub(super) fn outbox_take_done(
    server: &ServerId,
    rid: &str,
) -> Vec<(String, Res<Box<rocketchat::models::Message>>)> {
    let Ok(mut map) = OUTBOX.lock() else {
        return Vec::new();
    };
    let keys: Vec<(String, String)> = map
        .iter()
        .filter(|((s, _), e)| {
            s == server.as_str() && e.rid == rid && matches!(e.outcome, Outcome::Done(_))
        })
        .map(|(k, _)| k.clone())
        .collect();
    keys.into_iter()
        .filter_map(|k| match map.remove(&k)?.outcome {
            Outcome::Done(r) => Some((k.1, r)),
            Outcome::InFlight(_) | Outcome::Ended => None,
        })
        .collect()
}
