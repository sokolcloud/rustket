//! Searching the messages of every room (`Account.open_message_search`, the
//! `MessageSearch` object), as the desktop's search view does
//! (`crates/rustket/src/app/search.rs`; the run is the core's
//! `search::SearchRun`, what drives it `search::server`).
//!
//! One search per account, with one run at a time: `set_query` starts a new
//! run and ends the one before it. The server is asked in one server-wide
//! request when its provider allows it, otherwise room by room, the most
//! recently active first (at most [`MAX_ROOMS`]), at most two requests at
//! once and paced by the backend's interval and the server's rate limits
//! (`Pacing`, shared by the runs of a session). The provider is looked up
//! once per session, with the core's back-off after a failure
//! (`chat.search` meanwhile).
//!
//! The actor never waits: each request runs in a task of its own that posts
//! its answer back with its run and target, and a pause of the pacing is a
//! timer task that posts a tick. An answer of an older run, of a target not
//! in flight or of an older login (`epoch`) is dropped; a new run, `detach`,
//! a sign-out and a suspension abort the requests in flight. No request (the
//! provider's lookup included) starts while the app is suspended, without a
//! client, for a cleartext server the host does not allow, or while the
//! session is not connected (the run waits for it, as the desktop's does). A
//! request with the words waits also, as a message does, until a sync brought
//! the rooms as they are on this connection (the core's `is_up_to_date`): a
//! room encrypted meanwhile is known then. A stream that stays down holds
//! nothing back (`session::is_caught_up` would wait for it). A suspension or a
//! client that went away stops a run that is not over
//! (`Stopped { NotConnected }`). Requests go only through the account's REST
//! client.
//!
//! A run's states: *unplanned* (the account's rooms are not loaded yet: its
//! plan is made at the first batch after the first load), *awaiting the
//! backend* (the provider is not known: planned with it when the lookup
//! answers, a failed lookup meaning `chat.search`), *asking* (requests while
//! connected, waiting for the pacing, for the rooms to be up to date or for a
//! back-off), then `Done` or `Stopped`. A new session plans a run again that
//! has had no answer and has nothing in flight (with the new session's provider). Any of
//! the waits ends with a new query, `detach`, a sign-out, or a suspension
//! (`Stopped { NotConnected }`: the client is gone while suspended).
//!
//! A hit's record (`SearchHit`) is built once, when its message enters the
//! run (again when an answer brings it changed); the run itself keeps only
//! the message's ids and time. A publish copies what it shows: at most
//! [`MAX_GROUPS`] groups of [`GROUP_HITS`] hits, the rooms' lists only for
//! the rooms that changed.
//!
//! The query, the hits' texts and the rooms' names reach no log line and no
//! error text: the commands and ends that carry them have no `Debug`, and
//! failures are logged by their kind.

use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rocketchat::RestClient;
use rocketchat::models::{Message, SearchProvider};
use rustket_core::inbox::load::{LoadFailure, load_failure};
use rustket_core::search::{
    Backend, GLOBAL_LIMIT, Next, PER_ROOM_LIMIT, Pacing, Provider, RunPlan, SearchQuery, SearchRun,
    Target, backend, fetch, note_failure,
};
use rustket_core::workspace::{Changes, ConnectionState};
use tokio::task::AbortHandle;

use super::Account;
use super::actor::{Actor, Cmd, Done, Reply};
use super::{lifecycle, rooms, view};
use crate::FfiError;
use crate::dto::search::{
    self as dto, MessageSearchSnapshot, SearchClosedReason, SearchGroup, SearchHit, SearchPhase,
    SearchStop,
};
use crate::dto::text::MAX_ID_LEN;
use crate::dto::timeline::shown_filter;
use crate::error::ErrorInfo;
use crate::message_search::{MessageSearch, MessageSearchObserver, SearchShared};

/// Rooms a run asks one by one at most: the most recently active.
pub(crate) const MAX_ROOMS: usize = 200;
/// Hits a run holds at most; at the bound no further request starts.
pub(crate) const MAX_HITS: usize = 1000;
/// Groups a snapshot shows at most.
pub(crate) const MAX_GROUPS: usize = 100;
/// Hits a group of a snapshot shows at most.
pub(crate) const GROUP_HITS: usize = 5;

/// Commands of this area. No `Debug`: the query is the user's.
pub(crate) enum SearchCmd {
    Open {
        handle: u64,
        shared: Arc<SearchShared>,
        reply: Reply<()>,
    },
    Query {
        handle: u64,
        text: String,
        reply: Reply<u64>,
    },
    Close {
        handle: u64,
    },
    /// Moves this area's clock ahead (the tests of the back-offs).
    TestClock {
        advance: Duration,
    },
    /// Sets the bound of hits (read at every answer).
    TestMaxHits {
        max: usize,
    },
}

/// Ends of this area's work. No `Debug`: the answers carry messages.
pub(crate) enum SearchDone {
    Provider {
        epoch: u64,
        /// The number of the lookup (`SearchState::lookup`).
        seq: u64,
        result: rocketchat::Result<Option<SearchProvider>>,
    },
    Fetched {
        epoch: u64,
        /// The run's id (its serial).
        run: u64,
        target: Target,
        result: rocketchat::Result<Vec<Message>>,
    },
    /// A pause of the pacing ended.
    Tick { seq: u64 },
}

/// The account's search and what its runs share.
pub(super) struct SearchState {
    open: Option<Open>,
    /// The server's provider as far as this session knows it.
    provider: Provider,
    /// The number of the provider's lookup in flight.
    lookup: Option<u64>,
    /// When requests may start, shared by the runs of a session.
    pacing: Pacing,
    /// Numbers the lookups and the timers.
    seq: u64,
    /// Numbers the queries (`set_query`'s answer) and the runs.
    serial: u64,
    /// How far the tests moved this area's clock ahead ([`now`]).
    clock: Duration,
    /// [`MAX_HITS`], smaller in some tests.
    max_hits: usize,
}

impl Default for SearchState {
    fn default() -> Self {
        Self {
            open: None,
            provider: Provider::default(),
            lookup: None,
            pacing: Pacing::default(),
            seq: 0,
            serial: 0,
            clock: Duration::ZERO,
            max_hits: MAX_HITS,
        }
    }
}

/// The open search.
struct Open {
    handle: u64,
    shared: Arc<SearchShared>,
    /// The serial of the last `set_query` (0: none yet).
    serial: u64,
    run: Option<Run>,
    /// The requests in flight of `run`.
    requests: Requests,
    /// The timer armed for a pause: when it fires and its number.
    timer: Option<Timer>,
    /// What was published last: the header, the results' revision and the
    /// groups built for it.
    published: Option<Published>,
    /// The room hits of the shared map are of an older run: cleared at the
    /// next publish.
    clear_rooms: bool,
    /// A room of the groups changed what it shows of itself (its name, its
    /// kind, its picture, it went): the groups are built again.
    rooms_changed: bool,
}

/// What was published last (the groups themselves are only in the
/// snapshot's slot).
struct Published {
    header: Header,
    /// `(serial, revision)` of the results the groups were built from.
    results: (u64, u64),
    /// What each room the groups went through showed of itself
    /// ([`face`]; `None`: gone from the workspace).
    faces: HashMap<String, Option<u64>>,
}

/// The snapshot without its groups.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Header {
    serial: u64,
    phase: SearchPhase,
    rooms_done: u32,
    rooms_total: u32,
    rooms_failed: u32,
    rooms_encrypted: u32,
    rooms_skipped: u32,
    hits_total: u32,
}

struct Timer {
    at: Instant,
    seq: u64,
    task: AbortHandle,
}

impl Drop for Timer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// The requests in flight of a run, aborted when it goes.
#[derive(Default)]
struct Requests(HashMap<Target, AbortHandle>);

impl Requests {
    fn abort_all(&mut self) {
        for (_, task) in self.0.drain() {
            task.abort();
        }
    }
}

impl Drop for Requests {
    fn drop(&mut self) {
        self.abort_all();
    }
}

/// One run: the core's state machine and the hits it found.
struct Run {
    /// An empty placeholder while `unplanned`.
    run: SearchRun,
    /// The parsed query, to plan the run (again).
    query: SearchQuery,
    /// The plan waits for the account's rooms (its first load).
    unplanned: bool,
    /// An answer of this run came: it is not planned again.
    answered: bool,
    /// The rooms asked so far (the counters leave out the rooms a stop
    /// gave up without asking them).
    asked: HashSet<String>,
    /// Why the facade stopped it (the bound of hits, no client).
    stop: Option<SearchStop>,
    /// Rooms the plan asks one by one (after the cut to [`MAX_ROOMS`]).
    planned: usize,
    /// Rooms left out by the cut.
    skipped: usize,
    /// Rooms a server-wide search covers: every one the plan found.
    all_rooms: usize,
    /// Names as the user set them when the run started.
    real_names: bool,
    results: Results,
}

impl Run {
    /// Whether a server-wide request carries the run.
    fn global(&self) -> bool {
        !self.unplanned && !self.run.awaiting_backend() && self.run.backend == Backend::Global
    }

    /// Requests are still to come (not stopped, not over).
    fn active(&self) -> bool {
        self.stop.is_none() && !self.run.stopped && !self.run.is_finished()
    }
}

// --- the hits ---------------------------------------------------------------

/// The hits of a run, ordered for the snapshot: rooms by their newest hit
/// (newest first, then by id), each room's hits newest first (then by id).
/// Every change costs a few map and tree steps: nothing is sorted at a
/// publish.
#[derive(Default)]
pub(crate) struct Results {
    hits: HashMap<String, Held>,
    rooms: HashMap<String, RoomHits>,
    /// `(newest hit's time, rid)` of every room with hits.
    order: BTreeSet<(Reverse<i64>, String)>,
    /// Bumped by every change.
    revision: u64,
    /// Rooms whose hits changed since the last publish.
    changed: HashSet<String>,
}

struct Held {
    rid: String,
    /// `_updatedAt` of the message the record was built from.
    updated: Option<i64>,
    hit: SearchHit,
}

#[derive(Default)]
struct RoomHits {
    /// `(time, message id)`, newest first.
    hits: BTreeSet<(Reverse<i64>, String)>,
    /// The server's answer for the room reached its limit.
    cut: bool,
}

impl RoomHits {
    fn newest(&self) -> Option<Reverse<i64>> {
        self.hits.first().map(|(ts, _)| *ts)
    }
}

impl Results {
    pub(crate) fn len(&self) -> usize {
        self.hits.len()
    }

    /// Whether message `id` of room `rid` is held as built from the copy
    /// updated at `updated`.
    fn holds(&self, id: &str, rid: &str, updated: Option<i64>) -> bool {
        self.hits
            .get(id)
            .is_some_and(|h| h.rid == rid && h.updated == updated)
    }

    fn contains(&self, id: &str) -> bool {
        self.hits.contains_key(id)
    }

    /// Holds `hit` of room `rid` (in place of an older record of its
    /// message, of whatever room).
    pub(crate) fn insert(&mut self, rid: &str, updated: Option<i64>, hit: SearchHit) {
        let id = hit.message_id.clone();
        if let Some(old) = self.hits.remove(&id) {
            self.detach(&old.rid, (Reverse(old.hit.ts_ms), id.clone()));
        }
        let ts = Reverse(hit.ts_ms);
        let room = self.rooms.entry(rid.to_owned()).or_default();
        let before = room.newest();
        room.hits.insert((ts, id.clone()));
        let after = room.newest();
        if before != after {
            if let Some(b) = before {
                self.order.remove(&(b, rid.to_owned()));
            }
            if let Some(a) = after {
                self.order.insert((a, rid.to_owned()));
            }
        }
        self.hits.insert(
            id,
            Held {
                rid: rid.to_owned(),
                updated,
                hit,
            },
        );
        self.changed.insert(rid.to_owned());
        self.revision += 1;
    }

    /// Removes `key` from room `rid`'s hits, and the room when it has none
    /// left.
    fn detach(&mut self, rid: &str, key: (Reverse<i64>, String)) {
        let Some(room) = self.rooms.get_mut(rid) else {
            return;
        };
        let before = room.newest();
        room.hits.remove(&key);
        let after = room.newest();
        if before != after {
            if let Some(b) = before {
                self.order.remove(&(b, rid.to_owned()));
            }
            if let Some(a) = after {
                self.order.insert((a, rid.to_owned()));
            }
        }
        if room.hits.is_empty() {
            self.rooms.remove(rid);
        }
        self.changed.insert(rid.to_owned());
    }

    /// The server's answer for room `rid` reached its limit.
    pub(crate) fn mark_cut(&mut self, rid: &str) {
        if let Some(room) = self.rooms.get_mut(rid)
            && !room.cut
        {
            room.cut = true;
            self.revision += 1;
        }
    }

    /// Every hit of room `rid`, newest first.
    pub(crate) fn room_hits(&self, rid: &str) -> Vec<SearchHit> {
        self.rooms.get(rid).map_or_else(Vec::new, |room| {
            room.hits
                .iter()
                .filter_map(|(_, id)| self.hits.get(id))
                .map(|h| h.hit.clone())
                .collect()
        })
    }

    /// Rooms with hits in the snapshot's order: `(rid, newest hits up to
    /// `n`, count, cut)`, read lazily.
    pub(crate) fn groups(
        &self,
        n: usize,
    ) -> impl Iterator<Item = (&str, Vec<SearchHit>, usize, bool)> + '_ {
        self.order.iter().filter_map(move |(_, rid)| {
            let room = self.rooms.get(rid)?;
            let hits = room
                .hits
                .iter()
                .take(n)
                .filter_map(|(_, id)| self.hits.get(id))
                .map(|h| h.hit.clone())
                .collect();
            Some((rid.as_str(), hits, room.hits.len(), room.cut))
        })
    }

    pub(crate) fn rooms_with_hits(&self) -> usize {
        self.order.len()
    }

    /// The rooms whose hits changed since the last call, with their hits
    /// now (`None`: none left).
    fn take_changed(&mut self) -> Vec<(String, Option<Arc<Vec<SearchHit>>>)> {
        std::mem::take(&mut self.changed)
            .into_iter()
            .map(|rid| {
                let hits = self
                    .rooms
                    .contains_key(&rid)
                    .then(|| Arc::new(self.room_hits(&rid)));
                (rid, hits)
            })
            .collect()
    }
}

// --- the commands -------------------------------------------------------------

pub(super) fn handle(actor: &mut Actor, cmd: SearchCmd) {
    match cmd {
        SearchCmd::Open {
            handle,
            shared,
            reply,
        } => open(actor, handle, shared, reply),
        SearchCmd::Query {
            handle,
            text,
            reply,
        } => query(actor, handle, &text, reply),
        SearchCmd::Close { handle } => {
            if actor
                .search
                .open
                .as_ref()
                .is_some_and(|o| o.handle == handle)
            {
                // Its requests and timer are aborted with it; the object
                // released the observer already (`detach`).
                actor.search.open = None;
            }
        }
        SearchCmd::TestClock { advance } => actor.search.clock += advance,
        SearchCmd::TestMaxHits { max } => actor.search.max_hits = max,
    }
}

pub(super) fn done(actor: &mut Actor, done: SearchDone) {
    match done {
        SearchDone::Provider { epoch, seq, result } => {
            if epoch != actor.epoch || actor.search.lookup != Some(seq) {
                return;
            }
            actor.search.lookup = None;
            let now = now(actor);
            actor.search.provider = match result {
                Ok(p) => Provider::Known(p),
                Err(e) => {
                    log_failure(actor, &e, "search provider lookup failed");
                    let wait = match load_failure(&e) {
                        LoadFailure::RateLimited(d) => Some(d),
                        _ => None,
                    };
                    actor.search.provider.failed(now, wait)
                }
            };
        }
        SearchDone::Fetched {
            epoch,
            run,
            target,
            result,
        } => {
            if epoch == actor.epoch {
                fetched(actor, run, &target, result);
            }
        }
        SearchDone::Tick { seq } => {
            if let Some(open) = actor.search.open.as_mut()
                && open.timer.as_ref().is_some_and(|t| t.seq == seq)
            {
                open.timer = None;
            }
        }
    }
}

/// `Account.open_message_search`: the search of handle `handle`, in place
/// of the one before it (`on_closed(Replaced)`).
fn open(actor: &mut Actor, handle: u64, shared: Arc<SearchShared>, reply: Reply<()>) {
    if !actor.is_signed_in() {
        let _ = reply.send(Err(FfiError::NotSignedIn));
        return;
    }
    if let Some(old) = actor.search.open.take() {
        end_later(actor, old, SearchClosedReason::Replaced);
    }
    actor.search.open = Some(Open {
        handle,
        shared,
        serial: 0,
        run: None,
        requests: Requests::default(),
        timer: None,
        published: None,
        clear_rooms: false,
        rooms_changed: false,
    });
    rooms::answer(actor, reply, Ok(()));
}

/// Ends `open` with `on_closed(reason)` once the batch is published; its
/// requests and timer stop now.
fn end_later(actor: &mut Actor, open: Open, reason: SearchClosedReason) {
    let shared = open.shared.clone();
    drop(open);
    rooms::later(actor, move || shared.end(reason));
}

/// `MessageSearch.set_query`: a new run of `text` on handle `handle`.
fn query(actor: &mut Actor, handle: u64, text: &str, reply: Reply<u64>) {
    let refusal = if actor
        .search
        .open
        .as_ref()
        .is_none_or(|o| o.handle != handle)
    {
        Some(FfiError::UnknownRoom)
    } else if lifecycle::is_suspended(actor) {
        Some(FfiError::NotConnected)
    } else if let Err(e) = actor.check_cleartext() {
        Some(e)
    } else if actor.rest.is_none() {
        Some(FfiError::NotConnected)
    } else {
        None
    };
    if let Some(e) = refusal {
        let _ = reply.send(Err(e));
        return;
    }
    actor.search.serial += 1;
    let serial = actor.search.serial;
    let q = SearchQuery::parse(text);
    let run = (!q.is_empty()).then(|| new_run(actor, q, serial));
    if let Some(open) = actor.search.open.as_mut() {
        open.requests.abort_all();
        open.timer = None;
        open.serial = serial;
        open.run = run;
        open.clear_rooms = true;
    }
    rooms::answer(actor, reply, Ok(serial));
}

/// The run `serial` of the parsed (non-empty) query `q`: unplanned until
/// the account's rooms are loaded, then waiting for the backend unless the
/// provider is known.
fn new_run(actor: &mut Actor, q: SearchQuery, serial: u64) -> Run {
    let pref = rooms::real_names(actor);
    let real_names = actor.ws.use_real_names(pref);
    if !view::is_loaded(actor) {
        return Run {
            run: SearchRun::deferred(serial, String::new(), Vec::new(), 0, false),
            query: q,
            unplanned: true,
            answered: false,
            asked: HashSet::new(),
            stop: None,
            planned: 0,
            skipped: 0,
            all_rooms: 0,
            real_names,
            results: Results::default(),
        };
    }
    let mut plan = RunPlan::new(&actor.ws, &q);
    let all_rooms = plan.rooms.len();
    let skipped = all_rooms.saturating_sub(MAX_ROOMS);
    plan.rooms.truncate(MAX_ROOMS);
    let planned = plan.rooms.len();
    // No local search here: `only` is for one.
    let (mut run, _only) = plan.into_run(serial);
    if let Some(b) = backend(&actor.search.provider) {
        run.start_server(b);
    }
    Run {
        run,
        query: q,
        unplanned: false,
        answered: false,
        asked: HashSet::new(),
        stop: None,
        planned,
        skipped,
        all_rooms,
        real_names,
        results: Results::default(),
    }
}

// --- driving the run ------------------------------------------------------------

/// This area's clock: the monotonic one, moved ahead by the tests.
fn now(actor: &Actor) -> Instant {
    Instant::now() + actor.search.clock
}

/// The client a request may start with now: none while suspended, without
/// a client or for a cleartext server the host does not allow.
fn client(actor: &Actor) -> Option<RestClient> {
    if lifecycle::is_suspended(actor) || actor.check_cleartext().is_err() {
        return None;
    }
    actor.rest.clone()
}

/// After each batch: the provider's lookup when it is due, the run's next
/// requests (or its timer), then the snapshot when something it shows
/// changed.
pub(super) fn after_batch(actor: &mut Actor, changes: &Changes) {
    if actor.search.open.is_none() {
        return;
    }
    if faces_changed(actor, changes)
        && let Some(open) = actor.search.open.as_mut()
    {
        open.rooms_changed = true;
    }
    drive(actor);
    publish(actor);
}

/// Whether a room the published groups went through shows itself
/// otherwise now (only the rooms of `changes` are looked at).
fn faces_changed(actor: &mut Actor, changes: &Changes) -> bool {
    fn published(actor: &Actor) -> Option<&HashMap<String, Option<u64>>> {
        actor
            .search
            .open
            .as_ref()
            .and_then(|o| o.published.as_ref())
            .map(|p| &p.faces)
    }
    if !published(actor).is_some_and(|f| changes.rooms.iter().any(|rid| f.contains_key(rid))) {
        return false;
    }
    let opts = view::find_options(actor);
    let Some(faces) = published(actor) else {
        return false;
    };
    changes.rooms.iter().any(|rid| {
        faces
            .get(rid)
            .is_some_and(|f| *f != face(&actor.ws, &actor.url, rid, &opts))
    })
}

/// What room `rid`'s group shows of the room (its name, kind and picture),
/// hashed; `None` for a room the groups leave out (gone).
fn face(
    ws: &rustket_core::Workspace,
    url: &rocketchat::ServerUrl,
    rid: &str,
    opts: &rustket_core::room_list::RoomListOptions,
) -> Option<u64> {
    let item = ws
        .room(rid)
        .filter(|e| e.sub.is_some())
        .map(|e| rustket_core::room_list::item(ws, e, opts))?;
    dto::group(&item, url, Vec::new(), 0, false).map(|g| face_of(&g))
}

fn face_of(g: &SearchGroup) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (&g.name, g.kind, &g.avatar_url).hash(&mut h);
    h.finish()
}

/// Plans the run that waited for the account's rooms once they are loaded.
fn plan_loaded(actor: &mut Actor) {
    let waiting = actor
        .search
        .open
        .as_ref()
        .and_then(|o| o.run.as_ref())
        .is_some_and(|r| r.unplanned && r.active());
    if waiting && view::is_loaded(actor) {
        replan(actor);
    }
}

/// Makes the open run's plan again, from its query, as a new run of the
/// same serial (nothing of it is in flight).
fn replan(actor: &mut Actor) {
    let Some(open) = actor.search.open.as_ref() else {
        return;
    };
    let Some(q) = open.run.as_ref().map(|r| r.query.clone()) else {
        return;
    };
    let serial = open.serial;
    let run = new_run(actor, q, serial);
    if let Some(open) = actor.search.open.as_mut() {
        open.requests.abort_all();
        open.timer = None;
        open.run = Some(run);
    }
}

fn drive(actor: &mut Actor) {
    let now = now(actor);
    let client = client(actor);
    let connected = *actor.ws.connection() == ConnectionState::Connected;
    // The sync that makes it so is an input: the call after its batch goes on.
    let up_to_date = connected && actor.ws.is_up_to_date();
    if let Some(rest) = &client
        && connected
        && actor.search.provider.due(now)
    {
        lookup(actor, rest.clone());
    }
    plan_loaded(actor);
    let known = backend(&actor.search.provider);
    let (tx, epoch) = (actor.done_tx.clone(), actor.epoch);
    let s = &mut actor.search;
    let Some(open) = s.open.as_mut() else {
        return;
    };
    let Some(run) = open.run.as_mut() else {
        return;
    };
    if let Some(b) = known
        && !run.unplanned
        && run.run.awaiting_backend()
    {
        run.run.start_server(b);
    }
    if !run.active() {
        return;
    }
    let Some(rest) = client else {
        // Suspended, or the client went: the run cannot go on.
        run.stop = Some(SearchStop::NotConnected);
        open.requests.abort_all();
        open.timer = None;
        return;
    };
    if !up_to_date || run.unplanned || run.run.awaiting_backend() {
        return;
    }
    // Rooms that became encrypted, or are not known any more, since the plan.
    run.run.leave_encrypted(&actor.ws);
    loop {
        match run.run.next(now, &mut s.pacing) {
            Next::Fetch(target) => {
                if let Target::Room(rid) = &target {
                    run.asked.insert(rid.clone());
                }
                let task = spawn_fetch(
                    &tx,
                    epoch,
                    rest.clone(),
                    run.run.id,
                    run.run.backend,
                    target.clone(),
                    run.run.server_query.clone(),
                );
                open.requests.0.insert(target, task);
            }
            Next::Wait(at) => {
                let armed = open.timer.as_ref().map(|t| t.at);
                if armed.is_none_or(|a| a > at || a <= now) {
                    s.seq += 1;
                    let seq = s.seq;
                    let tx = tx.clone();
                    let wait = at.saturating_duration_since(now);
                    let task = tokio::spawn(async move {
                        tokio::time::sleep(wait).await;
                        let _ = tx.send(Done::Search(SearchDone::Tick { seq }));
                    })
                    .abort_handle();
                    open.timer = Some(Timer { at, seq, task });
                }
                break;
            }
            Next::Idle => break,
        }
    }
}

/// Starts the provider's lookup.
fn lookup(actor: &mut Actor, rest: RestClient) {
    let s = &mut actor.search;
    s.provider = s.provider.loading();
    s.seq += 1;
    let seq = s.seq;
    s.lookup = Some(seq);
    let (tx, epoch) = (actor.done_tx.clone(), actor.epoch);
    tokio::spawn(async move {
        let result = rest.search_provider().await;
        let _ = tx.send(Done::Search(SearchDone::Provider { epoch, seq, result }));
    });
}

/// Starts the request of `target`; its answer comes back as
/// `SearchDone::Fetched`.
fn spawn_fetch(
    tx: &tokio::sync::mpsc::UnboundedSender<Done>,
    epoch: u64,
    rest: RestClient,
    run: u64,
    backend: Backend,
    target: Target,
    query: String,
) -> AbortHandle {
    let tx = tx.clone();
    tokio::spawn(async move {
        let result = fetch(&rest, backend, &target, &query).await;
        let _ = tx.send(Done::Search(SearchDone::Fetched {
            epoch,
            run,
            target,
            result,
        }));
    })
    .abort_handle()
}

/// The answer of `target` of run `run_id`.
fn fetched(
    actor: &mut Actor,
    run_id: u64,
    target: &Target,
    result: rocketchat::Result<Vec<Message>>,
) {
    let now = now(actor);
    if let Err(e) = &result {
        log_failure(actor, e, "message search request failed");
    }
    let Actor {
        ws, url, search, ..
    } = actor;
    let max_hits = search.max_hits;
    let Some(open) = search.open.as_mut() else {
        return;
    };
    let Some(run) = open.run.as_mut().filter(|r| r.run.id == run_id) else {
        return;
    };
    if open.requests.0.remove(target).is_none() {
        // Not in flight: its hits are not taken.
        return;
    }
    run.answered = true;
    if run.stop.is_some() {
        return;
    }
    match result {
        Ok(found) => {
            let (kept, overflow) = accept(ws, url, run, target, found, max_hits);
            run.run.finish(target, Ok(kept), now, &mut search.pacing);
            let full = run.results.len() >= max_hits;
            if overflow || (full && !run.run.is_finished()) {
                run.stop = Some(SearchStop::TooMany);
                open.requests.abort_all();
                open.timer = None;
            }
        }
        Err(e) => {
            note_failure(&mut run.run, &e);
            run.run
                .finish(target, Err(load_failure(&e)), now, &mut search.pacing);
        }
    }
}

/// Takes the hits of `found` (the answer of `target`) into `run`'s results:
/// at most the request's limit of it is read; a message of another room
/// than the one asked, of a room the user is not in (a server-wide answer),
/// without an id, encrypted, a system message or one the timeline does not
/// show is left out. Returns what the core's run is told (each kept
/// message's ids and time only) and whether a hit was left out at the bound
/// of `max_hits`.
fn accept(
    ws: &rustket_core::Workspace,
    url: &rocketchat::ServerUrl,
    run: &mut Run,
    target: &Target,
    mut found: Vec<Message>,
    max_hits: usize,
) -> (Vec<Message>, bool) {
    let limit = match target {
        Target::All => GLOBAL_LIMIT,
        Target::Room(_) => PER_ROOM_LIMIT,
    } as usize;
    let cut = found.len() >= limit;
    found.truncate(limit);
    let mut kept = Vec::new();
    let mut overflow = false;
    let mut touched: HashSet<String> = HashSet::new();
    for m in found {
        let ours = match target {
            Target::Room(rid) => m.rid == *rid,
            Target::All => {
                m.rid.len() <= MAX_ID_LEN
                    && ws.subscription(&m.rid).is_some()
                    && !ws.is_service_room(&m.rid)
            }
        };
        if !ours || m.id.is_empty() || m.is_encrypted() {
            continue;
        }
        let shown = shown_filter(ws, &m.rid);
        if !dto::listed(&m, &m.rid, &shown) {
            continue;
        }
        let updated = m.updated_at.map(|d| d.timestamp_millis());
        if !run.results.holds(&m.id, &m.rid, updated) {
            if !run.results.contains(&m.id) && run.results.len() >= max_hits {
                overflow = true;
                continue;
            }
            let hit = dto::hit(ws, url, &m, run.real_names, None);
            run.results.insert(&m.rid, updated, hit);
        }
        touched.insert(m.rid.clone());
        kept.push(Message {
            id: m.id,
            rid: m.rid,
            ts: m.ts,
            ..Message::default()
        });
    }
    if cut {
        for rid in &touched {
            run.results.mark_cut(rid);
        }
    }
    (kept, overflow)
}

/// Never the query or a name: the kind of the error only.
fn log_failure(actor: &Actor, e: &rocketchat::Error, what: &'static str) {
    let kind = ErrorInfo::from(&FfiError::of_action(e)).kind;
    tracing::debug!(server = %actor.sid, kind = ?kind, "{what}");
}

// --- publishing -----------------------------------------------------------------

/// The header of `open` now.
fn header(open: &Open, pacing: &Pacing, now: Instant) -> Header {
    let n = |v: usize| u32::try_from(v).unwrap_or(u32::MAX);
    let Some(run) = &open.run else {
        let idle = MessageSearchSnapshot::idle(open.serial);
        return Header {
            serial: idle.serial,
            phase: idle.phase,
            rooms_done: 0,
            rooms_total: 0,
            rooms_failed: 0,
            rooms_encrypted: 0,
            rooms_skipped: 0,
            hits_total: 0,
        };
    };
    let core = &run.run;
    let phase = if let Some(why) = run.stop {
        SearchPhase::Stopped { why }
    } else if core.stopped {
        SearchPhase::Stopped {
            why: if core.too_large {
                SearchStop::TooLarge
            } else {
                SearchStop::Rejected
            },
        }
    } else if core.is_finished() {
        SearchPhase::Done
    } else if pacing.paused_until(now).is_some() {
        SearchPhase::Waiting
    } else {
        SearchPhase::Searching
    };
    let (done, total) = core.progress();
    // Rooms a stop gave up without asking them: counted by neither.
    let not_asked = core
        .failed
        .iter()
        .filter(|rid| !run.asked.contains(*rid))
        .count();
    let (rooms_done, rooms_total, rooms_skipped) = if run.global() {
        (if done > 0 { run.all_rooms } else { 0 }, run.all_rooms, 0)
    } else if core.awaiting_backend() {
        (0, run.planned, run.skipped)
    } else {
        (done.saturating_sub(not_asked), total, run.skipped)
    };
    Header {
        serial: open.serial,
        phase,
        rooms_done: n(rooms_done),
        rooms_total: n(rooms_total),
        rooms_failed: n(core.failed.len().saturating_sub(not_asked)),
        rooms_encrypted: n(core.encrypted),
        rooms_skipped: n(rooms_skipped),
        hits_total: n(run.results.len()),
    }
}

/// Publishes the snapshot when its header, its results or a room of its
/// groups changed, and the rooms' lists that changed with it. A change of
/// the header alone changes the published snapshot in place.
fn publish(actor: &mut Actor) {
    let now = now(actor);
    let Some(open) = actor.search.open.as_ref() else {
        return;
    };
    let header = header(open, &actor.search.pacing, now);
    let results = open
        .run
        .as_ref()
        .map_or((open.serial, 0), |r| (open.serial, r.results.revision));
    let rebuild =
        open.rooms_changed || open.published.as_ref().is_none_or(|p| p.results != results);
    if !rebuild && open.published.as_ref().is_some_and(|p| p.header == header) {
        return;
    }
    let built = rebuild.then(|| groups(actor));
    let Some(open) = actor.search.open.as_mut() else {
        return;
    };
    let changed = open
        .run
        .as_mut()
        .map(|r| r.results.take_changed())
        .unwrap_or_default();
    open.rooms_changed = false;
    let clear = std::mem::take(&mut open.clear_rooms);
    let (snapshot, faces) = match built {
        Some(b) => {
            let mut s = MessageSearchSnapshot::idle(header.serial);
            s.groups = b.groups;
            s.groups_more = b.more;
            set_header(&mut s, &header);
            (Some(s), b.faces)
        }
        None => (
            None,
            open.published.take().map(|p| p.faces).unwrap_or_default(),
        ),
    };
    open.shared
        .publish(header.serial, clear, changed, |slot| match snapshot {
            Some(s) => slot.put_changed(s),
            None => slot.modify(|s| set_header(s, &header)),
        });
    open.published = Some(Published {
        header,
        results,
        faces,
    });
}

/// Writes `h` into `s`; whether that changed it.
fn set_header(s: &mut MessageSearchSnapshot, h: &Header) -> bool {
    let before = (
        s.serial,
        s.phase,
        s.rooms_done,
        s.rooms_total,
        s.rooms_failed,
        s.rooms_encrypted,
        s.rooms_skipped,
        s.hits_total,
    );
    let after = (
        h.serial,
        h.phase,
        h.rooms_done,
        h.rooms_total,
        h.rooms_failed,
        h.rooms_encrypted,
        h.rooms_skipped,
        h.hits_total,
    );
    (
        s.serial,
        s.phase,
        s.rooms_done,
        s.rooms_total,
        s.rooms_failed,
        s.rooms_encrypted,
        s.rooms_skipped,
        s.hits_total,
    ) = after;
    before != after
}

/// The groups of a snapshot, and what their rooms show of themselves.
struct Built {
    groups: Vec<SearchGroup>,
    more: u32,
    faces: HashMap<String, Option<u64>>,
}

/// The groups of the open run: at most [`MAX_GROUPS`] rooms of the
/// workspace, as the room list names and pictures them (a room the
/// workspace no longer has is left out), and how many rooms with hits are
/// beyond them (gone ones after the last group included). Reads only the
/// rooms it goes through.
fn groups(actor: &mut Actor) -> Built {
    let opts = view::find_options(actor);
    let mut built = Built {
        groups: Vec::new(),
        more: 0,
        faces: HashMap::new(),
    };
    let Some(run) = actor.search.open.as_ref().and_then(|o| o.run.as_ref()) else {
        return built;
    };
    let (ws, url) = (&actor.ws, &actor.url);
    let mut gone = 0usize;
    for (rid, hits, count, cut) in run.results.groups(GROUP_HITS) {
        if built.groups.len() >= MAX_GROUPS {
            break;
        }
        let item = ws
            .room(rid)
            .filter(|e| e.sub.is_some())
            .map(|e| rustket_core::room_list::item(ws, e, &opts));
        match item.and_then(|i| dto::group(&i, url, hits, count, cut)) {
            Some(g) => {
                built.faces.insert(rid.to_owned(), Some(face_of(&g)));
                built.groups.push(g);
            }
            None => {
                built.faces.insert(rid.to_owned(), None);
                gone += 1;
            }
        }
    }
    let more = run
        .results
        .rooms_with_hits()
        .saturating_sub(built.groups.len() + gone);
    built.more = u32::try_from(more).unwrap_or(u32::MAX);
    built
}

// --- lifecycle --------------------------------------------------------------------

/// A new session is ready: the provider is looked up again and the pacing
/// starts over, as on the desktop; the run goes on. A run that has had no
/// answer and has nothing in flight is planned again: the new session's
/// lookup gives its backend.
pub(super) fn new_session(actor: &mut Actor) {
    let s = &mut actor.search;
    s.provider = Provider::Unknown;
    s.lookup = None;
    s.pacing = Pacing::default();
    let Some(open) = s.open.as_mut() else {
        return;
    };
    open.timer = None;
    let fresh = open.requests.0.is_empty()
        && open
            .run
            .as_ref()
            .is_some_and(|r| !r.unplanned && !r.answered && r.active());
    if fresh {
        replan(actor);
    }
}

/// The workspace is about to be replaced (sign-out, sign-in, a session the
/// server ended): the search ends with `on_closed(SignedOut)`, and the
/// session's provider and pacing go.
pub(super) fn workspace_replaced(actor: &mut Actor) {
    if let Some(open) = actor.search.open.take() {
        end_later(actor, open, SearchClosedReason::SignedOut);
    }
    let s = &mut actor.search;
    s.provider = Provider::Unknown;
    s.lookup = None;
    s.pacing = Pacing::default();
}

// --- the exported calls -----------------------------------------------------

/// For the facade's own tests (Rust only, not exported to the apps).
impl Account {
    /// Moves the clock of the message search's back-offs and pacing ahead
    /// by `by`; what is due by then starts at the end of the actor's batch.
    #[doc(hidden)]
    pub fn advance_search_clock_for_tests(&self, by: Duration) {
        let _ = self.send(Cmd::Search(SearchCmd::TestClock { advance: by }));
    }

    /// Sets the most hits a message search holds (1,000 by default), as
    /// read at every answer from now on.
    #[doc(hidden)]
    pub fn set_search_max_hits_for_tests(&self, max: u32) {
        let max = usize::try_from(max).unwrap_or(usize::MAX);
        let _ = self.send(Cmd::Search(SearchCmd::TestMaxHits { max }));
    }
}

#[uniffi::export]
impl Account {
    /// Opens a search of the messages of every room of the account, as the
    /// desktop's search view: one per account, so opening another ends this
    /// one (`on_closed(Replaced)`). `observer` gets its snapshots and, at
    /// most once, `on_closed`. The first snapshot (`Idle`) is published
    /// before this returns; search with `MessageSearch.set_query`. Refused:
    /// `NotSignedIn`. Cancelling the call (Kotlin) leaves nothing open.
    pub async fn open_message_search(
        &self,
        observer: Arc<dyn MessageSearchObserver>,
    ) -> Result<Arc<MessageSearch>, FfiError> {
        let shared = SearchShared::new(self.shared.notify_handle(), observer);
        // Made first: when the caller stops waiting, dropping it closes the
        // search the actor may have opened meanwhile.
        let search = Arc::new(MessageSearch::new(self.shared.clone(), shared.clone()));
        let handle = search.handle();
        self.ask(|reply| {
            Cmd::Search(SearchCmd::Open {
                handle,
                shared,
                reply,
            })
        })
        .await?;
        Ok(search)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::account::actor::tests::{app, bare_actor};
    use crate::dto::account::AccountPhase;
    use crate::dto::timeline::Author;
    use crate::runtime;
    use rocketchat::{RcDate, ServerUrl};
    use rustket_core::ServerId;
    use tokio::sync::oneshot;

    struct Quiet;

    impl MessageSearchObserver for Quiet {
        fn on_search(&self, _: MessageSearchSnapshot) -> Result<(), FfiError> {
            Ok(())
        }
        fn on_closed(&self, _: SearchClosedReason) -> Result<(), FfiError> {
            Ok(())
        }
    }

    /// A signed-in actor with a REST client and search `1` open (its
    /// `Open` answered); runs inside `f` with the facade's runtime entered.
    fn with_search(f: impl FnOnce(&mut Actor, &Arc<SearchShared>)) {
        let (_rk, app, listener) = app();
        let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let (mut actor, _cmd_tx) = bare_actor(&app, ServerId("s1".into()), &url);
        actor.credentials = Some(rocketchat::Credentials::new("u1", "token-1"));
        actor.phase = AccountPhase::SignedIn;
        let _rt = runtime::runtime().unwrap().enter();
        actor.rest = Some(
            RestClient::new(
                ServerUrl::parse(&url).unwrap(),
                &rustket_core::session::tls_for(&[]).unwrap(),
            )
            .unwrap(),
        );
        let shared = SearchShared::new(app.notifier.handle(), Arc::new(Quiet));
        let (reply, mut rx) = oneshot::channel();
        handle(
            &mut actor,
            SearchCmd::Open {
                handle: 1,
                shared: shared.clone(),
                reply,
            },
        );
        rooms::flush(&mut actor);
        assert!(matches!(rx.try_recv(), Ok(Ok(()))));
        f(&mut actor, &shared);
        drop(listener);
    }

    /// Makes the open search's run `serial`, planned over `rids` with the
    /// provider's backend.
    fn planned(actor: &mut Actor, serial: u64, rids: &[&str]) {
        let rooms = rids.iter().map(|r| (*r).to_owned()).collect();
        let open = actor.search.open.as_mut().unwrap();
        open.serial = serial;
        open.run = Some(Run {
            run: SearchRun::new(serial, "q".into(), Backend::Provider, rooms, 0, false),
            query: SearchQuery::parse("q"),
            unplanned: false,
            answered: false,
            asked: HashSet::new(),
            stop: None,
            planned: rids.len(),
            skipped: 0,
            all_rooms: rids.len(),
            real_names: false,
            results: Results::default(),
        });
    }

    /// Starts the next request of the open run as `drive` does (the task
    /// waits forever); returns its target.
    fn ask_next(actor: &mut Actor) -> Target {
        let now = now(actor);
        let s = &mut actor.search;
        let open = s.open.as_mut().unwrap();
        let run = open.run.as_mut().unwrap();
        // Each start honours the pacing's interval: start "later".
        s.pacing = Pacing::default();
        let Next::Fetch(t) = run.run.next(now, &mut s.pacing) else {
            panic!("nothing to ask");
        };
        if let Target::Room(rid) = &t {
            run.asked.insert(rid.clone());
        }
        let task = tokio::spawn(std::future::pending::<()>()).abort_handle();
        open.requests.0.insert(t.clone(), task);
        t
    }

    fn msgs(rid: &str, n: usize) -> Vec<Message> {
        (0..n)
            .map(|i| Message {
                id: format!("{rid}-{i}"),
                rid: rid.to_owned(),
                msg: "found".into(),
                ts: RcDate::from_millis(1_000 + i64::try_from(i).unwrap()),
                u: rocketchat::models::UserRef {
                    id: "u2".into(),
                    ..Default::default()
                },
                ..Message::default()
            })
            .collect()
    }

    fn hits_of(actor: &Actor) -> usize {
        let open = actor.search.open.as_ref().unwrap();
        open.run.as_ref().map_or(0, |r| r.results.len())
    }

    fn snapshot(shared: &SearchShared) -> MessageSearchSnapshot {
        shared.snapshot.get().unwrap()
    }

    /// `set_query`'s answer waits for the publish of its batch, and a caller
    /// that left before the actor read the query stops nothing: the query
    /// runs, its snapshot is published and the next query gets the next
    /// serial. Seen to catch: the reply sent before the publish (the answer
    /// came before the batch's end); a query skipped when its caller left.
    #[test]
    fn a_query_is_answered_after_its_publish_and_runs_without_its_caller() {
        with_search(|actor, shared| {
            let (reply, rx) = oneshot::channel();
            drop(rx);
            handle(
                actor,
                SearchCmd::Query {
                    handle: 1,
                    text: "found".into(),
                    reply,
                },
            );
            after_batch(actor, &Changes::default());
            rooms::flush(actor);
            let open = actor.search.open.as_ref().unwrap();
            assert_eq!(open.serial, 1);
            assert!(open.run.as_ref().is_some_and(|r| r.run.id == 1));
            assert_eq!(snapshot(shared).serial, 1);
            assert_eq!(snapshot(shared).phase, SearchPhase::Searching);

            let (reply, mut rx) = oneshot::channel();
            handle(
                actor,
                SearchCmd::Query {
                    handle: 1,
                    text: "other".into(),
                    reply,
                },
            );
            assert!(rx.try_recv().is_err(), "answered before the publish");
            after_batch(actor, &Changes::default());
            assert!(rx.try_recv().is_err(), "answered before the flush");
            rooms::flush(actor);
            assert!(matches!(rx.try_recv(), Ok(Ok(2))));
            assert_eq!(snapshot(shared).serial, 2);
        });
    }

    /// An answer of an older run is dropped, also when the new run asks the
    /// same room: none of its hits is taken. Seen to catch: the run's id not
    /// checked on an answer.
    #[test]
    fn an_answer_of_an_older_run_is_dropped() {
        with_search(|actor, _| {
            planned(actor, 2, &["r1"]);
            let t = ask_next(actor);
            fetched(actor, 1, &t, Ok(msgs("r1", 2)));
            assert_eq!(hits_of(actor), 0);
            fetched(actor, 2, &t, Ok(msgs("r1", 2)));
            assert_eq!(hits_of(actor), 2);
        });
    }

    /// An answer of a target that is not in flight (never asked, or already
    /// answered) is dropped before its hits are taken. Seen to catch: the
    /// target's request not looked up first.
    #[test]
    fn an_answer_of_a_target_not_in_flight_is_dropped() {
        with_search(|actor, _| {
            planned(actor, 1, &["r1", "r2"]);
            fetched(actor, 1, &Target::Room("r2".into()), Ok(msgs("r2", 2)));
            assert_eq!(hits_of(actor), 0);
            let t = ask_next(actor);
            fetched(actor, 1, &t, Ok(msgs("r1", 1)));
            fetched(actor, 1, &t, Ok(msgs("r1", 3)));
            assert_eq!(hits_of(actor), 1);
        });
    }

    /// The bound of hits reached by one answer stops the run and drops the
    /// other request in flight; that request's answer, already sent, is not
    /// counted. Seen to catch only with both the stop's check and the
    /// in-flight lookup removed (each alone drops it).
    #[test]
    fn an_answer_after_a_stop_is_not_counted() {
        with_search(|actor, _| {
            actor.search.max_hits = 2;
            planned(actor, 1, &["r1", "r2", "r3"]);
            let (t1, t2) = (ask_next(actor), ask_next(actor));
            fetched(actor, 1, &t1, Ok(msgs("r1", 2)));
            let open = actor.search.open.as_ref().unwrap();
            let run = open.run.as_ref().unwrap();
            assert_eq!(run.stop, Some(SearchStop::TooMany));
            assert!(open.requests.0.is_empty());
            fetched(actor, 1, &t2, Ok(msgs("r2", 2)));
            let run = actor.search.open.as_ref().unwrap().run.as_ref().unwrap();
            assert_eq!((run.run.progress().0, run.results.len()), (1, 2));
        });
    }

    /// A server-wide answer too large to load stops the run
    /// (`Stopped { TooLarge }`). Seen to catch: the failure not noted before
    /// the run is told (the stop then read `Rejected`).
    #[test]
    fn a_too_large_answer_stops_the_search() {
        with_search(|actor, shared| {
            let open = actor.search.open.as_mut().unwrap();
            open.serial = 1;
            open.run = Some(Run {
                run: SearchRun::new(1, "q".into(), Backend::Global, vec!["r1".into()], 0, false),
                query: SearchQuery::parse("q"),
                unplanned: false,
                answered: false,
                asked: HashSet::new(),
                stop: None,
                planned: 1,
                skipped: 0,
                all_rooms: 1,
                real_names: false,
                results: Results::default(),
            });
            let t = ask_next(actor);
            assert_eq!(t, Target::All);
            fetched(actor, 1, &t, Err(rocketchat::Error::BodyTooLarge));
            publish(actor);
            assert_eq!(
                snapshot(shared).phase,
                SearchPhase::Stopped {
                    why: SearchStop::TooLarge
                }
            );
        });
    }

    /// A new session plans again a run that has had no answer and has
    /// nothing in flight (here planned with `chat.search` after a failed
    /// lookup): it waits for the new session's provider. One that was
    /// answered goes on as it is. Seen to catch: no new plan at a new
    /// session.
    #[test]
    fn a_new_session_plans_a_fresh_run_again() {
        with_search(|actor, _| {
            crate::account::view::first_load_applied(actor);
            actor.search.provider = Provider::Unknown.failed(now(actor), None);
            planned(actor, 1, &["r1", "r2"]);
            new_session(actor);
            let run = actor.search.open.as_ref().unwrap().run.as_ref().unwrap();
            assert!(run.run.awaiting_backend() && !run.unplanned);
            assert_eq!(run.query, SearchQuery::parse("q"));

            planned(actor, 2, &["r1", "r2"]);
            let t = ask_next(actor);
            fetched(actor, 2, &t, Ok(msgs("r1", 1)));
            new_session(actor);
            let run = actor.search.open.as_ref().unwrap().run.as_ref().unwrap();
            assert!(!run.run.awaiting_backend());
            assert_eq!(run.results.len(), 1);
        });
    }

    fn hit(id: &str, ts: i64) -> SearchHit {
        SearchHit {
            message_id: id.into(),
            thread_id: None,
            ts_ms: ts,
            author: Author {
                user_id: "u".into(),
                username: None,
                name: String::new(),
                avatar_url: None,
                is_me: false,
            },
            text: String::new(),
            files: 0,
            edited: false,
        }
    }

    fn order(r: &Results) -> Vec<(String, Vec<String>)> {
        r.groups(usize::MAX)
            .map(|(rid, hits, _, _)| {
                (
                    rid.to_owned(),
                    hits.into_iter().map(|h| h.message_id).collect(),
                )
            })
            .collect()
    }

    /// Rooms by their newest hit, hits newest first; a message brought
    /// again moves (its time, its room); a room without hits goes.
    #[test]
    fn results_keep_their_order_through_changes() {
        let mut r = Results::default();
        r.insert("a", None, hit("a1", 10));
        r.insert("b", None, hit("b1", 30));
        r.insert("a", None, hit("a2", 20));
        assert_eq!(
            order(&r),
            [
                ("b".into(), vec!["b1".into()]),
                ("a".into(), vec!["a2".into(), "a1".into()])
            ]
        );
        // a1 edited: newer now, room a first.
        r.insert("a", Some(1), hit("a1", 40));
        assert!(r.holds("a1", "a", Some(1)));
        assert!(!r.holds("a1", "a", None));
        assert_eq!(order(&r)[0], ("a".into(), vec!["a1".into(), "a2".into()]));
        // b1 brought as a message of room a: room b goes.
        r.insert("a", None, hit("b1", 5));
        assert_eq!(r.rooms_with_hits(), 1);
        assert_eq!(r.len(), 3);
        assert_eq!(
            r.room_hits("a")
                .into_iter()
                .map(|h| h.message_id)
                .collect::<Vec<_>>(),
            ["a1", "a2", "b1"]
        );
        let changed: HashSet<String> = r.take_changed().into_iter().map(|(rid, _)| rid).collect();
        assert_eq!(changed, ["a".to_owned(), "b".to_owned()].into());
        assert!(r.take_changed().is_empty());
    }
}
