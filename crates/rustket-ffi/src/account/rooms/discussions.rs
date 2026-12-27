//! A room's discussions and a team's rooms: the reads `Room.discussions`,
//! `Room.team_channels` (asked by `super::details`, as the other lists) and
//! `Room.discussion_draft`, and the write `Room.create_discussion`, which
//! runs as `Account.create_room` does (`super::targets`).
//!
//! The server takes every call for a new discussion, two of one name or from
//! one message too (8.9.1 looks for an earlier one by a field it never
//! stores). So after a call whose answer was lost, the same call again looks
//! first whether the discussion is there ([`Attempt`]), and only then makes
//! one. A call whose first message was refused looks at once: the server
//! sends that message after it made the room. Each caller is told what of
//! its own call the discussion found does not have ([`Wanted::outcome`]);
//! nothing is sent for it.
//!
//! The name and the first message are readable on the server. A first
//! message goes out only where the core's `outgoing::takes_readable_text`
//! says so; an encrypted message never fills in a name. Neither reaches a
//! log line or an error text.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use rocketchat::RestClient;
use rocketchat::rest::Page;
use rustket_core::e2e::outgoing::takes_readable_text;
use rustket_core::{Workspace, compose, permissions, room_details};

use super::super::actor::{Actor, Reply};
use super::targets::{
    Caller, Ended, Made, client, failed, member_names, member_sub, refused, start, valid_id,
};
use super::{answer, handle_of, now, real_names};
use crate::FfiError;
use crate::account::{actions, view};
use crate::dto::discussions::{self as dto, DiscussionDraft, NewDiscussion, StartedDiscussion};
use crate::dto::find::too_long;
use crate::error::{Refusal, never_sent};

/// The most creations with a lost answer an account remembers.
pub(super) const MAX_LOST: usize = 8;

/// How long after its end a creation with a lost answer is what a new call
/// for the same means (the rooms' clock).
const LOST_FOR: Duration = Duration::from_secs(10 * 60);

/// A creation, and what tells its discussion from another of the same name.
/// No `Debug`: the texts are the user's.
#[derive(Clone)]
pub(super) struct Attempt {
    parent: String,
    /// Where the server announces it.
    room: String,
    message: Option<String>,
    name: String,
    members: Vec<String>,
    first_message: Option<String>,
    /// The discussions of the room the user was in before it.
    before: HashSet<String>,
    /// Its answer was lost then; `None` while it runs.
    lost: Option<Instant>,
    /// Its discussion is in the room list since: only its own caller, who
    /// asks again, still means it.
    listed: bool,
}

impl Attempt {
    fn new(ws: &Workspace, r: &Request) -> Self {
        let before = ws
            .rooms()
            .values()
            .filter(|e| e.sub.is_some() && e.is_discussion())
            .filter(|e| permissions::discussion_parent(ws, e.rid()) == r.parent)
            .map(|e| e.rid().to_owned())
            .collect();
        Self {
            parent: r.parent.clone(),
            room: r.room.clone(),
            message: r.message.clone(),
            name: r.name.clone(),
            members: r.members.clone(),
            first_message: r.first_message.clone(),
            before,
            lost: None,
            listed: false,
        }
    }

    /// Its answer was lost, at `at` unless it was before.
    pub(super) fn lost_at(self, at: Instant) -> Self {
        Self {
            lost: self.lost.or(Some(at)),
            ..self
        }
    }

    /// Too long ago for a new call to mean it.
    fn is_over(&self, at: Instant) -> bool {
        self.lost
            .is_some_and(|l| at.saturating_duration_since(l) >= LOST_FOR)
    }

    /// Marks it once its discussion is among the user's rooms.
    pub(super) fn follow(&mut self, ws: &Workspace) {
        self.listed = self.listed
            || ws
                .rooms()
                .values()
                .any(|e| e.sub.is_some() && e.is_discussion() && self.made(ws, e.rid()));
    }

    /// Whether a call at `at`, `again` or a new one, means it.
    pub(super) fn is_meant(&self, again: bool, at: Instant) -> bool {
        again || !self.listed && !self.is_over(at)
    }

    /// What the server has of it when its room is there: of the words, those
    /// the room counts (`messages`).
    fn arrived(&self, messages: u64) -> Arrived {
        Arrived {
            members: self.members.clone(),
            first_message: self.first_message.clone().filter(|_| messages > 0),
        }
    }

    /// Whether both ask for the same discussion.
    pub(super) fn is_same(&self, other: &Self) -> bool {
        self.room == other.room && self.message == other.message && self.name == other.name
    }

    /// Whether the user's room `rid` is the discussion this asked for.
    pub(super) fn made(&self, ws: &Workspace, rid: &str) -> bool {
        !self.before.contains(rid)
            && permissions::discussion_parent(ws, rid) == self.parent
            && ws
                .room(rid)
                .and_then(|e| e.room.as_ref())
                .is_some_and(|r| r.display_name() == self.name)
    }
}

/// What of a creation is in the discussion the server has. No `Debug`.
#[derive(Clone, Default)]
pub(super) struct Arrived {
    members: Vec<String>,
    first_message: Option<String>,
}

/// What one caller of `create_discussion` asked for. No `Debug`.
pub(super) struct Wanted {
    members: Vec<String>,
    first_message: Option<String>,
}

impl Wanted {
    /// The answer for the discussion `rid`, which has `arrived`.
    pub(super) fn outcome(self, rid: &str, arrived: &Arrived) -> StartedDiscussion {
        StartedDiscussion {
            rid: rid.to_owned(),
            unsent: self
                .first_message
                .filter(|m| arrived.first_message.as_ref() != Some(m)),
            not_added: self
                .members
                .into_iter()
                .filter(|m| !arrived.members.contains(m))
                .collect(),
        }
    }
}

/// What `Room.create_discussion` sends.
struct Request {
    parent: String,
    /// The room it is started in.
    room: String,
    message: Option<String>,
    name: String,
    members: Vec<String>,
    first_message: Option<String>,
}

/// `RoomCmd::DiscussionDraft`.
pub(super) fn draft(
    actor: &mut Actor,
    handle: u64,
    message: Option<&str>,
    reply: Reply<DiscussionDraft>,
) {
    let pref = real_names(actor);
    let names = actor.ws.use_real_names(pref);
    let made = source(actor, handle, message, names).map(|(parent, name)| {
        let ws = &actor.ws;
        DiscussionDraft {
            encrypted: ws.room(&parent).is_some_and(|e| e.is_encrypted()),
            first_message: takes_first_message(ws, &parent),
            parent: dto::parent_room(ws, &parent, names),
            name,
        }
    });
    answer(actor, reply, made);
}

/// The parent room of a discussion started on handle `handle` (from
/// `message`), and the name to fill in; the refusal where the user may not
/// start one.
fn source(
    actor: &Actor,
    handle: u64,
    message: Option<&str>,
    names: bool,
) -> Result<(String, String), FfiError> {
    if !actor.is_signed_in() {
        return Err(FfiError::NotSignedIn);
    }
    let (rid, _) = handle_of(actor, handle)?;
    if !view::is_loaded(actor) {
        // The permissions are not known yet.
        return Err(FfiError::NotConnected);
    }
    let ws = &actor.ws;
    let name = match message {
        Some(id) => {
            let m = actions::discussion_source(actor, handle, id)?;
            dto::name_from(m, names)
        }
        None if dto::may_start(ws, &rid) => String::new(),
        None => return Err(refused(Refusal::NotAllowed)),
    };
    let parent = permissions::discussion_parent(ws, &rid);
    if !valid_id(&parent) {
        return Err(FfiError::UnknownRoom);
    }
    Ok((parent, name))
}

/// Whether a discussion of `parent` may start with a message (the desktop's
/// rule): the server gets it readable.
fn takes_first_message(ws: &Workspace, parent: &str) -> bool {
    ws.room(parent).is_some_and(|e| !e.is_encrypted()) && takes_readable_text(ws, parent)
}

/// `RoomCmd::CreateDiscussion`.
pub(super) fn create(
    actor: &mut Actor,
    handle: u64,
    new: NewDiscussion,
    reply: Reply<StartedDiscussion>,
) {
    let again = new.again;
    let (rest, request) = match checked(actor, handle, new) {
        Ok(v) => v,
        Err(e) => return answer(actor, reply, Err(e)),
    };
    let ws = &actor.ws;
    // As the core's `create_room::asks_encrypted`: one that comes otherwise
    // asks before readable text.
    let encrypted = ws.room(&request.parent).is_some_and(|e| e.is_encrypted());
    let attempt = Attempt::new(ws, &request);
    // The same call while one runs: both get the one discussion.
    let wanted = Wanted {
        members: request.members.clone(),
        first_message: request.first_message.clone(),
    };
    let caller = Caller::Discussion(reply, wanted);
    let caller = match actor.rooms.targets.join(&attempt, caller) {
        Some(caller) => caller,
        None => return,
    };
    let me = ws.user_id().unwrap_or_default().to_owned();
    let at = now(actor);
    let lost = actor.rooms.targets.lost(&attempt, again, at);
    let run = run(rest, me, request, attempt.clone(), lost);
    start(actor, caller, encrypted, Some(attempt), run);
}

/// Looks for what the call `lost` left, else makes the discussion.
async fn run(
    rest: RestClient,
    me: String,
    request: Request,
    mut attempt: Attempt,
    lost: Option<Attempt>,
) -> Ended {
    if let Some(lost) = lost.clone() {
        match look_for(&rest, &me, &lost).await {
            Ok(None) => attempt.before.clone_from(&lost.before),
            Ok(Some((made, messages))) => return found(made, messages, lost),
            // Also one that never left: the earlier call may have made it.
            Err(e) => return unsure(FfiError::of_action(&e), lost),
        }
    }
    match make(&rest, &request).await {
        Ok(made) => Ended {
            lost: (!matches!(made.sub, Ok(Some(_)))).then(|| attempt.clone()),
            arrived: attempt.arrived(1),
            result: Ok(made),
        },
        Err(e) if never_sent(&e) => Ended {
            result: Err(failed(&e)),
            arrived: Arrived::default(),
            lost,
        },
        Err(e) => {
            let error = FfiError::of_action(&e);
            // The server refuses a first message after it made the room, by
            // codes it also refuses the room with.
            if request.first_message.is_none() || !matches!(error, FfiError::Refused { .. }) {
                return unsure(error, attempt);
            }
            match look_for(&rest, &me, &attempt).await {
                Ok(None) => unsure(error, attempt),
                // Whatever is written there by now, these words are not.
                Ok(Some((made, _))) => found(made, 0, attempt),
                Err(e) => unsure(FfiError::of_action(&e), attempt),
            }
        }
    }
}

/// The call `by` made the discussion `made`, which has `messages`.
fn found(made: Made, messages: u64, by: Attempt) -> Ended {
    Ended {
        result: Ok(made),
        arrived: by.arrived(messages),
        lost: None,
    }
}

/// The server may have a discussion of the call `lost`.
fn unsure(error: FfiError, lost: Attempt) -> Ended {
    Ended {
        result: Err(error),
        arrived: Arrived::default(),
        lost: Some(lost),
    }
}

fn checked(
    actor: &Actor,
    handle: u64,
    new: NewDiscussion,
) -> Result<(RestClient, Request), FfiError> {
    if !actor.is_signed_in() {
        return Err(FfiError::NotSignedIn);
    }
    if too_long(&new.name) {
        return Err(FfiError::invalid_argument(
            "the name is longer than 256 characters",
        ));
    }
    let name = new.name.trim();
    if name.is_empty() {
        return Err(FfiError::invalid_argument("the name is empty"));
    }
    let members = member_names(&new.members)?;
    let first = new.first_message.as_deref().unwrap_or_default();
    let max = actor.ws.settings().max_message_size();
    let limit = |max: usize| FfiError::MessageTooLong {
        max: u32::try_from(max).unwrap_or(u32::MAX),
    };
    if compose::too_many_bytes(first) {
        return Err(limit(max.min(compose::MAX_TEXT_UNITS)));
    }
    let first = first.trim();
    // The server would refuse it after it made the discussion.
    if compose::too_long(first, max) {
        return Err(limit(max));
    }
    let (room, _) = handle_of(actor, handle)?;
    let (parent, _) = source(actor, handle, new.message_id.as_deref(), false)?;
    if !first.is_empty() && !takes_first_message(&actor.ws, &parent) {
        return Err(FfiError::EncryptionRequired);
    }
    let request = Request {
        parent,
        room,
        name: name.to_owned(),
        members,
        first_message: (!first.is_empty()).then(|| first.to_owned()),
        message: new.message_id,
    };
    Ok((client(actor)?, request))
}

/// `rooms.createDiscussion`, then the user's subscription.
async fn make(rest: &RestClient, r: &Request) -> rocketchat::Result<Made> {
    let users: Vec<&str> = r.members.iter().map(String::as_str).collect();
    let room = rest
        .rooms_create_discussion_from(
            &r.parent,
            r.message.as_deref(),
            &r.name,
            r.first_message.as_deref(),
            &users,
        )
        .await?;
    let sub = if valid_id(&room.id) {
        member_sub(rest, &room.id).await
    } else {
        Ok(None)
    };
    Ok(Made { room, sub })
}

/// The discussion an earlier call made whose answer was lost: the newest of
/// that name in the room that the user started, is in and was not in before,
/// and how many messages the server counts in it.
async fn look_for(
    rest: &RestClient,
    me: &str,
    a: &Attempt,
) -> rocketchat::Result<Option<(Made, u64)>> {
    let page = rest
        .chat_get_discussions(&a.room, Some(&a.name), Page::new(0, room_details::PAGE))
        .await?;
    for m in &page.items {
        let Some(rid) = m.drid.as_deref().filter(|d| valid_id(d)) else {
            continue;
        };
        if m.u.id != me || m.msg.trim() != a.name || a.before.contains(rid) {
            continue;
        }
        if let Some(sub) = member_sub(rest, rid).await? {
            let made = Made {
                room: rest.rooms_info(rid).await?,
                sub: Ok(Some(sub)),
            };
            return Ok(Some((made, m.dcount.unwrap_or(0))));
        }
    }
    Ok(None)
}
