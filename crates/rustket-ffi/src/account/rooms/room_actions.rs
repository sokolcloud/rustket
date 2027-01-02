//! The room actions of a room's handle: `Room.set_favorite`, `Room.hide` and
//! `Room.leave` (the core's `RoomAction::run`: `rooms.favorite`,
//! `rooms.hide`, `rooms.leave`), offered by the desktop's rule
//! (`room_action_allowed`). `Account.set_room_favorite`, `hide_room`,
//! `leave_room` and `save_room_notifications` are the same calls for a room
//! that is not open, in the same queue.
//!
//! They are writes, so they are actor commands that run to their end
//! whatever the caller does: the actor checks the call, the request runs in
//! a task of its own and posts its end back, and the reply waits in
//! `RoomsState::answers` until the state that shows the action is published
//! (`set_favorite`: the user's subscription carries the mark; `hide`: the
//! subscription is closed or gone; `leave`: it is gone). The server's
//! subscription change normally arrives on the session's stream within
//! moments of its answer, before or after it: the action is done once both
//! are in ([`check`], where the workspace's changes are published). When
//! the change has not arrived [`ACTION_WAIT`] after the server's answer, or
//! the app is suspended (no session brings it), the facade applies what the
//! server confirmed to its own copy of the subscription, when that copy is
//! still the one the request started from, and answers; the next sync
//! replaces it with the server's. When a newer copy came meanwhile, that
//! copy (the server's later word) stays and the call answers `Ok`. The
//! server's "already hidden" and "not in the room" answers change nothing on
//! the server, so no change will come: they are applied at once.
//!
//! One action of a room at a time: a call while one runs is answered with
//! it when it is the same action and nothing waits behind it, and otherwise
//! waits and runs after the ones before it (checked again then, its handle
//! too: `UnknownRoom` once the room is gone). A sign-out answers every call
//! `NotSignedIn`, the account's end `AccountStopped`; a request already sent
//! still reaches the server. A member's action or a block says how it ended
//! ([`Act::on_person`]): one whose request is out as the account signs out
//! waits for the server's answer, and one the server carried out is `Ok`,
//! also when the room is gone before the state shows it.
//!
//! The same queue runs the room's other writes, each in turn with these:
//! the people's (`super::people`: a member's action, adding people, the
//! invite link), which answer after the server's answer; and the room's
//! administration (`super::settings`): `Room.save_settings`,
//! `Room.set_archived` and `Room.delete`, which run as the actions above
//! (each answered once the state shows it: the room's record and the
//! user's subscription carry the change, or the room is gone; applied by the
//! account at the bound) but are not sent while the app is suspended, and a
//! connection that could not be made is `NotConnected`. A delete's settle
//! removes the room whatever copy the account holds: the server confirmed
//! it is gone, and no later copy of it can come. The room's notification
//! settings (`Room.save_notifications`) run by the same rules; they stand in
//! the user's subscription alone.

use std::collections::{HashMap, VecDeque};
use std::time::Duration;

use rocketchat::RestClient;
use rocketchat::models::RoomType;
use rustket_core::Change;
use rustket_core::moderation::direct_with;
use rustket_core::room_details::{RoomAction, room_action_allowed};
use rustket_core::room_notify::{self, Changes};
use tokio::task::AbortHandle;

use super::super::Account;
use super::super::actor::{Actor, Cmd, Done, Reply};
use super::super::e2e::keys;
use super::super::lifecycle;
use super::settings::{self, Before, Sent};
use super::{RoomCmd, RoomDone, answer, handle_of, people};
use crate::FfiError;
use crate::dto::people::member_action_offered;
use crate::dto::room_notify::RoomNotificationsChanges;
use crate::dto::settings::{self as dto, Prepared, RoomSettingsChanges};
use crate::error::Refusal;
use rustket_core::room_admin::{self as admin, UserAction};

/// How long an action the server carried out waits for its subscription
/// change before the facade applies it itself.
const ACTION_WAIT: Duration = Duration::from_secs(5);

/// A call of a room's queue.
pub(crate) enum Job {
    /// `Room.set_favorite`, `hide`, `leave`.
    Room {
        action: RoomAction,
        reply: Reply<()>,
    },
    /// A write of `people`.
    People(people::Job),
    /// `Room.save_settings`.
    Settings {
        changes: RoomSettingsChanges,
        reply: Reply<()>,
    },
    /// `Room.set_archived`.
    Archive { archived: bool, reply: Reply<()> },
    /// `Room.save_notifications`.
    Notify { changes: Changes, reply: Reply<()> },
    /// `Room.set_encrypted` (its rules: `e2e::keys`).
    Encrypted { on: bool, reply: Reply<()> },
    /// `Room.member_action` with `Block` (`on`) or `Unblock`, or a step of
    /// `Account.block_person`: the partner of the direct room.
    Block {
        user_id: String,
        username: String,
        on: bool,
        reply: Reply<()>,
    },
}

/// A room run's call, without its caller.
enum Call {
    Room(RoomAction),
    Settings(RoomSettingsChanges),
    Archive(bool),
    Notify(Changes),
    Encrypted(bool),
    /// A member action whose change the account's state shows (mute and
    /// ignore: `people::shown_by_state`).
    Member {
        user_id: String,
        username: String,
        action: UserAction,
    },
    /// A block (`on`) or an unblock of the direct room's partner.
    Block {
        user_id: String,
        username: String,
        on: bool,
    },
}

impl Job {
    /// A room run's call and its caller; a people's job as it is.
    fn split(self) -> Result<(Call, Reply<()>), people::Job> {
        match self {
            Self::Room { action, reply } => Ok((Call::Room(action), reply)),
            Self::Settings { changes, reply } => Ok((Call::Settings(changes), reply)),
            Self::Archive { archived, reply } => Ok((Call::Archive(archived), reply)),
            Self::Notify { changes, reply } => Ok((Call::Notify(changes), reply)),
            Self::Encrypted { on, reply } => Ok((Call::Encrypted(on), reply)),
            Self::Block {
                user_id,
                username,
                on,
                reply,
            } => Ok((
                Call::Block {
                    user_id,
                    username,
                    on,
                },
                reply,
            )),
            Self::People(people::Job::Member {
                user_id,
                username,
                action,
                reply,
            }) if people::shown_by_state(&action) => Ok((
                Call::Member {
                    user_id,
                    username,
                    action,
                },
                reply,
            )),
            Self::People(job) => Err(job),
        }
    }
}

/// What a room run does: a room action of the core (`Room.set_favorite`,
/// `hide`, `leave`, `delete`), a save of the settings, an archiving, a
/// member's mute or ignore.
enum Act {
    Core(RoomAction),
    Settings(Sent),
    Archive(bool),
    /// The room's notification settings: the fields sent.
    Notify(Changes),
    /// The room's encryption switched on or off.
    Encrypted(bool),
    Member {
        user_id: String,
        username: String,
        action: UserAction,
        call: admin::Call,
    },
    /// The direct room's partner `user_id` blocked (`on`) or unblocked
    /// (`dm_set_blocked`, the server's version choosing the path).
    Block {
        user_id: String,
        on: bool,
    },
}

impl Act {
    /// The writes of the room's administration (and the people's): not
    /// sent while suspended, a connection never made is `NotConnected`.
    fn admin(&self) -> bool {
        !matches!(
            self,
            Self::Core(RoomAction::Favorite(_) | RoomAction::Hide | RoomAction::Leave)
        )
    }

    /// A member's mute or ignore, or a block: its caller never hears of an
    /// end that would say "not done" while the server may have done it.
    fn on_person(&self) -> bool {
        matches!(self, Self::Member { .. } | Self::Block { .. })
    }

    /// Whether `job` is the same call (it joins the run): never a save.
    fn joins(&self, job: &Job) -> bool {
        match (self, job) {
            (Self::Core(a), Job::Room { action, .. }) => a == action,
            (Self::Archive(a), Job::Archive { archived, .. }) => a == archived,
            (Self::Encrypted(a), Job::Encrypted { on, .. }) => a == on,
            (
                Self::Block { user_id, on },
                Job::Block {
                    user_id: u, on: o, ..
                },
            ) => on == o && user_id == u,
            _ => false,
        }
    }
}

/// Ends of this area's requests and waits.
pub(crate) enum ActionDone {
    /// The request `seq` of room `rid` ended.
    Ended {
        epoch: u64,
        seq: u64,
        rid: String,
        result: rocketchat::Result<()>,
    },
    /// The wait of the run `seq` of room `rid` is over.
    WaitOver { epoch: u64, seq: u64, rid: String },
    /// The read of the room that the refused save `seq` of room `rid`
    /// made ended (`room_actions::reread`).
    Reread {
        epoch: u64,
        seq: u64,
        rid: String,
        room: rocketchat::Result<Box<rocketchat::models::Room>>,
    },
    /// A request of the people's run `seq` of room `rid` ended.
    People {
        epoch: u64,
        seq: u64,
        rid: String,
        end: people::End,
    },
}

/// The action running on each room, and the ones waiting behind it.
#[derive(Default)]
pub(in crate::account) struct Actions {
    runs: HashMap<String, Run>,
    /// The member's actions and blocks whose requests were sent before the
    /// workspace was replaced, by the run's number.
    left: HashMap<u64, Work>,
    /// How long a wait lasts: [`ACTION_WAIT`] unless the tests set one.
    wait: Option<Duration>,
    /// Numbers the runs.
    next: u64,
}

/// A call waiting for its turn.
struct Asked {
    /// The handle it was made on: checked again at its turn. `None` for a call
    /// that names the room: a step of `Account.block_person` (`person_block`),
    /// `Account.hide_room` and its like.
    handle: Option<u64>,
    job: Job,
}

/// The call running on a room and the ones waiting behind it.
struct Run {
    seq: u64,
    work: Work,
    /// Other calls made meanwhile, run in turn after this one.
    queued: VecDeque<Asked>,
}

/// What a run is doing.
enum Work {
    Room(RoomRun),
    People(people::Running),
}

/// A room action running: its request, then (the server carried it out)
/// the wait for its subscription change.
struct RoomRun {
    action: Act,
    /// The `_updatedAt` of the user's subscription (and of the room's record)
    /// when the request started: the copies the account may apply it to.
    before: Before,
    /// The callers of this action.
    waiters: Vec<Reply<()>>,
    /// The server carried the action out: the run answers once the state
    /// shows it ([`check`]).
    confirmed: bool,
    /// The wait for the change, while it runs.
    timer: Option<Timer>,
    /// The server refused a save of several fields: the room is read once
    /// before the callers get this refusal (`reread`).
    refused: Option<FfiError>,
}

/// A wait's timer task, stopped when the run goes.
struct Timer(AbortHandle);

impl Drop for Timer {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// The room action running on `rid`, if one is.
fn room_run<'a>(actor: &'a Actor, rid: &str) -> Option<&'a RoomRun> {
    match &actor.rooms.actions.runs.get(rid)?.work {
        Work::Room(r) => Some(r),
        Work::People(_) => None,
    }
}

fn room_run_mut<'a>(actor: &'a mut Actor, rid: &str) -> Option<&'a mut RoomRun> {
    match &mut actor.rooms.actions.runs.get_mut(rid)?.work {
        Work::Room(r) => Some(r),
        Work::People(_) => None,
    }
}

/// What the state says of `action` on `rid`: `Some(Ok)` once it shows it,
/// `Some(Err)` when it never will (a favourite of a room the user left
/// meanwhile), `None` while it does not.
fn shown(actor: &Actor, rid: &str, action: &Act) -> Option<Result<(), FfiError>> {
    let action = match action {
        Act::Core(RoomAction::Delete) => return actor.ws.room(rid).is_none().then_some(Ok(())),
        Act::Core(a) => *a,
        Act::Settings(sent) => return settings::shows(&actor.ws, rid, sent),
        Act::Archive(a) => return settings::archive_shows(&actor.ws, rid, *a),
        Act::Notify(c) => {
            return match actor.ws.subscription(rid) {
                None => Some(Err(FfiError::UnknownRoom)),
                Some(s) => c.differing(s).is_empty().then_some(Ok(())),
            };
        }
        Act::Encrypted(on) => return keys::encrypted_shows(&actor.ws, rid, *on),
        Act::Member {
            user_id,
            username,
            action,
            ..
        } => return people::member_shows(&actor.ws, rid, action, user_id, username),
        Act::Block { on, .. } => {
            return match actor.ws.subscription(rid) {
                None => Some(Err(FfiError::UnknownRoom)),
                Some(s) => ((s.blocker == Some(true)) == *on).then_some(Ok(())),
            };
        }
    };
    let sub = actor.ws.subscription(rid);
    match action {
        RoomAction::Favorite(on) => match sub {
            None => Some(Err(FfiError::UnknownRoom)),
            Some(s) => (s.f == on).then_some(Ok(())),
        },
        RoomAction::Hide => sub.is_none_or(|s| !s.open).then_some(Ok(())),
        _ => sub.is_none().then_some(Ok(())),
    }
}

/// The server carried out the run on `rid` and its change did not come
/// (in time, or at all): applies it to the workspace's copy of the user's
/// subscription when that copy is still the one the request started from;
/// when a newer copy came meanwhile, that copy stands and the run answers
/// `Ok`. [`check`] answers an applied run once the batch's changes are in.
fn settle(actor: &mut Actor, rid: &str) {
    let Some((before, action)) = room_run(actor, rid).map(|r| {
        let a = match &r.action {
            Act::Core(a) => Some(*a),
            _ => None,
        };
        (r.before, a)
    }) else {
        return;
    };
    let Some(action) = action else {
        // A save, an archiving, a mute or an ignore: applied where it may
        // be, then answered (after this batch is published).
        if let Some(Run {
            work: Work::Room(run),
            ..
        }) = actor.rooms.actions.runs.get(rid)
        {
            match &run.action {
                Act::Settings(sent) => {
                    settings::settle(&mut actor.ws, rid, Some(sent), false, before)
                }
                Act::Archive(a) => settings::settle(&mut actor.ws, rid, None, *a, before),
                Act::Notify(c) => notify_settle(&mut actor.ws, rid, *c, before),
                Act::Encrypted(on) => keys::encrypted_settle(&mut actor.ws, rid, *on, before.room),
                Act::Member {
                    user_id,
                    username,
                    action,
                    ..
                } => people::member_settle(&mut actor.ws, rid, action, user_id, username, before),
                Act::Block { on, .. } => block_settle(&mut actor.ws, rid, *on, before),
                Act::Core(_) => {}
            }
        }
        let gone = actor.ws.room(rid).is_none()
            && !room_run(actor, rid).is_some_and(|r| r.action.on_person());
        return finish(
            actor,
            rid,
            if gone {
                Err(FfiError::UnknownRoom)
            } else {
                Ok(())
            },
        );
    };
    if action == RoomAction::Delete {
        // Gone on the server: whatever copy the account holds goes.
        let entry = actor.ws.room(rid);
        let room = entry.and_then(|e| e.room.clone());
        let sub = entry.and_then(|e| e.sub.clone());
        match (room, sub) {
            (Some(r), _) => actor.ws.apply_room(Change::Removed, r),
            (None, Some(s)) => actor.ws.apply_subscription(Change::Removed, s),
            (None, None) => {}
        }
        return;
    }
    let Some(sub) = actor.ws.subscription(rid) else {
        return;
    };
    if sub.updated_at != before.sub {
        return finish(actor, rid, Ok(()));
    }
    let mut sub = sub.clone();
    match action {
        RoomAction::Favorite(on) => {
            sub.f = on;
            actor.ws.apply_subscription(Change::Updated, sub);
        }
        RoomAction::Hide => {
            sub.open = false;
            actor.ws.apply_subscription(Change::Updated, sub);
        }
        _ => actor.ws.apply_subscription(Change::Removed, sub),
    }
}

/// The checks of a room run's call asked now, its rule first: `None` when
/// the state shows it already or there is nothing to send (nothing asked),
/// else the client to ask with and what to run.
fn step(
    actor: &Actor,
    handle: Option<u64>,
    rid: &str,
    call: Call,
) -> Result<Option<(RestClient, Act)>, FfiError> {
    if !actor.is_signed_in() {
        return Err(FfiError::NotSignedIn);
    }
    if let Some(handle) = handle {
        handle_of(actor, handle)?;
    }
    // Gone in the batch that is still running: its handles end at its end.
    if actor.ws.room(rid).is_none() {
        return Err(FfiError::UnknownRoom);
    }
    let not_allowed = || FfiError::Refused {
        refusal: Refusal::NotAllowed,
    };
    let action = match call {
        Call::Room(action) => {
            if !room_action_allowed(&actor.ws, rid, action) {
                return Err(not_allowed());
            }
            Act::Core(action)
        }
        Call::Archive(archived) => {
            if !dto::archive_offered(&actor.ws, rid, archived) {
                return Err(not_allowed());
            }
            Act::Archive(archived)
        }
        Call::Notify(changes) => {
            let Some(sub) = actor
                .ws
                .subscription(rid)
                .filter(|_| room_notify::offered(&actor.ws, rid))
            else {
                return Err(not_allowed());
            };
            // Only what differs now: the other settings stay as they are.
            Act::Notify(changes.differing(sub))
        }
        Call::Encrypted(on) => {
            if let Some(e) = keys::toggle_refusal(actor, rid) {
                return Err(e);
            }
            Act::Encrypted(on)
        }
        Call::Member {
            user_id,
            username,
            action,
        } => {
            if !member_action_offered(&actor.ws, rid, &user_id, &username, &action) {
                return Err(not_allowed());
            }
            let call = admin::member_action_call(&actor.ws, rid, &action, &user_id, &username)
                .ok_or(FfiError::UnknownRoom)?;
            Act::Member {
                user_id,
                username,
                action,
                call,
            }
        }
        Call::Block {
            user_id,
            username,
            on,
        } => {
            // A handle's room by the card's rule; the account's own call by
            // the ids of the room's two members.
            let offered = match handle {
                Some(_) => {
                    crate::dto::people::block_offered(&actor.ws, rid, &user_id, &username).is_some()
                }
                None => direct_with(&actor.ws, &user_id).as_deref() == Some(rid),
            };
            if !offered {
                return Err(not_allowed());
            }
            Act::Block { user_id, on }
        }
        Call::Settings(changes) => match dto::prepare(&actor.ws, rid, &changes)? {
            Prepared::Nothing => return Ok(None),
            Prepared::Send {
                want,
                before,
                fields,
            } => Act::Settings(Sent {
                want,
                before,
                fields,
            }),
        },
    };
    // A member action goes out as asked: whether the member is muted or
    // ignored already is the server's to say.
    if !matches!(action, Act::Member { .. })
        && let Some(r) = shown(actor, rid, &action)
    {
        return r.map(|()| None);
    }
    // No session while suspended: an administration write waits for none,
    // it is not sent.
    if action.admin() && lifecycle::is_suspended(actor) {
        return Err(FfiError::NotConnected);
    }
    actor.check_cleartext()?;
    let rest = actor.rest.clone().ok_or(FfiError::NotConnected)?;
    Ok(Some((rest, action)))
}

/// `RoomCmd::Action`.
pub(super) fn start(actor: &mut Actor, handle: u64, job: Job) {
    let rid = match handle_of(actor, handle) {
        Ok((rid, _)) => rid,
        Err(e) => return refuse(actor, job, e),
    };
    if !actor.is_signed_in() {
        return refuse(actor, job, FfiError::NotSignedIn);
    }
    enqueue(actor, rid, Some(handle), job);
}

/// Runs `job` in the queue of room `rid` without a handle: a call of the
/// account for a room that is not open (`RoomCmd::ActionIn`), or a step of
/// `Account.block_person` (an ignore, a block or a hiding, `person_block`).
pub(super) fn start_in(actor: &mut Actor, rid: String, job: Job) {
    if !actor.is_signed_in() {
        return refuse(actor, job, FfiError::NotSignedIn);
    }
    enqueue(actor, rid, None, job);
}

fn enqueue(actor: &mut Actor, rid: String, handle: Option<u64>, job: Job) {
    if let Some(run) = actor.rooms.actions.runs.get_mut(&rid) {
        // The same action joins the run only when nothing waits behind it:
        // the calls keep their order (on, off, on ends on).
        let joins =
            run.queued.is_empty() && matches!(&run.work, Work::Room(r) if r.action.joins(&job));
        match (&mut run.work, job) {
            (
                Work::Room(r),
                Job::Room { reply, .. }
                | Job::Archive { reply, .. }
                | Job::Settings { reply, .. }
                | Job::Notify { reply, .. }
                | Job::Encrypted { reply, .. }
                | Job::Block { reply, .. },
            ) if joins => r.waiters.push(reply),
            (_, job) => run.queued.push_back(Asked { handle, job }),
        }
        return;
    }
    begin(actor, rid, VecDeque::from([Asked { handle, job }]));
}

/// Answers `job`, which did not run, with `e`.
fn refuse(actor: &mut Actor, job: Job, e: FfiError) {
    match job.split() {
        Ok((_, reply)) => answer(actor, reply, Err(e)),
        Err(job) => people::refuse(actor, job, e),
    }
}

/// Runs the calls of `queue` on `rid` in turn, each unless its checks
/// answer it, until one runs.
fn begin(actor: &mut Actor, rid: String, mut queue: VecDeque<Asked>) {
    while let Some(a) = queue.pop_front() {
        match a.job.split() {
            Ok((call, reply)) => match step(actor, a.handle, &rid, call) {
                Ok(Some((rest, action))) => return run(actor, rest, rid, action, reply, queue),
                Ok(None) => answer(actor, reply, Ok(())),
                Err(e) => answer(actor, reply, Err(e)),
            },
            Err(job) => {
                let Some(handle) = a.handle else {
                    people::refuse(actor, job, FfiError::UnknownRoom);
                    continue;
                };
                actor.rooms.actions.next += 1;
                let seq = actor.rooms.actions.next;
                if let Some(running) = people::begin(actor, seq, handle, &rid, job) {
                    actor.rooms.actions.runs.insert(
                        rid,
                        Run {
                            seq,
                            work: Work::People(running),
                            queued: queue,
                        },
                    );
                    return;
                }
            }
        }
    }
}

/// The request of a room run.
enum Request {
    Core(RoomAction),
    Settings(Box<admin::RoomSettings>, Box<admin::RoomSettings>),
    Archive(bool),
    Notify(serde_json::Value),
    Encrypted(bool),
    Member(admin::Call),
    Block {
        partner: String,
        on: bool,
        version: Option<(u32, u32, u32)>,
    },
}

fn run(
    actor: &mut Actor,
    rest: RestClient,
    rid: String,
    action: Act,
    reply: Reply<()>,
    queued: VecDeque<Asked>,
) {
    let before = Before::of(&actor.ws, &rid);
    // What the task sends.
    let request = match &action {
        Act::Core(a) => Request::Core(*a),
        Act::Settings(sent) => Request::Settings(sent.want.clone(), sent.before.clone()),
        Act::Archive(a) => Request::Archive(*a),
        Act::Notify(c) => Request::Notify(c.payload(&rid)),
        Act::Encrypted(on) => Request::Encrypted(*on),
        Act::Member { call, .. } => Request::Member(call.clone()),
        Act::Block { user_id, on } => Request::Block {
            partner: user_id.clone(),
            on: *on,
            version: actor.ws.server_version(),
        },
    };
    let a = &mut actor.rooms.actions;
    a.next += 1;
    let seq = a.next;
    a.runs.insert(
        rid.clone(),
        Run {
            seq,
            work: Work::Room(RoomRun {
                action,
                before,
                waiters: vec![reply],
                confirmed: false,
                timer: None,
                refused: None,
            }),
            queued,
        },
    );
    let (tx, epoch) = (actor.done_tx.clone(), actor.epoch);
    tokio::spawn(async move {
        let result = match request {
            Request::Core(a) => a.run(rest, rid.clone()).await,
            Request::Settings(want, before) => Sent::send(rest, rid.clone(), want, before).await,
            Request::Archive(a) => admin::set_archived(rest, rid.clone(), a).await,
            Request::Notify(body) => room_notify::save(rest, body).await,
            // What the core's `E2eManager::toggle_room` sends.
            Request::Encrypted(on) => rest.e2e_set_room_encrypted(&rid, on).await,
            Request::Member(call) => admin::run_call(rest, call).await,
            Request::Block {
                partner,
                on,
                version,
            } => rest.dm_set_blocked(&rid, &partner, on, version).await,
        };
        let _ = tx.send(Done::Room(RoomDone::Action(ActionDone::Ended {
            epoch,
            seq,
            rid,
            result,
        })));
    });
}

pub(super) fn done(actor: &mut Actor, done: ActionDone) {
    match done {
        ActionDone::Ended {
            epoch,
            seq,
            rid,
            result,
        } => {
            if epoch == actor.epoch && is_run(actor, &rid, seq) {
                ended(actor, rid, result);
            } else if let Some(Work::Room(run)) = actor.rooms.actions.left.remove(&seq) {
                let r = match result.map_err(|e| failure(&run.action, &e)) {
                    Ok(()) | Err(None) => Ok(()),
                    Err(Some(e)) => Err(e),
                };
                for w in run.waiters {
                    answer(actor, w, r.clone());
                }
            }
        }
        ActionDone::Reread {
            epoch,
            seq,
            rid,
            room,
        } => {
            if epoch == actor.epoch && is_run(actor, &rid, seq) {
                reread_done(actor, &rid, room);
            }
        }
        ActionDone::WaitOver { epoch, seq, rid } => {
            if epoch == actor.epoch && is_run(actor, &rid, seq) && confirmed(actor, &rid) {
                tracing::debug!(server = %actor.sid, rid = logged(actor, &rid), "a room action's change did not arrive in time");
                settle(actor, &rid);
            }
        }
        ActionDone::People {
            epoch,
            seq,
            rid,
            end,
        } => {
            if epoch != actor.epoch || !is_run(actor, &rid, seq) {
                if let Some(Work::People(running)) = actor.rooms.actions.left.remove(&seq) {
                    people::ended(actor, seq, &rid, running, end);
                }
                return;
            }
            let Some(Run {
                work: Work::People(running),
                queued,
                ..
            }) = actor.rooms.actions.runs.remove(&rid)
            else {
                return;
            };
            match people::ended(actor, seq, &rid, running, end) {
                Some(running) => {
                    actor.rooms.actions.runs.insert(
                        rid,
                        Run {
                            seq,
                            work: Work::People(running),
                            queued,
                        },
                    );
                }
                None => {
                    if !queued.is_empty() {
                        begin(actor, rid, queued);
                    }
                }
            }
        }
    }
}

/// `rid` for a log line about an action: not a direct room's, whose id can
/// be made of its two members' ids and would say who was blocked.
fn logged<'a>(actor: &Actor, rid: &'a str) -> Option<&'a str> {
    let direct = actor
        .ws
        .room(rid)
        .is_none_or(|e| e.room_type() == RoomType::Direct);
    (!direct).then_some(rid)
}

fn is_run(actor: &Actor, rid: &str, seq: u64) -> bool {
    actor
        .rooms
        .actions
        .runs
        .get(rid)
        .is_some_and(|r| r.seq == seq)
}

/// Whether the server carried out the room action running on `rid`.
fn confirmed(actor: &Actor, rid: &str) -> bool {
    room_run(actor, rid).is_some_and(|r| r.confirmed)
}

/// What the state says of the room action running on `rid` ([`shown`]).
fn run_shown(actor: &Actor, rid: &str) -> Option<Result<(), FfiError>> {
    room_run(actor, rid).and_then(|r| shown(actor, rid, &r.action))
}

/// The request of the room action running on `rid` ended.
fn ended(actor: &mut Actor, rid: String, result: rocketchat::Result<()>) {
    let Some(result) = room_run(actor, &rid).map(|r| result.map_err(|e| failure(&r.action, &e)))
    else {
        return;
    };
    match result {
        // Carried out (or already so on the server). [`check`] answers once
        // the state shows it, at the latest after this batch's changes.
        r @ (Ok(()) | Err(None)) => {
            let Some(run) = room_run_mut(actor, &rid) else {
                return;
            };
            run.confirmed = true;
            let switched = match run.action {
                Act::Encrypted(on) => Some(on),
                _ => None,
            };
            match switched {
                Some(true) => actor.ws.switched_room_on(&rid),
                // The person was told what follows as they confirmed it.
                Some(false) => actor.ws.switched_room_off(&rid),
                None => {}
            }
            if run_shown(actor, &rid).is_some() {
                return;
            }
            // The server changed nothing ("already so": no change will
            // come), or no session brings the change now.
            if r.is_err() || lifecycle::is_suspended(actor) {
                return settle(actor, &rid);
            }
            let length = actor.rooms.actions.wait.unwrap_or(ACTION_WAIT);
            let (tx, epoch) = (actor.done_tx.clone(), actor.epoch);
            let Some(seq) = actor.rooms.actions.runs.get(&rid).map(|r| r.seq) else {
                return;
            };
            let key = rid.clone();
            let timer = tokio::spawn(async move {
                tokio::time::sleep(length).await;
                let _ = tx.send(Done::Room(RoomDone::Action(ActionDone::WaitOver {
                    epoch,
                    seq,
                    rid: key,
                })));
            })
            .abort_handle();
            if let Some(run) = room_run_mut(actor, &rid) {
                run.timer = Some(Timer(timer));
            }
        }
        Err(Some(e)) => {
            tracing::debug!(server = %actor.sid, rid = logged(actor, &rid), error = %e, "a room action failed");
            let several = room_run(actor, &rid)
                .is_some_and(|r| matches!(&r.action, Act::Settings(s) if s.fields.count() > 1));
            if several && matches!(e, FfiError::Refused { .. }) {
                return reread(actor, rid, e);
            }
            finish(actor, &rid, Err(e));
        }
    }
}

/// The server refused a save of several fields (`e`): it runs the fields'
/// savers in the order of the request's keys, and one that refuses leaves
/// the ones before it saved without telling any client. The room is read
/// once (`rooms.info`, through the account's client) and applied as a copy
/// of the stream would be (a newer copy wins), and the callers get `e`
/// after that publish. Without a client, while suspended or signed out, or
/// when the read fails, they get `e` as it is (the next sync brings the
/// room).
fn reread(actor: &mut Actor, rid: String, e: FfiError) {
    let rest = if actor.is_signed_in()
        && !lifecycle::is_suspended(actor)
        && actor.check_cleartext().is_ok()
    {
        actor.rest.clone()
    } else {
        None
    };
    let (Some(rest), Some(seq)) = (rest, actor.rooms.actions.runs.get(&rid).map(|r| r.seq)) else {
        return finish(actor, &rid, Err(e));
    };
    if let Some(run) = room_run_mut(actor, &rid) {
        run.refused = Some(e);
    }
    let (tx, epoch) = (actor.done_tx.clone(), actor.epoch);
    tokio::spawn(async move {
        let room = rest.rooms_info(&rid).await.map(Box::new);
        let _ = tx.send(Done::Room(RoomDone::Action(ActionDone::Reread {
            epoch,
            seq,
            rid,
            room,
        })));
    });
}

/// The read of [`reread`] ended: its room applied, the refusal answered.
fn reread_done(
    actor: &mut Actor,
    rid: &str,
    room: rocketchat::Result<Box<rocketchat::models::Room>>,
) {
    let Some(e) = room_run_mut(actor, rid).and_then(|r| r.refused.take()) else {
        return;
    };
    match room {
        // Not a room the account no longer holds (deleted meanwhile).
        Ok(room) if room.id == rid && actor.ws.room(rid).is_some() => {
            actor.ws.apply_room(Change::Updated, *room);
        }
        Ok(_) => {}
        Err(err) => {
            let kind = crate::error::ErrorInfo::from(&err).kind;
            tracing::debug!(server = %actor.sid, rid, kind = ?kind, "the room's read after a refused save failed");
        }
    }
    finish(actor, rid, Err(e));
}

/// The error of a failed action, `None` when the server's refusal says the
/// action holds already (a room hidden before, or one the user is not in).
/// The room's administration by `settings::failure`.
fn failure(action: &Act, e: &rocketchat::Error) -> Option<FfiError> {
    let action = match action {
        Act::Core(a) if !action.admin() => *a,
        Act::Member { action, .. } => return Some(people::member_failure(action, e)),
        Act::Block { .. } => return Some(block_failure(e)),
        Act::Notify(_) => return Some(notify_failure(e)),
        _ => return Some(settings::failure(e)),
    };
    match (action, e.api_error_code()) {
        (RoomAction::Hide, Some("error-room-already-hidden"))
        | (RoomAction::Leave, Some("error-user-not-in-room")) => None,
        (_, Some("error-room-not-found" | "error-invalid-room")) => Some(FfiError::UnknownRoom),
        // An archived room, or a favourite of a room the user is not in.
        (_, Some("error-room-archived" | "error-invalid-subscription")) => {
            Some(FfiError::Refused {
                refusal: Refusal::NotAllowed,
            })
        }
        _ => Some(FfiError::of_action(e)),
    }
}

/// A failed block or unblock. The server answers `error-invalid-room` for a
/// room that exists but takes no block (a group or federated direct room, a
/// partner without a subscription): a refusal, not an unknown room.
fn block_failure(e: &rocketchat::Error) -> FfiError {
    let invalid_room = people::codes(e).any(|c| c == "error-invalid-room")
        || matches!(e, rocketchat::Error::Method(m) if m.code().as_deref() == Some("error-invalid-room"));
    if invalid_room {
        return FfiError::Refused {
            refusal: Refusal::NotAllowed,
        };
    }
    settings::named(e).unwrap_or_else(|| FfiError::of_write(e))
}

/// A failed save of the room's notification settings. The server knows no
/// subscription of the user: a refusal, as for a favourite.
fn notify_failure(e: &rocketchat::Error) -> FfiError {
    if people::codes(e).any(|c| c == "error-invalid-subscription") {
        return FfiError::Refused {
            refusal: Refusal::NotAllowed,
        };
    }
    settings::failure(e)
}

/// The server saved `changes` of the room's notification settings and the
/// subscription that shows them did not come: applied to the copy the
/// request started from (`before`), never to a newer one.
fn notify_settle(ws: &mut rustket_core::Workspace, rid: &str, changes: Changes, before: Before) {
    let Some(mut sub) = ws
        .subscription(rid)
        .filter(|s| s.updated_at == before.sub)
        .cloned()
    else {
        return;
    };
    changes.apply(&mut sub);
    ws.apply_subscription(Change::Updated, sub);
}

/// The server blocked (`on`) or unblocked the partner of `rid` and its
/// change did not come: the user's subscription carries the mark as the
/// server sets it (`blocker`, removed on an unblock), only when that copy is
/// still the one the request started from (`before`).
fn block_settle(ws: &mut rustket_core::Workspace, rid: &str, on: bool, before: Before) {
    let Some(mut sub) = ws
        .subscription(rid)
        .filter(|s| s.updated_at == before.sub)
        .cloned()
    else {
        return;
    };
    sub.blocker = on.then_some(true);
    ws.apply_subscription(Change::Updated, sub);
}

/// Ends the room action running on `rid`: its callers get `r`, then the
/// queued calls run.
fn finish(actor: &mut Actor, rid: &str, r: Result<(), FfiError>) {
    if room_run(actor, rid).is_none() {
        return;
    }
    let Some(run) = actor.rooms.actions.runs.remove(rid) else {
        return;
    };
    if let Work::Room(room) = run.work {
        for w in room.waiters {
            answer(actor, w, r.clone());
        }
    }
    if !run.queued.is_empty() {
        begin(actor, rid.to_owned(), run.queued);
    }
}

/// Where the workspace's changes are published (after the rooms that left
/// the workspace ended their handles): a run the server carried out whose
/// change is in answers, after the batch is published. The actions queued
/// behind it start.
pub(super) fn check(actor: &mut Actor) {
    let due: Vec<(String, Result<(), FfiError>)> = actor
        .rooms
        .actions
        .runs
        .iter()
        .filter_map(|(rid, r)| match &r.work {
            Work::Room(r) if r.confirmed => shown(actor, rid, &r.action).map(|s| {
                // Done, though the room that would show it is gone.
                let s = if r.action.on_person() { Ok(()) } else { s };
                (rid.clone(), s)
            }),
            _ => None,
        })
        .collect();
    for (rid, r) in due {
        finish(actor, &rid, r);
    }
}

/// The app is suspended: no session brings a change now, so a run waiting
/// for one is settled ([`settle`]). The people's writes stop before their
/// next request (`people`).
pub(super) fn suspended(actor: &mut Actor) {
    let due: Vec<String> = actor
        .rooms
        .actions
        .runs
        .iter()
        .filter_map(|(rid, r)| match &r.work {
            Work::Room(r) if r.confirmed && shown(actor, rid, &r.action).is_none() => {
                Some(rid.clone())
            }
            _ => None,
        })
        .collect();
    for rid in due {
        settle(actor, &rid);
    }
}

/// The workspace is about to be replaced: every caller answers
/// `NotSignedIn` now (an invite that sent a request: what it did, stopped
/// by the sign-out); the results of the old workspace are dropped. Not a
/// member's action or a block whose request is out: its caller waits for the
/// server's answer, or gets `Ok` when that came.
pub(super) fn workspace_replaced(actor: &mut Actor) {
    let runs = std::mem::take(&mut actor.rooms.actions.runs);
    for (_, run) in runs {
        match run.work {
            Work::Room(room) if room.action.on_person() => {
                if room.confirmed {
                    for w in room.waiters {
                        answer(actor, w, Ok(()));
                    }
                } else {
                    actor.rooms.actions.left.insert(run.seq, Work::Room(room));
                }
            }
            Work::People(running @ people::Running::Member { .. }) => {
                let work = Work::People(running);
                actor.rooms.actions.left.insert(run.seq, work);
            }
            Work::Room(room) => {
                for w in room.waiters {
                    answer(actor, w, Err(FfiError::NotSignedIn));
                }
            }
            Work::People(running) => people::signed_out(actor, running),
        }
        for a in run.queued {
            refuse(actor, a.job, FfiError::NotSignedIn);
        }
    }
}

/// The facade's tests: the length of a wait.
pub(super) fn set_wait(actor: &mut Actor, wait: Duration) {
    actor.rooms.actions.wait = Some(wait);
}

// --- the exported calls -----------------------------------------------------

/// What the menu of a row of the room list does, without opening the room:
/// each as the call of `Room` named with it, in the same queue of the room,
/// with the same answer, wait and refusals (`UnknownRoom` for a room that the
/// account does not have). Refused before anything: `InvalidArgument` for an
/// id that is empty or longer than 255 bytes.
#[uniffi::export]
impl Account {
    /// `Room.set_favorite` of room `rid`.
    pub async fn set_room_favorite(&self, rid: String, on: bool) -> Result<(), FfiError> {
        self.act_in(rid, |reply| Job::Room {
            action: RoomAction::Favorite(on),
            reply,
        })
        .await
    }

    /// `Room.hide` of room `rid`. Ask the user to confirm first.
    pub async fn hide_room(&self, rid: String) -> Result<(), FfiError> {
        self.act_in(rid, |reply| Job::Room {
            action: RoomAction::Hide,
            reply,
        })
        .await
    }

    /// `Room.leave` of room `rid`: every open handle of it ends. Ask the
    /// user to confirm first.
    pub async fn leave_room(&self, rid: String) -> Result<(), FfiError> {
        self.act_in(rid, |reply| Job::Room {
            action: RoomAction::Leave,
            reply,
        })
        .await
    }

    /// `Room.save_notifications` of room `rid`.
    pub async fn save_room_notifications(
        &self,
        rid: String,
        changes: RoomNotificationsChanges,
    ) -> Result<(), FfiError> {
        self.act_in(rid, |reply| Job::Notify {
            changes: changes.into(),
            reply,
        })
        .await
    }
}

/// Not exported: what the calls above share, and a wait for the facade's own
/// tests.
impl Account {
    async fn act_in(
        &self,
        rid: String,
        job: impl FnOnce(Reply<()>) -> Job,
    ) -> Result<(), FfiError> {
        super::details::check_rid(&rid)?;
        self.ask(|reply| {
            Cmd::Room(RoomCmd::ActionIn {
                rid,
                job: job(reply),
            })
        })
        .await
    }

    /// Sets how long a room action the server carried out waits for its
    /// subscription change before the facade applies it (five seconds by
    /// default).
    #[doc(hidden)]
    pub fn set_room_action_wait_for_tests(&self, wait: Duration) {
        let _ = self.send(Cmd::Room(RoomCmd::TestActionWait { wait }));
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::account::actor::tests::{app, bare_actor};
    use crate::account::rooms;
    use rocketchat::Credentials;
    use rocketchat::models::{Room as RcRoom, Subscription};
    use rustket_core::ServerId;
    use serde_json::json;

    fn sub(rid: &str, f: bool) -> Subscription {
        sub_at(rid, f, 1_000)
    }

    /// The subscription as the server's copy of time `ms` has it.
    fn sub_at(rid: &str, f: bool, ms: i64) -> Subscription {
        serde_json::from_value(json!({
            "_id": format!("s-{rid}"), "rid": rid, "name": "r", "t": "c", "open": true,
            "f": f, "u": {"_id": "u1", "username": "me"}, "_updatedAt": {"$date": ms},
        }))
        .unwrap()
    }

    fn room(rid: &str) -> RcRoom {
        serde_json::from_value(json!({"_id": rid, "t": "c", "name": "r"})).unwrap()
    }

    fn running(
        actor: &mut Actor,
        rid: &str,
        action: RoomAction,
    ) -> tokio::sync::oneshot::Receiver<Result<(), FfiError>> {
        running_act(actor, rid, Act::Core(action))
    }

    fn running_act(
        actor: &mut Actor,
        rid: &str,
        action: Act,
    ) -> tokio::sync::oneshot::Receiver<Result<(), FfiError>> {
        let (reply, rx) = tokio::sync::oneshot::channel();
        let before = Before::of(&actor.ws, rid);
        actor.rooms.actions.next += 1;
        let seq = actor.rooms.actions.next;
        actor.rooms.actions.runs.insert(
            rid.into(),
            Run {
                seq,
                work: Work::Room(RoomRun {
                    action,
                    before,
                    waiters: vec![reply],
                    confirmed: false,
                    timer: None,
                    refused: None,
                }),
                queued: VecDeque::new(),
            },
        );
        rx
    }

    /// An action the server carried out answers only when the batch is
    /// flushed, after the state that shows it was published: at once when
    /// the change came first, else when it arrives; never from the result's
    /// handler.
    #[test]
    fn replies_wait_for_the_publish() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _rt = rt.enter();
        let (_rk, app, _listener) = app();
        let (mut actor, _cmd_tx) = bare_actor(&app, ServerId("s1".into()), "http://127.0.0.1:1");
        actor.credentials = Some(Credentials::new("u1", "token-1"));
        for rid in ["r-a", "r-b"] {
            actor.ws.apply_room(Change::Updated, room(rid));
            actor
                .ws
                .apply_subscription(Change::Updated, sub(rid, false));
        }
        // The change came first.
        let mut first = running(&mut actor, "r-a", RoomAction::Favorite(true));
        actor
            .ws
            .apply_subscription(Change::Updated, sub("r-a", true));
        let seq = actor.rooms.actions.runs["r-a"].seq;
        done(
            &mut actor,
            ActionDone::Ended {
                epoch: 0,
                seq,
                rid: "r-a".into(),
                result: Ok(()),
            },
        );
        rooms::flush(&mut actor);
        assert!(first.try_recv().is_err());
        check(&mut actor);
        assert!(first.try_recv().is_err());
        rooms::flush(&mut actor);
        assert_eq!(first.try_recv().unwrap(), Ok(()));
        // The answer came first: it waits for the change.
        let mut second = running(&mut actor, "r-b", RoomAction::Leave);
        let seq = actor.rooms.actions.runs["r-b"].seq;
        done(
            &mut actor,
            ActionDone::Ended {
                epoch: 0,
                seq,
                rid: "r-b".into(),
                result: Ok(()),
            },
        );
        check(&mut actor);
        rooms::flush(&mut actor);
        assert!(second.try_recv().is_err());
        actor
            .ws
            .apply_subscription(Change::Removed, sub("r-b", false));
        check(&mut actor);
        assert!(second.try_recv().is_err());
        rooms::flush(&mut actor);
        assert_eq!(second.try_recv().unwrap(), Ok(()));
        assert!(actor.rooms.actions.runs.is_empty());
    }

    /// The wait for a block's change ends in the batch that takes its room
    /// away: the block was carried out.
    #[test]
    fn a_block_done_in_a_room_that_goes_away_is_done() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _rt = rt.enter();
        let (_rk, app, _listener) = app();
        let (mut actor, _cmd_tx) = bare_actor(&app, ServerId("s1".into()), "http://127.0.0.1:1");
        actor.credentials = Some(Credentials::new("u1", "token-1"));
        actor.ws.apply_room(Change::Updated, room("r-a"));
        actor
            .ws
            .apply_subscription(Change::Updated, sub("r-a", false));
        let act = Act::Block {
            user_id: "u2".into(),
            on: true,
        };
        let mut rx = running_act(&mut actor, "r-a", act);
        let seq = actor.rooms.actions.runs["r-a"].seq;
        done(
            &mut actor,
            ActionDone::Ended {
                epoch: 0,
                seq,
                rid: "r-a".into(),
                result: Ok(()),
            },
        );
        actor
            .ws
            .apply_subscription(Change::Removed, sub("r-a", false));
        actor.ws.apply_room(Change::Removed, room("r-a"));
        assert!(actor.ws.room("r-a").is_none());
        done(
            &mut actor,
            ActionDone::WaitOver {
                epoch: 0,
                seq,
                rid: "r-a".into(),
            },
        );
        rooms::flush(&mut actor);
        assert_eq!(rx.try_recv().unwrap(), Ok(()));
    }

    /// A failed member's action or block says whether it may have been
    /// carried out.
    #[tokio::test]
    async fn a_failure_says_whether_it_may_have_happened() {
        use crate::error::tests::says_whether_it_may_have_happened;
        use rustket_core::room_admin::Role;
        for action in [
            UserAction::SetRole(Role::Owner, false),
            UserAction::Mute(true),
            UserAction::Ignore(true),
        ] {
            says_whether_it_may_have_happened(|e| people::member_failure(&action, e)).await;
        }
        says_whether_it_may_have_happened(block_failure).await;
    }

    /// The documented bound: five seconds after the server's answer.
    #[test]
    fn the_bound_is_five_seconds() {
        assert_eq!(ACTION_WAIT, Duration::from_secs(5));
        assert_eq!(Actions::default().wait, None);
    }

    /// At the bound the account applies what the server confirmed only to
    /// the copy of the subscription the request started from; a newer copy
    /// that came meanwhile (the server's later word) stays, and the call
    /// answers `Ok` all the same.
    #[test]
    fn the_bound_applies_only_to_the_copy_the_request_started_from() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _rt = rt.enter();
        let (_rk, app, _listener) = app();
        let (mut actor, _cmd_tx) = bare_actor(&app, ServerId("s1".into()), "http://127.0.0.1:1");
        actor.credentials = Some(Credentials::new("u1", "token-1"));
        for rid in ["r-a", "r-b"] {
            actor.ws.apply_room(Change::Updated, room(rid));
            actor
                .ws
                .apply_subscription(Change::Updated, sub_at(rid, false, 1_000));
        }
        let over = |actor: &mut Actor, rid: &str| {
            let seq = actor.rooms.actions.runs[rid].seq;
            for d in [
                ActionDone::Ended {
                    epoch: 0,
                    seq,
                    rid: rid.into(),
                    result: Ok(()),
                },
                ActionDone::WaitOver {
                    epoch: 0,
                    seq,
                    rid: rid.into(),
                },
            ] {
                done(actor, d);
            }
            check(actor);
            rooms::flush(actor);
        };
        // The copy the request started from: applied.
        let mut a = running(&mut actor, "r-a", RoomAction::Favorite(true));
        over(&mut actor, "r-a");
        assert_eq!(a.try_recv().unwrap(), Ok(()));
        assert!(actor.ws.subscription("r-a").unwrap().f);
        // A newer copy came (another client cleared the mark after this
        // one's change, which was lost): it stays.
        let mut b = running(&mut actor, "r-b", RoomAction::Favorite(true));
        actor
            .ws
            .apply_subscription(Change::Updated, sub_at("r-b", false, 2_000));
        over(&mut actor, "r-b");
        assert_eq!(b.try_recv().unwrap(), Ok(()));
        let kept = actor.ws.subscription("r-b").unwrap();
        assert!(!kept.f);
        assert_eq!(kept.updated_at, sub_at("r-b", false, 2_000).updated_at);
        assert!(actor.rooms.actions.runs.is_empty());
    }

    /// The stream's removal of the room and the running request's failure in
    /// one batch: the call queued behind it, answered before the batch's end
    /// ends the room's handles, is `UnknownRoom`.
    #[test]
    fn removed_and_failed_in_one_batch() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _rt = rt.enter();
        let (_rk, app, _listener) = app();
        let (mut actor, _cmd_tx) = bare_actor(&app, ServerId("s1".into()), "http://127.0.0.1:1");
        actor.credentials = Some(Credentials::new("u1", "token-1"));
        actor.ws.apply_room(Change::Updated, room("r-a"));
        actor
            .ws
            .apply_subscription(Change::Updated, sub("r-a", false));
        actor
            .rooms
            .handles
            .insert(7, crate::account::rooms::HandleOf::Room("r-a".into()));
        let _first = running(&mut actor, "r-a", RoomAction::Favorite(true));
        let (reply, mut queued) = tokio::sync::oneshot::channel();
        actor
            .rooms
            .actions
            .runs
            .get_mut("r-a")
            .unwrap()
            .queued
            .push_back(Asked {
                handle: Some(7),
                job: Job::Room {
                    action: RoomAction::Hide,
                    reply,
                },
            });
        actor
            .ws
            .apply_subscription(Change::Removed, sub("r-a", false));
        let seq = actor.rooms.actions.runs["r-a"].seq;
        done(
            &mut actor,
            ActionDone::Ended {
                epoch: 0,
                seq,
                rid: "r-a".into(),
                result: Err(rocketchat::Error::Api {
                    status: 500,
                    error: None,
                    error_type: None,
                    message: None,
                    details: None,
                }),
            },
        );
        rooms::flush(&mut actor);
        assert_eq!(queued.try_recv().unwrap(), Err(FfiError::UnknownRoom));
    }

    /// The server's refusals by their code; an answer that says the action
    /// holds already is no failure.
    #[test]
    fn failures_by_code() {
        let api = |code: &str| rocketchat::Error::Api {
            status: 400,
            error: Some(format!("secret [{code}]")),
            error_type: Some(code.to_owned()),
            message: None,
            details: None,
        };
        assert_eq!(
            failure(
                &Act::Core(RoomAction::Hide),
                &api("error-room-already-hidden")
            ),
            None
        );
        assert_eq!(
            failure(
                &Act::Core(RoomAction::Leave),
                &api("error-user-not-in-room")
            ),
            None
        );
        assert_eq!(
            failure(
                &Act::Core(RoomAction::Leave),
                &api("error-you-are-last-owner")
            ),
            Some(FfiError::Refused {
                refusal: Refusal::LastOwner
            })
        );
        assert_eq!(
            failure(&Act::Core(RoomAction::Leave), &api("error-not-allowed")),
            Some(FfiError::Refused {
                refusal: Refusal::NotAllowed
            })
        );
        assert_eq!(
            failure(
                &Act::Core(RoomAction::Favorite(true)),
                &api("error-invalid-subscription")
            ),
            Some(FfiError::Refused {
                refusal: Refusal::NotAllowed
            })
        );
        assert_eq!(
            failure(&Act::Core(RoomAction::Leave), &api("error-room-archived")),
            Some(FfiError::Refused {
                refusal: Refusal::NotAllowed
            })
        );
        assert_eq!(
            failure(&Act::Core(RoomAction::Hide), &api("error-room-not-found")),
            Some(FfiError::UnknownRoom)
        );
        assert_eq!(
            failure(
                &Act::Core(RoomAction::Favorite(false)),
                &api("error-room-already-hidden")
            ),
            Some(FfiError::Refused {
                refusal: Refusal::Other
            })
        );
    }
}
