//! Reports to the server's moderators: `Room.report_message`,
//! `Room.report_author` and `Account.report_user`, the desktop's report
//! dialogs without their widgets (`chat.reportMessage`,
//! `moderation.reportUser`).
//!
//! A write the server keeps for its moderators: nothing is published for
//! it. The actor checks the call (the message's rule is checked by
//! `actions`, the same check `message_actions` makes), the request runs to
//! its end in a task of its own whatever the caller does (a cancelled
//! caller never stops a report half-way), and the call answers after the
//! server's answer, through the room replies. One report of a target (a
//! message, a user) at a time: a second call for it while one runs is
//! refused with nothing sent (`InvalidArgument`), never a second request.
//! A sign-out does not end the wait of a report whose request is out: its
//! caller gets the server's answer all the same.
//!
//! The description is the user's text and may name people: it lives only in
//! the request's task, from the call until the request ends, and reaches no
//! log line, no error text and no `Debug` output (nothing here derives
//! `Debug`; a failure is logged by its kind and mapped by its code).

use std::collections::HashMap;

use rocketchat::RestClient;
use rustket_core::moderation::{MAX_REPORT_CHARS, report_description, report_fits};

use super::super::Account;
use super::super::actor::{Actor, Done, Reply};
use super::super::lifecycle;
use super::{RoomDone, answer};
use crate::FfiError;
use crate::error::{ErrorInfo, Refusal};

/// What a report is about.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) enum Target {
    /// A message, by id.
    Message(String),
    /// A user, by id.
    User(String),
}

/// The reports running: their callers, by target.
#[derive(Default)]
pub(in crate::account) struct Reports {
    running: HashMap<Target, (u64, Reply<()>)>,
    /// The callers of requests sent before the workspace was replaced, by
    /// the request's number.
    left: HashMap<u64, Reply<()>>,
    /// Numbers the requests.
    next: u64,
}

/// The end of a report's request.
pub(crate) struct ReportDone {
    epoch: u64,
    seq: u64,
    target: Target,
    result: rocketchat::Result<()>,
}

/// The description `text` as it is sent: trimmed, at most
/// [`MAX_REPORT_CHARS`] characters. Refused with nothing sent, the reason
/// never quoting it: `InvalidArgument`.
pub(crate) fn description(text: &str) -> Result<&str, FfiError> {
    let Some(text) = report_description(text) else {
        return Err(FfiError::invalid_argument("the description is empty"));
    };
    if !report_fits(text) {
        return Err(FfiError::invalid_argument(format!(
            "the description is longer than {MAX_REPORT_CHARS} characters"
        )));
    }
    Ok(text)
}

/// Sends the report of `target` with `text` (checked by [`description`]),
/// unless one of it runs, the app is suspended or there is no client: the
/// caller is answered then. The rule that offers it was checked by the
/// caller.
pub(in crate::account) fn start(actor: &mut Actor, target: Target, text: String, reply: Reply<()>) {
    let checked = (|| {
        if !actor.is_signed_in() {
            return Err(FfiError::NotSignedIn);
        }
        if actor.rooms.reports.running.contains_key(&target) {
            return Err(FfiError::invalid_argument(match target {
                Target::Message(_) => "a report of this message is being sent",
                Target::User(_) => "a report of this user is being sent",
            }));
        }
        // No session while suspended: a write waits for none, it is not
        // sent.
        if lifecycle::is_suspended(actor) {
            return Err(FfiError::NotConnected);
        }
        actor.check_cleartext()?;
        actor.rest.clone().ok_or(FfiError::NotConnected)
    })();
    let rest = match checked {
        Ok(rest) => rest,
        Err(e) => return answer(actor, reply, Err(e)),
    };
    let r = &mut actor.rooms.reports;
    r.next += 1;
    let seq = r.next;
    r.running.insert(target.clone(), (seq, reply));
    let (tx, epoch) = (actor.done_tx.clone(), actor.epoch);
    tokio::spawn(async move {
        let result = send(&rest, &target, &text).await;
        drop(text);
        let _ = tx.send(Done::Room(RoomDone::Report(ReportDone {
            epoch,
            seq,
            target,
            result,
        })));
    });
}

async fn send(rest: &RestClient, target: &Target, text: &str) -> rocketchat::Result<()> {
    match target {
        Target::Message(id) => rest.moderation_report_message(id, text).await,
        Target::User(id) => rest.moderation_report_user(id, text).await,
    }
}

/// A report's request ended: its caller gets the server's answer.
pub(super) fn done(actor: &mut Actor, done: ReportDone) {
    let ReportDone {
        epoch,
        seq,
        target,
        result,
    } = done;
    let r = &mut actor.rooms.reports;
    let ours = epoch == actor.epoch && r.running.get(&target).is_some_and(|(s, _)| *s == seq);
    let reply = if ours {
        r.running.remove(&target).map(|(_, reply)| reply)
    } else {
        r.left.remove(&seq)
    };
    let Some(reply) = reply else {
        return;
    };
    let result = result.map_err(|e| {
        let error = failure(&target, &e);
        let kind = ErrorInfo::from(&error).kind;
        tracing::debug!(server = %actor.sid, kind = ?kind, "a report failed");
        error
    });
    answer(actor, reply, result);
}

/// The server's refusal of a message it does not have or show
/// (`reportMessage`).
const INVALID_MESSAGE: &str = "error-invalid-message_id";
/// The server's refusal of a user it does not have (`moderation.reportUser`).
const INVALID_USER: &str = "Invalid user id provided.";

/// The error of a failed report, by the server's code (never its text),
/// else by [`FfiError::of_write`].
fn failure(target: &Target, e: &rocketchat::Error) -> FfiError {
    let refused = |refusal| FfiError::Refused { refusal };
    match (target, e) {
        (_, rocketchat::Error::Api { status, .. }) if *status < 500 => {
            match (target, e.api_error_code().map(str::trim)) {
                (Target::Message(_), Some(INVALID_MESSAGE)) => refused(Refusal::MessageGone),
                (Target::User(_), Some(INVALID_USER)) => refused(Refusal::UnknownUser),
                _ => FfiError::of_write(e),
            }
        }
        _ => FfiError::of_write(e),
    }
}

/// The workspace is about to be replaced: the requests sent go on, and
/// their callers wait for the server's answer; the targets are free.
pub(super) fn workspace_replaced(actor: &mut Actor) {
    let r = &mut actor.rooms.reports;
    r.left.extend(r.running.drain().map(|(_, run)| run));
}

#[uniffi::export]
impl Account {
    /// Reports user `user_id` to the server's moderators with the user's
    /// `description` (`moderation.reportUser`), when their card offers it
    /// (`UserCard.can_report`, with the card's `user_id`): the desktop's
    /// "Report user" of the user panel. The description is trimmed and
    /// sent as it is otherwise; ask for it first. Nothing is published: the
    /// server keeps the report for its moderators (and the reported person
    /// is not told). Answers after the server's answer.
    ///
    /// A write that runs to its end in the account when the caller stops
    /// waiting (Kotlin); one report of a user at a time (also with
    /// `Room.report_author`). Refused, with nothing sent: `InvalidArgument`
    /// for an empty user id or one longer than 255 bytes, an empty
    /// description (after trimming), one longer than `report_max_chars()`
    /// characters (nothing is cut), and while a report of the same user
    /// runs; `Refused { NotAllowed }` for the user's own id; `NotSignedIn`;
    /// `NotConnected` while the app is suspended or without a client;
    /// `CleartextNotAllowed`. The server's answers: `Refused { UnknownUser }`
    /// for a user it does not have ("Invalid user id provided."); the
    /// others as for the other actions. `FfiError.may_have_happened` says
    /// whether a failed report may have been filed all the same (no automatic
    /// retry). A sign-out while the request is out does not end the wait: the
    /// call answers what the server did. The description reaches no log line,
    /// no error text and no `Debug` output.
    pub async fn report_user(&self, user_id: String, description: String) -> Result<(), FfiError> {
        if user_id.is_empty() || user_id.len() > crate::dto::text::MAX_ID_LEN {
            return Err(FfiError::invalid_argument(
                "the user id is empty or longer than 255 bytes",
            ));
        }
        let description = self::description(&description)?.to_owned();
        self.ask(|reply| {
            crate::account::Cmd::Room(super::RoomCmd::ReportUser {
                user_id,
                description,
                reply,
            })
        })
        .await
    }
}

/// The longest description a report takes, in characters (Unicode scalar
/// values; a host that counts UTF-16 units, as Kotlin's `String.length`
/// does, stays within it at the same number): longer ones are refused, never
/// cut.
#[uniffi::export]
pub fn report_max_chars() -> u32 {
    u32::try_from(MAX_REPORT_CHARS).unwrap_or(u32::MAX)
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
            message: None,
            details: None,
        }
    }

    fn refused(refusal: Refusal) -> FfiError {
        FfiError::Refused { refusal }
    }

    #[test]
    fn failures_by_code() {
        let msg = Target::Message("m".into());
        let user = Target::User("u".into());
        assert_eq!(
            failure(&msg, &api(400, Some(INVALID_MESSAGE))),
            refused(Refusal::MessageGone)
        );
        assert_eq!(
            failure(&user, &api(400, Some(INVALID_USER))),
            refused(Refusal::UnknownUser)
        );
        // A code of the other kind of report is no special case.
        assert_eq!(
            failure(&user, &api(400, Some(INVALID_MESSAGE))),
            refused(Refusal::Other)
        );
        assert_eq!(failure(&msg, &api(403, None)), refused(Refusal::NotAllowed));
        assert!(matches!(
            failure(&msg, &api(502, None)),
            FfiError::Server { .. }
        ));
        assert_eq!(
            failure(&msg, &rocketchat::Error::Timeout("request")),
            FfiError::Timeout
        );
    }

    /// A failed report says whether it may have been filed.
    #[tokio::test]
    async fn a_failure_says_whether_it_may_have_happened() {
        use crate::error::tests::says_whether_it_may_have_happened;
        for target in [Target::Message("m".into()), Target::User("u".into())] {
            says_whether_it_may_have_happened(|e| failure(&target, e)).await;
        }
    }

    /// A connection that could not be made sent nothing: `NotConnected`,
    /// for either target.
    #[test]
    fn a_connection_never_made_is_not_connected() {
        let port = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let send = || {
            rt.block_on(
                reqwest::Client::builder()
                    .no_proxy()
                    .build()
                    .unwrap()
                    .post(format!("http://127.0.0.1:{port}/api/v1/chat.reportMessage"))
                    .send(),
            )
            .unwrap_err()
        };
        let e = send();
        assert!(e.is_connect() && !e.is_timeout());
        let msg = Target::Message("m".into());
        let user = Target::User("u".into());
        assert_eq!(
            failure(&msg, &rocketchat::Error::from(e)),
            FfiError::NotConnected
        );
        assert_eq!(
            failure(&user, &rocketchat::Error::from(send())),
            FfiError::NotConnected
        );
    }

    #[test]
    fn descriptions_are_trimmed_and_bounded() {
        assert_eq!(description("  spam\n").unwrap(), "spam");
        let empty = description(" \n\t").unwrap_err();
        assert!(matches!(empty, FfiError::InvalidArgument { .. }));
        let at = "é".repeat(MAX_REPORT_CHARS);
        assert_eq!(description(&format!(" {at} ")).unwrap(), at);
        let over = format!("{at}secret-name");
        let e = description(&over).unwrap_err();
        assert!(matches!(e, FfiError::InvalidArgument { .. }));
        assert!(!e.to_string().contains("secret-name"));
        assert!(!format!("{e:?}").contains("secret-name"));
    }
}
