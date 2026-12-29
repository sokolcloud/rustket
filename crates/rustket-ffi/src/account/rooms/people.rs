//! A room's people: `Room.member_action` (a member's role, mute, removal,
//! ignore), `Room.invite` (adding people) and `Room.invite_link`, the
//! desktop's user panel and invite panel (`rustket_core::room_admin`)
//! without their widgets.
//!
//! They are writes on a server other people share, so they run in the
//! room's queue (`room_actions`): one call of a room at a time, each checked
//! again at its turn by the core's rule that offers it
//! (`dto::people::member_action_offered`, `add_users_offered`,
//! `invite_link_offered`), each request in a task of its own that runs to
//! its end whatever the caller does, and each call answered once, after the
//! server's answer, through the room replies (after the publish of that
//! batch). Nothing is asked again after an outcome that is not known.
//!
//! `invite` sends one request a name, in order: a refusal that concerns the
//! name (no such user, banned) is that name's and the next is tried; a
//! refusal that holds for every name (not allowed, the room archived or
//! gone), a rate limit, a lost connection, a timeout or a server failure
//! ends the call with what was done before it (`InviteOutcome.stopped`).
//!
//! User names, the invite link and the server's texts reach no log line, no
//! error text and no `Debug` output: nothing here derives `Debug`, a failure
//! is logged by its kind and mapped by its code.

use std::collections::VecDeque;

use rocketchat::models::RoomType;
use rocketchat::{RestClient, ServerUrl};
use rustket_core::room_admin::{self as admin, Invite, UserAction};

use super::super::actor::{Actor, Done, Reply};
use super::super::lifecycle;
use super::room_actions::ActionDone;
use super::settings::Before;
use super::{RoomDone, answer, handle_of};
use crate::FfiError;
use crate::dto::people::{
    InviteFailure, InviteLink, InviteOutcome, InviteStop, member_action_offered,
};
use crate::dto::rich::MAX_URL_LEN;
use crate::error::{ErrorInfo, Refusal, never_sent};
use rustket_core::{Change, Workspace};

/// A call of this area, as it waits in the room's queue.
pub(crate) enum Job {
    Member {
        user_id: String,
        username: String,
        action: UserAction,
        reply: Reply<()>,
    },
    Invite {
        names: Vec<String>,
        reply: Reply<InviteOutcome>,
    },
    Link {
        reply: Reply<InviteLink>,
    },
}

/// A call of this area whose request runs.
pub(super) enum Running {
    Member {
        action: UserAction,
        reply: Reply<()>,
    },
    Invite(Inviting),
    Link {
        reply: Reply<InviteLink>,
    },
}

/// An `invite` under way.
pub(super) struct Inviting {
    reply: Reply<InviteOutcome>,
    /// The name whose request runs.
    asking: String,
    /// The names after it.
    rest: VecDeque<String>,
    added: Vec<String>,
    failed: Vec<InviteFailure>,
}

/// The end of a request of this area.
pub(crate) enum End {
    Member(rocketchat::Result<()>),
    Invited(rocketchat::Result<()>),
    /// No `Debug`: the invite carries the link.
    Link(rocketchat::Result<Invite>),
}

impl Job {
    pub(crate) fn member(
        user_id: String,
        username: String,
        action: UserAction,
        reply: Reply<()>,
    ) -> Self {
        Self::Member {
            user_id,
            username,
            action,
            reply,
        }
    }
}

/// Answers `job`, which did not run, with `e`.
pub(super) fn refuse(actor: &mut Actor, job: Job, e: FfiError) {
    match job {
        Job::Member { reply, .. } => answer(actor, reply, Err(e)),
        Job::Invite { reply, .. } => answer(actor, reply, Err(e)),
        Job::Link { reply } => answer(actor, reply, Err(e)),
    }
}

/// The checks every call of this area passes at its turn, `allowed` being
/// its rule: signed in, the handle, then [`room_checks`]. The room's type
/// and the client to ask with.
fn checks(
    actor: &Actor,
    handle: u64,
    rid: &str,
    allowed: impl FnOnce(&Actor) -> bool,
) -> Result<(RoomType, RestClient), FfiError> {
    if !actor.is_signed_in() {
        return Err(FfiError::NotSignedIn);
    }
    handle_of(actor, handle)?;
    room_checks(actor, rid, allowed)
}

/// The checks of a call of this area that do not ask its handle (an
/// invite's later names, which go on when the host lets the handle go):
/// signed in, the room (by its id), the rule, not suspended, the cleartext
/// rule, a client.
pub(super) fn room_checks(
    actor: &Actor,
    rid: &str,
    allowed: impl FnOnce(&Actor) -> bool,
) -> Result<(RoomType, RestClient), FfiError> {
    if !actor.is_signed_in() {
        return Err(FfiError::NotSignedIn);
    }
    // Gone in the batch that is still running: its handles end at its end.
    let Some(entry) = actor.ws.room(rid) else {
        return Err(FfiError::UnknownRoom);
    };
    let t = entry.room_type();
    if !allowed(actor) {
        return Err(FfiError::Refused {
            refusal: Refusal::NotAllowed,
        });
    }
    // No session while suspended: a write waits for none, it is not sent.
    if lifecycle::is_suspended(actor) {
        return Err(FfiError::NotConnected);
    }
    actor.check_cleartext()?;
    let rest = actor.rest.clone().ok_or(FfiError::NotConnected)?;
    Ok((t, rest))
}

/// Runs the request `request` of the run `seq` on `rid` in a task of its
/// own, which nothing stops: its end comes back as `ActionDone::People`.
fn spawn(actor: &Actor, seq: u64, rid: &str, request: impl Future<Output = End> + Send + 'static) {
    let (tx, epoch, rid) = (actor.done_tx.clone(), actor.epoch, rid.to_owned());
    tokio::spawn(async move {
        let end = request.await;
        let _ = tx.send(Done::Room(RoomDone::Action(ActionDone::People {
            epoch,
            seq,
            rid,
            end,
        })));
    });
}

/// `job` takes its turn as the run `seq` of `rid`: its request starts, or
/// (a check refused it) it is answered and `None` comes back.
pub(super) fn begin(
    actor: &mut Actor,
    seq: u64,
    handle: u64,
    rid: &str,
    job: Job,
) -> Option<Running> {
    match job {
        Job::Member {
            user_id,
            username,
            action,
            reply,
        } => {
            let checked = checks(actor, handle, rid, |a| {
                member_action_offered(&a.ws, rid, &user_id, &username, &action)
            })
            .and_then(|(_, rest)| {
                admin::member_action_call(&actor.ws, rid, &action, &user_id, &username)
                    .map(|call| (rest, call))
                    .ok_or(FfiError::UnknownRoom)
            });
            match checked {
                Ok((rest, call)) => {
                    spawn(actor, seq, rid, async move {
                        End::Member(admin::run_call(rest, call).await)
                    });
                    Some(Running::Member { action, reply })
                }
                Err(e) => {
                    answer(actor, reply, Err(e));
                    None
                }
            }
        }
        Job::Invite { names, reply } => {
            let mut rest: VecDeque<String> = names.into();
            let Some(first) = rest.pop_front() else {
                answer(
                    actor,
                    reply,
                    Err(FfiError::invalid_argument(
                        "invite takes one to 50 user names",
                    )),
                );
                return None;
            };
            match checks(actor, handle, rid, |a| invite_rule(a, rid)) {
                Ok((t, client)) => {
                    invite_one(actor, seq, rid, client, t, first.clone());
                    Some(Running::Invite(Inviting {
                        reply,
                        asking: first,
                        rest,
                        added: Vec::new(),
                        failed: Vec::new(),
                    }))
                }
                Err(e) => {
                    answer(actor, reply, Err(e));
                    None
                }
            }
        }
        Job::Link { reply } => {
            match checks(actor, handle, rid, |a| {
                admin::invite_link_offered(&a.ws, rid)
            }) {
                Ok((_, rest)) => {
                    let id = rid.to_owned();
                    spawn(actor, seq, rid, async move {
                        End::Link(
                            admin::find_or_create_invite(
                                rest,
                                id,
                                admin::INVITE_DAYS,
                                admin::INVITE_MAX_USES,
                            )
                            .await,
                        )
                    });
                    Some(Running::Link { reply })
                }
                Err(e) => {
                    answer(actor, reply, Err(e));
                    None
                }
            }
        }
    }
}

fn invite_rule(actor: &Actor, rid: &str) -> bool {
    admin::add_users_offered(&actor.ws, rid)
}

/// Adds `name` as the desktop's invite panel does, one name a request.
fn invite_one(actor: &Actor, seq: u64, rid: &str, rest: RestClient, t: RoomType, name: String) {
    let id = rid.to_owned();
    spawn(actor, seq, rid, async move {
        End::Invited(admin::invite_users(rest, t, id, vec![name]).await)
    });
}

/// The request of the run `seq` on `rid` (`running`) ended: the call is
/// answered and `None` comes back, or (an invite with names left) the next
/// name's request starts and the run comes back.
pub(super) fn ended(
    actor: &mut Actor,
    seq: u64,
    rid: &str,
    running: Running,
    end: End,
) -> Option<Running> {
    match (running, end) {
        (Running::Member { action, reply }, End::Member(result)) => {
            let result =
                result.map_err(|e| logged(actor, member_failure(&action, &e), "a member action"));
            answer(actor, reply, result);
            None
        }
        (Running::Link { reply }, End::Link(result)) => {
            let result = result
                .map_err(|e| link_failure(&e))
                .and_then(|invite| link(&actor.url, invite))
                .map_err(|e| logged(actor, e, "an invite link"));
            answer(actor, reply, result);
            None
        }
        (Running::Invite(mut inv), End::Invited(result)) => {
            let name = std::mem::take(&mut inv.asking);
            let stop = match result.map_or_else(|e| turn(&e), |()| Turn::Added) {
                Turn::Added => {
                    inv.added.push(name);
                    None
                }
                Turn::Refused(refusal) => {
                    inv.failed.push(InviteFailure {
                        username: name,
                        refusal,
                    });
                    None
                }
                Turn::RefusedAll(refusal) => {
                    inv.failed.push(InviteFailure {
                        username: name,
                        refusal,
                    });
                    Some((FfiError::Refused { refusal }, None))
                }
                Turn::NotDone(e) => {
                    inv.rest.push_front(name);
                    Some((e, None))
                }
                Turn::Unsure(e) => Some((e, Some(name))),
            };
            if let Some((error, unsure)) = stop {
                logged(actor, error.clone(), "an invite");
                return stopped(actor, inv, error, unsure);
            }
            let Some(next) = inv.rest.pop_front() else {
                let outcome = InviteOutcome {
                    added: inv.added,
                    failed: inv.failed,
                    stopped: None,
                };
                answer(actor, inv.reply, Ok(outcome));
                return None;
            };
            // The next name, checked again as at the call's turn but for the
            // handle: a host that lets it go does not stop the invite.
            match room_checks(actor, rid, |a| invite_rule(a, rid)) {
                Ok((t, client)) => {
                    invite_one(actor, seq, rid, client, t, next.clone());
                    inv.asking = next;
                    Some(Running::Invite(inv))
                }
                Err(e) => {
                    inv.rest.push_front(next);
                    logged(actor, e.clone(), "an invite");
                    stopped(actor, inv, e, None)
                }
            }
        }
        // A run gets only its own kind of end.
        (running, _) => Some(running),
    }
}

/// Answers `inv` with what it did, ended by `error`.
fn stopped(
    actor: &mut Actor,
    inv: Inviting,
    error: FfiError,
    unsure: Option<String>,
) -> Option<Running> {
    let outcome = InviteOutcome {
        added: inv.added,
        failed: inv.failed,
        stopped: Some(InviteStop {
            error: ErrorInfo::from(&error),
            unsure,
            not_tried: inv.rest.into(),
        }),
    };
    answer(actor, inv.reply, Ok(outcome));
    None
}

/// The account signed out while `running` ran: its caller answers
/// `NotSignedIn`, an invite with what it did (its request running is
/// `unsure`). A member action waits for its answer instead
/// (`room_actions::workspace_replaced`).
pub(super) fn signed_out(actor: &mut Actor, running: Running) {
    match running {
        Running::Member { reply, .. } => answer(actor, reply, Err(FfiError::NotSignedIn)),
        Running::Link { reply } => answer(actor, reply, Err(FfiError::NotSignedIn)),
        Running::Invite(mut inv) => {
            let unsure = Some(std::mem::take(&mut inv.asking));
            stopped(actor, inv, FfiError::NotSignedIn, unsure);
        }
    }
}

/// Logs a failure by its kind only, and passes it on.
fn logged(actor: &Actor, e: FfiError, what: &str) -> FfiError {
    let kind = ErrorInfo::from(&e).kind;
    tracing::debug!(server = %actor.sid, kind = ?kind, "{what} failed");
    e
}

/// The codes of a refusal of the server (HTTP 4xx): `errorType`, then
/// `error` (an `API.v1.failure('code', 'sentence')` puts the code in
/// `error` and its sentence in `errorType`).
pub(super) fn codes(e: &rocketchat::Error) -> impl Iterator<Item = &str> {
    let (t, c) = match e {
        rocketchat::Error::Api {
            status,
            error,
            error_type,
            ..
        } if *status < 500 => (error_type.as_deref(), error.as_deref()),
        _ => (None, None),
    };
    t.into_iter().chain(c).map(str::trim)
}

/// The server's codes for a user it does not know (`getUserFromParams`,
/// `addUsersToRoom`, `channels.invite`'s empty list, `rooms.muteUser`'s
/// `API.v1.failure('Invalid user')`, `teams.removeMember`).
fn no_such_user(code: &str) -> bool {
    matches!(
        code,
        "error-invalid-user"
            | "error-user-not-found"
            | "invalid-user-invite-list"
            | "invalid-user"
            | "Invalid user"
    )
}

/// The error of a failed member action `action`, by the server's code
/// (never its text), else by [`FfiError::of_write`].
pub(super) fn member_failure(action: &UserAction, e: &rocketchat::Error) -> FfiError {
    let refused = |refusal| FfiError::Refused { refusal };
    for code in codes(e) {
        return match code {
            // Taking a role from someone without a subscription
            // (`removeRoomOwner`, `removeRoomModerator`): the room was
            // there at the call's turn.
            "error-invalid-room" if matches!(action, UserAction::SetRole(_, false)) => {
                refused(Refusal::NotInRoom)
            }
            "error-user-not-in-room" => refused(Refusal::NotInRoom),
            "error-user-already-owner"
            | "error-user-already-moderator"
            | "error-user-already-leader"
            | "error-user-not-owner"
            | "error-user-not-moderator"
            | "error-user-not-leader" => refused(Refusal::NoChange),
            "error-remove-last-owner" | "error-you-are-last-owner" => refused(Refusal::LastOwner),
            "error-room-not-found" | "error-invalid-room" | "team-does-not-exist" => {
                FfiError::UnknownRoom
            }
            c if no_such_user(c) => refused(Refusal::UnknownUser),
            // An archived room; a room type without the action; ignoring in
            // a room the user is not in.
            "error-room-archived" | "error-invalid-room-type" | "error-invalid-subscription" => {
                refused(Refusal::NotAllowed)
            }
            _ => continue,
        };
    }
    FfiError::of_write(e)
}

/// Whether `action` is run as a room run of `room_actions` (answered once
/// the account's state shows it, as a favourite): mute and ignore, whose
/// marks on the card come from the account's copy of the room's `muted`
/// list and of the user's subscription's `ignored` list. The roles and the
/// removal answer after the server's answer (the card reads the roles from
/// the server each time).
pub(super) fn shown_by_state(action: &UserAction) -> bool {
    matches!(action, UserAction::Mute(_) | UserAction::Ignore(_))
}

fn listed(list: Option<&Vec<String>>, who: &str) -> bool {
    list.is_some_and(|l| l.iter().any(|u| u == who))
}

/// `who` added to `list` (once) or taken out of it.
fn set_listed(list: &mut Option<Vec<String>>, who: &str, on: bool) {
    if on {
        let l = list.get_or_insert_with(Vec::new);
        if !l.iter().any(|u| u == who) {
            l.push(who.to_owned());
        }
    } else if let Some(l) = list {
        l.retain(|u| u != who);
    }
}

/// What the server changes for mute (`on`) or unmute of `username` in a room
/// that is read-only (`ro`) or not (`muteUserInRoom`, `unmuteUserInRoom`):
/// whether it is in `muted` and in `unmuted` afterwards (`None`: left as
/// it is).
fn mute_lists(on: bool, ro: bool) -> (Option<bool>, Option<bool>) {
    match (on, ro) {
        (true, true) => (None, Some(false)),
        (true, false) => (Some(true), Some(false)),
        (false, true) => (Some(false), Some(true)),
        (false, false) => (Some(false), None),
    }
}

/// What the state says of the mute or ignore `action` on the member
/// `user_id` (`username`) of `rid`: `Some(Ok)` once the account's copy of the
/// room (its `muted` and `unmuted` lists, as the server changes them) or of
/// the user's subscription (`ignored`) shows it, `Some(Err)` when the room
/// or the subscription is gone, `None` while not.
pub(super) fn member_shows(
    ws: &Workspace,
    rid: &str,
    action: &UserAction,
    user_id: &str,
    username: &str,
) -> Option<Result<(), FfiError>> {
    let Some(entry) = ws.room(rid) else {
        return Some(Err(FfiError::UnknownRoom));
    };
    let shown = match action {
        UserAction::Mute(on) => {
            let room = entry.room.as_ref()?;
            let (muted, unmuted) = mute_lists(*on, room.ro == Some(true));
            muted.is_none_or(|m| listed(room.muted.as_ref(), username) == m)
                && unmuted.is_none_or(|u| listed(room.unmuted.as_ref(), username) == u)
        }
        UserAction::Ignore(on) => {
            let Some(sub) = entry.sub.as_ref() else {
                return Some(Err(FfiError::UnknownRoom));
            };
            listed(sub.ignored.as_ref(), user_id) == *on
        }
        _ => true,
    };
    shown.then_some(Ok(()))
}

/// The server carried out the mute or ignore `action` and its change did
/// not come: applies it as the server does to the account's copy of the
/// room's record (mute) or of the user's subscription (ignore), only when
/// that copy is still the one the request started from (`before`); a newer
/// copy stands.
pub(super) fn member_settle(
    ws: &mut Workspace,
    rid: &str,
    action: &UserAction,
    user_id: &str,
    username: &str,
    before: Before,
) {
    let Some(entry) = ws.room(rid) else {
        return;
    };
    match action {
        UserAction::Mute(on) => {
            let Some(mut r) = entry.room.clone().filter(|r| r.updated_at == before.room) else {
                return;
            };
            let (muted, unmuted) = mute_lists(*on, r.ro == Some(true));
            if let Some(m) = muted {
                set_listed(&mut r.muted, username, m);
            }
            if let Some(u) = unmuted {
                set_listed(&mut r.unmuted, username, u);
            }
            ws.apply_room(Change::Updated, r);
        }
        UserAction::Ignore(on) => {
            let Some(mut sub) = entry.sub.clone().filter(|s| s.updated_at == before.sub) else {
                return;
            };
            set_listed(&mut sub.ignored, user_id, *on);
            ws.apply_subscription(Change::Updated, sub);
        }
        _ => {}
    }
}

/// What one name's request of an invite came to.
enum Turn {
    Added,
    /// Refused for this name: the next is tried.
    Refused(Refusal),
    /// Refused as every name would be: the call ends, this name failed.
    RefusedAll(Refusal),
    /// Known not carried out (never sent, a rate limit, the session
    /// refused, the room gone): the call ends, this name not tried.
    NotDone(FfiError),
    /// The outcome is not known (a timeout, a failure after the request was
    /// written, a server failure, an answer cut or not understood): the
    /// call ends, this name unsure.
    Unsure(FfiError),
}

fn turn(e: &rocketchat::Error) -> Turn {
    if never_sent(e) {
        return Turn::NotDone(FfiError::NotConnected);
    }
    for code in codes(e) {
        match code {
            c if no_such_user(c) => return Turn::Refused(Refusal::UnknownUser),
            "error-user-is-banned" | "error-app-prevented" => {
                return Turn::Refused(Refusal::NotAllowed);
            }
            "error-room-not-found" | "error-invalid-room" => {
                return Turn::NotDone(FfiError::UnknownRoom);
            }
            "error-room-archived" | "error-cant-invite-for-direct-room" => {
                return Turn::RefusedAll(Refusal::NotAllowed);
            }
            _ => {}
        }
    }
    match FfiError::of_action(e) {
        FfiError::Refused {
            refusal: Refusal::NotAllowed,
        } => Turn::RefusedAll(Refusal::NotAllowed),
        FfiError::Refused { refusal } => Turn::Refused(refusal),
        // Answered before the server acted on the name: a rate limit, a
        // session it refused; or never sent (a certificate refused in the
        // handshake, an address that cannot be asked).
        e @ (FfiError::RateLimited { .. }
        | FfiError::Unauthorized { .. }
        | FfiError::Certificate { .. }
        | FfiError::InvalidUrl { .. }) => Turn::NotDone(e),
        // Anything else may come after the server read the request (a
        // timeout, a server failure, an answer cut or not understood).
        e => Turn::Unsure(e),
    }
}

/// The error of a failed `findOrCreateInvite`, by the server's code.
fn link_failure(e: &rocketchat::Error) -> FfiError {
    if never_sent(e) {
        return FfiError::NotConnected;
    }
    // `create-invite-links` missing; a room type without links; a room the
    // user is not in (or that is gone: the server says the same).
    if codes(e).any(|c| {
        matches!(
            c,
            "not_authorized" | "error-room-type-not-allowed" | "error-invalid-room"
        )
    }) {
        return FfiError::Refused {
            refusal: Refusal::NotAllowed,
        };
    }
    FfiError::of_action(e)
}

/// The record of the server's invite: its address only when it is at most
/// [`MAX_URL_LEN`] bytes, without white space or control characters, and an
/// `https://` address or one of the account's own server (under its path).
/// The address handed on is the one checked, as the parser wrote it out
/// (a `\` read as `/`, …): another parser reads the same host in it.
fn link(server: &ServerUrl, invite: Invite) -> Result<InviteLink, FfiError> {
    let Some(url) = checked_link(server, &invite.url) else {
        return Err(FfiError::Server {
            reason: "the server's invite link is not an address this app passes on".into(),
        });
    };
    Ok(InviteLink {
        expires_ms: invite.expires.map(|d| d.timestamp_millis()),
        uses_left: invite.uses_left(),
        url,
    })
}

/// The address `s` as parsed and written out again, when it passes (see
/// [`link`]).
fn checked_link(server: &ServerUrl, s: &str) -> Option<String> {
    if s.len() > MAX_URL_LEN || s.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    let u = url::Url::parse(s).ok()?;
    if u.host_str().is_none_or(str::is_empty) || !u.username().is_empty() || u.password().is_some()
    {
        return None;
    }
    let prefix = server.path_prefix();
    let passes = u.scheme() == "https"
        || (u.origin() == server.url().origin()
            && u.path()
                .strip_prefix(prefix)
                .is_some_and(|p| p.starts_with('/')));
    // Written out, an address may grow (characters escaped).
    (passes && u.as_str().len() <= MAX_URL_LEN).then(|| u.as_str().to_owned())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use rustket_core::room_admin::Role;

    fn api(status: u16, error: Option<&str>, error_type: Option<&str>) -> rocketchat::Error {
        rocketchat::Error::Api {
            status,
            error: error.map(str::to_owned),
            error_type: error_type.map(str::to_owned),
            message: Some("secret text".into()),
            details: None,
        }
    }

    fn refused(refusal: Refusal) -> FfiError {
        FfiError::Refused { refusal }
    }

    /// The member actions' refusals by the codes of Rocket.Chat 8.9.1
    /// (`apps/meteor/server/meteor-methods/rooms/*.ts`, `api/v1/*.ts`),
    /// never the server's text.
    #[test]
    fn member_failures_by_code() {
        for (e, want) in [
            (
                api(
                    400,
                    Some("User is not in this room [error-user-not-in-room]"),
                    Some("error-user-not-in-room"),
                ),
                refused(Refusal::NotInRoom),
            ),
            (
                api(400, Some("x"), Some("error-user-already-owner")),
                refused(Refusal::NoChange),
            ),
            (
                api(400, Some("x"), Some("error-user-not-moderator")),
                refused(Refusal::NoChange),
            ),
            (
                api(400, Some("x"), Some("error-remove-last-owner")),
                refused(Refusal::LastOwner),
            ),
            (
                api(400, Some("x"), Some("error-you-are-last-owner")),
                refused(Refusal::LastOwner),
            ),
            (
                api(400, Some("x"), Some("error-not-allowed")),
                refused(Refusal::NotAllowed),
            ),
            (api(403, Some("secret"), None), refused(Refusal::NotAllowed)),
            (
                api(400, Some("Invalid user"), None),
                refused(Refusal::UnknownUser),
            ),
            (
                api(400, Some("x"), Some("error-invalid-user")),
                refused(Refusal::UnknownUser),
            ),
            (
                api(400, Some("invalid-user"), None),
                refused(Refusal::UnknownUser),
            ),
            (
                api(400, Some("team-does-not-exist"), None),
                FfiError::UnknownRoom,
            ),
            (
                api(400, Some("x"), Some("error-invalid-room")),
                FfiError::UnknownRoom,
            ),
            (
                api(400, Some("x"), Some("error-room-archived")),
                refused(Refusal::NotAllowed),
            ),
            (
                api(400, Some("x"), Some("error-invalid-subscription")),
                refused(Refusal::NotAllowed),
            ),
            (
                api(400, Some("secret"), Some("error-whatever")),
                refused(Refusal::Other),
            ),
            (
                api(500, Some("secret"), Some("error-user-not-in-room")),
                FfiError::Server {
                    reason: "the server failed (HTTP 500)".into(),
                },
            ),
        ] {
            let got = member_failure(&UserAction::Remove, &e);
            assert_eq!(got, want);
            assert!(!format!("{got} {got:?}").contains("secret"));
        }
        // Taking a role from someone without a subscription: the server's
        // `error-invalid-room` (`removeRoomOwner`, `removeRoomModerator`)
        // means the member is not in the room; elsewhere the room is gone.
        let invalid_room = api(400, Some("x"), Some("error-invalid-room"));
        for role in [Role::Owner, Role::Moderator, Role::Leader] {
            assert_eq!(
                member_failure(&UserAction::SetRole(role, false), &invalid_room),
                refused(Refusal::NotInRoom)
            );
            assert_eq!(
                member_failure(&UserAction::SetRole(role, true), &invalid_room),
                FfiError::UnknownRoom
            );
        }
        for action in [
            UserAction::Mute(true),
            UserAction::Remove,
            UserAction::Ignore(true),
        ] {
            assert_eq!(
                member_failure(&action, &invalid_room),
                FfiError::UnknownRoom
            );
        }
    }

    /// An invite's turns: a name's own refusal lets the next be tried; one
    /// that holds for all, a rate limit, a lost connection and an unknown
    /// outcome end the call, each as what it is.
    #[test]
    fn invite_turns_by_code() {
        let kind = |e: &rocketchat::Error| match turn(e) {
            Turn::Added => "added".to_owned(),
            Turn::Refused(r) => format!("refused {r:?}"),
            Turn::RefusedAll(r) => format!("all {r:?}"),
            Turn::NotDone(e) => format!("not done {:?}", ErrorInfo::from(&e).kind),
            Turn::Unsure(e) => format!("unsure {:?}", ErrorInfo::from(&e).kind),
        };
        let cases = [
            (
                api(
                    400,
                    Some("invalid-user-invite-list"),
                    Some("Cannot invite if no users are provided"),
                ),
                "refused UnknownUser",
            ),
            (
                api(400, Some("x"), Some("error-user-not-found")),
                "refused UnknownUser",
            ),
            (
                api(400, Some("x"), Some("error-user-is-banned")),
                "refused NotAllowed",
            ),
            (
                api(400, Some("x"), Some("error-not-allowed")),
                "all NotAllowed",
            ),
            (api(403, None, None), "all NotAllowed"),
            (
                api(400, Some("x"), Some("error-room-archived")),
                "all NotAllowed",
            ),
            (
                api(400, Some("x"), Some("error-room-not-found")),
                "not done UnknownRoom",
            ),
            (api(400, Some("x"), Some("error-other")), "refused Other"),
            (api(500, None, None), "unsure Server"),
            (
                rocketchat::Error::RateLimited {
                    retry_after: None,
                    message: None,
                },
                "not done RateLimited { retry_after_ms: None }",
            ),
            (
                rocketchat::Error::Unauthorized {
                    code: None,
                    message: None,
                },
                "not done Unauthorized { rejection: InvalidCredentials }",
            ),
            (
                rocketchat::Error::Certificate {
                    host: None,
                    reason: "x".into(),
                },
                "not done Certificate { host: None }",
            ),
            // What may come after the server read the request: unsure.
            (rocketchat::Error::Timeout("x"), "unsure Timeout"),
            (
                rocketchat::Error::Json(serde_json::from_str::<u8>("<html>").unwrap_err()),
                "unsure Internal",
            ),
            (rocketchat::Error::Protocol("x".into()), "unsure Internal"),
            (rocketchat::Error::BodyTooLarge, "unsure Server"),
            (rocketchat::Error::Tls("x".into()), "unsure Tls"),
        ];
        for (e, want) in cases {
            assert_eq!(kind(&e), want);
        }
    }

    #[test]
    fn link_failures_by_code() {
        for code in [
            "not_authorized",
            "error-room-type-not-allowed",
            "error-invalid-room",
        ] {
            assert_eq!(
                link_failure(&api(400, Some("x"), Some(code))),
                refused(Refusal::NotAllowed)
            );
        }
        assert_eq!(
            link_failure(&api(400, Some("not_authorized"), None)),
            refused(Refusal::NotAllowed)
        );
    }

    /// An invite link passes only as an `https://` address or one under the
    /// account's own server, within the bound, without white space.
    #[test]
    fn links_that_pass() {
        let http = ServerUrl::parse("http://localhost:3000").unwrap();
        let sub = ServerUrl::parse("http://chat.example/rc").unwrap();
        for (server, s, ok) in [
            (
                &http,
                "https://go.rocket.chat/invite?host=localhost%3A3000&path=invite%2FabC123",
                true,
            ),
            (&http, "http://localhost:3000/invite/abC123", true),
            (&http, "HTTP://LOCALHOST:3000/invite/abC123", true),
            (&http, "http://localhost:3000", true),
            (&http, "http://localhost:3000.evil.example/invite/x", false),
            (&http, "http://localhost:3001/invite/x", false),
            (&http, "http://evil.example/invite/x", false),
            (&http, "javascript:alert(1)", false),
            (&http, "https://go.rocket.chat/invite x", false),
            (&http, " https://go.rocket.chat/invite", false),
            (&http, "https://user:pw@go.rocket.chat/invite", false),
            (&http, "", false),
            (&sub, "http://chat.example/rc/invite/x", true),
            (&sub, "http://chat.example/rcx/invite/x", false),
            (&sub, "http://chat.example/invite/x", false),
        ] {
            assert_eq!(checked_link(server, s).is_some(), ok, "{s}");
        }
        // A backslash, which this parser reads as `/` and another (RFC 3986:
        // Android's `Uri`) as part of the authority: handed on as parsed,
        // its host the one checked.
        assert_eq!(
            checked_link(&http, "http://localhost:3000\\@evil.example/invite/x").as_deref(),
            Some("http://localhost:3000/@evil.example/invite/x")
        );
        // Written out longer than the bound (escaped): refused.
        let wide = format!("https://go.rocket.chat/{}", "é".repeat(MAX_URL_LEN / 4));
        assert!(wide.len() <= MAX_URL_LEN);
        assert!(checked_link(&http, &wide).is_none());
        let long = format!("https://go.rocket.chat/{}", "a".repeat(MAX_URL_LEN));
        assert!(checked_link(&http, &long).is_none());
        let at = format!("https://go.rocket.chat/{}", "a".repeat(MAX_URL_LEN - 23));
        assert_eq!(at.len(), MAX_URL_LEN);
        assert!(checked_link(&http, &at).is_some());
    }

    /// The link's record: its expiry and uses left from the server's
    /// invite; a refused address is an error that does not quote it.
    #[test]
    fn link_records() {
        let server = ServerUrl::parse("http://localhost:3000").unwrap();
        let invite: Invite = serde_json::from_value(serde_json::json!({
            "_id": "abC123", "url": "https://go.rocket.chat/invite?path=invite%2FabC123",
            "days": 1, "maxUses": 5, "uses": 2, "expires": "2026-12-17T10:00:00.000Z",
        }))
        .unwrap();
        let l = link(&server, invite.clone()).unwrap();
        assert_eq!(l.url, invite.url);
        assert_eq!(l.uses_left, Some(3));
        assert_eq!(l.expires_ms, Some(1_797_501_600_000));
        let bad = Invite {
            url: "http://evil.example/secret-token".into(),
            ..invite
        };
        let e = link(&server, bad).unwrap_err();
        assert!(!format!("{e} {e:?}").contains("secret"));
    }
}
