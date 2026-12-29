//! Actions on one message of an open room: the list of what the user may do
//! (`Room.message_actions`), reactions, edits, deletes, links and who
//! reacted. The rules are the desktop's, from the core
//! (`rustket_core::actions`, `rustket_core::permissions`, the core's
//! `e2e::outgoing` for encrypted rooms); the facade is stricter where its
//! sending is (no command posted by way of an edit).
//!
//! Each call checks the message again at the time of the call, with the
//! same check the list makes, so a list shown a while ago never lets a call
//! through that the list would no longer offer. Calls that change the
//! message answer after the timeline that shows the change is published.

use std::collections::VecDeque;

use rocketchat::models::{IdRef, Message, Reaction, RoomType};
use rocketchat::{RestClient, ServerUrl};
use rustket_core::Workspace;
// What an edit replaces, as the server takes it: a file's caption when the
// message has one, otherwise `msg` (the desktop's rule too).
use rustket_core::actions::{self as core, Act, edit_source as source};
use rustket_core::compose;
use rustket_core::e2e::outgoing::{self, Mode};
use rustket_core::own_state::{self, OwnState};
use rustket_core::permissions::{self, ActionBlock};
use rustket_core::timeline::{DeliveryState, Timeline};

use super::actor::{Actor, Done, Reply};
use super::rooms::{self, RoomDone};
use super::{session, view};
use crate::FfiError;
use crate::dto::account::Connection;
use crate::dto::actions::{MessageAction, WhoReacted, who_reacted};
use crate::dto::find::TargetRooms;
use crate::dto::rich::{MAX_TEXT_WEIGHT, without_quote_lines};
use crate::dto::text::MAX_ID_LEN;
use crate::dto::timeline::{ForwardedMessage, shown_filter, ts_ms};
use crate::error::Refusal;

/// The longest link `Room.message_link` gives, in bytes.
const MAX_LINK_LEN: usize = 8 * 1024;

/// `RoomCmd::Act`. No `Debug`: an edit carries the user's text.
pub(crate) enum ActCmd {
    Actions {
        id: String,
        reply: Reply<Vec<MessageAction>>,
    },
    React {
        id: String,
        reaction: String,
        on: bool,
        reply: Reply<()>,
    },
    EditSource {
        id: String,
        reply: Reply<String>,
    },
    Edit {
        id: String,
        text: String,
        base: Option<String>,
        reply: Reply<()>,
    },
    Delete {
        id: String,
        reply: Reply<()>,
    },
    Link {
        id: String,
        reply: Reply<String>,
    },
    WhoReacted {
        id: String,
        reply: Reply<WhoReacted>,
    },
    /// `Room.follow_thread` (a row of the handle) and
    /// `ThreadList.follow_thread` (a thread of the list).
    Follow {
        id: String,
        follow: bool,
        reply: Reply<()>,
    },
    /// `Room.report_message` (`author` false) and `Room.report_author`
    /// (`author` true): the description, checked and trimmed.
    Report {
        id: String,
        author: bool,
        description: String,
        reply: Reply<()>,
    },
    /// `Room.pin_message`, `Room.star_message`.
    Flag {
        id: String,
        flag: Flag,
        on: bool,
        reply: Reply<()>,
    },
    /// `Room.mark_unread` (`rooms::unread`).
    MarkUnread {
        id: String,
        reply: Reply<()>,
    },
    /// `Room.forward_message`.
    Forward {
        id: String,
        reply: Reply<()>,
    },
}

/// A mark a message carries on the server.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Flag {
    /// For everybody in the room.
    Pin,
    /// For the user alone.
    Star,
}

impl Flag {
    /// The entries that set it and take it away.
    fn entries(self) -> (MessageAction, MessageAction) {
        match self {
            Self::Pin => (MessageAction::Pin, MessageAction::Unpin),
            Self::Star => (MessageAction::Star, MessageAction::Unstar),
        }
    }
}

/// `RoomDone::Act`: the server's answer and the caller waiting for it.
pub(crate) enum ActDone {
    Reacted {
        epoch: u64,
        rid: String,
        /// The thread of the handle that reacted.
        tmid: Option<String>,
        id: String,
        key: String,
        on: bool,
        result: rocketchat::Result<()>,
        /// The message as the server has it after the reaction
        /// (`chat.getMessage`), when the reaction succeeded.
        after: Option<Box<rocketchat::Result<Message>>>,
        reply: Reply<()>,
    },
    Edited {
        epoch: u64,
        id: String,
        /// The text sent (of an encrypted message the readable one).
        text: String,
        result: Box<rocketchat::Result<Message>>,
        reply: Reply<()>,
    },
    Deleted {
        epoch: u64,
        rid: String,
        /// The thread of the handle that deleted.
        tmid: Option<String>,
        id: String,
        result: rocketchat::Result<()>,
        /// The message as the server has it after the delete
        /// (`chat.getMessage`), when the delete succeeded.
        after: Option<Box<rocketchat::Result<Message>>>,
        reply: Reply<()>,
    },
    Followed {
        epoch: u64,
        rid: String,
        tmid: String,
        follow: bool,
        result: rocketchat::Result<()>,
        reply: Reply<()>,
    },
    Flagged {
        epoch: u64,
        rid: String,
        /// The thread of the handle that asked.
        tmid: Option<String>,
        id: String,
        flag: Flag,
        on: bool,
        result: rocketchat::Result<()>,
        /// The message as the server has it after the change
        /// (`chat.getMessage`), when it took it.
        after: Option<Box<rocketchat::Result<Message>>>,
        reply: Reply<()>,
    },
}

pub(super) fn handle(actor: &mut Actor, handle: u64, cmd: ActCmd) {
    match cmd {
        ActCmd::Actions { id, reply } => {
            let r = in_room(actor, handle).and_then(|at| actions(actor, &at, &id));
            rooms::answer(actor, reply, r);
        }
        ActCmd::React {
            id,
            reaction,
            on,
            reply,
        } => match in_room(actor, handle).and_then(|at| react(actor, &at, &id, &reaction, on)) {
            Ok(Some(start)) => start(actor, reply),
            Ok(None) => rooms::answer(actor, reply, Ok(())),
            Err(e) => rooms::answer(actor, reply, Err(e)),
        },
        ActCmd::EditSource { id, reply } => {
            let r = in_room(actor, handle).and_then(|at| {
                let m = editable(actor, &at, &id)?;
                Ok((source(m).to_owned(), is_e2e(m)))
            });
            let r = r.map(|(text, encrypted)| {
                actor.rooms.edits.begun(id, encrypted);
                text
            });
            rooms::answer(actor, reply, r);
        }
        ActCmd::Edit {
            id,
            text,
            base,
            reply,
        } => {
            let r =
                in_room(actor, handle).and_then(|at| edit(actor, &at, &id, &text, base.as_deref()));
            match r {
                Ok(Some(start)) => start(actor, reply),
                Ok(None) => rooms::answer(actor, reply, Ok(())),
                Err(e) => rooms::answer(actor, reply, Err(e)),
            }
        }
        ActCmd::Delete { id, reply } => {
            match in_room(actor, handle).and_then(|at| delete(actor, &at, &id)) {
                Ok(start) => start(actor, reply),
                Err(e) => rooms::answer(actor, reply, Err(e)),
            }
        }
        ActCmd::Link { id, reply } => {
            let r = in_room(actor, handle).and_then(|at| message_link(actor, &at, &id));
            rooms::answer(actor, reply, r);
        }
        ActCmd::WhoReacted { id, reply } => {
            let real = rooms::real_names(actor);
            let r = in_room(actor, handle).and_then(|at| {
                let real = actor.ws.use_real_names(real);
                let m = sent(actor, &at, &id)?;
                Ok(who_reacted(m, &actor.ws, &actor.url, real))
            });
            rooms::answer(actor, reply, r);
        }
        ActCmd::Follow { id, follow, reply } => match follow_thread(actor, handle, &id, follow) {
            Ok(start) => start(actor, reply),
            Err(e) => rooms::answer(actor, reply, Err(e)),
        },
        ActCmd::Report {
            id,
            author,
            description,
            reply,
        } => match in_room(actor, handle).and_then(|at| report_target(actor, &at, &id, author)) {
            Ok(target) => rooms::reports::start(actor, target, description, reply),
            Err(e) => rooms::answer(actor, reply, Err(e)),
        },
        ActCmd::Flag {
            id,
            flag,
            on,
            reply,
        } => match in_room(actor, handle).and_then(|at| set_flag(actor, &at, &id, flag, on)) {
            Ok(Some(start)) => start(actor, reply),
            Ok(None) => rooms::answer(actor, reply, Ok(())),
            Err(e) => rooms::answer(actor, reply, Err(e)),
        },
        ActCmd::MarkUnread { id, reply } => {
            let r = in_room(actor, handle).and_then(|at| {
                let ts = ts_ms(sent(actor, &at, &id)?);
                offered(actor, &at, &id, MessageAction::MarkUnread)?;
                Ok((at.rid, ts))
            });
            match r {
                Ok((rid, ts)) => rooms::unread::start(actor, rid, id, ts, reply),
                Err(e) => rooms::answer(actor, reply, Err(e)),
            }
        }
        ActCmd::Forward { id, reply } => {
            let r = in_room(actor, handle).and_then(|at| choose_forward(actor, at, id));
            rooms::answer(actor, reply, r);
        }
    }
}

/// What a report of message `id` (`author`: of its author) is about, when
/// the list offers it now (`Report`, `ReportUser`): `NotAllowed` when it
/// does not, and the kinds of `message_actions`.
fn report_target(
    actor: &Actor,
    at: &At,
    id: &str,
    author: bool,
) -> Result<rooms::reports::Target, FfiError> {
    let m = sent(actor, at, id)?;
    let wanted = if author {
        MessageAction::ReportUser
    } else {
        MessageAction::Report
    };
    offered(actor, at, id, wanted)?;
    Ok(if author {
        rooms::reports::Target::User(m.u.id.clone())
    } else {
        rooms::reports::Target::Message(m.id.clone())
    })
}

/// `NotAllowed` when the list does not offer `wanted` for message `id` now.
fn offered(actor: &Actor, at: &At, id: &str, wanted: MessageAction) -> Result<(), FfiError> {
    if actions(actor, at, id)?.contains(&wanted) {
        Ok(())
    } else {
        Err(refused(Refusal::NotAllowed))
    }
}

pub(super) fn done(actor: &mut Actor, done: ActDone) {
    match done {
        ActDone::Reacted {
            epoch,
            rid,
            tmid,
            id,
            key,
            on,
            result,
            after,
            reply,
        } => {
            if result.is_ok() && epoch == actor.epoch {
                match after.map(|a| *a) {
                    // The server's record: exact also when a stream record
                    // or another device's change came in between.
                    Some(Ok(m)) if m.rid == rid && m.id == id => actor.ws.apply_message(m),
                    _ => patch_reaction(&mut actor.ws, &rid, tmid.as_deref(), &id, &key, on),
                }
            }
            rooms::answer(actor, reply, result.map_err(|e| FfiError::of_write(&e)));
        }
        ActDone::Edited {
            epoch,
            id,
            text,
            result,
            reply,
        } => {
            let r = match *result {
                Ok(m) => {
                    if epoch == actor.epoch {
                        // The server may store it in its own way. What an
                        // encrypted one holds is what was sent.
                        let now = if is_e2e(&m) { &text } else { source(&m) };
                        actor.rooms.edits.saved(&id, &text, now);
                        actor.ws.apply_message(m);
                    }
                    Ok(())
                }
                Err(e) => Err(FfiError::of_write(&e)),
            };
            rooms::answer(actor, reply, r);
        }
        ActDone::Deleted {
            epoch,
            rid,
            tmid,
            id,
            result,
            after,
            reply,
        } => {
            if result.is_ok() && epoch == actor.epoch {
                match after.map(|a| *a) {
                    // Kept as a "message removed" row (show-deleted, or a
                    // thread parent); any other record is a read that raced
                    // the delete.
                    Some(Ok(m))
                        if m.rid == rid
                            && m.id == id
                            && m.hidden != Some(true)
                            && m.t.as_deref() == Some("rm") =>
                    {
                        actor.ws.apply_message(m);
                    }
                    // The server keeps a parent with replies as a removed
                    // row: without its record read back, the local copy
                    // stays until the stream or the next sync shows it.
                    Some(Err(_)) if has_replies(&actor.ws, &rid, tmid.as_deref(), &id) => {}
                    _ => actor.ws.apply_message_deleted(&rid, &id),
                }
            }
            rooms::answer(actor, reply, result.map_err(|e| FfiError::of_write(&e)));
        }
        ActDone::Followed {
            epoch,
            rid,
            tmid,
            follow,
            result,
            reply,
        } => {
            if result.is_ok() && epoch == actor.epoch {
                patch_follow(actor, &rid, &tmid, follow);
            }
            rooms::answer(actor, reply, result.map_err(|e| FfiError::of_write(&e)));
        }
        ActDone::Flagged {
            epoch,
            rid,
            tmid,
            id,
            flag,
            on,
            result,
            after,
            reply,
        } => {
            if result.is_ok() && epoch == actor.epoch {
                match after.map(|a| *a) {
                    Some(Ok(m)) if m.rid == rid && m.id == id => actor.ws.apply_message(m),
                    _ => patch_flag(&mut actor.ws, &rid, tmid.as_deref(), &id, flag, on),
                }
            }
            rooms::answer(actor, reply, result.map_err(|e| FfiError::of_write(&e)));
        }
    }
}

/// A call's start: sends the request with the caller waiting for its answer.
type Start = Box<dyn FnOnce(&mut Actor, Reply<()>)>;

fn refused(refusal: Refusal) -> FfiError {
    FfiError::Refused { refusal }
}

/// Where a handle's actions look: its room, and on a thread handle the
/// thread (its replies and its parent instead of the room's rows).
struct At {
    rid: String,
    tmid: Option<String>,
}

fn in_room(actor: &Actor, handle: u64) -> Result<At, FfiError> {
    let (rid, kind) = rooms::handle_of(actor, handle)?;
    if !actor.is_signed_in() {
        return Err(FfiError::NotSignedIn);
    }
    Ok(At {
        rid,
        tmid: kind.tmid().map(str::to_owned),
    })
}

/// The message `id` of `rid` held by its room timeline, or by the open
/// thread `tmid` (a reply or the parent), with its delivery state.
fn held<'a>(
    ws: &'a Workspace,
    rid: &str,
    tmid: Option<&str>,
    id: &str,
) -> Option<(&'a Message, bool)> {
    let pending = |s: &DeliveryState| matches!(s, DeliveryState::Sent);
    let Some(tmid) = tmid else {
        return ws
            .timeline(rid)
            .and_then(|t| t.get(id))
            .map(|i| (&i.message, pending(&i.state)));
    };
    let t = ws.thread(tmid).filter(|t| t.rid() == rid)?;
    t.get(id)
        .map(|i| (&i.message, pending(&i.state)))
        .or_else(|| t.parent().filter(|p| p.id == id).map(|p| (p, true)))
}

/// Whether the local copy of message `id` (the room's row, or the open
/// thread's parent) starts a thread with replies.
fn has_replies(ws: &Workspace, rid: &str, tmid: Option<&str>, id: &str) -> bool {
    let replies = |m: &Message| m.tcount.is_some_and(|n| n > 0);
    held(ws, rid, None, id).is_some_and(|(m, _)| replies(m))
        || held(ws, rid, tmid, id).is_some_and(|(m, _)| replies(m))
}

/// Message `id` as a row of the handle's timeline (on a thread handle: a
/// reply or the parent), whatever its state: `MessageGone` when it shows no
/// such row.
fn row<'a>(actor: &'a Actor, at: &At, id: &str) -> Result<(&'a Message, bool), FfiError> {
    let gone = || refused(Refusal::MessageGone);
    // Longer than any shown message's id: no row, before any lookup.
    if id.len() > MAX_ID_LEN {
        return Err(gone());
    }
    let ws = &actor.ws;
    let (m, sent) = held(ws, &at.rid, at.tmid.as_deref(), id).ok_or_else(gone)?;
    if !shown_filter(ws, &at.rid)(m) {
        return Err(gone());
    }
    Ok((m, sent && !ws.is_ephemeral(&at.rid, id)))
}

/// Message `id` as a sent row of the handle: `NotSent` for a pending,
/// failed or ephemeral one, `MessageGone` for a removed one.
fn sent<'a>(actor: &'a Actor, at: &At, id: &str) -> Result<&'a Message, FfiError> {
    let (m, sent) = row(actor, at, id)?;
    if !sent {
        return Err(refused(Refusal::NotSent));
    }
    if m.t.as_deref() == Some("rm") {
        return Err(refused(Refusal::MessageGone));
    }
    Ok(m)
}

/// The refusal of a permission check.
fn blocked(b: ActionBlock) -> FfiError {
    refused(match b {
        ActionBlock::Pending => Refusal::NotSent,
        ActionBlock::System | ActionBlock::NotPermitted => Refusal::NotAllowed,
        ActionBlock::TooLate => Refusal::MessageLocked,
        ActionBlock::NotSubscribed | ActionBlock::Room(_) => Refusal::RoomNotWritable,
    })
}

fn is_e2e(m: &Message) -> bool {
    m.t.as_deref() == Some("e2e")
}

/// What `m` lists (the desktop's list, its encryption rules, and the
/// facade's own: quote and edit only where `Room.send` would send, edit
/// only of a source the facade can carry, a link only when one can be made).
fn listed(
    ws: &Workspace,
    url: &ServerUrl,
    m: &Message,
    now: chrono::DateTime<chrono::Utc>,
    shown: &rustket_core::e2e::shown::Shown,
) -> Vec<MessageAction> {
    // Verified: decrypted by this account, this version.
    let decrypted = shown.is_decrypted(m);
    let keeps = core::encryption_keeps(ws, m, decrypted);
    // `Room.send` would send here (encrypted, or as the server allows).
    let writable = !matches!(crate::dto::encryption::send_mode(ws, &m.rid), Mode::Blocked);
    let omnichannel = ws
        .room(&m.rid)
        .is_some_and(|e| matches!(e.room_type(), RoomType::Livechat | RoomType::Voip));
    core::available(ws, m, now, || false)
        .into_iter()
        .filter(|a| keeps(*a))
        .filter_map(|a| match a {
            Act::React => Some(MessageAction::React),
            // `open_thread` refuses an omnichannel room.
            Act::ReplyInThread => (!omnichannel).then_some(MessageAction::ReplyInThread),
            // `keeps` drops a quote of an encrypted message not shown
            // decrypted; the quote link travels inside the ciphertext.
            Act::Quote => {
                (writable && link(ws, url, &m.rid, &m.id).is_some()).then_some(MessageAction::Quote)
            }
            Act::Reactions => Some(MessageAction::Reactions),
            Act::CopyLink => link(ws, url, &m.rid, &m.id).map(|_| MessageAction::CopyLink),
            Act::Edit => (edit_encryption(ws, &m.rid, m, readable(shown, m)).is_none()
                && source_fits(ws, m).is_ok())
            .then_some(MessageAction::Edit),
            Act::Delete => Some(MessageAction::Delete),
            // `follow_thread` refuses these (`follow_target`).
            Act::Follow | Act::Unfollow => {
                let tmid = m.tmid.as_deref().unwrap_or(&m.id);
                let offered =
                    !omnichannel && tmid.len() <= MAX_ID_LEN && !removed(ws, &m.rid, tmid);
                offered.then_some(if a == Act::Follow {
                    MessageAction::Follow
                } else {
                    MessageAction::Unfollow
                })
            }
            Act::Report => Some(MessageAction::Report),
            Act::ReportUser => Some(MessageAction::ReportUser),
            // What goes into the other room is the message's link.
            Act::Forward => (!omnichannel && link(ws, url, &m.rid, &m.id).is_some())
                .then_some(MessageAction::Forward),
            Act::Pin => Some(MessageAction::Pin),
            Act::Unpin => Some(MessageAction::Unpin),
            Act::Star | Act::StarThread => Some(MessageAction::Star),
            Act::Unstar | Act::UnstarThread => Some(MessageAction::Unstar),
            Act::MarkUnread => Some(MessageAction::MarkUnread),
            Act::StartDiscussion => Some(MessageAction::StartDiscussion),
            _ => None,
        })
        .collect()
}

fn actions(actor: &Actor, at: &At, id: &str) -> Result<Vec<MessageAction>, FfiError> {
    let (m, sent) = row(actor, at, id)?;
    if !sent || m.is_system() || m.t.as_deref() == Some("rm") {
        return Ok(Vec::new());
    }
    let mut list = listed(
        &actor.ws,
        &actor.url,
        m,
        rooms::wall_now(actor),
        &actor.e2e.shown,
    );
    // The parent inside its own thread.
    if at.tmid.as_deref() == Some(id) {
        list.retain(|a| *a != MessageAction::ReplyInThread);
    }
    // It is the room that becomes unread, not the thread, and a discussion
    // starts from the room (as on the desktop).
    if at.tmid.is_some() {
        list.retain(|a| {
            !matches!(
                a,
                MessageAction::MarkUnread | MessageAction::StartDiscussion
            )
        });
    }
    Ok(list)
}

/// Message `id` of the handle, to start a discussion from: refused where its
/// menu does not list that.
pub(in crate::account) fn discussion_source<'a>(
    actor: &'a Actor,
    handle: u64,
    id: &str,
) -> Result<&'a Message, FfiError> {
    let at = in_room(actor, handle)?;
    let m = sent(actor, &at, id)?;
    if !actions(actor, &at, id)?.contains(&MessageAction::StartDiscussion) {
        return Err(refused(Refusal::NotAllowed));
    }
    Ok(m)
}

/// Whether `m`'s source fits what an edit may carry: the server's limit and
/// the most text a record carries. UTF-16 units are at most the bytes and at
/// least a third of them, so only a source between the limit and three times
/// the limit, in bytes, is counted (the list reads no text otherwise).
fn source_fits(ws: &Workspace, m: &Message) -> Result<(), FfiError> {
    let max = ws.settings().max_message_size();
    let len = source(m).len();
    let refused = |max: usize| FfiError::MessageTooLong {
        max: u32::try_from(max).unwrap_or(u32::MAX),
    };
    if len > MAX_TEXT_WEIGHT {
        return Err(refused(max.min(MAX_TEXT_WEIGHT)));
    }
    if len > max.saturating_mul(3) || (len > max && compose::too_long(source(m), max)) {
        return Err(refused(max));
    }
    Ok(())
}

/// The link of message `mid` of `rid` ([`compose::permalink`]), when one can
/// be made: ids of at most 255 bytes, a room name of more is replaced by the
/// room's id (the server resolves either), at most [`MAX_LINK_LEN`] bytes.
pub(super) fn link(ws: &Workspace, url: &ServerUrl, rid: &str, mid: &str) -> Option<String> {
    if rid.len() > MAX_ID_LEN || mid.len() > MAX_ID_LEN {
        return None;
    }
    let entry = ws.room(rid);
    let kind = entry.map(|e| e.room_type()).unwrap_or_default();
    let name = entry
        .map(|e| e.name())
        .filter(|n| n.len() <= MAX_ID_LEN)
        .unwrap_or_default();
    let site = compose::site_base(url, ws);
    if site.len() > MAX_LINK_LEN {
        return None;
    }
    Some(compose::permalink(&site, kind, name, rid, mid)).filter(|l| l.len() <= MAX_LINK_LEN)
}

fn message_link(actor: &Actor, at: &At, id: &str) -> Result<String, FfiError> {
    let m = sent(actor, at, id)?;
    if m.is_system() {
        return Err(refused(Refusal::NotAllowed));
    }
    if is_e2e(m) {
        return Err(refused(Refusal::Encrypted));
    }
    link(&actor.ws, &actor.url, &at.rid, id).ok_or_else(|| refused(Refusal::NotAllowed))
}

// --- react ------------------------------------------------------------------

/// The key `reaction` stands for on `m`: one of its keys as given; a Unicode
/// emoji as the picker sends it (`👍` → `:thumbsup:`); a name of the server's
/// emoji (`thumbsup`, `:party_parrot:`) as the server stores it.
fn reaction_key(ws: &Workspace, m: &Message, reaction: &str) -> Option<String> {
    if reaction.is_empty() || reaction.len() > MAX_ID_LEN {
        return None;
    }
    let carried = |k: &str| m.reactions.as_ref().is_some_and(|r| r.contains_key(k));
    if carried(reaction) {
        return Some(reaction.to_owned());
    }
    if let Some(code) = rustket_core::emoji::to_shortcode(reaction) {
        return Some(code);
    }
    // The server stores `:` + the name without its colons + `:`.
    let key = format!(":{}:", reaction.replace(':', ""));
    (key.len() > 2 && (carried(&key) || ws.emoji().is_valid_reaction(&key))).then_some(key)
}

fn react(
    actor: &mut Actor,
    at: &At,
    id: &str,
    reaction: &str,
    on: bool,
) -> Result<Option<Start>, FfiError> {
    let m = sent(actor, at, id)?;
    if m.is_system() {
        return Err(refused(Refusal::NotAllowed));
    }
    if let Some(b) = permissions::react_block(&actor.ws, &at.rid) {
        return Err(blocked(b));
    }
    let key = reaction_key(&actor.ws, m, reaction).ok_or(refused(Refusal::UnknownEmoji))?;
    let Some(rest) = actor.rest.clone() else {
        return Err(FfiError::NotConnected);
    };
    let (rid, tmid, id) = (at.rid.clone(), at.tmid.clone(), id.to_owned());
    Ok(Some(Box::new(move |actor: &mut Actor, reply| {
        let (tx, epoch) = (actor.done_tx.clone(), actor.epoch);
        tokio::spawn(async move {
            let result = rest.react(&id, &key, Some(on)).await;
            // The server answers only "done": its record says what holds.
            let after = match &result {
                Ok(()) => Some(Box::new(rest.get_message(&id).await)),
                Err(_) => None,
            };
            let _ = tx.send(Done::Room(RoomDone::Act(ActDone::Reacted {
                epoch,
                rid,
                tmid,
                id,
                key,
                on,
                result,
                after,
                reply,
            })));
        });
    })))
}

/// Sets (`on`) or removes the user's reaction `key` on message `id` of
/// `rid` as the server does after `chat.react` with `shouldReact`: nothing
/// when it already holds. Only when the server's record could not be read
/// back; the stream brings it later. On a thread handle (`tmid`) the copy
/// is the thread's (a reply, or the parent). A list the core cut keeps its
/// original count (`reaction_totals`) until the server's record replaces
/// the copy.
fn patch_reaction(
    ws: &mut Workspace,
    rid: &str,
    tmid: Option<&str>,
    id: &str,
    key: &str,
    on: bool,
) {
    let Some(me) = ws.username().map(str::to_owned) else {
        return;
    };
    let my_name = ws.me().and_then(|u| u.name.clone());
    let Some(mut m) = held(ws, rid, tmid, id).map(|(m, _)| m.clone()) else {
        return;
    };
    let mut reactions = m.reactions.take().unwrap_or_default();
    let r = reactions
        .entry(key.to_owned())
        .or_insert_with(Reaction::default);
    let aligned = r
        .names
        .as_ref()
        .is_some_and(|n| n.len() == r.usernames.len());
    let at = r.usernames.iter().position(|u| *u == me);
    let changed = match (on, at) {
        (true, None) => {
            r.usernames.push(me);
            if aligned && let Some(n) = r.names.as_mut() {
                n.push(my_name.unwrap_or_default());
            }
            true
        }
        (false, Some(i)) => {
            r.usernames.remove(i);
            if aligned && let Some(n) = r.names.as_mut() {
                n.remove(i);
            }
            true
        }
        _ => false,
    };
    if !changed {
        return;
    }
    reactions.retain(|_, r| !r.usernames.is_empty());
    m.reactions = (!reactions.is_empty()).then_some(reactions);
    ws.apply_message(m);
}

// --- pin and star -----------------------------------------------------------

/// Sets (`on`) or takes away `flag` of message `id`; `None` when it is so
/// already (the change came from elsewhere since the menu was read).
fn set_flag(
    actor: &mut Actor,
    at: &At,
    id: &str,
    flag: Flag,
    on: bool,
) -> Result<Option<Start>, FfiError> {
    sent(actor, at, id)?;
    let list = actions(actor, at, id)?;
    let (set, clear) = flag.entries();
    let (wanted, other) = if on { (set, clear) } else { (clear, set) };
    if !list.contains(&wanted) {
        return if list.contains(&other) {
            Ok(None)
        } else {
            Err(refused(Refusal::NotAllowed))
        };
    }
    let Some(rest) = actor.rest.clone() else {
        return Err(FfiError::NotConnected);
    };
    let (rid, tmid, id) = (at.rid.clone(), at.tmid.clone(), id.to_owned());
    Ok(Some(Box::new(move |actor: &mut Actor, reply| {
        let (tx, epoch) = (actor.done_tx.clone(), actor.epoch);
        tokio::spawn(async move {
            let result = match (flag, on) {
                // Its answer is the room's "pinned a message" row.
                (Flag::Pin, true) => rest.pin_message(&id).await.map(|_| ()),
                (Flag::Pin, false) => rest.unpin_message(&id).await,
                (Flag::Star, true) => rest.star_message(&id).await,
                (Flag::Star, false) => rest.unstar_message(&id).await,
            };
            // The server tells nobody that a message was pinned but by that
            // row: its record says what holds.
            let after = match &result {
                Ok(()) => Some(Box::new(rest.get_message(&id).await)),
                Err(_) => None,
            };
            let _ = tx.send(Done::Room(RoomDone::Act(ActDone::Flagged {
                epoch,
                rid,
                tmid,
                id,
                flag,
                on,
                result,
                after,
                reply,
            })));
        });
    })))
}

/// Changes the copy of message `id` as the server changed its own, only when
/// the server's record could not be read back.
fn patch_flag(ws: &mut Workspace, rid: &str, tmid: Option<&str>, id: &str, flag: Flag, on: bool) {
    let Some(me) = ws.user_id().map(str::to_owned) else {
        return;
    };
    let Some(mut m) = held(ws, rid, tmid, id).map(|(m, _)| m.clone()) else {
        return;
    };
    match flag {
        // Who pinned it and when come with the server's record.
        Flag::Pin => m.pinned = Some(on),
        Flag::Star => {
            let list = m.starred.get_or_insert_with(Vec::new);
            let before = list.len();
            list.retain(|r| r.id != me);
            if on {
                list.push(IdRef { id: me });
            } else if list.len() < before
                && let Some(total) = m.bounded.starred_total.as_mut()
            {
                *total = total.saturating_sub(1);
            }
        }
    }
    ws.apply_message(m);
}

// --- forward ----------------------------------------------------------------

/// The most chosen messages remembered; the oldest goes first.
const MAX_FORWARDS: usize = 64;

/// The messages chosen to be forwarded (`Room.forward_message`). Their rooms
/// may be closed by the time they are sent, so what the send needs is kept:
/// that the message was one to forward, and its link. No `Debug`.
#[derive(Default)]
pub(super) struct Forwards(std::collections::VecDeque<Chosen>);

struct Chosen {
    rid: String,
    /// The thread of the handle it was chosen on.
    tmid: Option<String>,
    id: String,
    link: String,
}

fn choose_forward(actor: &mut Actor, at: At, id: String) -> Result<(), FfiError> {
    if is_e2e(sent(actor, &at, &id)?) {
        return Err(refused(Refusal::Encrypted));
    }
    offered(actor, &at, &id, MessageAction::Forward)?;
    let link = link(&actor.ws, &actor.url, &at.rid, &id).ok_or(refused(Refusal::NotAllowed))?;
    let list = &mut actor.rooms.forwards.0;
    list.retain(|c| c.id != id || c.rid != at.rid);
    if list.len() >= MAX_FORWARDS {
        list.pop_front();
    }
    list.push_back(Chosen {
        rid: at.rid,
        tmid: at.tmid,
        id,
        link,
    });
    Ok(())
}

/// The links of the messages `wanted` for a send into room `to` (duplicates
/// dropped, order kept). The room must take them now and each must have been
/// chosen; a copy still held must still be one to forward: not encrypted, not
/// removed.
pub(super) fn forwarded(
    actor: &Actor,
    to: &str,
    tmid: Option<&str>,
    wanted: &[ForwardedMessage],
) -> Result<Vec<String>, FfiError> {
    if wanted.is_empty() {
        return Ok(Vec::new());
    }
    if tmid.is_some() {
        return Err(FfiError::invalid_argument(
            "messages are not forwarded into a thread",
        ));
    }
    let ws = &actor.ws;
    let room = ws.room(to).ok_or(FfiError::UnknownRoom)?;
    if let Some(e) = TargetRooms::Forward.refusal(ws, room) {
        return Err(e);
    }
    let mut links: Vec<String> = Vec::new();
    for f in wanted {
        let mut chosen = actor.rooms.forwards.0.iter();
        let c = chosen
            .find(|c| c.id == f.id && c.rid == f.rid)
            .ok_or_else(|| {
                FfiError::invalid_argument("a message was not chosen to be forwarded")
            })?;
        let copies = [None, c.tmid.as_deref()].map(|t| held(ws, &c.rid, t, &c.id));
        for (m, _) in copies.into_iter().flatten() {
            if is_e2e(m) {
                return Err(refused(Refusal::Encrypted));
            }
            if m.t.as_deref() == Some("rm") {
                return Err(refused(Refusal::MessageGone));
            }
        }
        if !links.contains(&c.link) {
            links.push(c.link.clone());
        }
    }
    Ok(links)
}

// --- follow -----------------------------------------------------------------

/// The copies of thread `tmid`'s parent the facade holds: the room's row and
/// the open thread's parent.
fn parent_copies<'a>(ws: &'a Workspace, rid: &str, tmid: &str) -> [Option<&'a Message>; 2] {
    [
        ws.timeline(rid)
            .and_then(|t| t.get(tmid))
            .map(|i| &i.message),
        ws.thread(tmid)
            .filter(|t| t.rid() == rid)
            .and_then(|t| t.parent()),
    ]
    .map(|m| m.filter(|m| m.rid == rid && m.id == tmid))
}

/// Whether the facade holds thread `tmid`'s parent as removed (`t: "rm"`).
fn removed(ws: &Workspace, rid: &str, tmid: &str) -> bool {
    tmid.len() <= MAX_ID_LEN
        && parent_copies(ws, rid, tmid)
            .into_iter()
            .flatten()
            .any(|m| m.t.as_deref() == Some("rm"))
}

/// The room and thread a follow of `id` on `handle` acts on, with the
/// refusals of `follow_thread`: on a list handle `id` must be a thread of
/// the list (a removed parent included); on a room or thread handle a row of
/// the handle (on a thread handle also the thread's own id while its parent
/// is not held), whose thread is its own or its parent's, not held as
/// removed.
fn follow_target(actor: &Actor, handle: u64, id: &str) -> Result<(String, String), FfiError> {
    let gone = || refused(Refusal::MessageGone);
    if let Some(rid) = rooms::list_rid(actor, handle) {
        rooms::thread_checks(actor, &rid)?;
        // No removed check: a removed parent that kept its replies is a live
        // thread, and whether a removed copy is held elsewhere must not change
        // the answer (the desktop's list has no such check either).
        if id.len() > MAX_ID_LEN || !rooms::list_holds(actor, &rid, handle, id) {
            return Err(gone());
        }
        return Ok((rid, id.to_owned()));
    }
    let at = in_room(actor, handle)?;
    rooms::thread_checks(actor, &at.rid)?;
    // The thread's own id on its handle, before its parent arrived.
    if id.len() <= MAX_ID_LEN
        && at.tmid.as_deref() == Some(id)
        && held(&actor.ws, &at.rid, at.tmid.as_deref(), id).is_none()
    {
        return Ok((at.rid, id.to_owned()));
    }
    let m = sent(actor, &at, id)?;
    if m.is_system() {
        return Err(refused(Refusal::NotAllowed));
    }
    let tmid = m.tmid.as_deref().unwrap_or(&m.id);
    if tmid.len() > MAX_ID_LEN || removed(&actor.ws, &at.rid, tmid) {
        return Err(gone());
    }
    Ok((at.rid.clone(), tmid.to_owned()))
}

fn follow_thread(
    actor: &mut Actor,
    handle: u64,
    id: &str,
    follow: bool,
) -> Result<Start, FfiError> {
    let (rid, tmid) = follow_target(actor, handle, id)?;
    let Some(rest) = actor.rest.clone() else {
        return Err(FfiError::NotConnected);
    };
    Ok(Box::new(move |actor: &mut Actor, reply| {
        let (tx, epoch) = (actor.done_tx.clone(), actor.epoch);
        tokio::spawn(async move {
            // No read-back: the server's change is exactly the patch below,
            // and it broadcasts the parent after it.
            let result = if follow {
                rest.follow_message(&tmid).await
            } else {
                rest.unfollow_message(&tmid).await
            };
            let _ = tx.send(Done::Room(RoomDone::Act(ActDone::Followed {
                epoch,
                rid,
                tmid,
                follow,
                result,
                reply,
            })));
        });
    }))
}

/// Adds the user `me` to `m`'s followers (`follow`, only when absent) or
/// removes every occurrence, as the server's `$addToSet` / `$pull` does.
/// A list the core cut keeps its tail: a follow appends to it, and the
/// server's count (`replies_total`) moves only for an unfollow of a user the
/// tail held (one in the cut part may or may not have been counted).
fn follow_patch(m: &mut Message, me: &str, follow: bool) -> bool {
    let before = own_state::follow(m, Some(me));
    let list = m.replies.get_or_insert_with(Vec::new);
    let changed = if follow {
        let absent = !list.iter().any(|u| u == me);
        if absent {
            list.push(me.to_owned());
        }
        absent
    } else {
        let n = list.len();
        list.retain(|u| u != me);
        list.len() != n
    };
    if changed
        && !follow
        && before == OwnState::Yes
        && let Some(total) = m.bounded.replies_total.as_mut()
    {
        *total = total.saturating_sub(1);
    }
    changed
}

/// A follow the server took (F3): every copy of the parent the facade holds
/// gets the user's id added or removed, and the room's list rows follow
/// (`rooms::lists_followed`). Each copy is patched on its own and applied
/// (the workspace keeps the newer of two copies in each place).
fn patch_follow(actor: &mut Actor, rid: &str, tmid: &str, follow: bool) {
    let Some(me) = actor.ws.user_id().map(str::to_owned) else {
        return;
    };
    let copies: Vec<Message> = parent_copies(&actor.ws, rid, tmid)
        .into_iter()
        .flatten()
        .cloned()
        .collect();
    let mut newest: Option<Message> = None;
    for mut m in copies {
        if follow_patch(&mut m, &me, follow) {
            actor.ws.apply_message(m.clone());
        }
        let stamp = |m: &Message| m.updated_at.map(|d| d.timestamp_millis());
        if newest.as_ref().is_none_or(|n| stamp(&m) >= stamp(n)) {
            newest = Some(m);
        }
    }
    rooms::lists_followed(actor, rid, tmid, follow, newest.as_ref());
}

// --- edit -------------------------------------------------------------------

/// Message `id` of the handle if the user may edit it now: the check of the
/// list.
fn editable<'a>(actor: &'a Actor, at: &At, id: &str) -> Result<&'a Message, FfiError> {
    let m = sent(actor, at, id)?;
    let decrypted = readable(&actor.e2e.shown, m);
    may_edit(&actor.ws, &at.rid, m, rooms::wall_now(actor), decrypted)?;
    Ok(m)
}

/// Whether `m` shows text: not encrypted, or decrypted by this account
/// (verified, this version; not a stub).
fn readable(shown: &rustket_core::e2e::shown::Shown, m: &Message) -> bool {
    crate::dto::encryption::readable(shown, m)
}

/// The checks of [`editable`] on a sent message `m` of room `rid`;
/// `decrypted`: `m` is shown decrypted by this account.
fn may_edit(
    ws: &Workspace,
    rid: &str,
    m: &Message,
    now: chrono::DateTime<chrono::Utc>,
    decrypted: bool,
) -> Result<(), FfiError> {
    if let Some(b) = permissions::edit_block(ws, m, now) {
        return Err(blocked(b));
    }
    // The core kept only part of it: an edit would save that part over the
    // original (and `edit_source` would hand it out as the whole text).
    if permissions::bound_edit_refusal(m).is_some() {
        return Err(refused(Refusal::NotAllowed));
    }
    if let Some(r) = edit_encryption(ws, rid, m, decrypted) {
        return Err(edit_refused(r));
    }
    source_fits(ws, m)
}

/// Why `m` cannot be edited in `rid` as far as encryption goes: the checks
/// of the core's `outgoing::prepare_edit`, in its order, without encrypting.
/// An encrypted message only when it is shown decrypted, is of this room and
/// the room's key is usable now; a plaintext one as the core's
/// `plain_edit_block` says.
fn edit_encryption(
    ws: &Workspace,
    rid: &str,
    m: &Message,
    decrypted: bool,
) -> Option<outgoing::EditRefusal> {
    if !outgoing::is_encrypted_message(m) {
        return core::plain_edit_block(ws, rid).map(|b| outgoing::edit_refusal(ws, rid, b));
    }
    if let Err(b) = core::check_edit(ws, m, decrypted) {
        return Some(outgoing::edit_refusal(ws, &m.rid, b));
    }
    (m.rid != rid || !matches!(outgoing::mode(ws, rid), Mode::Encrypt(_)))
        .then_some(outgoing::EditRefusal::Unavailable)
}

/// The refusal of an edit for the core's kind (no text of the core's).
fn edit_refused(r: outgoing::EditRefusal) -> FfiError {
    use outgoing::EditRefusal as R;
    match r {
        R::Bound(_) => refused(Refusal::NotAllowed),
        // The header's `send` says why.
        R::Blocked(_) => FfiError::EncryptionRequired,
        R::PlaintextRefused => refused(Refusal::EditPlaintextRefused),
        R::Unreadable => refused(Refusal::EditUnreadable),
        R::Encrypt(rustket_core::e2e::E2eManagerError::TooLarge) => {
            refused(Refusal::EncryptedTooLarge)
        }
        // The key went away between the check and the encryption.
        R::Unavailable | R::Encrypt(_) => refused(Refusal::EditUnavailable),
    }
}

/// `base`: what the edit replaces, as the caller knows it (`Room.edit`).
fn edit(
    actor: &mut Actor,
    at: &At,
    id: &str,
    raw: &str,
    base: Option<&str>,
) -> Result<Option<Start>, FfiError> {
    let typed = compose::typed(raw);
    if typed.is_empty() {
        return Err(FfiError::invalid_argument(
            "the text is empty: delete the message instead",
        ));
    }
    // A command is refused before anything else, also as the line after a
    // quote reply's links: an edit never posts one.
    if compose::parse_slash(without_quote_lines(&typed).trim_start()).is_some() {
        return Err(rooms::command_refused());
    }
    let m = editable(actor, at, id)?;
    if !is_e2e(m) {
        let edits = &actor.rooms.edits;
        edits.check_plain(&actor.ws, &at.rid, id).map_err(refused)?;
    }
    // Also with an old `base`: the edit whose answer was lost did arrive.
    if typed == source(m).trim() {
        let now = source(m).to_owned();
        actor.rooms.edits.unchanged(id, now);
        return Ok(None);
    }
    if let Some(base) = base {
        // An older copy says nothing about what the base has become.
        if !is_current(actor, at, id) {
            return Err(not_current(actor));
        }
        let now = source(m);
        if base != now && !actor.rooms.edits.is_own(id, now) {
            return Err(refused(Refusal::ChangedMeanwhile));
        }
    }
    let max = actor.ws.settings().max_message_size();
    let text = compose::message_text(raw, &[], max).map_err(|r| match r {
        compose::Refused::Empty => FfiError::invalid_argument("the text is empty"),
        compose::Refused::Command => rooms::command_refused(),
        compose::Refused::TooLong { max } => FfiError::MessageTooLong {
            max: u32::try_from(max).unwrap_or(u32::MAX),
        },
    })?;
    // Saved rooms do not say whether the room was encrypted since.
    if !view::is_loaded(actor) {
        return Err(not_current(actor));
    }
    // An encrypted message is edited encrypted (`chat.update` with
    // `content` only, its files' keys kept), never with plain text.
    let decrypted = readable(&actor.e2e.shown, m);
    let body = match outgoing::prepare_edit(&actor.ws, &at.rid, m, &text, decrypted) {
        None => EditBody::Plain,
        Some(Ok(enc)) => EditBody::Encrypted(enc),
        Some(Err(r)) => return Err(edit_refused(r)),
    };
    let Some(rest) = actor.rest.clone() else {
        return Err(FfiError::NotConnected);
    };
    let (rid, id) = (at.rid.clone(), id.to_owned());
    Ok(Some(Box::new(move |actor: &mut Actor, reply| {
        actor.rooms.edits.sent(&id, &text);
        spawn_edit(actor, rest, rid, id, text, body, reply);
    })))
}

/// Whether the row of `id` shows what the server has, as far as this device
/// can know: not one saved here or from before a reload that a page has yet to
/// replace, and no catch-up that may bring a change is under way.
fn is_current(actor: &Actor, at: &At, id: &str) -> bool {
    if !view::is_loaded(actor) || rooms::is_catching_up(actor) {
        return false;
    }
    let ws = &actor.ws;
    let (room, thread) = match at.tmid.as_deref() {
        None => (ws.timeline(&at.rid), None),
        // The thread's parent is a row of the room.
        Some(tmid) if tmid == id => (ws.timeline(&at.rid), ws.thread(tmid)),
        Some(tmid) => (None, ws.thread(tmid)),
    };
    !room.into_iter().chain(thread).any(Timeline::has_seeded)
}

/// Why an edit waits for the server's copy: it is on its way, or there is no
/// connection that brings it.
fn not_current(actor: &Actor) -> FfiError {
    if actor.rest.is_some() && session::connection(actor) == Connection::Online {
        refused(Refusal::CatchingUp)
    } else {
        FfiError::NotConnected
    }
}

/// The most begun edits remembered, and the most messages whose texts of this
/// account's edits are; the oldest goes first.
const MAX_EDITS: usize = 64;

/// The most texts remembered of one message's edits; the oldest goes first.
const MAX_OWN_TEXTS: usize = 4;

/// The edits `edit_source` began. Of the account, not of a handle: a room may
/// be opened anew under an edit. An edit saved or given up stays until another
/// takes its place.
#[derive(Default)]
pub(super) struct Edits {
    /// By message, each with whether the message was an encrypted one then
    /// (shown decrypted, or `edit_source` refuses it). Such an edit goes out
    /// encrypted or not at all, whatever copy of the message is held when it is
    /// saved.
    begun: VecDeque<(String, bool)>,
    /// By message, the texts this account's edits here gave it since its edit
    /// began: the one the last answer confirmed, then those sent since, whose
    /// answers are not known. An edit that goes on after a save replaces its
    /// own text, not somebody's. In memory only.
    own: VecDeque<(String, Vec<String>)>,
}

impl Edits {
    fn begun(&mut self, id: String, encrypted: bool) {
        self.own.retain(|(i, _)| *i != id);
        self.begun.retain(|(i, _)| *i != id);
        if self.begun.len() >= MAX_EDITS {
            self.begun.pop_front();
        }
        self.begun.push_back((id, encrypted));
    }

    fn set_own(&mut self, id: &str, texts: Vec<String>) {
        self.own.retain(|(i, _)| i != id);
        if self.own.len() >= MAX_EDITS {
            self.own.pop_front();
        }
        self.own.push_back((id.to_owned(), texts));
    }

    /// An edit of `id` to `text` goes out.
    fn sent(&mut self, id: &str, text: &str) {
        let held = self.own.iter_mut().find(|(i, _)| i == id);
        let mut texts = held.map(|(_, t)| std::mem::take(t)).unwrap_or_default();
        if texts.len() >= MAX_OWN_TEXTS {
            texts.remove(0);
        }
        texts.push(text.to_owned());
        self.set_own(id, texts);
    }

    /// The server took the edit of `id` to `text`; the message's source is
    /// `now`. Nothing for an edit from before the one begun last.
    fn saved(&mut self, id: &str, text: &str, now: &str) {
        let Some((_, texts)) = self.own.iter_mut().find(|(i, _)| i == id) else {
            return;
        };
        if let Some(at) = texts.iter().position(|t| t == text) {
            texts.splice(..=at, [now.to_owned()]);
        }
    }

    /// `id` was saved with the text it has, `now`.
    fn unchanged(&mut self, id: &str, now: String) {
        self.set_own(id, vec![now]);
    }

    /// Whether `now`, the source of `id`, came from an edit of this account
    /// here since the edit began.
    fn is_own(&self, id: &str, now: &str) -> bool {
        self.own
            .iter()
            .any(|(i, texts)| i == id && texts.iter().any(|t| t == now))
    }

    /// Whether the edit of `id`, a plaintext message as it is held now, may
    /// be saved. One whose beginning is not known (the process ended
    /// meanwhile) only in a room that never was encrypted as far as is known.
    fn check_plain(&self, ws: &Workspace, rid: &str, id: &str) -> Result<(), Refusal> {
        match self.begun.iter().find(|(i, _)| i == id) {
            Some((_, true)) => Err(Refusal::EditUnavailable),
            None if ws.encryption_memory().asks(rid) => Err(Refusal::EditStartUnknown),
            _ => Ok(()),
        }
    }
}

/// What an edit sends.
enum EditBody {
    /// `chat.update` with `text`.
    Plain,
    /// `chat.update` with `content` (and the plaintext mentions), no `text`.
    Encrypted(rustket_core::e2e::OutgoingEncrypted),
}

fn spawn_edit(
    actor: &Actor,
    rest: RestClient,
    rid: String,
    id: String,
    text: String,
    body: EditBody,
    reply: Reply<()>,
) {
    let (tx, epoch) = (actor.done_tx.clone(), actor.epoch);
    tokio::spawn(async move {
        let result = Box::new(match body {
            EditBody::Plain => rest.update_message(&rid, &id, &text).await,
            EditBody::Encrypted(e) => {
                rest.e2e_update_message(&rid, &id, &e.content, e.mentions.as_ref())
                    .await
            }
        });
        let _ = tx.send(Done::Room(RoomDone::Act(ActDone::Edited {
            epoch,
            id,
            text,
            result,
            reply,
        })));
    });
}

// --- delete -----------------------------------------------------------------

fn delete(actor: &mut Actor, at: &At, id: &str) -> Result<Start, FfiError> {
    let m = sent(actor, at, id)?;
    if let Some(b) = permissions::delete_block(&actor.ws, m, rooms::wall_now(actor)) {
        return Err(blocked(b));
    }
    let Some(rest) = actor.rest.clone() else {
        return Err(FfiError::NotConnected);
    };
    let (rid, tmid, id) = (at.rid.clone(), at.tmid.clone(), id.to_owned());
    Ok(Box::new(move |actor: &mut Actor, reply| {
        let (tx, epoch) = (actor.done_tx.clone(), actor.epoch);
        tokio::spawn(async move {
            let result = rest.delete_message(&rid, &id).await;
            // What the delete left: a "message removed" row, or nothing.
            let after = match &result {
                Ok(()) => Some(Box::new(rest.get_message(&id).await)),
                Err(_) => None,
            };
            let _ = tx.send(Done::Room(RoomDone::Act(ActDone::Deleted {
                epoch,
                rid,
                tmid,
                id,
                result,
                after,
                reply,
            })));
        });
    }))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use rocketchat::RcDate;
    use rocketchat::models::{Permission, Room, RoomType, Setting, Subscription, User, UserRef};
    use rustket_core::sync::InitialData;
    use serde_json::{Value, json};

    const NOW: i64 = 1_800_000_000_000;

    /// When a base may be compared with a row: after the load, with no
    /// catch-up under way, and not in front of rows a page has yet to replace;
    /// for a thread's parent those of the room count too, for a reply only the
    /// thread's.
    #[test]
    fn a_base_is_compared_with_current_rows_only() {
        let (_rk, app, _listener) = crate::account::actor::tests::app();
        let mut a = crate::account::cache::tests::signed_in(&app, "edit-current");
        let m = |v: Value| -> Message { serde_json::from_value(v).unwrap() };
        let row = |id: &str| m(json!({"_id": id, "rid": "r1", "msg": "x", "ts": {"$date": 1}}));
        let reply =
            m(json!({"_id": "a1", "rid": "r1", "tmid": "p1", "msg": "x", "ts": {"$date": 2}}));
        a.ws = ws(&World::default());
        a.ws.open_room("r1");
        let cursor = a.ws.begin_load_older("r1").unwrap();
        a.ws.finish_load_older("r1", cursor, Ok(vec![row("p1")]));
        a.ws.open_thread("r1", "p1");
        a.ws.seed_cached_messages("r1", Some("p1"), None, vec![reply.clone()]);
        let at = |tmid: Option<&str>| At {
            rid: "r1".into(),
            tmid: tmid.map(str::to_owned),
        };
        let rows = |a: &Actor| {
            [
                is_current(a, &at(None), "p1"),
                is_current(a, &at(Some("p1")), "p1"),
                is_current(a, &at(Some("p1")), "a1"),
            ]
        };
        assert_eq!(rows(&a), [false; 3], "before the load");
        view::first_load_applied(&mut a);
        assert_eq!(rows(&a), [true, false, false], "a saved reply");
        a.ws.begin_load_thread("p1").unwrap();
        let page = |reply: &Message| rocketchat::models::Paginated {
            items: vec![reply.clone()],
            count: 1,
            offset: 0,
            total: 1,
            raw_len: 1,
            refused: 0,
            dropped: 0,
        };
        a.ws.finish_load_thread("p1", Ok(page(&reply)));
        assert_eq!(rows(&a), [true; 3]);
        rooms::start_catch_up(&mut a);
        assert_eq!(rows(&a), [false; 3], "a catch-up");
        let started = rooms::sync_started(&mut a);
        let before = rooms::before_sync(&a, &[], &[], started);
        rooms::sync_filled(&mut a, before);
        assert_eq!(rows(&a), [true; 3]);
        a.ws.reset_room_timelines("r1");
        a.ws.begin_load_thread("p1").unwrap();
        a.ws.finish_load_thread("p1", Ok(page(&reply)));
        assert_eq!(rows(&a), [false, false, true], "the room loads again");
    }

    /// Which texts count as an edit's own: each sent since the last answer,
    /// as any of them may have arrived, and what the answer said; none of an
    /// edit before, nor of another message.
    #[test]
    fn the_own_texts_of_an_edit() {
        let mut e = Edits::default();
        e.sent("m", "one");
        e.sent("m", "two");
        assert!(e.is_own("m", "one") && e.is_own("m", "two"));
        assert!(!e.is_own("m", "three") && !e.is_own("n", "one"));
        e.sent("m", "three");
        e.saved("m", "two", "two, as stored");
        assert!(!e.is_own("m", "one") && !e.is_own("m", "two"));
        assert!(e.is_own("m", "two, as stored") && e.is_own("m", "three"));
        e.unchanged("m", "four".into());
        assert!(e.is_own("m", "four") && !e.is_own("m", "three"));
        // A new edit has none, also when an answer of the one before comes.
        e.sent("m", "five");
        e.begun("m".into(), false);
        e.saved("m", "five", "five");
        assert!(!e.is_own("m", "four") && !e.is_own("m", "five"));
        for i in 0..=MAX_OWN_TEXTS {
            e.sent("m", &i.to_string());
        }
        assert!(!e.is_own("m", "0") && e.is_own("m", "1"));
        for i in 0..MAX_EDITS {
            e.sent(&format!("n{i}"), "x");
        }
        assert!(!e.is_own("m", "1") && e.is_own("n0", "x"));
    }

    /// A room `r1` of type `t` named `name` the user `me` is subscribed to
    /// with `room_roles`, with `extra` merged into the room document.
    struct World<'a> {
        t: RoomType,
        name: &'a str,
        perms: &'a [(&'a str, &'a [&'a str])],
        settings: &'a [(&'a str, Value)],
        room_roles: &'a [&'a str],
        room: Value,
    }

    impl Default for World<'_> {
        fn default() -> Self {
            Self {
                t: RoomType::Channel,
                name: "dev-team",
                perms: &[
                    ("delete-own-message", &["user"]),
                    ("edit-message", &["moderator"]),
                    ("delete-message", &["moderator"]),
                ],
                settings: &[],
                room_roles: &[],
                room: json!({}),
            }
        }
    }

    fn ws(w: &World<'_>) -> Workspace {
        let mut ws = Workspace::new();
        let mut room: Room = serde_json::from_value(w.room.clone()).unwrap();
        room.id = "r1".into();
        room.t = w.t;
        room.name = Some(w.name.into());
        room.updated_at = RcDate::from_millis(NOW);
        let mut settings = vec![
            ("Message_AllowEditing", json!(true)),
            ("Message_AllowDeleting", json!(true)),
            ("E2E_Enable", json!(true)),
            ("E2E_Allow_Unencrypted_Messages", json!(false)),
            ("Message_AllowStarring", json!(false)),
        ];
        settings.extend(w.settings.iter().cloned());
        ws.apply_initial(InitialData {
            me: User {
                id: "me".into(),
                username: Some("me".into()),
                roles: Some(vec!["user".into()]),
                ..Default::default()
            },
            subscriptions: vec![Subscription {
                id: "s1".into(),
                rid: "r1".into(),
                name: w.name.into(),
                t: w.t,
                open: true,
                roles: Some(w.room_roles.iter().map(|r| (*r).to_owned()).collect()),
                u: UserRef {
                    id: "me".into(),
                    username: Some("me".into()),
                    name: None,
                },
                updated_at: RcDate::from_millis(NOW),
                ..Default::default()
            }],
            rooms: vec![room],
            permissions: Some(
                w.perms
                    .iter()
                    .map(|(p, r)| Permission {
                        id: (*p).into(),
                        roles: r.iter().map(|s| (*s).to_owned()).collect(),
                        updated_at: None,
                    })
                    .collect(),
            ),
            settings: Some(
                settings
                    .into_iter()
                    .map(|(k, v)| Setting {
                        id: k.into(),
                        value: v,
                        ..Default::default()
                    })
                    .collect(),
            ),
            ..Default::default()
        });
        ws
    }

    fn msg(id: &str, from: &str, extra: Value) -> Message {
        let mut v = json!({
            "_id": id, "rid": "r1", "msg": "hello",
            "ts": RcDate::from_millis(NOW - 60_000).unwrap().to_iso(),
            "u": {"_id": from, "username": from},
        });
        for (k, x) in extra.as_object().unwrap() {
            v[k] = x.clone();
        }
        serde_json::from_value(v).unwrap()
    }

    fn now() -> chrono::DateTime<chrono::Utc> {
        chrono::DateTime::from_timestamp_millis(NOW).unwrap()
    }

    fn url() -> ServerUrl {
        ServerUrl::parse("https://chat.example.com").unwrap()
    }

    /// What the desktop's menu lists of the facade's actions: its list
    /// (`rustket_core::actions::available`, which the desktop's
    /// `timeline::actions::available` maps) with its encryption filter.
    fn desktop(ws: &Workspace, m: &Message) -> Vec<MessageAction> {
        let keeps = core::encryption_keeps(ws, m, false);
        core::available(ws, m, now(), || true)
            .into_iter()
            .filter(|a| keeps(*a))
            .filter_map(|a| match a {
                Act::React => Some(MessageAction::React),
                Act::ReplyInThread => Some(MessageAction::ReplyInThread),
                Act::Quote => Some(MessageAction::Quote),
                Act::Reactions => Some(MessageAction::Reactions),
                Act::CopyLink => Some(MessageAction::CopyLink),
                Act::Edit => Some(MessageAction::Edit),
                Act::Delete => Some(MessageAction::Delete),
                Act::Follow => Some(MessageAction::Follow),
                Act::Unfollow => Some(MessageAction::Unfollow),
                Act::Report => Some(MessageAction::Report),
                Act::ReportUser => Some(MessageAction::ReportUser),
                Act::Forward => Some(MessageAction::Forward),
                Act::Pin => Some(MessageAction::Pin),
                Act::Unpin => Some(MessageAction::Unpin),
                Act::Star => Some(MessageAction::Star),
                Act::Unstar => Some(MessageAction::Unstar),
                Act::MarkUnread => Some(MessageAction::MarkUnread),
                Act::StartDiscussion => Some(MessageAction::StartDiscussion),
                _ => None,
            })
            .collect()
    }

    /// The facade lists what the desktop lists, less quote where `Room.send`
    /// would not send (an encrypted room without its key) and less edit of
    /// a source over the limit. Follow and Unfollow
    /// as the desktop (threads on, no message has followers here).
    #[test]
    fn action_lists_follow_the_desktop() {
        use MessageAction::*;
        let mine = msg("m1", "me", json!({}));
        let theirs = msg("m2", "bob", json!({}));
        let reacted = msg(
            "m3",
            "bob",
            json!({"reactions": {":+1:": {"usernames": ["bob"]}}}),
        );
        let e2e = msg(
            "m4",
            "me",
            json!({"t": "e2e", "msg": "", "content": {"algorithm": "rc.v2.aes-sha2", "ciphertext": "x"}}),
        );
        let system = msg("m5", "bob", json!({"t": "uj"}));
        let long = msg("m6", "me", json!({"msg": "x".repeat(5001)}));
        let old = msg(
            "m7",
            "me",
            json!({"ts": RcDate::from_millis(NOW - 3_600_000).unwrap().to_iso()}),
        );
        let plain = World::default();
        let moderator = World {
            room_roles: &["moderator"],
            ..World::default()
        };
        let read_only = World {
            room: json!({"ro": true}),
            ..World::default()
        };
        let encrypted = World {
            t: RoomType::Private,
            room: json!({"encrypted": true}),
            ..World::default()
        };
        let limited = World {
            settings: &[
                ("Message_AllowEditing_BlockEditInMinutes", json!(10)),
                ("Message_AllowDeleting_BlockDeleteInMinutes", json!(10)),
            ],
            ..World::default()
        };
        let no_editing = World {
            settings: &[("Message_AllowEditing", json!(false))],
            ..World::default()
        };
        let no_editing_setting = [("Message_AllowEditing", json!(false))];
        let mod_no_editing = World {
            settings: &no_editing_setting,
            room_roles: &["moderator"],
            ..World::default()
        };
        let direct = World {
            t: RoomType::Direct,
            ..World::default()
        };
        let archived = World {
            room: json!({"archived": true}),
            ..World::default()
        };
        let muted = World {
            room: json!({"muted": ["me"]}),
            ..World::default()
        };
        let react_ro = World {
            room: json!({"ro": true, "reactWhenReadOnly": true}),
            ..World::default()
        };
        const BASE: [(&str, &[&str]); 3] = [
            ("delete-own-message", &["user"]),
            ("edit-message", &["moderator"]),
            ("delete-message", &["moderator"]),
        ];
        let with = |p: (&'static str, &'static [&'static str])| {
            let mut v = BASE.to_vec();
            v.push(p);
            v
        };
        let post_ro_perms = with(("post-readonly", &["user"]));
        let post_ro = World {
            room: json!({"ro": true}),
            perms: &post_ro_perms,
            ..World::default()
        };
        let limits = [
            ("Message_AllowEditing_BlockEditInMinutes", json!(10)),
            ("Message_AllowDeleting_BlockDeleteInMinutes", json!(10)),
        ];
        let bypass_perms = with(("bypass-time-limit-edit-and-delete", &["user"]));
        let bypass = World {
            settings: &limits,
            perms: &bypass_perms,
            ..World::default()
        };
        let force_perms = with(("force-delete-message", &["user"]));
        let force = World {
            settings: &limits,
            perms: &force_perms,
            ..World::default()
        };
        let long_site = [(
            "Site_Url",
            json!(format!("https://{}.example", "s".repeat(9000))),
        )];
        let no_link = World {
            settings: &long_site,
            ..World::default()
        };
        let marks_settings = [
            ("Message_AllowPinning", json!(true)),
            ("Message_AllowStarring", json!(true)),
        ];
        let marks_perms = with(("pin-message", &["user"]));
        let marks_world = |t: RoomType, room: Value| World {
            t,
            room,
            settings: &marks_settings,
            perms: &marks_perms,
            ..World::default()
        };
        let marks = marks_world(RoomType::Channel, json!({}));
        let omnichannel = marks_world(RoomType::Livechat, json!({}));
        let marks_encrypted = marks_world(RoomType::Private, json!({"encrypted": true}));
        let marked = msg(
            "m8",
            "bob",
            json!({"pinned": true, "starred": [{"_id": "x"}, {"_id": "me"}]}),
        );
        let mut cut_star = msg("m9", "bob", json!({"starred": [{"_id": "x"}]}));
        cut_star.bounded.starred_total = Some(30_000);
        let reply = msg("m10", "bob", json!({"tmid": "m2"}));
        let cases: Vec<(&str, &World<'_>, &Message, Vec<MessageAction>)> = vec![
            (
                "own",
                &plain,
                &mine,
                vec![
                    React,
                    ReplyInThread,
                    Quote,
                    CopyLink,
                    Forward,
                    Edit,
                    Follow,
                    Delete,
                ],
            ),
            (
                "theirs",
                &plain,
                &theirs,
                vec![
                    React,
                    ReplyInThread,
                    Quote,
                    CopyLink,
                    Forward,
                    MarkUnread,
                    Follow,
                    Report,
                    ReportUser,
                ],
            ),
            (
                "moderator",
                &moderator,
                &theirs,
                vec![
                    React,
                    ReplyInThread,
                    Quote,
                    CopyLink,
                    Forward,
                    Edit,
                    MarkUnread,
                    Follow,
                    Report,
                    ReportUser,
                    Delete,
                ],
            ),
            (
                "reacted",
                &plain,
                &reacted,
                vec![
                    React,
                    ReplyInThread,
                    Quote,
                    Reactions,
                    CopyLink,
                    Forward,
                    MarkUnread,
                    Follow,
                    Report,
                    ReportUser,
                ],
            ),
            (
                "read-only",
                &read_only,
                &mine,
                vec![CopyLink, Forward, Follow],
            ),
            (
                "encrypted room",
                &encrypted,
                &mine,
                vec![React, ReplyInThread, CopyLink, Forward, Follow, Delete],
            ),
            (
                "encrypted message",
                &encrypted,
                &e2e,
                vec![React, ReplyInThread, Follow, Delete],
            ),
            ("system", &plain, &system, vec![]),
            (
                "over the limit",
                &plain,
                &long,
                vec![
                    React,
                    ReplyInThread,
                    Quote,
                    CopyLink,
                    Forward,
                    Follow,
                    Delete,
                ],
            ),
            (
                "past the limits",
                &limited,
                &old,
                vec![React, ReplyInThread, Quote, CopyLink, Forward, Follow],
            ),
            (
                "in the limits",
                &limited,
                &mine,
                vec![
                    React,
                    ReplyInThread,
                    Quote,
                    CopyLink,
                    Forward,
                    Edit,
                    Follow,
                    Delete,
                ],
            ),
            (
                "no editing",
                &no_editing,
                &mine,
                vec![
                    React,
                    ReplyInThread,
                    Quote,
                    CopyLink,
                    Forward,
                    Follow,
                    Delete,
                ],
            ),
            (
                "moderator, no editing",
                &mod_no_editing,
                &theirs,
                vec![
                    React,
                    ReplyInThread,
                    Quote,
                    CopyLink,
                    Forward,
                    Edit,
                    MarkUnread,
                    Follow,
                    Report,
                    ReportUser,
                    Delete,
                ],
            ),
            (
                "direct message",
                &direct,
                &mine,
                vec![
                    React,
                    ReplyInThread,
                    Quote,
                    CopyLink,
                    Forward,
                    Edit,
                    Follow,
                    Delete,
                ],
            ),
            (
                "archived",
                &archived,
                &mine,
                vec![React, CopyLink, Forward, Follow, Delete],
            ),
            (
                "archived, theirs",
                &archived,
                &reacted,
                vec![
                    React, Reactions, CopyLink, Forward, MarkUnread, Follow, Report, ReportUser,
                ],
            ),
            (
                "muted",
                &muted,
                &mine,
                vec![CopyLink, Forward, Follow, Delete],
            ),
            (
                "muted, theirs",
                &muted,
                &reacted,
                vec![
                    Reactions, CopyLink, Forward, MarkUnread, Follow, Report, ReportUser,
                ],
            ),
            (
                "react when read-only",
                &react_ro,
                &mine,
                vec![React, CopyLink, Forward, Follow],
            ),
            (
                "post-readonly",
                &post_ro,
                &mine,
                vec![
                    React,
                    ReplyInThread,
                    Quote,
                    CopyLink,
                    Forward,
                    Edit,
                    Follow,
                    Delete,
                ],
            ),
            (
                "bypassing the limits",
                &bypass,
                &old,
                vec![
                    React,
                    ReplyInThread,
                    Quote,
                    CopyLink,
                    Forward,
                    Edit,
                    Follow,
                    Delete,
                ],
            ),
            (
                "force-delete past the limit",
                &force,
                &old,
                vec![
                    React,
                    ReplyInThread,
                    Quote,
                    CopyLink,
                    Forward,
                    Follow,
                    Delete,
                ],
            ),
            (
                "no link",
                &no_link,
                &mine,
                vec![React, ReplyInThread, Edit, Follow, Delete],
            ),
            (
                "pinning and starring, own",
                &marks,
                &mine,
                vec![
                    React,
                    ReplyInThread,
                    Quote,
                    CopyLink,
                    Forward,
                    Edit,
                    Pin,
                    Star,
                    Follow,
                    Delete,
                ],
            ),
            (
                "pinned and starred, theirs",
                &marks,
                &marked,
                vec![
                    React,
                    ReplyInThread,
                    Quote,
                    CopyLink,
                    Forward,
                    Unpin,
                    Unstar,
                    MarkUnread,
                    Follow,
                    Report,
                    ReportUser,
                ],
            ),
            (
                "starred by more than are kept",
                &marks,
                &cut_star,
                vec![
                    React,
                    ReplyInThread,
                    Quote,
                    CopyLink,
                    Forward,
                    Pin,
                    Star,
                    Unstar,
                    MarkUnread,
                    Follow,
                    Report,
                    ReportUser,
                ],
            ),
            (
                "a thread reply",
                &marks,
                &reply,
                vec![
                    React, Quote, CopyLink, Forward, Pin, Star, MarkUnread, Follow, Report,
                    ReportUser,
                ],
            ),
            (
                "omnichannel",
                &omnichannel,
                &theirs,
                vec![React, Quote, CopyLink, Pin, Star],
            ),
            (
                "encrypted message, pinning and starring",
                &marks_encrypted,
                &e2e,
                vec![React, ReplyInThread, Pin, Star, Follow, Delete],
            ),
        ];
        for (name, world, m, want) in cases {
            let w = ws(world);
            let got = listed(&w, &url(), m, now(), &Default::default());
            assert_eq!(got, want, "{name}");
            let mut desk = desktop(&w, m);
            let writable = !matches!(outgoing::mode(&w, "r1"), Mode::Blocked);
            let has_link = link(&w, &url(), "r1", &m.id).is_some();
            desk.retain(|a| match a {
                Quote => writable && has_link,
                CopyLink | Forward => has_link,
                ReplyInThread | Follow | Unfollow => world.t != RoomType::Livechat,
                Edit => source_fits(&w, m).is_ok(),
                _ => true,
            });
            assert_eq!(got, desk, "{name}: the desktop's list");
        }
    }

    /// A local HTTP server answering every request with `body` (JSON).
    async fn stub_server(body: String) -> ServerUrl {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let body = body.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 4096];
                    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                        match sock.read(&mut chunk).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => buf.extend_from_slice(&chunk[..n]),
                        }
                    }
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });
        ServerUrl::parse(&format!("http://127.0.0.1:{port}")).unwrap()
    }

    /// A ready manager (the interop key pair, cached) holding a key for each
    /// of the encrypted groups `rids`.
    async fn ready_manager(rids: &[&str]) -> rustket_core::e2e::E2eManager {
        use rocketchat::e2e::{RoomKey, UserPublicKey};
        use rustket_core::e2e::{E2eConfig, E2eManager, E2eSettings};
        use rustket_core::secrets::SecretStore as _;
        let path = format!(
            "{}/../rocketchat/tests/fixtures/e2e/keychain_pwdv2web.json",
            env!("CARGO_MANIFEST_DIR")
        );
        let kc: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let body = json!({"public_key": kc["public_key"], "private_key": kc["persisted"],
            "success": true});
        let server = stub_server(body.to_string()).await;
        let tls = rocketchat::TlsConfig::new().build().unwrap();
        let store = std::sync::Arc::new(rustket_core::secrets::MemoryStore::new());
        let sid = rustket_core::ServerId("s-actions".into());
        store
            .set(
                &rustket_core::e2e::private_key_secret(&sid, "me"),
                kc["private_key"].as_str().unwrap(),
            )
            .unwrap();
        let mgr = E2eManager::new(
            RestClient::new(server, &tls).unwrap(),
            store,
            &sid,
            "me",
            E2eSettings {
                enabled: true,
                ..Default::default()
            },
            E2eConfig {
                auto_distribution: false,
                ..Default::default()
            },
        );
        mgr.start().await.unwrap();
        let public = UserPublicKey::from_jwk_str(kc["public_key"].as_str().unwrap()).unwrap();
        for rid in rids {
            let key = RoomKey::generate();
            mgr.update_room(&Room {
                id: (*rid).into(),
                t: RoomType::Private,
                encrypted: Some(true),
                e2e_key_id: Some(key.kid.clone()),
                ..Default::default()
            })
            .await;
            mgr.update_subscription(&Subscription {
                id: format!("sub-{rid}"),
                rid: (*rid).into(),
                t: RoomType::Private,
                e2e_key: Some(key.wrap_for(&public).unwrap()),
                ..Default::default()
            })
            .await;
            assert!(mgr.can_encrypt(rid));
        }
        mgr
    }

    /// An encrypted message is edited only in the room it belongs to: a
    /// copy whose `rid` names another room is `Unavailable`, also when both
    /// rooms are encrypted with a key ready (the listing agrees with the
    /// core's `prepare_edit`, which checks the same).
    #[test]
    fn an_encrypted_message_of_another_room_is_not_edited() {
        use rustket_core::workspace::Change;
        let rt = crate::runtime::runtime().unwrap();
        let mgr = rt.block_on(ready_manager(&["ra", "rb"]));
        let mut w = Workspace::new();
        w.apply_setting(
            Change::Updated,
            Setting {
                id: "E2E_Enable".into(),
                value: json!(true),
                ..Default::default()
            },
        );
        for rid in ["ra", "rb"] {
            w.apply_room(
                Change::Inserted,
                Room {
                    id: rid.into(),
                    t: RoomType::Private,
                    encrypted: Some(true),
                    ..Default::default()
                },
            );
        }
        w.set_e2e(Some(mgr.clone()));
        let out = outgoing::encrypt_text(&mgr, "ra", "mine", &|_| false).unwrap();
        let m = Message {
            id: "m".into(),
            rid: "ra".into(),
            t: Some("e2e".into()),
            content: Some(out.content),
            ..Default::default()
        };
        assert!(edit_encryption(&w, "ra", &m, true).is_none());
        assert!(matches!(
            edit_encryption(&w, "rb", &m, true),
            Some(outgoing::EditRefusal::Unavailable)
        ));
        assert!(matches!(
            outgoing::prepare_edit(&w, "rb", &m, "x", true),
            Some(Err(outgoing::EditRefusal::Unavailable))
        ));
        mgr.stop();
    }

    /// `RoomEncryption.sending` says what a send would do: `Encrypted` in a
    /// keyed room the user may post in, `Off` once the room refuses the
    /// user's posts (read-only), whatever its key.
    #[test]
    fn sending_is_off_where_the_user_may_not_post() {
        use crate::dto::encryption::{SendEncryption, room};
        use rustket_core::workspace::Change;
        let rt = crate::runtime::runtime().unwrap();
        let mgr = rt.block_on(ready_manager(&["ra"]));
        let mut w = Workspace::new();
        w.apply_setting(
            Change::Updated,
            Setting {
                id: "E2E_Enable".into(),
                value: json!(true),
                ..Default::default()
            },
        );
        let keyed = |ro: bool| Room {
            id: "ra".into(),
            t: RoomType::Private,
            encrypted: Some(true),
            ro: Some(ro),
            ..Default::default()
        };
        w.apply_room(Change::Inserted, keyed(false));
        w.apply_subscription(
            Change::Inserted,
            Subscription {
                id: "sub-ra".into(),
                rid: "ra".into(),
                t: RoomType::Private,
                open: true,
                ..Default::default()
            },
        );
        w.set_e2e(Some(mgr.clone()));
        assert_eq!(room(&w, "ra").sending, SendEncryption::Encrypted);
        w.apply_room(Change::Updated, keyed(true));
        assert!(permissions::post_block(&w, "ra").is_some());
        assert_eq!(room(&w, "ra").sending, SendEncryption::Off);
        mgr.stop();
    }

    /// What an edit replaces is the core's rule (`edit_source_follows_the_server`
    /// there): a file's caption when the message has one, otherwise `msg`.
    #[test]
    fn edit_sources_follow_the_server() {
        let both = msg(
            "m2",
            "me",
            json!({"msg": "visible", "attachments": [{"description": "hidden"}]}),
        );
        assert_eq!(source(&both), "hidden");
        let plain = msg("m4", "me", json!({"attachments": [{"title": "t"}]}));
        assert_eq!(source(&plain), "hello");
    }

    /// The limit in UTF-16 units, decided by the bytes where they can
    /// decide it; a source over 256 KiB names the smaller limit; a caption
    /// is measured, not `msg`.
    #[test]
    fn edit_source_limits() {
        let ten = [("Message_MaxAllowedSize", json!(10))];
        let million = [("Message_MaxAllowedSize", json!(1_000_000))];
        let limit = |settings| {
            ws(&World {
                settings,
                ..World::default()
            })
        };
        let fits =
            |w: &Workspace, text: &str| source_fits(w, &msg("m1", "me", json!({"msg": text})));
        let w = limit(&ten);
        assert!(fits(&w, &"x".repeat(10)).is_ok());
        assert!(fits(&w, &"x".repeat(11)).is_err());
        assert!(fits(&w, &"é".repeat(10)).is_ok());
        assert!(fits(&w, &"€".repeat(10)).is_ok());
        assert!(fits(&w, &"€".repeat(11)).is_err());
        assert!(fits(&w, &"😀".repeat(5)).is_ok());
        assert!(fits(&w, &"😀".repeat(6)).is_err());
        let w = limit(&million);
        assert_eq!(
            fits(&w, &"x".repeat(300_000)),
            Err(FfiError::MessageTooLong {
                max: MAX_TEXT_WEIGHT as u32
            })
        );
        let w = limit(&ten);
        let caption = msg(
            "m1",
            "me",
            json!({"msg": "", "attachments": [{"description": "x".repeat(11)}]}),
        );
        assert!(source_fits(&w, &caption).is_err());
    }

    /// A message the core shortened (its text, its decrypted payload, or a
    /// text of a first attachment that has a caption) is never edited: Edit
    /// is not listed, and an edit or its source is refused, so the kept
    /// beginning is never saved over the original.
    #[test]
    fn cut_messages_are_never_edited() {
        let w = ws(&World::default());
        let whole = msg("m1", "me", json!({}));
        assert!(
            listed(&w, &url(), &whole, now(), &Default::default()).contains(&MessageAction::Edit)
        );
        assert_eq!(may_edit(&w, "r1", &whole, now(), true), Ok(()));
        let mut text = msg("m1", "me", json!({}));
        text.bounded.text_cut = Some(3 << 20);
        let mut pruned = msg("m1", "me", json!({}));
        pruned.bounded.payload_pruned = true;
        let mut caption = msg(
            "m1",
            "me",
            json!({"msg": "", "attachments": [{"description": "the kept beginning"}]}),
        );
        caption.bounded.cut_attachments = vec![0];
        for m in [&text, &pruned, &caption] {
            assert!(permissions::bound_edit_refusal(m).is_some());
            let list = listed(&w, &url(), m, now(), &Default::default());
            assert!(!list.contains(&MessageAction::Edit), "{:?}", m.bounded);
            assert!(list.contains(&MessageAction::Delete), "{:?}", m.bounded);
            assert_eq!(
                may_edit(&w, "r1", m, now(), true),
                Err(refused(Refusal::NotAllowed)),
                "{:?}",
                m.bounded
            );
        }
    }

    /// The reasons behind the list, as the calls refuse.
    #[test]
    fn permission_blocks_map_to_refusals() {
        let refusal = |b| match blocked(b) {
            FfiError::Refused { refusal } => refusal,
            other => panic!("{other:?}"),
        };
        assert_eq!(refusal(ActionBlock::TooLate), Refusal::MessageLocked);
        assert_eq!(refusal(ActionBlock::NotPermitted), Refusal::NotAllowed);
        assert_eq!(refusal(ActionBlock::System), Refusal::NotAllowed);
        assert_eq!(refusal(ActionBlock::Pending), Refusal::NotSent);
        assert_eq!(
            refusal(ActionBlock::NotSubscribed),
            Refusal::RoomNotWritable
        );
        let ro = World {
            room: json!({"ro": true}),
            ..World::default()
        };
        let w = ws(&ro);
        let mine = msg("m1", "me", json!({}));
        assert!(matches!(
            permissions::edit_block(&w, &mine, now()),
            Some(ActionBlock::Room(_))
        ));
        assert!(matches!(
            permissions::delete_block(&w, &mine, now()),
            Some(ActionBlock::Room(_))
        ));
        assert!(matches!(
            permissions::react_block(&w, "r1"),
            Some(ActionBlock::Room(_))
        ));
        let limited = World {
            settings: &[("Message_AllowEditing_BlockEditInMinutes", json!(1))],
            ..World::default()
        };
        assert_eq!(
            permissions::edit_block(&ws(&limited), &mine, now()),
            Some(ActionBlock::TooLate)
        );
        let theirs = msg("m2", "bob", json!({}));
        assert_eq!(
            permissions::edit_block(&ws(&World::default()), &theirs, now()),
            Some(ActionBlock::NotPermitted)
        );
    }

    /// Links equal the desktop's (`compose::message_link`) for a channel, a
    /// private room, a direct message and a thread reply; a room name over
    /// 255 bytes is replaced by the id, overlong ids give none.
    #[test]
    fn links_are_the_desktops() {
        for t in [RoomType::Channel, RoomType::Private, RoomType::Direct] {
            let w = ws(&World {
                t,
                ..World::default()
            });
            for id in ["m1", "reply-1"] {
                assert_eq!(
                    link(&w, &url(), "r1", id),
                    Some(compose::message_link(&w, &url(), "r1", id)),
                    "{t:?}"
                );
            }
        }
        let w = ws(&World::default());
        assert_eq!(
            link(&w, &url(), "r1", "m1").unwrap(),
            "https://chat.example.com/channel/dev-team?msg=m1"
        );
        let long = "n".repeat(256);
        let w = ws(&World {
            name: &long,
            ..World::default()
        });
        assert_eq!(
            link(&w, &url(), "r1", "m1").unwrap(),
            "https://chat.example.com/channel/r1?msg=m1"
        );
        assert_eq!(link(&w, &url(), "r1", &"i".repeat(256)), None);
        assert_eq!(link(&w, &url(), &"r".repeat(256), "m1"), None);
        let w = ws(&World {
            settings: &[(
                "Site_Url",
                json!(format!("https://{}.example", "s".repeat(9000))),
            )],
            ..World::default()
        });
        assert_eq!(link(&w, &url(), "r1", "m1"), None);
    }

    /// Follow and Unfollow by the user's state: Unfollow for a follower,
    /// both when the followers were cut and the user is not in the kept
    /// tail, neither for a reply whose thread id is over 255 bytes nor in an
    /// omnichannel room.
    #[test]
    fn follow_offers_by_state() {
        use MessageAction::*;
        let w = ws(&World::default());
        let follows = |w: &Workspace, m: &Message| {
            listed(w, &url(), m, now(), &Default::default())
                .into_iter()
                .filter(|a| matches!(a, Follow | Unfollow))
                .collect::<Vec<_>>()
        };
        assert_eq!(follows(&w, &msg("m1", "bob", json!({}))), [Follow]);
        let followed = msg("m1", "bob", json!({"tcount": 1, "replies": ["bob", "me"]}));
        assert_eq!(follows(&w, &followed), [Unfollow]);
        let mut cut = msg("m1", "bob", json!({"tcount": 1, "replies": ["bob"]}));
        cut.bounded.replies_total = Some(30_000);
        assert_eq!(follows(&w, &cut), [Follow, Unfollow]);
        // The core refuses such a record; built here past its gate.
        let mut long = msg("m2", "bob", json!({}));
        long.tmid = Some("t".repeat(300));
        assert_eq!(follows(&w, &long), []);
        let live = ws(&World {
            t: RoomType::Livechat,
            ..World::default()
        });
        assert_eq!(follows(&live, &msg("m1", "bob", json!({}))), []);
    }

    /// The patch of a follow is the server's `$addToSet` / `$pull`: added
    /// once, every occurrence removed; a cut list's count moves only for an
    /// unfollow of a user its tail held.
    #[test]
    fn follow_patch_is_the_servers_change() {
        let ids = |m: &Message| m.replies.clone().unwrap_or_default();
        let mut m = msg("p", "bob", json!({"replies": ["bob", "me", "me"]}));
        assert!(!follow_patch(&mut m, "me", true));
        assert!(follow_patch(&mut m, "me", false));
        assert_eq!(ids(&m), ["bob"]);
        assert!(!follow_patch(&mut m, "me", false));
        assert!(follow_patch(&mut m, "me", true));
        assert_eq!(ids(&m), ["bob", "me"]);
        let mut none = msg("p", "bob", json!({}));
        assert!(follow_patch(&mut none, "me", true));
        assert_eq!(ids(&none), ["me"]);
        let mut cut = msg("p", "bob", json!({"replies": ["bob"]}));
        cut.bounded.replies_total = Some(30_000);
        assert!(follow_patch(&mut cut, "me", true));
        assert_eq!(cut.bounded.replies_total, Some(30_000));
        assert_eq!(own_state::follow(&cut, Some("me")), OwnState::Yes);
        assert!(follow_patch(&mut cut, "me", false));
        assert_eq!(cut.bounded.replies_total, Some(29_999));
        assert_eq!(own_state::follow(&cut, Some("me")), OwnState::Unknown);
    }

    /// A reaction is a key the message carries as given, a Unicode emoji as
    /// the picker sends it, or a known name as the server stores it.
    #[test]
    fn reaction_keys() {
        let w = ws(&World::default());
        let m = msg(
            "m1",
            "bob",
            json!({"reactions": {":+1:": {"usernames": ["bob"]}, ":gone_custom:": {"usernames": ["bob"]}}}),
        );
        let key = |r: &str| reaction_key(&w, &m, r);
        assert_eq!(key(":+1:").as_deref(), Some(":+1:"));
        assert_eq!(key(":gone_custom:").as_deref(), Some(":gone_custom:"));
        assert_eq!(key("gone_custom").as_deref(), Some(":gone_custom:"));
        assert_eq!(key("👍").as_deref(), Some(":thumbsup:"));
        assert_eq!(key("thumbsup").as_deref(), Some(":thumbsup:"));
        assert_eq!(key(":smile:").as_deref(), Some(":smile:"));
        assert_eq!(key("no_such_emoji"), None);
        assert_eq!(key(""), None);
        assert_eq!(key("::"), None);
        assert_eq!(key(&format!(":{}:", "x".repeat(300))), None);
    }
}
