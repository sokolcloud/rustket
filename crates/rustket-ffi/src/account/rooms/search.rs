//! `Room.search`: one page of the server's search of a room's messages
//! (`chat.search`), as the desktop's search panel asks it.
//!
//! A read: it changes no state. The actor checks the call, the request runs
//! in a task of its own that holds the caller's reply and posts its end
//! back, and the actor builds the hits against the workspace of that moment
//! (the authors' names, the timeline's rule of what it shows). A caller that
//! stops waiting (Kotlin) closes its reply, which stops the request at once;
//! so do a sign-out and the account's end, which answer at once
//! (`NotSignedIn`, `AccountStopped`).
//!
//! The search text and the hits' texts reach no log line and no error text;
//! the command and the end that carry them have no `Debug`.

use rocketchat::models::{Message, Paginated};

use super::*;
use crate::account::find::Ended;
use crate::dto::encryption;
use crate::dto::search::{self, SEARCH_PAGE, SearchPage};
use crate::dto::text::cut_at;

/// The end of a search's request.
pub(crate) struct SearchDone {
    epoch: u64,
    rid: String,
    offset: u32,
    result: Ended<Paginated<Message>>,
    reply: Reply<SearchPage>,
}

/// `RoomCmd::Search` (`Room.search` on handle `handle`): the refusals
/// before any request, then the request of `text` (trimmed, not blank, at
/// most 256 characters: checked by the caller) from `offset`.
pub(super) fn start(
    actor: &mut Actor,
    handle: u64,
    text: &str,
    offset: u32,
    mut reply: Reply<SearchPage>,
) {
    let checked = checks(actor, handle);
    let (rid, rest) = match checked {
        Ok(v) => v,
        Err(e) => {
            let _ = reply.send(Err(e));
            return;
        }
    };
    let text = text.trim().to_owned();
    if text.is_empty() {
        // The desktop's panel asks the server nothing for a blank text.
        let _ = reply.send(Ok(SearchPage {
            hits: Vec::new(),
            next_offset: None,
        }));
        return;
    }
    let (tx, epoch) = (actor.done_tx.clone(), actor.epoch);
    let mut signed_out = actor.find.signed_out();
    tokio::spawn(async move {
        let request =
            rest.search_messages_page(&rid, &text, u64::from(offset), u64::from(SEARCH_PAGE));
        let result = tokio::select! {
            r = request => Ended::Answer(r),
            () = reply.closed() => Ended::Left,
            _ = signed_out.changed() => Ended::Stopped,
        };
        let _ = tx.send(Done::Room(RoomDone::Search(SearchDone {
            epoch,
            rid,
            offset,
            result,
            reply,
        })));
    });
}

/// The refusals of `Room.search` on handle `handle`, and the handle's room
/// and the client to ask with.
fn checks(actor: &Actor, handle: u64) -> Result<(String, RestClient), FfiError> {
    if !actor.is_signed_in() {
        return Err(FfiError::NotSignedIn);
    }
    let (rid, kind) = handle_of(actor, handle)?;
    if matches!(kind, HandleKind::Thread(_)) {
        return Err(FfiError::invalid_argument(
            "a search is the room's: call it on the room's handle",
        ));
    }
    encryption::check_search(&actor.ws, &rid)?;
    actor.check_cleartext()?;
    let rest = actor.rest.clone().ok_or(FfiError::NotConnected)?;
    Ok((rid, rest))
}

/// A search's request ended: the caller gets the page built against the
/// workspace now, or the error.
pub(super) fn done(actor: &mut Actor, done: SearchDone) {
    let SearchDone {
        epoch,
        rid,
        offset,
        result,
        reply,
    } = done;
    let current = epoch == actor.epoch && actor.is_signed_in();
    let answer = match result {
        Ended::Left => return,
        // The room may have become encrypted meanwhile.
        Ended::Answer(Ok(page)) if current => {
            encryption::check_search(&actor.ws, &rid).map(|()| {
                let pref = real_names(actor);
                let names = actor.ws.use_real_names(pref);
                SearchPage {
                    // The server searched plain text only: an encrypted hit has none.
                    hits: search::hits(&actor.ws, &actor.url, &rid, &page.items, names, None),
                    next_offset: search::next_offset(offset, page.raw_len),
                }
            })
        }
        Ended::Answer(Err(e)) if current => {
            let error = error_of(&e);
            let kind = ErrorInfo::from(&error).kind;
            // Never the search text: the error's address is not logged.
            tracing::debug!(server = %actor.sid, rid, kind = ?kind, "room search failed");
            Err(error)
        }
        _ => Err(FfiError::NotSignedIn),
    };
    let _ = reply.send(answer);
}

/// The error of a `chat.search` request. Rocket.Chat answers a room the user
/// may not read with its bare failure (`API.v1.failure()`, no code), and a
/// search pattern its database refuses with `error-while-finding-messages`
/// (earlier versions with the database's sentence, which may quote the
/// pattern): neither passes the server's text.
fn error_of(e: &rocketchat::Error) -> FfiError {
    match e {
        rocketchat::Error::Api {
            status: 400,
            error: None,
            error_type: None,
            message: None,
            ..
        } => FfiError::Refused {
            refusal: Refusal::NotAllowed,
        },
        rocketchat::Error::Api {
            status: 400,
            error,
            error_type,
            message,
            ..
        } if [error, error_type, message]
            .iter()
            .any(|s| s.as_deref().is_some_and(names_a_bad_pattern)) =>
        {
            FfiError::invalid_argument("the server cannot search for this text")
        }
        _ => FfiError::of_action(e),
    }
}

/// Whether a code or sentence of the server names a search pattern it could
/// not run; reads at most its first KiB.
fn names_a_bad_pattern(s: &str) -> bool {
    let s = cut_at(s, 1024).to_ascii_lowercase();
    s.contains("error-while-finding-messages")
        || s.contains("regular expression")
        || s.contains("$regex")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn api(error: Option<&str>, message: Option<&str>) -> rocketchat::Error {
        rocketchat::Error::Api {
            status: 400,
            error: error.map(str::to_owned),
            error_type: None,
            message: message.map(str::to_owned),
            details: None,
        }
    }

    #[test]
    fn errors_never_pass_the_servers_text() {
        let not_allowed = FfiError::Refused {
            refusal: Refusal::NotAllowed,
        };
        assert_eq!(error_of(&api(None, None)), not_allowed);
        let bad = |e: &FfiError| matches!(e, FfiError::InvalidArgument { reason } if !reason.contains("zebra"));
        assert!(bad(&error_of(&api(
            Some("error-while-finding-messages"),
            None
        ))));
        assert!(bad(&error_of(&api(
            None,
            Some("Regular expression is invalid: missing ) in /(zebra/")
        ))));
        assert_eq!(error_of(&api(Some("error-not-allowed"), None)), not_allowed);
        assert_eq!(
            error_of(&api(Some("something zebra"), None)),
            FfiError::Refused {
                refusal: Refusal::Other
            }
        );
    }
}
