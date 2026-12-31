//! Links to messages, as the desktop opens them (`open_room_url`,
//! `focus_message`): `Account.link_target` says whether an `https` link is
//! a permalink of the account's server and what it opens, and
//! `Room.locate` where a message of the room is shown (its thread, its
//! time), for `Room.reveal`. `Room.thread_is_gone` asks for a thread's first
//! message as `locate` does, by another rule.
//!
//! All are reads: they change no state. `link_target` asks nothing (the
//! core's permalink rule against the workspace) and never decides a sign-in
//! link (`handle_url`, the core's `deeplink::decide`). `locate` asks the
//! server for the message (`chat.getMessage`, what the desktop fetches for a
//! permalink) in the caller's `runtime::run`: a Kotlin cancellation stops
//! the request. A link, an address and a message id reach no log line and
//! no error text.

use rustket_core::deeplink;

use super::*;
use crate::dto::attachment::{self, AttachmentContext};
use crate::dto::find::RoomTarget;
use crate::dto::rich::{MAX_URL_LEN, RichContext};
use crate::dto::search::{LinkTarget, MessagePlace};

/// `Account.link_target(url)`: the room and message a permalink of this
/// account's server names, by the desktop's rule. `None` when signed out,
/// before the first load, for a `url` over [`MAX_URL_LEN`] (not parsed), a
/// link that is no permalink of the server's address or `Site_Url`, and a
/// room the account does not have unless the path names a channel or
/// private group (opened by name, as a preview).
pub(super) fn link_target(actor: &Actor, url: &str) -> Option<LinkTarget> {
    if url.len() > MAX_URL_LEN || !actor.is_signed_in() || actor.ws.last_sync().is_none() {
        return None;
    }
    let site = actor.ws.settings().str("Site_Url");
    let path = deeplink::permalink_path(url, &actor.url, site)?;
    let message_id = deeplink::message_id_from_path(&path)?;
    let (kind, segment) = deeplink::room_name_from_path(&path)?;
    let name = deeplink::percent_decode(segment);
    let target = match deeplink::find_room(&actor.ws, kind, &name) {
        Some(rid) => RoomTarget::Room { rid },
        None => crate::links::named_target(kind, &name)?,
    };
    Some(LinkTarget { target, message_id })
}

/// `Room.quote_target` on handle `handle`: the room and message the quote
/// of `quoted` in the row `message_id` of the handle's timeline names (on a
/// thread's handle also its parent's row), resolved from the quote's own
/// link by [`link_target`]. `None` when the row or the quote is not there,
/// the link is no message link of this server, or it names this room.
pub(super) fn quote_target(
    actor: &Actor,
    handle: u64,
    message_id: &str,
    quoted: &str,
) -> Result<Option<LinkTarget>, FfiError> {
    let (rid, kind) = handle_of(actor, handle)?;
    let own = match &kind {
        HandleKind::Room => actor.ws.timeline(&rid),
        HandleKind::Thread(tmid) => actor.ws.thread(tmid),
    };
    let item = own
        .and_then(|t| t.get(message_id))
        .map(|i| &i.message)
        .or_else(|| match &kind {
            // The parent row the thread's snapshot shows, then the room's.
            HandleKind::Thread(tmid) if tmid == message_id => {
                own.and_then(|t| t.parent()).or_else(|| {
                    actor
                        .ws
                        .timeline(&rid)
                        .and_then(|t| t.get(message_id))
                        .map(|i| &i.message)
                })
            }
            _ => None,
        });
    let Some(m) = item else {
        return Ok(None);
    };
    if !crate::dto::timeline::shows_text(&actor.e2e.shown, m) {
        return Ok(None);
    }
    let cx = AttachmentContext {
        url: &actor.url,
        site: actor.ws.settings().str("Site_Url"),
        // Names do not matter here: no text is built.
        rich: RichContext {
            emoji: actor.ws.emoji(),
            url: &actor.url,
            site: actor.ws.settings().str("Site_Url"),
            real_names: false,
        },
        decrypted: false,
    };
    let Some(link) = attachment::quote_link(m, &cx, quoted) else {
        return Ok(None);
    };
    Ok(link_target(actor, link)
        .filter(|t| !matches!(&t.target, RoomTarget::Room { rid: r } if *r == rid)))
}

/// What the actor answers `Room.locate`.
pub(crate) enum LocateStep {
    /// The room's loaded timeline holds the message: no request.
    Answer(MessagePlace),
    /// Ask the server for it in this room with this client.
    Ask(String, RestClient),
}

/// `Room.locate(id)` on handle `handle`: the refusals, then the answer from
/// the room's loaded timeline when it holds the message (as the desktop's
/// `focus_message` looks there first), else the room and the client to
/// ask with.
pub(super) fn locate_step(actor: &Actor, handle: u64, id: &str) -> Result<LocateStep, FfiError> {
    if !actor.is_signed_in() {
        return Err(FfiError::NotSignedIn);
    }
    let (rid, _) = handle_of(actor, handle)?;
    let loaded = actor
        .ws
        .timeline(&rid)
        .and_then(|t| t.get(id))
        .map(|i| i.message.clone());
    if let Some(m) = loaded {
        return located(&rid, id, Ok(m)).map(LocateStep::Answer);
    }
    actor.check_cleartext()?;
    let rest = actor.rest.clone().ok_or(FfiError::NotConnected)?;
    Ok(LocateStep::Ask(rid, rest))
}

/// The answer of `Room.locate` in room `rid` from the server's answer: a
/// reply with `tmid` is shown in its thread (the desktop's `show_message`,
/// also for a reply sent to the room as well), anything else in the
/// room's timeline. A message of another room, another message than `id`
/// (a server that answers about another one), a removed one (`rm`), one
/// without a time and a thread id over [`MAX_ID_LEN`] are `MessageGone`. An
/// empty thread id, or the message's own, is no thread.
pub(crate) fn located(
    rid: &str,
    id: &str,
    found: Result<Message, rocketchat::Error>,
) -> Result<MessagePlace, FfiError> {
    let gone = || FfiError::Refused {
        refusal: Refusal::MessageGone,
    };
    let m = found.map_err(|e| error_of(&e))?;
    if m.id != id || m.rid != rid || m.t.as_deref() == Some("rm") || m.ts.is_none() {
        return Err(gone());
    }
    let thread_id = m.tmid.filter(|t| !t.is_empty() && *t != m.id);
    if thread_id.as_ref().is_some_and(|t| t.len() > MAX_ID_LEN) {
        return Err(gone());
    }
    Ok(MessagePlace {
        thread_id,
        ts_ms: m.ts.map_or(0, |d| d.timestamp_millis()),
    })
}

/// `Room.thread_is_gone(tmid)` on handle `handle`: the refusals of `locate`,
/// then `None` when the account holds the thread's first message ([`holds`]),
/// else the room and the client to ask with.
pub(super) fn thread_gone_step(
    actor: &Actor,
    handle: u64,
    tmid: &str,
) -> Result<Option<(String, RestClient)>, FfiError> {
    if !actor.is_signed_in() {
        return Err(FfiError::NotSignedIn);
    }
    let (rid, _) = handle_of(actor, handle)?;
    if holds(actor, &rid, tmid) {
        return Ok(None);
    }
    actor.check_cleartext()?;
    let rest = actor.rest.clone().ok_or(FfiError::NotConnected)?;
    Ok(Some((rid, rest)))
}

/// Whether the timeline of room `rid` or an open thread of it holds message
/// `id` as the server's, removed (`rm`) or not. Saved rows do not count: the
/// message may have been deleted since.
fn holds(actor: &Actor, rid: &str, id: &str) -> bool {
    let threads = actor.rooms.rooms.get(rid).map(|r| &r.threads);
    let threads = threads.into_iter().flat_map(BTreeMap::keys);
    threads
        .filter_map(|t| actor.ws.thread(t))
        .chain(actor.ws.timeline(rid))
        .filter(|t| t.rid() == rid && !t.has_seeded())
        .any(|t| {
            t.parent().is_some_and(|p| p.id == id)
                || t.get(id)
                    .is_some_and(|i| matches!(i.state, DeliveryState::Sent))
        })
}

/// The answer of `Room.thread_is_gone` in room `rid` from the server's
/// answer, by the rule of `Account.open_thread` ([`is_message_gone`]): gone
/// only when there is no such message or it stands in another room. A removed
/// one (`rm`) keeps its replies and takes new ones. An answer about another
/// message, or of no room, says nothing.
pub(crate) fn thread_gone(
    rid: &str,
    tmid: &str,
    found: Result<Message, rocketchat::Error>,
) -> Result<bool, FfiError> {
    match found {
        Err(e) if is_message_gone(&e) => Ok(true),
        Err(e) => Err(FfiError::of_action(&e)),
        Ok(m) if m.id != tmid || m.rid.is_empty() => Err(FfiError::Server {
            reason: "the server answered about another message".into(),
        }),
        Ok(m) => Ok(m.rid != rid),
    }
}

/// The error of a `chat.getMessage` request. Rocket.Chat 8.9.1 answers a
/// missing message with its bare failure (400, no code) and a room the user
/// may not read with `error-not-allowed`: both are `MessageGone`, never
/// with the server's text. The rest as for the other actions (`RateLimited`
/// with its wait).
fn error_of(e: &rocketchat::Error) -> FfiError {
    let gone = FfiError::Refused {
        refusal: Refusal::MessageGone,
    };
    match e {
        rocketchat::Error::Api {
            status: 400,
            error: None,
            error_type: None,
            message: None,
            ..
        } => gone,
        rocketchat::Error::Api { status: 400, .. }
            if e.api_error_code() == Some("error-not-allowed") =>
        {
            gone
        }
        _ => match FfiError::of_action(e) {
            FfiError::Refused {
                refusal: Refusal::NotAllowed,
            } => gone,
            other => other,
        },
    }
}

#[uniffi::export]
impl Account {
    /// Whether `url` (a link the user tapped in a message) is a permalink of
    /// a message of this account's server, and what it opens, by the
    /// desktop's rule: a link on the server's address or its `Site_Url`
    /// whose path is `channel/`, `group/`, `direct/` or `live/` and a room,
    /// with a `msg` parameter. The room is `RoomTarget::Room` when the account has
    /// it (by id, a direct room by the user name, others by their own name,
    /// never by a shown one), otherwise `RoomTarget::Name` for a
    /// `channel` or `group` path (`open_target` opens it as a preview where
    /// the server lets the user see it). Open the target, then ask
    /// `Room.locate(message_id)` and `Room.reveal` on the right handle.
    /// `None` (open the link in the browser): another host, another path, no
    /// `msg`, a `direct` path of a room the account does not have, a link
    /// longer than 8 KiB (not read), signed out or before the account's first
    /// load. Asks the server nothing and changes nothing; never a sign-in
    /// link (`Rustket.handle_url` decides those). The link reaches no log
    /// line.
    pub async fn link_target(&self, url: String) -> Option<LinkTarget> {
        if url.len() > MAX_URL_LEN {
            return None;
        }
        self.ask(|reply| Cmd::Room(RoomCmd::LinkTarget { url, reply }))
            .await
            .ok()
            .flatten()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn api(status: u16, error: Option<&str>) -> rocketchat::Error {
        rocketchat::Error::Api {
            status,
            error: error.map(str::to_owned),
            error_type: None,
            message: error.map(|_| "Not allowed [error-not-allowed]".to_owned()),
            details: None,
        }
    }

    fn message(rid: &str, extra: serde_json::Value) -> Message {
        let mut v = serde_json::json!({
            "_id": "m1", "rid": rid, "msg": "x",
            "ts": "2026-12-15T10:00:00.000Z",
            "u": {"_id": "u1", "username": "bob"}
        });
        if let (Some(o), Some(e)) = (v.as_object_mut(), extra.as_object()) {
            o.extend(e.clone());
        }
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn errors_are_gone_without_the_servers_text() {
        let gone = FfiError::Refused {
            refusal: Refusal::MessageGone,
        };
        assert_eq!(error_of(&api(400, None)), gone);
        assert_eq!(error_of(&api(400, Some("error-not-allowed"))), gone);
        assert_eq!(error_of(&api(403, None)), gone);
    }

    #[test]
    fn places() {
        let ts = 1_797_328_800_000;
        let place = located("r1", "m1", Ok(message("r1", serde_json::json!({})))).unwrap();
        assert_eq!((place.thread_id, place.ts_ms), (None, ts));
        let reply = message("r1", serde_json::json!({"tmid": "p1", "tshow": true}));
        let place = located("r1", "m1", Ok(reply)).unwrap();
        assert_eq!(place.thread_id.as_deref(), Some("p1"));
        let gone = |m| {
            matches!(
                located("r1", "m1", Ok(m)),
                Err(FfiError::Refused {
                    refusal: Refusal::MessageGone
                })
            )
        };
        assert!(gone(message("r2", serde_json::json!({}))));
        assert!(gone(message("r1", serde_json::json!({"_id": "m2"}))));
        let own = message("r1", serde_json::json!({"tmid": "m1"}));
        assert_eq!(located("r1", "m1", Ok(own)).unwrap().thread_id, None);
        let empty = message("r1", serde_json::json!({"tmid": ""}));
        assert_eq!(located("r1", "m1", Ok(empty)).unwrap().thread_id, None);
        assert!(gone(message("r1", serde_json::json!({"t": "rm"}))));
        // The protocol crate refuses such a message already; built by hand.
        let mut long = message("r1", serde_json::json!({}));
        long.tmid = Some("p".repeat(MAX_ID_LEN + 1));
        assert!(gone(long));
    }

    /// Catches: a removed first message, a refused access or an answer that
    /// names no room taken for a thread that is gone.
    #[test]
    fn a_thread_is_gone_only_by_the_servers_word() {
        let none = serde_json::json!({});
        assert_eq!(thread_gone("r1", "m1", Err(api(400, None))), Ok(true));
        assert_eq!(
            thread_gone("r1", "m1", Ok(message("r2", none.clone()))),
            Ok(true)
        );
        assert_eq!(
            thread_gone("r1", "m1", Ok(message("r1", none.clone()))),
            Ok(false)
        );
        let removed = message("r1", serde_json::json!({"t": "rm"}));
        assert_eq!(thread_gone("r1", "m1", Ok(removed)), Ok(false));
        let says_nothing = [
            Err(api(400, Some("error-not-allowed"))),
            Err(api(403, None)),
            Err(api(403, Some("x"))),
            Err(api(500, None)),
            Ok(message("r1", serde_json::json!({"_id": "m2"}))),
            Ok(message("r2", serde_json::json!({"_id": "m2"}))),
            Ok(message("", none)),
        ];
        for (n, found) in says_nothing.into_iter().enumerate() {
            let r = thread_gone("r1", "m1", found);
            let gone = Err(FfiError::Refused {
                refusal: Refusal::MessageGone,
            });
            assert!(r.is_err() && r != gone, "{n}: {r:?}");
        }
    }
}
