//! Starting conversations: `Account.open_target` (open what was found: a room
//! by id or name, also one the user has not joined, or a person),
//! `Account.create_room` (a channel or private group) and `Room.join`.
//!
//! They are writes (`rooms.open`, `im.create`, `channels.create`,
//! `groups.create`, `rooms.join` change the server), so they are actor
//! commands that run to their end whatever the caller does: the actor checks
//! the call, the request runs in a task of its own and posts its end back,
//! the actor applies the result to the workspace and answers through
//! `rooms::answer`, after the state that shows it is published. A result of
//! a workspace that was replaced meanwhile (sign-out, a new sign-in) is
//! dropped: its callers were answered `NotSignedIn` when it was replaced.
//!
//! Membership is never guessed: "not joined" is only the server's answer
//! without a subscription (`subscriptions.getOne` with `subscription:
//! null`); any other failure of that read is an error. A creation or a join
//! the server carried out whose read failed waits ([`Wait`]) until the
//! session brings the subscription (checked where the workspace's changes
//! are published, [`check_waits`]), at most [`MEMBERSHIP_WAIT`], then
//! answers the read's error; a suspension answers it at once (no session
//! brings it then), a sign-out `NotSignedIn`.
//!
//! A caller of `open_target` that stopped waiting dropped its handle, whose
//! `Close` removed the pending open: a preview it would have shown is not
//! applied (nothing would forget it), a room or direct message the server
//! made or showed again is applied (it exists on the server) and no handle
//! opens.
//!
//! Names, user names and the join code reach no log line and no error text;
//! the types that carry them have no `Debug`.

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rocketchat::RestClient;
use rocketchat::models::{Room as RcRoom, RoomType, Subscription};
use rocketchat::rest::{CreateRoom, UserLookup};
use rustket_core::create_room::names::check_room_name;
use rustket_core::create_room::{extra_data, private_encryption};
use rustket_core::open::{Opened, Target, local, local_dm};
use rustket_core::permissions;
use rustket_core::workspace::RoomEntry;
use rustket_core::{Change, Workspace};
use tokio::task::AbortHandle;

use super::super::Account;
use super::super::actor::{Actor, Cmd, Done, Reply};
use super::super::{lifecycle, view};
use super::discussions::{Arrived, Attempt, MAX_LOST, Wanted};
use super::{HandleKind, RoomCmd, RoomDone, answer, handle_of, now};
use crate::FfiError;
use crate::dto::account::Abilities;
use crate::dto::discussions::StartedDiscussion;
use crate::dto::find::{MAX_MEMBERS, MAX_TOPIC_CHARS, NewRoom, RoomTarget, TargetRooms, too_long};
use crate::dto::text::MAX_ID_LEN;
use crate::error::{Refusal, never_sent};
use crate::room::{Room, RoomObserver, RoomShared};

/// The longest join code `Room.join` takes, in bytes.
const MAX_CODE_BYTES: usize = 1024;

/// How long a creation or a join the server carried out waits for the
/// user's subscription when its read failed (the session's subscription
/// stream brings it within moments while connected).
const MEMBERSHIP_WAIT: Duration = Duration::from_secs(10);

/// The other users a direct room may have when the server's limit
/// (`DirectMesssage_maxUsers`, the user included; 8 by default) is not
/// known.
const DEFAULT_DIRECT_OTHERS: usize = 7;

/// The protocol's errors of a `subscriptions.getOne` answer without a
/// subscription (not joined): `subscription: null`, as the server sends
/// it, and the key missing.
const NULL_SUBSCRIPTION: &str = "invalid type: null, expected struct Subscription";
const NO_SUBSCRIPTION: &str = "missing `subscription` in response";

/// A room's join code (its password). No `Debug`, no `Display`.
pub(crate) struct JoinCode(pub(crate) String);

/// A room the server made or joined the user to, and the read of the user's
/// subscription to it (`None`: the server answered none).
pub(crate) struct Made {
    pub(super) room: RcRoom,
    pub(super) sub: rocketchat::Result<Option<Subscription>>,
}

/// The end of a creation.
pub(crate) struct Ended {
    pub(super) result: Result<Made, FfiError>,
    /// What a discussion has of what was asked for.
    pub(super) arrived: Arrived,
    /// The creation of a discussion the server may have carried out unseen.
    pub(super) lost: Option<Attempt>,
}

/// Who asked for a room to be made.
pub(super) enum Caller {
    /// `create_room`.
    Room(Reply<String>),
    /// `create_discussion`, and what it asked for.
    Discussion(Reply<StartedDiscussion>, Wanted),
}

impl Caller {
    /// Answers with the room `rid`, which has `arrived`, or the error.
    fn answer(self, actor: &mut Actor, r: Result<&str, FfiError>, arrived: &Arrived) {
        match self {
            Self::Room(reply) => answer(actor, reply, r.map(str::to_owned)),
            Self::Discussion(reply, wanted) => {
                answer(actor, reply, r.map(|rid| wanted.outcome(rid, arrived)));
            }
        }
    }
}

/// Ends of this area's requests.
pub(crate) enum TargetDone {
    /// The request of an `open_target` of handle `handle`.
    Resolved {
        epoch: u64,
        handle: u64,
        result: Box<Result<Opened, FfiError>>,
    },
    /// A `create_room` or `create_discussion` (`seq`: `Targets::creating`).
    Created {
        epoch: u64,
        seq: u64,
        ended: Box<Ended>,
    },
    /// A join of room `rid` (`seq`: `Targets::joining`).
    Joined {
        epoch: u64,
        seq: u64,
        rid: String,
        result: Box<Result<Made, FfiError>>,
    },
    /// The wait `seq` ([`Wait`]) is over.
    WaitOver { epoch: u64, seq: u64 },
}

/// The writes whose request runs, and those waiting for a subscription.
#[derive(Default)]
pub(in crate::account) struct Targets {
    /// `open_target` calls, by handle.
    opening: HashMap<u64, Pending>,
    /// `create_room` and `create_discussion` calls, by number.
    creating: HashMap<u64, Creating>,
    /// Creations of a discussion whose answer was lost, the oldest first.
    lost: VecDeque<Attempt>,
    /// The join running for a room, by room.
    joining: HashMap<String, JoinRun>,
    /// Creations and joins the server carried out, waiting for the user's
    /// subscription.
    waits: Vec<Wait>,
    /// How long a wait lasts: [`MEMBERSHIP_WAIT`] unless the tests set one.
    wait: Option<Duration>,
    /// Numbers the requests and the waits.
    next: u64,
}

/// A creation whose request runs.
struct Creating {
    callers: Vec<Caller>,
    /// The room was asked for as encrypted.
    encrypted: bool,
    /// The discussion it asks for.
    attempt: Option<Attempt>,
}

impl Targets {
    /// Adds the caller to the running creation like `a`; it comes back when
    /// none runs.
    pub(super) fn join(&mut self, a: &Attempt, caller: Caller) -> Option<Caller> {
        let same = |c: &&mut Creating| c.attempt.as_ref().is_some_and(|x| x.is_same(a));
        match self.creating.values_mut().find(same) {
            Some(c) => {
                c.callers.push(caller);
                None
            }
            None => Some(caller),
        }
    }

    /// The creation like `a` whose answer was lost and which a call (`again`
    /// or a new one) at `at` means; one it does not mean is forgotten.
    pub(super) fn lost(&mut self, a: &Attempt, again: bool, at: Instant) -> Option<Attempt> {
        self.lost.retain(|l| !l.is_same(a) || l.is_meant(again, at));
        self.lost.iter().find(|l| l.is_same(a)).cloned()
    }

    /// The creation `a` ended at `at`: `lost` is remembered.
    fn ended(&mut self, a: &Attempt, lost: Option<Attempt>, at: Instant) {
        self.lost.retain(|l| !l.is_same(a));
        if let Some(lost) = lost {
            if self.lost.len() == MAX_LOST {
                self.lost.pop_front();
            }
            self.lost.push_back(lost.lost_at(at));
        }
    }
}

struct Pending {
    rooms: Option<TargetRooms>,
    shared: Arc<RoomShared>,
    reply: Reply<()>,
}

/// The join request running for a room.
struct JoinRun {
    seq: u64,
    /// The callers of the request.
    waiters: Vec<Reply<()>>,
    /// Joins asked meanwhile, each with its own code: when the request
    /// fails they run in turn (a code is never answered by another's
    /// request); when it joins, they are answered with it.
    queued: VecDeque<(Option<JoinCode>, Reply<()>)>,
}

/// The callers a [`Wait`] answers.
enum Waiting {
    Created(Vec<Caller>, Arrived),
    Joined(Vec<Reply<()>>),
}

/// A creation or a join the server carried out whose subscription read
/// failed: answered `Ok` once the workspace has the user's subscription to
/// `rid`, else `error` when its timer ends.
struct Wait {
    seq: u64,
    rid: String,
    replies: Waiting,
    error: FfiError,
    _timer: Timer,
}

/// A wait's timer task, stopped when the wait goes.
struct Timer(AbortHandle);

impl Drop for Timer {
    fn drop(&mut self) {
        self.0.abort();
    }
}

pub(super) fn done(actor: &mut Actor, done: TargetDone) {
    match done {
        TargetDone::Resolved {
            epoch,
            handle,
            result,
        } => {
            if epoch == actor.epoch && actor.is_signed_in() {
                resolved(actor, handle, *result);
            }
        }
        TargetDone::Created { epoch, seq, ended } => {
            let Some(Creating {
                callers,
                encrypted,
                attempt,
            }) = actor.rooms.targets.creating.remove(&seq)
            else {
                return;
            };
            if epoch != actor.epoch || !actor.is_signed_in() {
                return refuse(actor, callers, FfiError::NotSignedIn);
            }
            let Ended {
                result,
                arrived,
                lost,
            } = *ended;
            if let Some(a) = attempt {
                let at = now(actor);
                let lost = lost.map(|mut l| {
                    l.follow(&actor.ws);
                    l
                });
                actor.rooms.targets.ended(&a, lost, at);
            }
            match result {
                Ok(made) if valid_id(&made.room.id) => {
                    if encrypted {
                        actor.ws.switched_room_on(&made.room.id);
                    }
                    settle(actor, made, Waiting::Created(callers, arrived));
                }
                Ok(_) => refuse(actor, callers, refused(Refusal::Other)),
                Err(e) => {
                    tracing::debug!(server = %actor.sid, error = %e, "creating a room failed");
                    refuse(actor, callers, e);
                }
            }
        }
        TargetDone::Joined {
            epoch,
            seq,
            rid,
            result,
        } => joined(actor, epoch, seq, rid, *result),
        TargetDone::WaitOver { epoch, seq } => {
            if epoch != actor.epoch {
                return;
            }
            let waits = &mut actor.rooms.targets.waits;
            let Some(i) = waits.iter().position(|w| w.seq == seq) else {
                return;
            };
            let w = waits.remove(i);
            let r = if actor.ws.subscription(&w.rid).is_some() {
                Ok(())
            } else {
                Err(w.error)
            };
            finish(actor, w.replies, &w.rid, r);
        }
    }
}

/// The workspace is about to be replaced: every write in flight or waiting
/// answers `NotSignedIn` now, and its result will be dropped.
pub(super) fn workspace_replaced(actor: &mut Actor) {
    let t = std::mem::take(&mut actor.rooms.targets);
    let (next, wait) = (t.next, t.wait);
    for (_, p) in t.opening {
        answer(actor, p.reply, Err(FfiError::NotSignedIn));
    }
    for (_, c) in t.creating {
        refuse(actor, c.callers, FfiError::NotSignedIn);
    }
    for (_, run) in t.joining {
        for w in run.waiters {
            answer(actor, w, Err(FfiError::NotSignedIn));
        }
        for (_, w) in run.queued {
            answer(actor, w, Err(FfiError::NotSignedIn));
        }
    }
    for w in t.waits {
        finish(actor, w.replies, &w.rid, Err(FfiError::NotSignedIn));
    }
    // Numbers are never taken twice.
    actor.rooms.targets.next = next;
    actor.rooms.targets.wait = wait;
}

/// The app is suspended: no session brings a subscription now, so every
/// wait answers its read's error at once.
pub(super) fn suspended(actor: &mut Actor) {
    for w in std::mem::take(&mut actor.rooms.targets.waits) {
        finish(actor, w.replies, &w.rid, Err(w.error));
    }
}

/// Where the workspace's changes are published: a wait whose subscription
/// arrived answers `Ok` (after the batch is published).
pub(super) fn check_waits(actor: &mut Actor) {
    let (t, ws) = (&mut actor.rooms.targets, &actor.ws);
    t.lost.iter_mut().for_each(|l| l.follow(ws));
    if actor.rooms.targets.waits.is_empty() {
        return;
    }
    for w in std::mem::take(&mut actor.rooms.targets.waits) {
        if actor.ws.subscription(&w.rid).is_some() {
            finish(actor, w.replies, &w.rid, Ok(()));
        } else {
            actor.rooms.targets.waits.push(w);
        }
    }
}

/// The facade's tests: the length of a wait.
pub(super) fn set_wait(actor: &mut Actor, wait: Duration) {
    actor.rooms.targets.wait = Some(wait);
}

/// The handle of an `open_target` was dropped before it opened: its result
/// opens nothing.
pub(super) fn forget(actor: &mut Actor, handle: u64) {
    actor.rooms.targets.opening.remove(&handle);
}

pub(super) fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_ID_LEN
}

pub(super) fn refused(refusal: Refusal) -> FfiError {
    FfiError::Refused { refusal }
}

/// The account's REST client for a write: the cleartext rule, then a
/// client (`NotConnected` without one).
pub(super) fn client(actor: &Actor) -> Result<RestClient, FfiError> {
    actor.check_cleartext()?;
    actor.rest.clone().ok_or(FfiError::NotConnected)
}

/// The abilities, once the first load brought the permissions
/// (`NotConnected` before).
fn abilities(actor: &Actor) -> Result<Abilities, FfiError> {
    if view::is_loaded(actor) {
        Ok(Abilities::of(&actor.ws))
    } else {
        Err(FfiError::NotConnected)
    }
}

/// The user's subscription to `rid`: `None` only when the server answers
/// none (not joined); every other failure is the error.
pub(super) async fn member_sub(
    rest: &RestClient,
    rid: &str,
) -> rocketchat::Result<Option<Subscription>> {
    match rest.subscriptions_get_one(rid).await {
        Ok(s) => Ok(Some(s)),
        Err(rocketchat::Error::Json(e)) if e.to_string() == NULL_SUBSCRIPTION => Ok(None),
        Err(rocketchat::Error::Protocol(m)) if m == NO_SUBSCRIPTION => Ok(None),
        Err(e) => Err(e),
    }
}

/// Puts a room the server made or joined into the workspace with the
/// user's subscription, and answers `replies` once the subscription is in
/// (now, or when the session brings it: [`Wait`]).
fn settle(actor: &mut Actor, made: Made, replies: Waiting) {
    let Made { room, sub } = made;
    let rid = room.id.clone();
    actor.ws.apply_room(Change::Updated, room);
    let error = match sub {
        // A subscription to another room is no answer.
        Ok(Some(s)) if s.rid == rid => {
            actor.ws.apply_subscription(Change::Updated, s);
            None
        }
        Ok(_) => Some(FfiError::Server {
            reason: "the server did not list the room among the user's rooms".into(),
        }),
        Err(e) => Some(FfiError::of_action(&e)),
    };
    if actor.ws.subscription(&rid).is_some() {
        return finish(actor, replies, &rid, Ok(()));
    }
    let error = error.unwrap_or(FfiError::Server {
        reason: "the server did not list the room among the user's rooms".into(),
    });
    tracing::debug!(server = %actor.sid, rid, error = %error, "the new subscription could not be read");
    if lifecycle::is_suspended(actor) {
        return finish(actor, replies, &rid, Err(error));
    }
    let t = &mut actor.rooms.targets;
    t.next += 1;
    let seq = t.next;
    let length = t.wait.unwrap_or(MEMBERSHIP_WAIT);
    let (tx, epoch) = (actor.done_tx.clone(), actor.epoch);
    let timer = tokio::spawn(async move {
        tokio::time::sleep(length).await;
        let _ = tx.send(Done::Room(RoomDone::Target(TargetDone::WaitOver {
            epoch,
            seq,
        })));
    })
    .abort_handle();
    actor.rooms.targets.waits.push(Wait {
        seq,
        rid,
        replies,
        error,
        _timer: Timer(timer),
    });
}

/// Answers the callers of a creation that failed.
fn refuse(actor: &mut Actor, callers: Vec<Caller>, e: FfiError) {
    for c in callers {
        c.answer(actor, Err(e.clone()), &Arrived::default());
    }
}

/// Answers the callers of a creation or a join of `rid`.
fn finish(actor: &mut Actor, replies: Waiting, rid: &str, r: Result<(), FfiError>) {
    if let Err(e) = &r {
        tracing::debug!(server = %actor.sid, rid, error = %e, "a creation or a join ended");
    }
    match replies {
        Waiting::Created(list, arrived) => {
            if r.is_ok() {
                let (t, ws) = (&mut actor.rooms.targets, &actor.ws);
                t.lost.retain(|l| !l.made(ws, rid));
            }
            for c in list {
                c.answer(actor, r.clone().map(|()| rid), &arrived);
            }
        }
        Waiting::Joined(list) => {
            for w in list {
                answer(actor, w, r.clone());
            }
        }
    }
}

// --- open_target -------------------------------------------------------------

/// A user name as a target names it: no ends' white space, no leading `@`.
/// `None` for a name no user can have (empty, or longer than an id).
fn username(raw: &str) -> Result<String, FfiError> {
    let u = raw.trim();
    let u = u.strip_prefix('@').unwrap_or(u);
    if u.is_empty() {
        return Err(FfiError::invalid_argument("the user name is empty"));
    }
    if u.len() > MAX_ID_LEN {
        return Err(refused(Refusal::Other));
    }
    Ok(u.to_owned())
}

/// The other users a direct room may have: the server's limit
/// (`DirectMesssage_maxUsers`) less the user, else
/// [`DEFAULT_DIRECT_OTHERS`].
fn direct_others(ws: &Workspace) -> usize {
    ws.settings()
        .i64("DirectMesssage_maxUsers")
        .and_then(|n| usize::try_from(n.saturating_sub(1)).ok())
        .filter(|n| *n >= 1)
        .map_or(DEFAULT_DIRECT_OTHERS, |n| n.min(MAX_MEMBERS))
}

/// The core's target of `target`, checked: lengths, empty names, and for
/// `Users` the user's own name and duplicates dropped, then at most
/// `max_others` names.
fn core_target(
    target: RoomTarget,
    me: Option<&str>,
    max_others: usize,
) -> Result<Target, FfiError> {
    match target {
        RoomTarget::Room { rid } => {
            if rid.is_empty() {
                return Err(FfiError::invalid_argument("the room id is empty"));
            }
            if rid.len() > MAX_ID_LEN {
                return Err(FfiError::UnknownRoom);
            }
            Ok(Target::Room(rid))
        }
        RoomTarget::Name { name } => {
            let n = name.trim();
            let n = n.strip_prefix('#').unwrap_or(n);
            if n.is_empty() {
                return Err(FfiError::invalid_argument("the room name is empty"));
            }
            if n.len() > MAX_ID_LEN {
                return Err(FfiError::UnknownRoom);
            }
            Ok(Target::Name(n.to_owned()))
        }
        RoomTarget::User { username: u } => Ok(Target::User(username(&u)?)),
        RoomTarget::Users { usernames } => {
            if usernames.len() > MAX_MEMBERS {
                return Err(FfiError::invalid_argument("more than 100 user names"));
            }
            let mut list: Vec<String> = Vec::with_capacity(usernames.len());
            for u in &usernames {
                let u = username(u)?;
                if me != Some(u.as_str()) && !list.contains(&u) {
                    list.push(u);
                }
            }
            if list.len() > max_others {
                return Err(FfiError::invalid_argument(
                    "more users than a direct room may have",
                ));
            }
            match list.len() {
                0 => Err(FfiError::invalid_argument(
                    "no user names but the user's own",
                )),
                1 => Ok(Target::User(list.remove(0))),
                _ => Ok(Target::Users(list)),
            }
        }
    }
}

/// A room a name may name: a channel, a group, a team's room or a
/// discussion; never a direct room, never Rustket's service room.
fn named(e: &RoomEntry) -> bool {
    !e.is_service_room() && matches!(e.room_type(), RoomType::Channel | RoomType::Private)
}

/// The core's `local`, except that a name resolves to a named room only
/// (a direct room's name is its partner's user name), the room's own name;
/// `mentioned`: else its display name, which a mention may be written with
/// and a link never means.
fn local_target(ws: &Workspace, target: &Target, mentioned: bool) -> Option<String> {
    let Target::Name(name) = target else {
        return local(ws, target);
    };
    let rooms = || ws.rooms().values().filter(|e| named(e));
    let rid = rooms()
        .find(|e| e.name() == name)
        .or_else(|| rooms().find(|e| mentioned && e.fname() == Some(name.as_str())))
        .map(|e| e.rid().to_owned())?;
    let hidden = ws.subscription(&rid).is_some_and(|s| !s.open);
    (!hidden).then_some(rid)
}

/// What an `open_target` does: open a room the workspace has, or ask.
enum Step {
    Now(String),
    Ask(RestClient, Target),
}

fn step(actor: &Actor, target: RoomTarget) -> Result<Step, FfiError> {
    if !actor.is_signed_in() {
        return Err(FfiError::NotSignedIn);
    }
    let mentioned =
        matches!(&target, RoomTarget::Name { name } if name.trim_start().starts_with('#'));
    let target = core_target(target, actor.ws.username(), direct_others(&actor.ws))?;
    if let Some(rid) = local_target(&actor.ws, &target, mentioned) {
        return Ok(Step::Now(rid));
    }
    let target = match target {
        // A hidden direct room is shown again (`rooms.open`), not made.
        Target::User(u) => match local_dm(&actor.ws, &u) {
            Some(rid) => Target::Room(rid),
            None => {
                if !abilities(actor)?.create_direct {
                    return Err(refused(Refusal::NotAllowed));
                }
                Target::User(u)
            }
        },
        Target::Users(list) => {
            if !abilities(actor)?.create_direct {
                return Err(refused(Refusal::NotAllowed));
            }
            Target::Users(list)
        }
        other => other,
    };
    Ok(Step::Ask(client(actor)?, target))
}

/// `RoomCmd::OpenTarget`.
pub(super) fn open_target(
    actor: &mut Actor,
    target: RoomTarget,
    rooms: Option<TargetRooms>,
    handle: u64,
    shared: Arc<RoomShared>,
    reply: Reply<()>,
) {
    match step(actor, target) {
        Err(e) => answer(actor, reply, Err(e)),
        Ok(Step::Now(rid)) => {
            let r = open_checked(actor, rid, rooms, handle, shared);
            answer(actor, reply, r);
        }
        Ok(Step::Ask(rest, target)) => {
            let (tx, epoch) = (actor.done_tx.clone(), actor.epoch);
            tokio::spawn(async move {
                let result = Box::new(resolve(rest, target).await);
                let _ = tx.send(Done::Room(RoomDone::Target(TargetDone::Resolved {
                    epoch,
                    handle,
                    result,
                })));
            });
            actor.rooms.targets.opening.insert(
                handle,
                Pending {
                    rooms,
                    shared,
                    reply,
                },
            );
        }
    }
}

/// Opens `rid` for `handle` when it is one of `rooms` as it is known now.
fn open_checked(
    actor: &mut Actor,
    rid: String,
    rooms: Option<TargetRooms>,
    handle: u64,
    shared: Arc<RoomShared>,
) -> Result<(), FfiError> {
    let ws = &actor.ws;
    if let Some(rooms) = rooms
        && let Some(e) = ws.room(&rid).and_then(|e| rooms.refusal(ws, e))
    {
        return Err(e);
    }
    let _ = shared.rid.set(rid.clone());
    super::open(actor, rid, handle, shared)
}

/// A room asked by id or name that does not exist or may not be seen:
/// the server's refusals are `UnknownRoom`.
fn unknown(e: &rocketchat::Error) -> FfiError {
    match FfiError::of_action(e) {
        FfiError::Refused { .. } => FfiError::UnknownRoom,
        other => other,
    }
}

fn action(e: &rocketchat::Error) -> FfiError {
    FfiError::of_action(e)
}

/// The room with the user's subscription (strictly: [`member_sub`]); a
/// hidden subscription is opened again (`rooms.open`).
async fn with_sub(rest: &RestClient, room: RcRoom) -> rocketchat::Result<Opened> {
    let mut sub = member_sub(rest, &room.id).await?;
    if let Some(s) = sub.as_mut().filter(|s| !s.open) {
        rest.rooms_open(&room.id).await?;
        s.open = true;
    }
    Ok(Opened { room, sub })
}

/// The room `rid` (`rooms.info`) with the user's subscription.
async fn fetch(rest: &RestClient, rid: &str) -> Result<Opened, FfiError> {
    if !valid_id(rid) {
        return Err(FfiError::UnknownRoom);
    }
    let room = rest.rooms_info(rid).await.map_err(|e| action(&e))?;
    with_sub(rest, room).await.map_err(|e| action(&e))
}

/// A user name `im.create` may be given: the server knows a user of exactly
/// that name (its lookup also matches ids, and `im.create` makes a room
/// also for a name nobody has).
async fn look_up(rest: &RestClient, u: &str) -> Result<(), FfiError> {
    let user = rest
        .users_info(UserLookup::Username(u))
        .await
        .map_err(|e| action(&e))?;
    if user.username.as_deref() == Some(u) {
        Ok(())
    } else {
        Err(refused(Refusal::Other))
    }
}

/// Asks the server for `target`, its errors told apart: a room that does
/// not exist or may not be seen is `UnknownRoom`; people are looked up
/// first ([`look_up`]).
async fn resolve(rest: RestClient, target: Target) -> Result<Opened, FfiError> {
    match target {
        Target::Room(rid) => {
            let room = rest.rooms_info(&rid).await.map_err(|e| unknown(&e))?;
            if !valid_id(&room.id) {
                return Err(FfiError::UnknownRoom);
            }
            with_sub(&rest, room).await.map_err(|e| unknown(&e))
        }
        Target::Name(name) => {
            let room = rest
                .rooms_info_by_name(&name)
                .await
                .map_err(|e| unknown(&e))?;
            // A name never opens a direct room.
            if !valid_id(&room.id) || !matches!(room.t, RoomType::Channel | RoomType::Private) {
                return Err(FfiError::UnknownRoom);
            }
            with_sub(&rest, room).await.map_err(|e| unknown(&e))
        }
        Target::User(u) => {
            look_up(&rest, &u).await?;
            let r = rest.im_create(&u).await.map_err(|e| action(&e))?;
            fetch(&rest, &r.id).await
        }
        Target::Users(list) => {
            for u in &list {
                look_up(&rest, u).await?;
            }
            let refs: Vec<&str> = list.iter().map(String::as_str).collect();
            let r = rest.im_create_group(&refs).await.map_err(|e| action(&e))?;
            fetch(&rest, &r.id).await
        }
        // Never asked here (`core_target` makes no `Join`).
        Target::Join(_) => Err(FfiError::UnknownRoom),
    }
}

/// The request of the `open_target` of `handle` ended.
fn resolved(actor: &mut Actor, handle: u64, result: Result<Opened, FfiError>) {
    let pending = actor.rooms.targets.opening.remove(&handle);
    let r = match result {
        Err(e) => Err(e),
        Ok(o) if !valid_id(&o.room.id) => Err(FfiError::UnknownRoom),
        Ok(o) => {
            let rid = o.room.id.clone();
            match pending {
                Some(p) => {
                    rustket_core::open::apply(&mut actor.ws, o);
                    let r = open_checked(actor, rid.clone(), p.rooms, handle, p.shared);
                    if r.is_err() {
                        // A room the user is not in was only looked at.
                        actor.ws.forget_preview(&rid);
                    }
                    return answer(actor, p.reply, r);
                }
                None => {
                    // Nobody holds it: a preview is not kept; a room the
                    // user has (made or shown again) is.
                    if o.sub.is_some() || actor.ws.room(&rid).is_some() {
                        rustket_core::open::apply(&mut actor.ws, o);
                    }
                    return;
                }
            }
        }
    };
    if let Err(e) = &r {
        tracing::debug!(server = %actor.sid, error = %e, "opening a target failed");
    }
    if let Some(p) = pending {
        answer(actor, p.reply, r);
    }
}

// --- create_room -------------------------------------------------------------

/// `RoomCmd::Create`.
pub(super) fn create(actor: &mut Actor, room: NewRoom, reply: Reply<String>) {
    // As the core's `create_room::asks_encrypted`: one that comes otherwise
    // asks before readable text.
    let encrypted = room.private && (room.encrypted || private_encryption(&actor.ws).forced);
    match create_request(actor, room) {
        Err(e) => answer(actor, reply, Err(e)),
        Ok((rest, private, params)) => {
            start(actor, Caller::Room(reply), encrypted, None, async move {
                let made = make_room(&rest, private, &params).await;
                Ended {
                    result: made.map_err(|e| failed(&e)),
                    arrived: Arrived::default(),
                    lost: None,
                }
            });
        }
    }
}

/// The error of a request that makes a room: `NotConnected` for one that
/// certainly never left.
pub(super) fn failed(e: &rocketchat::Error) -> FfiError {
    if never_sent(e) {
        FfiError::NotConnected
    } else {
        FfiError::of_action(e)
    }
}

/// Runs `request`, which makes a room, to its end whatever the caller does.
pub(super) fn start(
    actor: &mut Actor,
    caller: Caller,
    encrypted: bool,
    attempt: Option<Attempt>,
    request: impl Future<Output = Ended> + Send + 'static,
) {
    let t = &mut actor.rooms.targets;
    t.next += 1;
    let seq = t.next;
    t.creating.insert(
        seq,
        Creating {
            callers: vec![caller],
            encrypted,
            attempt,
        },
    );
    let (tx, epoch) = (actor.done_tx.clone(), actor.epoch);
    tokio::spawn(async move {
        let ended = Box::new(request.await);
        let _ = tx.send(Done::Room(RoomDone::Target(TargetDone::Created {
            epoch,
            seq,
            ended,
        })));
    });
}

/// `channels.create` or `groups.create`, then the user's subscription. The
/// room is the creating call's own answer (no `rooms.info`, whose rate
/// limit could fail a creation the server carried out).
async fn make_room(
    rest: &RestClient,
    private: bool,
    params: &CreateRoom,
) -> rocketchat::Result<Made> {
    let room = if private {
        rest.groups_create(params).await?
    } else {
        rest.channels_create(params).await?
    };
    let sub = if valid_id(&room.id) {
        member_sub(rest, &room.id).await
    } else {
        Ok(None)
    };
    Ok(Made { room, sub })
}

/// The user names to add to a new room: without a leading `@`, each once.
pub(super) fn member_names(names: &[String]) -> Result<Vec<String>, FfiError> {
    if names.len() > MAX_MEMBERS {
        return Err(FfiError::invalid_argument("more than 100 members"));
    }
    let mut members: Vec<String> = Vec::with_capacity(names.len());
    for m in names {
        let m = m.trim();
        let m = m.strip_prefix('@').unwrap_or(m);
        if m.is_empty() || m.len() > MAX_ID_LEN {
            return Err(FfiError::invalid_argument(
                "a member's user name is empty or longer than 255 bytes",
            ));
        }
        if !members.iter().any(|x| x == m) {
            members.push(m.to_owned());
        }
    }
    Ok(members)
}

fn create_request(
    actor: &Actor,
    room: NewRoom,
) -> Result<(RestClient, bool, CreateRoom), FfiError> {
    if !actor.is_signed_in() {
        return Err(FfiError::NotSignedIn);
    }
    if too_long(&room.name) {
        return Err(FfiError::invalid_argument(
            "the name is longer than 256 characters",
        ));
    }
    let topic = room
        .topic
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty());
    if topic.is_some_and(|t| t.chars().nth(MAX_TOPIC_CHARS).is_some()) {
        return Err(FfiError::invalid_argument(
            "the topic is longer than 1000 characters",
        ));
    }
    let members = member_names(&room.members)?;
    let abilities = abilities(actor)?;
    let allowed = if room.private {
        abilities.create_private
    } else {
        abilities.create_channel
    };
    if !allowed {
        return Err(refused(Refusal::NotAllowed));
    }
    if room.encrypted && !(room.private && abilities.create_encrypted) {
        return Err(FfiError::invalid_argument(
            "only a private group can be encrypted, where the server encrypts",
        ));
    }
    if room.private && abilities.create_encrypted_forced && !room.encrypted {
        // The server refuses it (`error-encrypted-private-rooms-enforced`).
        return Err(refused(Refusal::NotAllowed));
    }
    let name = room.name.trim();
    if check_room_name(&actor.ws, name).is_err() {
        return Err(refused(Refusal::NameInvalid));
    }
    let rest = client(actor)?;
    let mut extra = extra_data(topic.map(str::to_owned), room.broadcast);
    if room.private {
        // Always said: the server's default would otherwise decide.
        extra["encrypted"] = room.encrypted.into();
    }
    let params = CreateRoom {
        name: name.to_owned(),
        members,
        read_only: room.read_only,
        extra_data: Some(extra),
        ..CreateRoom::default()
    };
    Ok((rest, room.private, params))
}

// --- join ----------------------------------------------------------------------

/// `RoomCmd::Join`.
pub(super) fn join(actor: &mut Actor, handle: u64, code: Option<JoinCode>, reply: Reply<()>) {
    match join_step(actor, handle, code) {
        Err(e) => answer(actor, reply, Err(e)),
        Ok(None) => answer(actor, reply, Ok(())),
        Ok(Some((rest, rid, code))) => {
            // Joined on the server, its subscription awaited: that wait
            // answers this one too.
            let t = &mut actor.rooms.targets;
            if let Some(Waiting::Joined(list)) = t
                .waits
                .iter_mut()
                .find(|w| w.rid == rid)
                .map(|w| &mut w.replies)
            {
                list.push(reply);
                return;
            }
            // One join of a room at a time; this one runs after it, with
            // its own code, when the room is still not joined then.
            if let Some(run) = t.joining.get_mut(&rid) {
                run.queued.push_back((code, reply));
                return;
            }
            start_join(actor, rest, rid, code, vec![reply], VecDeque::new());
        }
    }
}

fn start_join(
    actor: &mut Actor,
    rest: RestClient,
    rid: String,
    code: Option<JoinCode>,
    waiters: Vec<Reply<()>>,
    queued: VecDeque<(Option<JoinCode>, Reply<()>)>,
) {
    let t = &mut actor.rooms.targets;
    t.next += 1;
    let seq = t.next;
    t.joining.insert(
        rid.clone(),
        JoinRun {
            seq,
            waiters,
            queued,
        },
    );
    let (tx, epoch) = (actor.done_tx.clone(), actor.epoch);
    tokio::spawn(async move {
        let result = Box::new(join_room(&rest, &rid, code).await);
        let _ = tx.send(Done::Room(RoomDone::Target(TargetDone::Joined {
            epoch,
            seq,
            rid,
            result,
        })));
    });
}

/// The join request of `rid` numbered `seq` ended.
fn joined(actor: &mut Actor, epoch: u64, seq: u64, rid: String, result: Result<Made, FfiError>) {
    if actor
        .rooms
        .targets
        .joining
        .get(&rid)
        .is_none_or(|r| r.seq != seq)
    {
        return;
    }
    let Some(run) = actor.rooms.targets.joining.remove(&rid) else {
        return;
    };
    if epoch != actor.epoch || !actor.is_signed_in() {
        let all = run
            .waiters
            .into_iter()
            .chain(run.queued.into_iter().map(|(_, r)| r));
        for w in all.collect::<Vec<_>>() {
            answer(actor, w, Err(FfiError::NotSignedIn));
        }
        return;
    }
    match result {
        // The room of the request, not another one: joined on the server.
        Ok(made) if made.room.id == rid => {
            let mut replies = run.waiters;
            replies.extend(run.queued.into_iter().map(|(_, r)| r));
            settle(actor, made, Waiting::Joined(replies));
        }
        r => {
            let e = match r {
                Ok(_) => refused(Refusal::Other),
                Err(e) => e,
            };
            tracing::debug!(server = %actor.sid, rid, error = %e, "joining a room failed");
            for w in run.waiters {
                answer(actor, w, Err(e.clone()));
            }
            next_join(actor, &rid, run.queued);
        }
    }
}

/// Runs the first of the joins that waited behind a failed one, with its
/// own code; the rest wait behind it.
fn next_join(actor: &mut Actor, rid: &str, mut queued: VecDeque<(Option<JoinCode>, Reply<()>)>) {
    while let Some((code, reply)) = queued.pop_front() {
        if actor.ws.subscription(rid).is_some() {
            answer(actor, reply, Ok(()));
            continue;
        }
        match client(actor) {
            Err(e) => answer(actor, reply, Err(e)),
            Ok(rest) => {
                return start_join(actor, rest, rid.to_owned(), code, vec![reply], queued);
            }
        }
    }
}

/// The checks of a join: `None` when the user has joined already.
fn join_step(
    actor: &Actor,
    handle: u64,
    code: Option<JoinCode>,
) -> Result<Option<(RestClient, String, Option<JoinCode>)>, FfiError> {
    let (rid, kind) = handle_of(actor, handle)?;
    if matches!(kind, HandleKind::Thread(_)) {
        return Err(FfiError::UnknownRoom);
    }
    if !actor.is_signed_in() {
        return Err(FfiError::NotSignedIn);
    }
    if actor.ws.subscription(&rid).is_some() {
        return Ok(None);
    }
    if code.as_ref().is_some_and(|c| c.0.len() > MAX_CODE_BYTES) {
        return Err(FfiError::invalid_argument(
            "the join code is longer than 1024 bytes",
        ));
    }
    if !permissions::can_join(&actor.ws, &rid) {
        return Err(refused(Refusal::NotAllowed));
    }
    let code = code
        .map(|c| JoinCode(c.0.trim().to_owned()))
        .filter(|c| !c.0.is_empty());
    if code.is_none() && permissions::needs_join_code(&actor.ws, &rid) {
        return Err(refused(Refusal::WrongJoinCode));
    }
    Ok(Some((client(actor)?, rid, code)))
}

/// `rooms.join`, then the user's new subscription (its failure is kept:
/// the join went through).
async fn join_room(rest: &RestClient, rid: &str, code: Option<JoinCode>) -> Result<Made, FfiError> {
    let room = rest
        .rooms_join(rid, code.as_ref().map(|c| c.0.as_str()))
        .await
        .map_err(|e| action(&e))?;
    let sub = member_sub(rest, rid).await;
    Ok(Made { room, sub })
}

// --- the exported calls -----------------------------------------------------

/// For the facade's own tests (Rust only, not exported to the apps).
impl Account {
    /// Sets how long a creation or a join the server carried out waits for
    /// the user's subscription when its read failed (ten seconds by
    /// default).
    #[doc(hidden)]
    pub fn set_membership_wait_for_tests(&self, wait: Duration) {
        let _ = self.send(Cmd::Room(RoomCmd::TestWait { wait }));
    }
}

impl Account {
    async fn open_found(
        &self,
        target: RoomTarget,
        rooms: Option<TargetRooms>,
        observer: Arc<dyn RoomObserver>,
    ) -> Result<Arc<Room>, FfiError> {
        let shared = RoomShared::new(self.shared.notify.clone(), observer);
        // Made first: when the caller stops waiting, dropping it closes the
        // handle the actor may have opened, or forgets the pending open.
        let room = Arc::new(Room::unresolved(self.shared.clone(), shared.clone()));
        let handle = room.handle();
        self.ask(|reply| {
            Cmd::Room(RoomCmd::OpenTarget {
                target,
                rooms,
                handle,
                shared,
                reply,
            })
        })
        .await?;
        Ok(room)
    }
}

#[uniffi::export]
impl Account {
    /// Opens what a search, the directory, a mention or a link names and
    /// returns a handle of it, as `open_room` does (`observer` as there; the
    /// first timeline is published before this returns). A room the account
    /// has opens at once; otherwise one request round first: `Room` asks the
    /// server for the room (`rooms.info`, the user's subscription, and
    /// `rooms.open` for a hidden room, which is in the room list again when
    /// this returns); `Name` the same by name (a channel, a group, a team or
    /// a discussion, never a direct message); `User` and `Users` look the
    /// users up and make the direct message (`im.create`) when the account
    /// has none (a hidden one is shown again). A room the user has not
    /// joined opens as a preview: its header's `send` is `NotJoined`, `join`
    /// says whether it may be joined (`Room.join`), its history loads where
    /// the server lets non-members read it (otherwise the timeline stays
    /// with `first_page_loaded`, `loading_before` false and no
    /// `history_error`: join to read it), and it leaves no trace once its
    /// last handle is detached. The room's id is `Room.rid()`. On a server
    /// that encrypts new direct messages by default, a direct message made
    /// here is encrypted; with the keys loaded this device makes its first
    /// key, and its messages are written and read encrypted.
    ///
    /// Refused, with nothing opened: `InvalidArgument` for an empty id,
    /// name or user name, more than 100 user names, or more users than a
    /// direct message may have (the server's `DirectMesssage_maxUsers` less
    /// the user, 7 when not known; the user's own name and repeated names
    /// are dropped first); `NotSignedIn`; `UnknownRoom` for a room that does
    /// not exist or that the user may not see (also an id or name over 255
    /// bytes); `Refused { Other }` for a user name nobody has (the server's
    /// user of that exact name); `Refused { NotAllowed }` to make a direct
    /// message without `Abilities.create_direct` (before any request), or
    /// when the server refuses; `NotConnected` before the account's first
    /// load where the ability is needed, or without a client;
    /// `CleartextNotAllowed`; the transport errors and `RateLimited` (with
    /// its wait), also when the user's subscription could not be read: a
    /// failed read is never taken for "not joined". For `User` and `Users`
    /// such an error after the server made the direct message leaves it
    /// made: it arrives in the room list, and a retry finds it.
    /// Cancelling the call (Kotlin) leaves no handle open: a room or direct
    /// message the server made or showed again stays (it is the user's), a
    /// preview is dropped. Swift cannot cancel it: detach the returned
    /// handle at once when the user gave up.
    pub async fn open_target(
        &self,
        target: RoomTarget,
        observer: Arc<dyn RoomObserver>,
    ) -> Result<Arc<Room>, FfiError> {
        self.open_found(target, None, observer).await
    }

    /// `open_target` for a room picked to put a message in
    /// (`forward_targets`): opens it only when `rooms` allows it as it is by
    /// then. A room may have changed since the list was shown, and a direct
    /// message made or shown again here may be encrypted or closed to the
    /// user. Refused besides `open_target`'s refusals, with no handle opened
    /// (the direct message stays): with `Forward`
    /// `Refused { ForwardRefused }`; with `Write` `Refused { RoomNotWritable }`
    /// or, when this device cannot encrypt there now, `EncryptionRequired`.
    pub async fn open_target_for(
        &self,
        target: RoomTarget,
        rooms: TargetRooms,
        observer: Arc<dyn RoomObserver>,
    ) -> Result<Arc<Room>, FfiError> {
        self.open_found(target, Some(rooms), observer).await
    }

    /// Creates a public channel or a private group (end-to-end encrypted as
    /// `NewRoom.encrypted` says, where `Abilities.create_encrypted` offers
    /// it) and returns its id. When this returns `Ok`, the room and
    /// the user's subscription are in the account's rooms and in the
    /// published room list: `open_room(id)` opens it as the user's own.
    /// When the subscription could not be read after the server made the
    /// room, the call waits for the session to bring it (moments while
    /// connected), at most 10 seconds, then answers the read's error.
    ///
    /// Refused, with nothing created: `InvalidArgument` for a name over 256
    /// characters, a topic over 1,000 characters, more than 100 members or
    /// a member name empty (also `@` alone) or over 255 bytes, and for
    /// `encrypted` where it is not offered (a public channel, encryption off
    /// on the server); `NotSignedIn`; `NotConnected` before the account's first load (its
    /// permissions are not known), without a client, or when the request
    /// certainly never left; `Refused
    /// { NotAllowed }` without `Abilities.create_channel` (or
    /// `create_private` for a group), and a group without `encrypted` where
    /// `Abilities.create_encrypted_forced`, before any request, or when the
    /// server refuses; `Refused { NameInvalid }` for a name the server's rules
    /// refuse (checked first as `check_room_name` reads them, then by the
    /// server); `Refused { NameTaken }` for a name in use;
    /// `CleartextNotAllowed`. After `RateLimited`, `Network`, `Timeout` or
    /// `Server` the room may exist all the same (the server made it, then
    /// its subscription could not be read, or the answer was lost): it then
    /// arrives in the room list, and a retry may answer `NameTaken`. No
    /// error repeats the name. Cancelling the call (Kotlin) does not stop
    /// the creation: the room then simply appears in the room list.
    pub async fn create_room(&self, room: NewRoom) -> Result<String, FfiError> {
        self.ask(|reply| Cmd::Room(RoomCmd::Create { room, reply }))
            .await
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::account::actor::tests::{app, bare_actor};
    use crate::account::rooms;
    use rocketchat::Credentials;
    use rustket_core::ServerId;
    use serde_json::json;

    fn room(rid: &str) -> RcRoom {
        serde_json::from_value(json!({"_id": rid, "t": "c", "name": "r"})).unwrap()
    }

    fn sub(rid: &str) -> Subscription {
        serde_json::from_value(json!({
            "_id": format!("s-{rid}"), "rid": rid, "name": "r", "t": "c", "open": true,
            "u": {"_id": "u1", "username": "me"},
        }))
        .unwrap()
    }

    fn made(sub: Option<Subscription>) -> Box<Ended> {
        Box::new(Ended {
            result: Ok(Made {
                room: room("r-new"),
                sub: Ok(sub),
            }),
            arrived: Arrived::default(),
            lost: None,
        })
    }

    fn creation(reply: Reply<String>) -> Creating {
        Creating {
            callers: vec![Caller::Room(reply)],
            encrypted: false,
            attempt: None,
        }
    }

    /// A name opens the room that has it as its own; a mention also the one
    /// that is shown so.
    #[test]
    fn a_shown_name_opens_only_a_mention() {
        let mut ws = Workspace::new();
        for (rid, name, fname) in [("r1", "finance-1", "finance"), ("r2", "plan", "Plan")] {
            let sub = json!({"_id": rid, "rid": rid, "t": "p", "name": name, "fname": fname,
                "open": true, "u": {"_id": "me"}});
            ws.apply_subscription(Change::Inserted, serde_json::from_value(sub).unwrap());
        }
        let found =
            |name: &str, mentioned| local_target(&ws, &Target::Name(name.to_owned()), mentioned);
        assert_eq!(found("finance", false), None);
        assert_eq!(found("finance", true).as_deref(), Some("r1"));
        for mentioned in [false, true] {
            assert_eq!(found("finance-1", mentioned).as_deref(), Some("r1"));
            assert_eq!(found("plan", mentioned).as_deref(), Some("r2"));
        }
    }

    /// A creation and a join answer only when the batch is flushed, after
    /// the state that shows them was published, never from the result's
    /// handler.
    #[test]
    fn replies_wait_for_the_publish() {
        let (_rk, app, _listener) = app();
        let (mut actor, _cmd_tx) = bare_actor(&app, ServerId("s1".into()), "http://127.0.0.1:1");
        actor.credentials = Some(Credentials::new("u1", "token-1"));
        let (reply, mut created) = tokio::sync::oneshot::channel();
        actor.rooms.targets.creating.insert(1, creation(reply));
        done(
            &mut actor,
            TargetDone::Created {
                epoch: 0,
                seq: 1,
                ended: made(Some(sub("r-new"))),
            },
        );
        let (reply, mut joined_rx) = tokio::sync::oneshot::channel();
        actor.rooms.targets.joining.insert(
            "r-join".into(),
            JoinRun {
                seq: 2,
                waiters: vec![reply],
                queued: VecDeque::new(),
            },
        );
        done(
            &mut actor,
            TargetDone::Joined {
                epoch: 0,
                seq: 2,
                rid: "r-join".into(),
                result: Box::new(Ok(Made {
                    room: room("r-join"),
                    sub: Ok(Some(sub("r-join"))),
                })),
            },
        );
        assert!(created.try_recv().is_err());
        assert!(joined_rx.try_recv().is_err());
        assert!(actor.ws.subscription("r-new").is_some());
        rooms::flush(&mut actor);
        assert_eq!(created.try_recv().unwrap(), Ok("r-new".to_owned()));
        assert_eq!(joined_rx.try_recv().unwrap(), Ok(()));
    }

    /// The timer's end and the subscription in one batch: a subscription
    /// the batch applied before the `WaitOver` answers `Ok`.
    #[test]
    fn a_wait_over_counts_a_subscription_of_its_batch() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _rt = rt.enter();
        let (_rk, app, _listener) = app();
        let (mut actor, _cmd_tx) = bare_actor(&app, ServerId("s1".into()), "http://127.0.0.1:1");
        actor.credentials = Some(Credentials::new("u1", "token-1"));
        let (reply, mut created) = tokio::sync::oneshot::channel();
        actor.rooms.targets.creating.insert(1, creation(reply));
        done(
            &mut actor,
            TargetDone::Created {
                epoch: 0,
                seq: 1,
                ended: made(None),
            },
        );
        rooms::flush(&mut actor);
        assert!(created.try_recv().is_err());
        let seq = actor.rooms.targets.waits[0].seq;
        actor.ws.apply_subscription(Change::Updated, sub("r-new"));
        done(&mut actor, TargetDone::WaitOver { epoch: 0, seq });
        rooms::flush(&mut actor);
        assert_eq!(created.try_recv().unwrap(), Ok("r-new".to_owned()));
    }
}
