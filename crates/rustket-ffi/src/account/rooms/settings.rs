//! A room's settings, archiving and deleting as writes of the room's queue
//! (`room_actions`): what a save sends, when the account's state shows a
//! save or an archiving, what the account applies itself when the server's
//! change does not come, and the server's refusals by their code.
//!
//! A save (`rooms.saveRoomSettings`) and an archiving
//! (`rooms.changeArchivationState`) change the room's record and the user's
//! subscription on the server, which streams both (`rooms-changed`,
//! `subscriptions-changed`) around its answer: a change of type moves the
//! room from channel to group there, but the account keeps it under the same
//! id (the subscription and the record are updated, not removed), so the
//! room's handles go on. Archiving closes the subscription (`open: false`,
//! out of the room list) and unarchiving opens it again; the handles go on.
//! A delete (`rooms.delete`) removes both: the room leaves the account and
//! its handles end (`room_actions`).

use super::people::codes;
use crate::FfiError;
use crate::dto::settings::Fields;
use crate::error::{Refusal, never_sent};
use rocketchat::RcDate;
use rocketchat::models::RoomType;
use rustket_core::room_admin::RoomSettings as Form;
use rustket_core::{Change, Workspace};

/// A save on its way: the core's form with the changes, the room's form
/// before them, and the fields sent.
pub(super) struct Sent {
    pub(super) want: Box<Form>,
    pub(super) before: Box<Form>,
    pub(super) fields: Fields,
}

impl Sent {
    /// The body of `rooms.saveRoomSettings`, as the desktop builds it
    /// (`RoomSettings::payload`: only the changed fields); `None` never
    /// (a save with nothing to send is answered before it is queued).
    pub(super) async fn send(
        rest: rocketchat::RestClient,
        rid: String,
        want: Box<Form>,
        before: Box<Form>,
    ) -> rocketchat::Result<()> {
        match want.payload(&rid, &before) {
            Some(body) => rustket_core::room_admin::save_room_settings(rest, body).await,
            None => Ok(()),
        }
    }
}

/// The `_updatedAt` of the room's record and of the user's subscription
/// when a request started: the copies the account may apply it to.
#[derive(Clone, Copy, Default)]
pub(super) struct Before {
    pub(super) room: Option<RcDate>,
    pub(super) sub: Option<RcDate>,
}

impl Before {
    pub(super) fn of(ws: &Workspace, rid: &str) -> Self {
        let entry = ws.room(rid);
        Self {
            room: entry
                .and_then(|e| e.room.as_ref())
                .and_then(|r| r.updated_at),
            sub: entry
                .and_then(|e| e.sub.as_ref())
                .and_then(|s| s.updated_at),
        }
    }
}

fn room_type(private: bool) -> RoomType {
    if private {
        RoomType::Private
    } else {
        RoomType::Channel
    }
}

/// The name a subscription shows.
fn sub_name(s: &rocketchat::models::Subscription) -> &str {
    s.fname
        .as_deref()
        .filter(|f| !f.is_empty())
        .unwrap_or(&s.name)
}

/// What the state says of the save `sent` on `rid`: `Some(Ok)` once the
/// room's record (and the subscription, for its name and type) shows every
/// field sent, `Some(Err)` when the room is gone, `None` while not.
pub(super) fn shows(ws: &Workspace, rid: &str, sent: &Sent) -> Option<Result<(), FfiError>> {
    let Some(entry) = ws.room(rid) else {
        return Some(Err(FfiError::UnknownRoom));
    };
    let room = entry.room.as_ref()?;
    let now = Form::from_room(room, ws.settings().allow_special_chars_in_room_names());
    let (w, f) = (&sent.want, sent.fields);
    let sub = entry.sub.as_ref();
    let shown = (!f.name
        || (now.name == w.name.trim() && sub.is_none_or(|s| sub_name(s) == w.name.trim())))
        && (!f.topic || now.topic == w.topic)
        && (!f.announcement || now.announcement == w.announcement)
        && (!f.description || now.description == w.description)
        && (!f.private || (now.private == w.private && entry.room_type() == room_type(w.private)))
        && (!f.read_only || now.read_only == w.read_only)
        && (!f.react_when_read_only || now.react_when_read_only == w.react_when_read_only)
        && (!f.system_messages || now.hide_system_messages == w.hide_system_messages);
    shown.then_some(Ok(()))
}

/// What the state says of archiving (`true`) or unarchiving `rid`, as
/// [`shows`].
pub(super) fn archive_shows(
    ws: &Workspace,
    rid: &str,
    archived: bool,
) -> Option<Result<(), FfiError>> {
    let Some(entry) = ws.room(rid) else {
        return Some(Err(FfiError::UnknownRoom));
    };
    let room = entry.room.as_ref()?;
    let shown = room.archived.unwrap_or(false) == archived
        && entry
            .sub
            .as_ref()
            .is_none_or(|s| s.archived.unwrap_or(false) == archived);
    shown.then_some(Ok(()))
}

/// The server carried out the save `sent` (`Some`) or the archiving
/// `archived` (`None` sent) and its change did not come: applies what it
/// confirmed to the account's copy of the room's record and of the user's
/// subscription, each only when it is still the copy the request started
/// from (`before`). A newer copy (the server's later word) stays; the next
/// copy the server sends replaces what was applied, which keeps the
/// `_updatedAt` it had.
pub(super) fn settle(
    ws: &mut Workspace,
    rid: &str,
    sent: Option<&Sent>,
    archived: bool,
    before: Before,
) {
    let Some(entry) = ws.room(rid) else {
        return;
    };
    let by_fname = ws.settings().allow_special_chars_in_room_names() || entry.is_discussion();
    let room = entry.room.clone().filter(|r| r.updated_at == before.room);
    let sub = entry.sub.clone().filter(|s| s.updated_at == before.sub);
    let f = sent.map(|s| s.fields).unwrap_or_default();
    if let Some(mut r) = room {
        match sent {
            Some(s) => {
                let w = &s.want;
                if f.name {
                    let name = w.name.trim().to_owned();
                    if !by_fname {
                        r.name = Some(name.clone());
                    }
                    r.fname = Some(name);
                }
                if f.topic {
                    r.topic = Some(w.topic.clone());
                }
                if f.announcement {
                    r.announcement = Some(w.announcement.clone());
                }
                if f.description {
                    r.description = Some(w.description.clone());
                }
                if f.private {
                    r.t = room_type(w.private);
                }
                if f.read_only {
                    r.ro = Some(w.read_only);
                }
                if f.react_when_read_only {
                    r.react_when_read_only = Some(w.react_when_read_only);
                }
                if f.system_messages
                    && let Some(body) = w.payload(rid, &s.before)
                    && let Some(list) = body.get("systemMessages")
                {
                    r.sys_mes = Some(list.clone());
                }
            }
            None => r.archived = Some(archived),
        }
        ws.apply_room(Change::Updated, r);
    }
    if let Some(mut s) = sub {
        match sent {
            Some(sent) => {
                let w = &sent.want;
                if f.name {
                    let name = w.name.trim().to_owned();
                    if !by_fname {
                        s.name = name.clone();
                    }
                    s.fname = Some(name);
                }
                if f.private {
                    s.t = room_type(w.private);
                }
            }
            None => {
                s.archived = Some(archived);
                s.open = !archived;
                s.alert = false;
            }
        }
        ws.apply_subscription(Change::Updated, s);
    }
}

/// The error of a failed save, archiving or delete, by the server's code
/// (never its text). A connection that could not be made sent nothing:
/// `NotConnected`.
pub(super) fn failure(e: &rocketchat::Error) -> FfiError {
    if never_sent(e) {
        return FfiError::NotConnected;
    }
    named(e).unwrap_or_else(|| FfiError::of_action(e))
}

/// The error of a refusal whose code has a meaning of its own here.
pub(super) fn named(e: &rocketchat::Error) -> Option<FfiError> {
    let refused = |refusal| FfiError::Refused { refusal };
    for code in codes(e) {
        return Some(match code {
            "error-room-not-found" | "error-invalid-room" | "invalid-room" => FfiError::UnknownRoom,
            "error-duplicate-channel-name"
            | "error-archived-duplicate-name"
            | "error-duplicate-handle" => refused(Refusal::NameTaken),
            "error-invalid-room-name" => refused(Refusal::NameInvalid),
            // An archived room; a direct message or a room type without the
            // setting; a team's main room or a federated room (delete).
            "error-room-archived"
            | "error-direct-room"
            | "error-direct-message-room"
            | "error-invalid-room-type"
            | "error-cannot-delete-team-channel"
            | "error-cannot-delete-federated-room" => refused(Refusal::NotAllowed),
            _ => continue,
        });
    }
    None
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn api(status: u16, error: Option<&str>, error_type: Option<&str>) -> rocketchat::Error {
        rocketchat::Error::Api {
            status,
            error: error.map(str::to_owned),
            error_type: error_type.map(str::to_owned),
            message: None,
            details: None,
        }
    }

    /// The server's refusals by their code; its text never passes.
    #[test]
    fn failures_by_code() {
        let refused = |refusal| FfiError::Refused { refusal };
        for (e, want) in [
            (
                api(
                    400,
                    Some("A channel with name 'secret' exists [error-duplicate-channel-name]"),
                    Some("error-duplicate-channel-name"),
                ),
                refused(Refusal::NameTaken),
            ),
            (
                api(400, Some("x"), Some("error-archived-duplicate-name")),
                refused(Refusal::NameTaken),
            ),
            (
                api(400, Some("x"), Some("error-duplicate-handle")),
                refused(Refusal::NameTaken),
            ),
            (
                api(
                    400,
                    Some("secret is not a valid room name. [error-invalid-room-name]"),
                    Some("error-invalid-room-name"),
                ),
                refused(Refusal::NameInvalid),
            ),
            (
                api(
                    400,
                    Some("Editing room is not allowed [error-action-not-allowed]"),
                    Some("error-action-not-allowed"),
                ),
                refused(Refusal::NotAllowed),
            ),
            (
                api(400, Some("x"), Some("error-not-authorized")),
                refused(Refusal::NotAllowed),
            ),
            (
                api(400, Some("x"), Some("error-not-allowed")),
                refused(Refusal::NotAllowed),
            ),
            (
                api(400, Some("x"), Some("error-room-archived")),
                refused(Refusal::NotAllowed),
            ),
            (
                api(400, Some("x"), Some("error-direct-message-room")),
                refused(Refusal::NotAllowed),
            ),
            (
                api(400, Some("x"), Some("error-cannot-delete-team-channel")),
                refused(Refusal::NotAllowed),
            ),
            (
                api(400, Some("x"), Some("error-app-prevented-deleting")),
                refused(Refusal::NotAllowed),
            ),
            (
                api(400, Some("x"), Some("error-invalid-room")),
                FfiError::UnknownRoom,
            ),
            (
                api(400, Some("x"), Some("invalid-room")),
                FfiError::UnknownRoom,
            ),
            (api(403, Some("secret"), None), refused(Refusal::NotAllowed)),
        ] {
            let got = failure(&e);
            assert_eq!(got, want, "{e:?}");
            assert!(!format!("{got} {got:?}").contains("secret"));
        }
        let e = failure(&api(500, Some("secret"), None));
        assert!(matches!(e, FfiError::Server { .. }), "{e:?}");
        assert!(!e.to_string().contains("secret"));
    }
}
