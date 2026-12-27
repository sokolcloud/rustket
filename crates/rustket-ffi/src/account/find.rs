//! Finding people and rooms: `Account.find` (the desktop's quick switcher),
//! `Account.directory` (one page of the server's directory) and
//! `Account.check_room_name`.
//!
//! They are reads: they change nothing. `find` and `directory` finish in the
//! actor, because their rows are marked against the workspace (a room the
//! user joined, a person's hidden direct room): the actor checks the call,
//! the request runs in a task of its own that holds the caller's reply and
//! posts its end back, and the actor builds the answer from the workspace
//! of that moment. A caller that stops waiting (Kotlin) closes its reply,
//! which stops the request at once; so do a sign-out and the account's end
//! (and a suspension for `find`), which answer at once. `check_room_name`
//! reads the name rule in the actor and asks the server under
//! `runtime::run`.
//!
//! At most one `spotlight` request of an account is in flight, so that
//! typing never queues requests: a `find` that comes meanwhile waits, and a
//! newer one replaces it (the replaced call answers `Cancelled`).
//!
//! The search text, names and topics reach no log line and no error text;
//! the commands that carry them have no `Debug`.

use std::collections::HashMap;

use rocketchat::RestClient;
use rocketchat::models::SpotlightResult;
use rocketchat::rest::{
    DIRECTORY_PAGE_SIZE, DirectoryItem, DirectoryItemKind, DirectoryPage as RcPage,
    DirectoryQuery as RcQuery, DirectorySort as RcSort, DirectoryType as RcType,
};
use rustket_core::create_room::names::{NameError, check_room_name};
use rustket_core::find::{Candidate, Limits, candidates};
use rustket_core::open::local_dm;
use rustket_core::room_list;
use rustket_core::workspace::RoomEntry;
use tokio::sync::watch;

use super::Account;
use super::actor::{Actor, Cmd, Done, Reply};
use super::view;
use crate::dto::account::Abilities;
use crate::dto::find::{
    DirectoryKind, DirectoryPage, DirectoryQuery, DirectoryRow, FindResults, FoundPerson,
    FoundRoom, MAX_FOUND, NameCheck, TargetRooms, UserRow, too_long,
};
use crate::error::Refusal;
use crate::{FfiError, runtime};

/// The most people and rooms of a `spotlight` answer the merge reads: the
/// rows it can keep, with room for the people it skips (a direct room in
/// the list) and the rooms the user joined.
const MAX_REMOTE: usize = 4 * MAX_FOUND;

/// Commands of this area. No `Debug`: they carry the user's text.
pub(crate) enum FindCmd {
    Find {
        text: String,
        /// `Account.forward_targets`: only these rooms, and people.
        rooms: Option<TargetRooms>,
        reply: Reply<FindResults>,
    },
    Directory {
        query: DirectoryQuery,
        reply: Reply<DirectoryPage>,
    },
    /// The local half of `check_room_name`.
    Name {
        name: String,
        reply: Reply<NameStep>,
    },
}

/// What the actor answers `FindCmd::Name`.
pub(crate) enum NameStep {
    /// The local rule decided.
    Answer(NameCheck),
    /// The rule passes: ask the server with this client.
    Ask(RestClient),
}

/// How a request of this area ended.
pub(crate) enum Ended<T> {
    /// The server's answer, or the request's error.
    Answer(rocketchat::Result<T>),
    /// The caller stopped waiting; the request was dropped.
    Left,
    /// A sign-out, a suspension (`find` only) or the account's end stopped
    /// it (`FindState::signed_out`, `FindState::suspended`).
    Stopped,
}

/// Ends of this area's requests.
pub(crate) enum FindDone {
    Spotlight {
        epoch: u64,
        /// The number of the request (`FindState::busy`).
        seq: u64,
        asked: Asked,
        result: Ended<SpotlightResult>,
        reply: Reply<FindResults>,
    },
    Directory {
        epoch: u64,
        /// The page and how many rows the server sent for it.
        result: Ended<(RcPage, u64)>,
        reply: Reply<DirectoryPage>,
    },
}

/// What a `find` looks for.
pub(crate) struct Asked {
    text: String,
    rooms: Option<TargetRooms>,
}

/// The spotlight requests of the account.
pub(super) struct FindState {
    /// The number of the request in flight.
    busy: Option<u64>,
    /// Numbers the requests.
    next: u64,
    /// The `find` waiting for the request in flight to end.
    waiting: Option<(Asked, Reply<FindResults>)>,
    /// Grows at every sign-out: the requests in flight (`find`,
    /// `directory`) stop; dropped with the actor, which stops them too.
    signed_out: watch::Sender<u64>,
    /// Grows at every suspension: the `find` in flight stops.
    suspended: watch::Sender<u64>,
}

impl Default for FindState {
    fn default() -> Self {
        Self {
            busy: None,
            next: 0,
            waiting: None,
            signed_out: watch::channel(0).0,
            suspended: watch::channel(0).0,
        }
    }
}

impl FindState {
    /// Changes at the next sign-out, and ends with the actor: a read that
    /// must stop then (`Room.search`) waits on it.
    pub(super) fn signed_out(&self) -> watch::Receiver<u64> {
        self.signed_out.subscribe()
    }

    /// Changes at the next suspension, and ends with the actor: a read that
    /// must stop then (`Room.suggest`'s query) waits on it.
    pub(super) fn suspended_watch(&self) -> watch::Receiver<u64> {
        self.suspended.subscribe()
    }
}

pub(super) fn handle(actor: &mut Actor, cmd: FindCmd) {
    match cmd {
        FindCmd::Find { text, rooms, reply } => {
            let text = text.trim().to_owned();
            find(actor, Asked { text, rooms }, reply);
        }
        FindCmd::Directory { query, reply } => directory(actor, query, reply),
        FindCmd::Name { name, reply } => {
            let step = client(actor).map(|rest| match check_room_name(&actor.ws, &name) {
                Err(NameError::Empty) => NameStep::Answer(NameCheck::Empty),
                Err(NameError::Invalid) => NameStep::Answer(NameCheck::Invalid),
                Ok(()) => NameStep::Ask(rest),
            });
            let _ = reply.send(step);
        }
    }
}

pub(super) fn done(actor: &mut Actor, done: FindDone) {
    match done {
        FindDone::Spotlight {
            epoch,
            seq,
            asked,
            result,
            reply,
        } => {
            if actor.find.busy == Some(seq) {
                actor.find.busy = None;
            }
            let current = epoch == actor.epoch && actor.is_signed_in();
            let answer = match result {
                Ended::Left => None,
                _ if !current => Some(Err(FfiError::NotSignedIn)),
                Ended::Answer(result) => Some(Ok(spotlight_answer(actor, &asked, result))),
                // Suspended: the user's own rooms, the server's part missing.
                Ended::Stopped => Some(Ok(results(actor, &asked, None, false, None))),
            };
            if let Some(answer) = answer {
                let _ = reply.send(answer);
            }
            start_waiting(actor);
        }
        FindDone::Directory {
            epoch,
            result,
            reply,
        } => {
            let current = epoch == actor.epoch && actor.is_signed_in();
            let answer = match result {
                Ended::Left => return,
                Ended::Answer(Ok(page)) if current => Ok(directory_answer(actor, page)),
                Ended::Answer(Err(e)) if current => Err(FfiError::of_action(&e)),
                _ => Err(FfiError::NotSignedIn),
            };
            let _ = reply.send(answer);
        }
    }
}

/// The workspace is being replaced (sign-out, sign-in): the waiting `find`
/// ends, the requests in flight stop and answer `NotSignedIn`, and the one
/// in flight no longer holds the slot.
pub(super) fn workspace_replaced(actor: &mut Actor) {
    actor.find.busy = None;
    actor.find.signed_out.send_modify(|n| *n += 1);
    if let Some((_, reply)) = actor.find.waiting.take() {
        let _ = reply.send(Err(FfiError::NotSignedIn));
    }
}

/// The app is suspended: the `find` in flight stops and the waiting one
/// ends, each answering the user's own rooms with `complete` false.
pub(super) fn suspended(actor: &mut Actor) {
    actor.find.suspended.send_modify(|n| *n += 1);
    if let Some((asked, reply)) = actor.find.waiting.take() {
        let answer = if actor.is_signed_in() {
            Ok(results(actor, &asked, None, false, None))
        } else {
            Err(FfiError::NotSignedIn)
        };
        let _ = reply.send(answer);
    }
}

/// The account's REST client for a read: `NotSignedIn` when signed out,
/// `CleartextNotAllowed` for a cleartext server the host does not allow.
fn client(actor: &Actor) -> Result<RestClient, FfiError> {
    if !actor.is_signed_in() {
        return Err(FfiError::NotSignedIn);
    }
    actor.check_cleartext()?;
    actor.rest.clone().ok_or(FfiError::NotSignedIn)
}

// --- find --------------------------------------------------------------------

fn find(actor: &mut Actor, asked: Asked, reply: Reply<FindResults>) {
    let rest = match client(actor) {
        Ok(rest) => rest,
        Err(e) => {
            let _ = reply.send(Err(e));
            return;
        }
    };
    // A newer search: the waiting one is stale.
    if let Some((_, old)) = actor.find.waiting.take() {
        let _ = old.send(Err(FfiError::Cancelled));
    }
    if asked.text.is_empty() {
        // The desktop's switcher asks the server nothing for an empty text.
        let answer = results(actor, &asked, None, true, None);
        let _ = reply.send(Ok(answer));
        return;
    }
    if actor.find.busy.is_some() {
        actor.find.waiting = Some((asked, reply));
        return;
    }
    start(actor, rest, asked, reply);
}

/// Starts the spotlight request of `text`; its end comes back as
/// `FindDone::Spotlight`.
fn start(actor: &mut Actor, rest: RestClient, asked: Asked, mut reply: Reply<FindResults>) {
    actor.find.next += 1;
    let seq = actor.find.next;
    actor.find.busy = Some(seq);
    let (tx, epoch) = (actor.done_tx.clone(), actor.epoch);
    let mut signed_out = actor.find.signed_out.subscribe();
    let mut suspended = actor.find.suspended.subscribe();
    tokio::spawn(async move {
        let result = tokio::select! {
            r = rest.spotlight(&asked.text) => Ended::Answer(r),
            () = reply.closed() => Ended::Left,
            _ = signed_out.changed() => Ended::Stopped,
            _ = suspended.changed() => Ended::Stopped,
        };
        let _ = tx.send(Done::Find(FindDone::Spotlight {
            epoch,
            seq,
            asked,
            result,
            reply,
        }));
    });
}

/// Starts the waiting `find` once no request is in flight; a waiting
/// caller that left is dropped.
fn start_waiting(actor: &mut Actor) {
    if actor.find.busy.is_some() {
        return;
    }
    let Some((asked, reply)) = actor.find.waiting.take() else {
        return;
    };
    if reply.is_closed() {
        return;
    }
    match client(actor) {
        Ok(rest) => start(actor, rest, asked, reply),
        Err(e) => {
            let _ = reply.send(Err(e));
        }
    }
}

/// The answer to a `find` of `text` once its spotlight request ended.
fn spotlight_answer(
    actor: &mut Actor,
    asked: &Asked,
    result: rocketchat::Result<SpotlightResult>,
) -> FindResults {
    match result {
        Ok(mut remote) => {
            remote.users.truncate(MAX_REMOTE);
            remote.rooms.truncate(MAX_REMOTE);
            results(actor, asked, Some(&remote), true, None)
        }
        Err(e) => {
            let retry = match &e {
                rocketchat::Error::RateLimited { retry_after, .. } => {
                    retry_after.map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
                }
                _ => None,
            };
            results(actor, asked, None, false, retry)
        }
    }
}

/// The quick switcher's rows for what was asked, split into rooms and people
/// and bounded ([`MAX_FOUND`] of each).
fn results(
    actor: &mut Actor,
    asked: &Asked,
    remote: Option<&SpotlightResult>,
    complete: bool,
    retry_after_ms: Option<u64>,
) -> FindResults {
    let opts = view::find_options(actor);
    let ws = &actor.ws;
    let server = &actor.url;
    let limits = Limits {
        joined: MAX_FOUND,
        total: usize::MAX,
    };
    let users: HashMap<&str, &rocketchat::models::UserSummary> = remote
        .map(|r| {
            r.users
                .iter()
                .filter_map(|u| Some((u.username.as_deref()?, u)))
                .collect()
        })
        .unwrap_or_default();
    let rooms_of: HashMap<&str, &rocketchat::models::RoomSummary> = remote
        .map(|r| r.rooms.iter().map(|s| (s.id.as_str(), s)).collect())
        .unwrap_or_default();
    let mut rooms = Vec::new();
    let mut people = Vec::new();
    let takes = |e: &RoomEntry| asked.rooms.is_none_or(|r| r.refusal(ws, e).is_none());
    let only: Option<&dyn Fn(&RoomEntry) -> bool> = asked.rooms.is_some().then_some(&takes);
    for c in candidates(ws, &opts, &asked.text, remote, limits, only) {
        match c {
            Candidate::Joined(e) if rooms.len() < MAX_FOUND => {
                let item = room_list::item(ws, e, &opts);
                let hidden = !e.sub.as_ref().is_some_and(|s| s.open);
                rooms.extend(FoundRoom::joined(&item, hidden, server));
            }
            Candidate::Room { rid, .. } if rooms.len() < MAX_FOUND => {
                if let Some(r) = rooms_of.get(rid.as_str()) {
                    let joined = ws.subscription(&rid).is_some();
                    rooms.extend(FoundRoom::remote(r, joined, server));
                }
            }
            Candidate::Person { username, .. } if people.len() < MAX_FOUND => {
                if let Some(user) = users
                    .get(username.as_str())
                    .and_then(|u| UserRow::of(u, server))
                {
                    people.push(FoundPerson {
                        direct_rid: local_dm(ws, &username),
                        user,
                    });
                }
            }
            _ => {}
        }
    }
    FindResults {
        rooms,
        people,
        complete,
        retry_after_ms,
    }
}

// --- directory ---------------------------------------------------------------

fn directory(actor: &mut Actor, query: DirectoryQuery, mut reply: Reply<DirectoryPage>) {
    let checked = client(actor).and_then(|rest| {
        if !view::is_loaded(actor) {
            return Err(FfiError::NotConnected);
        }
        let abilities = Abilities::of(&actor.ws);
        let allowed = match query.kind {
            DirectoryKind::Channels => abilities.directory_rooms,
            DirectoryKind::People => abilities.directory_people,
            DirectoryKind::Teams => true,
        };
        if !allowed {
            return Err(FfiError::Refused {
                refusal: Refusal::NotAllowed,
            });
        }
        Ok(rest)
    });
    let rest = match checked {
        Ok(rest) => rest,
        Err(e) => {
            let _ = reply.send(Err(e));
            return;
        }
    };
    let q = RcQuery {
        kind: query.kind.into(),
        text: query.text,
        sort: query.sort.into(),
        ascending: query.ascending,
        offset: query.offset,
        count: DIRECTORY_PAGE_SIZE,
    };
    let (tx, epoch) = (actor.done_tx.clone(), actor.epoch);
    let mut signed_out = actor.find.signed_out.subscribe();
    tokio::spawn(async move {
        let result = tokio::select! {
            r = directory_page(&rest, &q) => Ended::Answer(r),
            () = reply.closed() => Ended::Left,
            _ = signed_out.changed() => Ended::Stopped,
        };
        let _ = tx.send(Done::Find(FindDone::Directory {
            epoch,
            result,
            reply,
        }));
    });
}

/// One page of the directory (`RestClient::directory_page`) and how many
/// rows the server sent for it, counted before any is refused or left out.
async fn directory_page(rest: &RestClient, q: &RcQuery) -> rocketchat::Result<(RcPage, u64)> {
    let p = rest.directory(&q.query()).await?;
    let sent = u64::try_from(p.raw_len).unwrap_or(u64::MAX);
    let page = RcPage {
        rows: p
            .items
            .into_iter()
            .map(|r| DirectoryItem::from_row(q.kind, r))
            .collect(),
        offset: p.offset,
        total: p.total,
    };
    Ok((page, sent))
}

/// The rows of `page`: at most a page of them, without Rustket's service
/// room, `joined` against the workspace; the next page's offset counted
/// from the rows the server sent (`sent`), at most a page of them.
fn directory_answer(actor: &Actor, (page, sent): (RcPage, u64)) -> DirectoryPage {
    let ws = &actor.ws;
    let rows = page
        .rows
        .iter()
        .take(DIRECTORY_PAGE_SIZE as usize)
        .filter(|item| !ws.is_service_room(&item.id))
        .filter_map(|item| {
            let joined = match item.kind {
                DirectoryItemKind::User => item
                    .username
                    .as_deref()
                    .is_some_and(|u| local_dm(ws, u).is_some()),
                _ => ws.subscription(&item.id).is_some(),
            };
            DirectoryRow::of(item, joined, &actor.url)
        })
        .collect();
    let next = page.offset.saturating_add(sent.min(DIRECTORY_PAGE_SIZE));
    DirectoryPage {
        rows,
        offset: page.offset,
        total: page.total,
        next_offset: (sent > 0 && next < page.total).then_some(next),
    }
}

// --- the exported calls -----------------------------------------------------

fn too_long_text() -> FfiError {
    FfiError::invalid_argument("the text is longer than 256 characters")
}

#[uniffi::export]
impl Account {
    /// Finds rooms and people by name, as the desktop's quick switcher: the
    /// user's own rooms that match (hidden and archived ones too, marked),
    /// then what the server's search (`spotlight`) adds: rooms the user has
    /// not joined, and people without a direct room among the rooms or in
    /// the room list. A `@` before the text limits it to people and direct
    /// messages, `#` to rooms. An empty text answers the user's rooms
    /// (unread first, then the latest activity) and asks the server nothing.
    ///
    /// At most one search of an account is on the server at a time: a call
    /// made meanwhile waits for it, and a newer call replaces a waiting one,
    /// which then fails with `Cancelled`. So a host may call this at every
    /// key stroke; it should still wait for a short pause in the typing.
    /// When the server's part cannot be had (offline, a failure, a rate
    /// limit), the answer holds the user's rooms with `complete` false.
    /// Refused: `InvalidArgument` for a text longer than 256 characters
    /// (before anything reads it); `NotSignedIn`; `CleartextNotAllowed`.
    /// Cancelling the call (Kotlin) stops the request. A sign-out (or the
    /// account's end) stops the request in flight and answers at once
    /// (`NotSignedIn`, `AccountStopped`); a suspension answers the call in
    /// flight and the waiting one at once with the user's rooms and
    /// `complete` false.
    pub async fn find(&self, text: String) -> Result<FindResults, FfiError> {
        if too_long(&text) {
            return Err(too_long_text());
        }
        let rooms = None;
        self.ask(|reply| Cmd::Find(FindCmd::Find { text, rooms, reply }))
            .await
    }

    /// Finds where a message can go, as `find` does with the same order and
    /// limits: of the user's own rooms only those `rooms` allows, no room
    /// the user has not joined, and no person whose existing direct message
    /// it does not allow. An empty text answers the rooms alone. It shares
    /// `find`'s one place on the server: a newer call of either replaces a
    /// waiting one (`Cancelled`). Offline the user's rooms are found all the
    /// same, with `complete` false. Open what was picked with
    /// `open_target_for`, which asks the rule again.
    pub async fn forward_targets(
        &self,
        text: String,
        rooms: TargetRooms,
    ) -> Result<FindResults, FfiError> {
        if too_long(&text) {
            return Err(too_long_text());
        }
        let rooms = Some(rooms);
        self.ask(|reply| Cmd::Find(FindCmd::Find { text, rooms, reply }))
            .await
    }

    /// One page of the server's directory: 25 rows from `query.offset`,
    /// without Rustket's service room; ask the next page with the answer's
    /// `next_offset` (never with the number of rows shown: rows left out
    /// count). `joined` is read from the account's rooms when the page
    /// arrives. Refused before any request:
    /// `Refused { NotAllowed }` for channels without
    /// `Abilities.directory_rooms` and for people without
    /// `Abilities.directory_people`; `InvalidArgument` for a text longer
    /// than 256 characters or a sort the kind does not take (people:
    /// `Name`, `Username`, `Created`; channels and teams: `Name`,
    /// `Members`, `Created`); `NotSignedIn`; `NotConnected` before the
    /// account's first load (its permissions are not known yet);
    /// `CleartextNotAllowed`. The server's refusals are `Refused` without
    /// its text; `RateLimited` passes with its wait. Cancelling the call
    /// (Kotlin) stops the request, and so does a sign-out (`NotSignedIn` at
    /// once).
    pub async fn directory(&self, query: DirectoryQuery) -> Result<DirectoryPage, FfiError> {
        if too_long(&query.text) {
            return Err(too_long_text());
        }
        if !RcType::from(query.kind)
            .sorts()
            .contains(&RcSort::from(query.sort))
        {
            return Err(FfiError::invalid_argument(
                "this sort does not apply to this kind of directory",
            ));
        }
        self.ask(|reply| Cmd::Find(FindCmd::Directory { query, reply }))
            .await
    }

    /// Whether `name` (its ends' white space ignored) may name a new channel
    /// or private group: the server's name rules first (`Empty`, `Invalid`;
    /// as far as this version reads them: a rule of another form is left to
    /// the server), then whether a room of that name exists (`Taken`,
    /// `rooms.nameExists`). Refused: `InvalidArgument` for a name longer than
    /// 256 characters; `NotSignedIn`; `CleartextNotAllowed`; the server's
    /// refusals as `Refused` without its text; `RateLimited` with its wait.
    /// Cancelling the call (Kotlin) stops the request.
    pub async fn check_room_name(&self, name: String) -> Result<NameCheck, FfiError> {
        if too_long(&name) {
            return Err(too_long_text());
        }
        let (reply, rx) = tokio::sync::oneshot::channel();
        self.send(Cmd::Find(FindCmd::Name {
            name: name.clone(),
            reply,
        }))?;
        runtime::run(async move {
            match rx.await.map_err(|_| FfiError::AccountStopped)?? {
                NameStep::Answer(check) => Ok(check),
                NameStep::Ask(rest) => match rest.rooms_name_exists(name.trim()).await {
                    Ok(true) => Ok(NameCheck::Taken),
                    Ok(false) => Ok(NameCheck::Ok),
                    Err(e) => Err(FfiError::of_action(&e)),
                },
            }
        })
        .await
    }
}
