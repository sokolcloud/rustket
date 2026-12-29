//! `Account.block_person`: blocking a person from a card opened in any
//! room, and unblocking them. The rule is the core's
//! (`rustket_core::moderation::person_block`, `block_ignores`).
//!
//! The server blocks only inside a one-to-one direct room. A block runs up
//! to four steps, each after the one before it:
//!
//! 1. in the room the card was opened from the person is ignored, where
//!    Ignore is offered and they are not ignored yet;
//! 2. where the user has no direct room with them, one is made: the person's
//!    present user name is read by their id (`users.info`), `im.create`
//!    answers the room of the two (the one that exists, or a new one), and
//!    its record must list exactly the two ids;
//! 3. the person is blocked in it;
//! 4. a room that a block made is hidden from the user's own list while it
//!    holds no message and is not open on screen: nobody asked for an empty
//!    conversation. It stays known, so the card still offers Unblock. How
//!    this step ends changes nothing in the answer.
//!
//! A room made for a block is remembered ([`Blocks::made`]) until a block
//! succeeds or the person is unblocked, so that the call that finishes the
//! work of one whose answer was lost hides it too. Not across the app's
//! restart: the empty room then stays in the list.
//!
//! The ignoring, the block and the hiding are calls of those rooms' queues
//! (`room_actions`), with their checks, their wait for the state and their
//! answers after the publish. A step the server refused in the first room
//! (the person left it) does not stop the blocking; any other failure ends
//! the call, and what was done stays: the next call finds it in the state
//! and does only the rest. A direct room that was made is never deleted.
//!
//! One call about a person at a time: the same call joins it, another one
//! waits behind it. The steps are the account's own: they go on when the
//! caller stops waiting or the room's handle closes. After a sign-out
//! nothing more that changes something is asked for (no `im.create` after
//! `users.info` either), and the call answers once the step that runs has
//! ended: with that step's error, or with `NotSignedIn` for the blocking that
//! never began.

use std::collections::{HashMap, HashSet, VecDeque};

use rocketchat::RestClient;
use rocketchat::models::RoomType;
use rocketchat::rest::UserLookup;
use rustket_core::moderation::{
    PersonBlock, block_ignores, direct_with, is_direct_of, person_block,
};
use rustket_core::open::Opened;
use rustket_core::room_admin::UserAction;
use rustket_core::room_details::RoomAction;
use tokio::sync::oneshot;

use super::super::Account;
use super::super::actor::{Actor, Cmd, Done, Reply};
use super::super::{lifecycle, view};
use super::details::card_error;
use super::room_actions::{self, Job};
use super::targets::{member_sub, valid_id};
use super::{RoomCmd, RoomDone, answer, people};
use crate::FfiError;
use crate::dto::people::{BlockIgnore, BlockOutcome};
use crate::error::{ErrorInfo, Refusal};

/// A call of `block_person`. No `Debug`: it names a person.
pub(crate) struct Ask {
    user_id: String,
    username: String,
    /// The room the card was opened from.
    rid: Option<String>,
    /// Block, or unblock.
    on: bool,
    reply: Reply<BlockOutcome>,
}

/// The calls running, by the person's id.
#[derive(Default)]
pub(in crate::account) struct Blocks {
    runs: HashMap<String, Run>,
    /// The runs of a workspace that was replaced, by their numbers, each
    /// until the step that ran then ends.
    left: HashMap<u64, Run>,
    /// The persons an `im.create` of a block made a room with, or may have:
    /// the account knew none before it.
    made: HashSet<String>,
    /// Numbers the runs.
    next: u64,
}

struct Run {
    seq: u64,
    username: String,
    rid: Option<String>,
    on: bool,
    /// What the first step did.
    ignore: BlockIgnore,
    waiters: Vec<Reply<BlockOutcome>>,
    /// Other calls about the person made meanwhile, run in turn.
    queued: VecDeque<Ask>,
}

/// A step of the run `seq` about the person `user_id` ended.
pub(crate) struct StepDone {
    epoch: u64,
    seq: u64,
    user_id: String,
    end: End,
}

enum End {
    Ignored(Result<(), FfiError>),
    /// The user name the server gives the person now, to make the room with.
    Named(Result<String, FfiError>),
    /// The direct room; `sent`: `im.create` made it, or may have.
    Made {
        opened: Result<Box<Opened>, FfiError>,
        sent: bool,
    },
    Blocked(Result<(), FfiError>),
    Hidden(Result<(), FfiError>),
}

fn not_allowed() -> FfiError {
    FfiError::Refused {
        refusal: Refusal::NotAllowed,
    }
}

/// `RoomCmd::BlockPerson`.
pub(super) fn start(actor: &mut Actor, ask: Ask) {
    if let Some(run) = actor.rooms.blocks.runs.get_mut(&ask.user_id) {
        if run.queued.is_empty() && run.on == ask.on && run.rid == ask.rid {
            run.waiters.push(ask.reply);
        } else {
            run.queued.push_back(ask);
        }
        return;
    }
    begin(actor, VecDeque::from([ask]));
}

/// Runs the calls of `queue` (all about one person) in turn, each unless
/// its checks answer it, until one runs.
fn begin(actor: &mut Actor, mut queue: VecDeque<Ask>) {
    while let Some(ask) = queue.pop_front() {
        if let Err(e) = offered(actor, &ask.user_id, &ask.username, ask.on) {
            answer(actor, ask.reply, Err(e));
            continue;
        }
        let blocks = &mut actor.rooms.blocks;
        blocks.next += 1;
        let seq = blocks.next;
        let run = Run {
            seq,
            username: ask.username.clone(),
            rid: ask.rid.clone(),
            on: ask.on,
            ignore: BlockIgnore::NotAsked,
            waiters: vec![ask.reply],
            queued: queue,
        };
        blocks.runs.insert(ask.user_id.clone(), run);
        let here = ask
            .rid
            .filter(|rid| ask.on && block_ignores(&actor.ws, rid, &ask.user_id, &ask.username));
        match here {
            Some(rid) => {
                let reply = step(actor, &ask.user_id, seq, End::Ignored);
                let job =
                    people::Job::member(ask.user_id, ask.username, UserAction::Ignore(true), reply);
                room_actions::start_in(actor, rid, Job::People(job));
            }
            None => block(actor, &ask.user_id),
        }
        return;
    }
}

/// The room the call acts in now, by the rule that offers it on the card:
/// an unblock only where the user has the direct room.
fn offered(
    actor: &Actor,
    user_id: &str,
    username: &str,
    on: bool,
) -> Result<PersonBlock, FfiError> {
    if !actor.is_signed_in() {
        return Err(FfiError::NotSignedIn);
    }
    if !view::is_loaded(actor) {
        return Err(FfiError::NotConnected);
    }
    match person_block(&actor.ws, user_id, username) {
        Some(PersonBlock::Create) if !on => Err(not_allowed()),
        Some(b) => Ok(b),
        None => Err(not_allowed()),
    }
}

/// The reply of a step the run `seq` about `user_id` waits for: its answer
/// comes back to the actor as `end`.
fn step(actor: &Actor, user_id: &str, seq: u64, end: fn(Result<(), FfiError>) -> End) -> Reply<()> {
    let (reply, rx) = oneshot::channel();
    spawn(actor, user_id, seq, async move {
        end(rx.await.unwrap_or(Err(FfiError::AccountStopped)))
    });
    reply
}

fn spawn(actor: &Actor, user_id: &str, seq: u64, work: impl Future<Output = End> + Send + 'static) {
    let (tx, epoch, user_id) = (actor.done_tx.clone(), actor.epoch, user_id.to_owned());
    tokio::spawn(async move {
        let end = work.await;
        let _ = tx.send(Done::Room(RoomDone::BlockPerson(StepDone {
            epoch,
            seq,
            user_id,
            end,
        })));
    });
}

/// The run about `user_id` goes on with the direct room: blocks in it, or
/// asks for it first.
fn block(actor: &mut Actor, user_id: &str) {
    let Some(run) = actor.rooms.blocks.runs.get(user_id) else {
        return;
    };
    let (seq, on, username) = (run.seq, run.on, run.username.clone());
    match offered(actor, user_id, &username, on) {
        Err(e) => finish(actor, user_id, Err(e)),
        Ok(PersonBlock::Direct { rid, .. }) => block_in(actor, user_id, rid),
        Ok(PersonBlock::Create) => match client(actor) {
            Err(e) => finish(actor, user_id, Err(e)),
            Ok((rest, _)) => {
                let uid = user_id.to_owned();
                spawn(actor, user_id, seq, async move {
                    End::Named(present_name(&rest, &uid).await)
                });
            }
        },
    }
}

/// The run about `user_id` has the direct room made with `name`.
fn create(actor: &mut Actor, user_id: &str, name: String) {
    let Some(seq) = actor.rooms.blocks.runs.get(user_id).map(|r| r.seq) else {
        return;
    };
    match client(actor) {
        Err(e) => finish(actor, user_id, Err(e)),
        Ok((rest, me)) => {
            let uid = user_id.to_owned();
            spawn(actor, user_id, seq, async move {
                let mut sent = false;
                let opened = make(&rest, &me, &uid, &name, &mut sent).await.map(Box::new);
                End::Made { opened, sent }
            });
        }
    }
}

fn block_in(actor: &mut Actor, user_id: &str, rid: String) {
    let Some(run) = actor.rooms.blocks.runs.get(user_id) else {
        return;
    };
    let (seq, on, username) = (run.seq, run.on, run.username.clone());
    let reply = step(actor, user_id, seq, End::Blocked);
    let job = Job::Block {
        user_id: user_id.to_owned(),
        username,
        on,
        reply,
    };
    room_actions::start_in(actor, rid, job);
}

/// The client to make the room with, and the user's id.
fn client(actor: &Actor) -> Result<(RestClient, String), FfiError> {
    // No session while suspended: a write waits for none, it is not sent.
    if lifecycle::is_suspended(actor) {
        return Err(FfiError::NotConnected);
    }
    actor.check_cleartext()?;
    let me = actor.ws.user_id().ok_or(FfiError::NotSignedIn)?;
    let rest = actor.rest.clone().ok_or(FfiError::NotConnected)?;
    Ok((rest, me.to_owned()))
}

/// The user name the server gives the id `uid` now.
async fn present_name(rest: &RestClient, uid: &str) -> Result<String, FfiError> {
    let user = rest
        .users_info(UserLookup::Id(uid))
        .await
        .map_err(|e| match card_error(&e) {
            refused @ FfiError::Refused { .. } => refused,
            _ => FfiError::of_write(&e),
        })?;
    user.username
        .filter(|n| user.id == uid && valid_id(n))
        .ok_or(FfiError::Refused {
            refusal: Refusal::UnknownUser,
        })
}

/// The direct room of the user `me` and the person `uid`, made by the server
/// when there is none. `im.create` takes a user name and makes a room also
/// for a name nobody has, so `name` is [`present_name`]'s, and the room's
/// record must list exactly the two. `sent`: the server has made a room of
/// the two, or may have.
async fn make(
    rest: &RestClient,
    me: &str,
    uid: &str,
    name: &str,
    sent: &mut bool,
) -> Result<Opened, FfiError> {
    let failed = FfiError::of_write;
    let made = rest.im_create(name).await.map_err(|e| {
        *sent = e.may_have_arrived();
        failed(&e)
    })?;
    *sent = true;
    if !valid_id(&made.id) {
        return Err(not_allowed());
    }
    let room = rest.rooms_info(&made.id).await.map_err(|e| failed(&e))?;
    let theirs = room.id == made.id
        && room.t == RoomType::Direct
        && room
            .uids
            .as_deref()
            .is_some_and(|uids| is_direct_of(uids, me, uid));
    if !theirs {
        *sent = false;
        return Err(not_allowed());
    }
    let sub = member_sub(rest, &room.id).await.map_err(|e| failed(&e))?;
    if sub.as_ref().is_none_or(|s| s.rid != room.id) {
        return Err(FfiError::Server {
            reason: "the server did not list the direct room among the user's rooms".into(),
        });
    }
    Ok(Opened { room, sub })
}

pub(super) fn done(actor: &mut Actor, done: StepDone) {
    let StepDone {
        epoch,
        seq,
        user_id,
        end,
    } = done;
    if epoch != actor.epoch {
        if let Some(run) = actor.rooms.blocks.left.remove(&seq) {
            left_ended(actor, run, end);
        }
        return;
    }
    let Some(run) = actor.rooms.blocks.runs.get_mut(&user_id) else {
        return;
    };
    if run.seq != seq {
        return;
    }
    match end {
        End::Ignored(r) => {
            run.ignore = match ignored(r) {
                Ok(ignore) => ignore,
                Err(e) => return finish(actor, &user_id, Err(e)),
            };
            block(actor, &user_id);
        }
        End::Named(Ok(name)) => create(actor, &user_id, name),
        End::Named(Err(e)) => finish(actor, &user_id, Err(e)),
        End::Made { opened, sent } => {
            if sent {
                actor.rooms.blocks.made.insert(user_id.clone());
            }
            match opened {
                Ok(opened) => {
                    let rid = rustket_core::open::apply(&mut actor.ws, *opened);
                    block_in(actor, &user_id, rid);
                }
                Err(e) => finish(actor, &user_id, Err(e)),
            }
        }
        End::Blocked(r) => {
            let on = run.on;
            // An answer that was lost, while the state shows the change.
            let r = match r {
                Err(e) if !matches!(e, FfiError::Refused { .. }) => {
                    match person_block(&actor.ws, &user_id, &run.username) {
                        Some(PersonBlock::Direct { blocked, .. }) if blocked == on => Ok(()),
                        _ => Err(e),
                    }
                }
                r => r,
            };
            if r.is_err() {
                return finish(actor, &user_id, r);
            }
            let made = actor.rooms.blocks.made.remove(&user_id);
            match to_hide(actor, &user_id).filter(|_| on && made) {
                Some(rid) => {
                    let reply = step(actor, &user_id, seq, End::Hidden);
                    let action = RoomAction::Hide;
                    room_actions::start_in(actor, rid, Job::Room { action, reply });
                }
                None => finish(actor, &user_id, Ok(())),
            }
        }
        End::Hidden(r) => {
            if let Err(e) = r {
                let kind = ErrorInfo::from(&e).kind;
                tracing::debug!(server = %actor.sid, ?kind, "the room made for a block was not hidden");
            }
            finish(actor, &user_id, Ok(()));
        }
    }
}

/// What the end `r` of the first step says of the ignoring; an error ends
/// the call.
fn ignored(r: Result<(), FfiError>) -> Result<BlockIgnore, FfiError> {
    match r {
        Ok(()) => Ok(BlockIgnore::Ignored),
        // Nothing to collapse there, or not by this user.
        Err(FfiError::Refused { .. } | FfiError::UnknownRoom) => Ok(BlockIgnore::Refused),
        Err(e) => Err(e),
    }
}

/// The step `run` waited for as its workspace was replaced ended: nothing
/// comes after it.
fn left_ended(actor: &mut Actor, mut run: Run, end: End) {
    let r = match end {
        End::Ignored(r) => ignored(r).and_then(|ignore| {
            run.ignore = ignore;
            Err(FfiError::NotSignedIn)
        }),
        End::Named(r) => r.and(Err(FfiError::NotSignedIn)),
        End::Made { opened, .. } => opened.and(Err(FfiError::NotSignedIn)),
        End::Blocked(r) => r,
        End::Hidden(_) => Ok(()),
    };
    conclude(actor, run, r);
}

/// The direct room with `user_id` while it is empty, in the user's list and
/// not open on screen.
fn to_hide(actor: &Actor, user_id: &str) -> Option<String> {
    let rid = direct_with(&actor.ws, user_id)?;
    let entry = actor.ws.room(&rid)?;
    let room = entry.room.as_ref()?;
    let empty = room.msgs.unwrap_or(0) == 0 && room.lm.is_none() && room.last_message.is_none();
    let listed = entry.sub.as_ref().is_some_and(|s| s.open);
    (empty && listed && !actor.rooms.rooms.contains_key(&rid)).then_some(rid)
}

/// Ends the run about `user_id`: its callers get what it did, then the calls
/// behind it run.
fn finish(actor: &mut Actor, user_id: &str, r: Result<(), FfiError>) {
    let Some(run) = actor.rooms.blocks.runs.remove(user_id) else {
        return;
    };
    let queued = conclude(actor, run, r);
    if !queued.is_empty() {
        begin(actor, queued);
    }
}

/// Answers the callers of `run`, whose last step ended with `r`; the calls
/// behind it come back.
fn conclude(actor: &mut Actor, run: Run, r: Result<(), FfiError>) -> VecDeque<Ask> {
    let failed = r.err().map(|e| {
        let info = ErrorInfo::from(&e);
        // Only the kind: never who.
        tracing::debug!(server = %actor.sid, kind = ?info.kind, "blocking a person failed");
        (e, info)
    });
    let outcome = match failed {
        Some((e, _)) if run.ignore != BlockIgnore::Ignored => Err(e),
        failed => Ok(BlockOutcome {
            ignore: run.ignore,
            failed: failed.map(|(_, info)| info),
        }),
    };
    for w in run.waiters {
        answer(actor, w, outcome.clone());
    }
    run.queued
}

/// The workspace is about to be replaced: a call that waits behind another
/// answers `NotSignedIn`, the others once the step that runs has ended
/// ([`left_ended`]; a hiding ends at once).
pub(super) fn workspace_replaced(actor: &mut Actor) {
    actor.rooms.blocks.made.clear();
    let runs = std::mem::take(&mut actor.rooms.blocks.runs);
    for (_, mut run) in runs {
        for ask in std::mem::take(&mut run.queued) {
            answer(actor, ask.reply, Err(FfiError::NotSignedIn));
        }
        actor.rooms.blocks.left.insert(run.seq, run);
    }
}

#[uniffi::export]
impl Account {
    /// Blocks (`block`) or unblocks the person of a card opened anywhere, as
    /// `UserCard.blocking` offers it; `user_id` and `username` are the
    /// card's. The server blocks only inside a one-to-one direct room: the
    /// user's with this person, found by the ids of its two members, never by
    /// a name. Where the user has none a block makes it first (`im.create`);
    /// it stays, and once the person is blocked it is hidden from the room
    /// list while it is empty (a failure of that is not said). A room that
    /// was there before keeps its place, and an unblock brings none back.
    ///
    /// With `rid`, the room the card was opened from, a block first ignores
    /// the person there where `UserCard.blocking.ignores` says so
    /// (`BlockOutcome.ignore`). An unblock takes back the block alone:
    /// "Stop ignoring" is `Room.member_action` with `Unignore`.
    ///
    /// Answers once the account's state shows it, as `Room.member_action`
    /// does for these two: the card asked again offers the opposite action.
    /// What the state shows already is not sent again, so a call made again
    /// after a failure does what is left. `BlockOutcome.failed` is set when
    /// the ignoring was carried out and the blocking then failed; a failure
    /// before anything was carried out is the call's error.
    ///
    /// A write that runs to its end in the account when the caller stops
    /// waiting (Kotlin) or the room closes. A second same call joins the one
    /// running; another one about the same person waits for it. Refused with
    /// nothing sent: `InvalidArgument` for an empty id or name or one longer
    /// than 255 bytes; `NotSignedIn`; `Refused { NotAllowed }` where the card
    /// would not offer it (the user themselves; no direct room and no
    /// permission to create one); `NotConnected` before the first load, while
    /// the app is suspended or without a client; `CleartextNotAllowed`. From
    /// the server: `Refused { UnknownUser }` for an id it does not know,
    /// `Refused { NotAllowed }` when it refuses the direct room or the block
    /// (or answers a room that is not of the two), the others as for the
    /// other actions.
    ///
    /// Whether what failed may have been done all the same is said by
    /// `FfiError.may_have_happened` of the call's error (of the ignoring and
    /// the blocking), and by `ErrorInfo.may_have_happened` of
    /// `BlockOutcome.failed` (of the blocking alone: the ignoring was done).
    /// `false` says that the person was not blocked, not that nothing was
    /// changed: a direct room made for the block may stay in the list, empty,
    /// also after `NotConnected`. Ask the card again when it is `true`.
    /// After a sign-out no further step starts, nor the making of the room
    /// when it had not begun, and the call answers once the step that runs
    /// has ended: `NotSignedIn` when the blocking never began.
    pub async fn block_person(
        &self,
        user_id: String,
        username: String,
        rid: Option<String>,
        block: bool,
    ) -> Result<BlockOutcome, FfiError> {
        if ![&user_id, &username]
            .into_iter()
            .chain(&rid)
            .all(|s| valid_id(s))
        {
            return Err(FfiError::invalid_argument(
                "a user id, a user name or a room id is empty or longer than 255 bytes",
            ));
        }
        self.ask(|reply| {
            Cmd::Room(RoomCmd::BlockPerson(Ask {
                user_id,
                username,
                rid,
                on: block,
                reply,
            }))
        })
        .await
    }
}
