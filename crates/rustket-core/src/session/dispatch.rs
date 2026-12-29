//! The session-event dispatcher: maps every [`SessionEvent`] onto a
//! `Workspace::apply_*` call and tells the caller what to do next
//! ([`Followup`]).

use rocketchat::SessionEvent;
use rocketchat::session::{ChangeKind, ConnectionState as RcConn, ResyncReason};

use crate::workspace::ConnectionState;
use crate::{Change, Workspace};

/// What the app has to do after an event was applied.
#[derive(Debug, Clone, PartialEq)]
pub enum Followup {
    None,
    /// `Ready`: run `sync::initial_load`.
    InitialLoad,
    /// `Resync`: run `delta_sync` (+ `sync_room` for open rooms).
    /// `reconnected`: open rooms also re-check their room watch and history.
    Resync {
        reconnected: bool,
    },
    /// A room's history was replaced (`MessagesImported`): its timelines were
    /// reset; open room views reload the first page.
    RoomReset(String),
    /// The token is no longer valid; show the login screen with this reason.
    LoggedOut(String),
    /// A user or room avatar changed; drop cached images.
    AvatarChanged {
        username: Option<String>,
        /// The user's id when known (presence, loaded messages): drops
        /// `/avatar/uid/` copies too.
        uid: Option<String>,
        rid: Option<String>,
    },
    /// Hand the notification to the front end's notifier (the desktop:
    /// `Desktop::on_notification`).
    Notification(Box<rocketchat::session::DesktopNotification>),
    /// A UIKit push, `stream-apps` event or banner change (`crate::uikit`).
    UiKit(crate::uikit::SessionHook),
}

fn change(kind: ChangeKind) -> Change {
    match kind {
        ChangeKind::Inserted => Change::Inserted,
        ChangeKind::Updated => Change::Updated,
        ChangeKind::Removed => Change::Removed,
    }
}

pub fn map_connection(s: &RcConn) -> ConnectionState {
    match s {
        RcConn::Connecting => ConnectionState::Connecting,
        RcConn::Connected => ConnectionState::Connected,
        RcConn::Reconnecting {
            attempt, failure, ..
        } => ConnectionState::Reconnecting {
            attempt: *attempt,
            reason: failure.clone(),
        },
        RcConn::Failed { .. } | RcConn::Closed => ConnectionState::Disconnected,
    }
}

/// The id of `username` from presence or the loaded messages.
fn user_id_of(ws: &Workspace, username: &str) -> Option<String> {
    if let Some(p) = ws.presence().get_by_username(username) {
        return Some(p.uid.clone());
    }
    ws.loaded_messages()
        .map(|m| &m.u)
        .find(|u| u.username.as_deref() == Some(username))
        .map(|u| u.id.clone())
}

/// Applies one realtime event to the workspace and tells the caller which
/// asynchronous follow-up (sync, logout handling) is needed.
pub fn apply_event(ws: &mut Workspace, ev: &SessionEvent) -> Followup {
    apply_event_for(ws, ev, None)
}

/// [`apply_event`] for the session whose DDP session id is `own_session`.
/// `force_logout` is broadcast to every connection of the user: with a
/// session id (`sessions/logout`, device management) it is for that session
/// only; without one (`users.resetE2EKey`) it is for all of them.
pub fn apply_event_for(
    ws: &mut Workspace,
    ev: &SessionEvent,
    own_session: Option<&str>,
) -> Followup {
    use SessionEvent as E;
    match ev {
        E::Connection(s) => {
            if !s.is_connected() {
                ws.connection_lost();
            }
            // A closed session after logout keeps the LoggedOut state.
            if *ws.connection() != ConnectionState::LoggedOut {
                ws.apply_connection(map_connection(s));
            }
            Followup::None
        }
        E::Ready { me } => {
            // A new session: what happened before it was not streamed; its
            // streams are subscribed.
            ws.session_ready();
            ws.apply_me((**me).clone());
            ws.apply_connection(ConnectionState::Connected);
            Followup::InitialLoad
        }
        // The user is known as saved, if at all, until the load's own `/me`.
        E::ReadyWithoutUser => {
            ws.session_ready();
            ws.note_me_unconfirmed();
            ws.apply_connection(ConnectionState::Connected);
            ws.take_chosen_status(rocketchat::RcDate::now());
            Followup::InitialLoad
        }
        E::Resync { reason, complete } => {
            tracing::debug!(?reason, complete, "resync requested");
            ws.resync_sign(reason, *complete);
            let reconnected = matches!(reason, ResyncReason::Reconnected);
            if reconnected {
                ws.apply_connection(ConnectionState::Connected);
            }
            Followup::Resync { reconnected }
        }
        E::LoggedOut { reason } => {
            ws.apply_logged_out();
            Followup::LoggedOut(reason.clone())
        }
        E::ForceLogout { session_id } => {
            if session_id
                .as_deref()
                .is_some_and(|id| Some(id) != own_session)
            {
                // Another device was logged out (the web only sets a flag); if
                // that also revoked our token, the session reports it.
                tracing::debug!("force_logout for another session ignored");
                return Followup::None;
            }
            ws.apply_logged_out();
            Followup::LoggedOut(String::from("force_logout"))
        }
        E::Message {
            message,
            room_participant,
        } => {
            // `__my_messages__` also carries messages of public channels the
            // user never joined; keep them only for rooms that are open.
            if *room_participant
                || ws.subscription(&message.rid).is_some()
                || ws.timeline(&message.rid).is_some()
            {
                ws.apply_stream_message((**message).clone());
            } else {
                // Sent just before its room went.
                ws.settle_gone(&message.id);
            }
            Followup::None
        }
        // Streams that are down are re-subscribed by the session, which sends
        // a Resync once they are back; until then events may be missing.
        E::Degraded { streams } => {
            ws.streams_down(streams);
            Followup::None
        }
        // An import replaced history in bulk: reload the room from scratch.
        E::MessagesImported { rid } => {
            ws.reset_room_timelines(rid);
            Followup::RoomReset(rid.clone())
        }
        E::EphemeralMessage(m) => {
            ws.apply_ephemeral_message((**m).clone());
            Followup::None
        }
        E::MessageDeleted { rid, id } => {
            ws.apply_message_deleted(rid, id);
            Followup::None
        }
        E::MessagesDeletedBulk(b) => {
            let ids: Vec<String> = match &b.ids {
                Some(ids) => ids.clone(),
                None => ws
                    .timeline(&b.rid)
                    .map(|t| {
                        t.messages()
                            .filter(|m| m.ts.is_some_and(|ts| b.ts.contains(ts)))
                            .filter(|m| !(b.exclude_pinned && m.pinned == Some(true)))
                            .filter(|m| !(b.ignore_discussion && m.drid.is_some()))
                            .filter(|m| {
                                b.users.is_empty()
                                    || m.u.username.as_ref().is_some_and(|u| b.users.contains(u))
                            })
                            .map(|m| m.id.clone())
                            .collect()
                    })
                    .unwrap_or_default(),
            };
            if b.files_only == Some(true) {
                // Messages stay; their attachments changed. Let the resync fetch them.
                return Followup::Resync { reconnected: false };
            }
            for id in ids {
                ws.apply_message_deleted(&b.rid, &id);
            }
            Followup::None
        }
        E::UserActivity {
            rid,
            username,
            activities,
            tmid,
        } => {
            ws.apply_user_activity(rid, username, activities, tmid.as_deref());
            Followup::None
        }
        E::MessagesRead { rid, until, tmid } => {
            ws.apply_messages_read(rid, *until, tmid.as_deref());
            Followup::None
        }
        E::SubscriptionChanged { kind, sub } => {
            ws.apply_subscription(change(*kind), (**sub).clone());
            Followup::None
        }
        E::RoomChanged { kind, room } => {
            ws.apply_room(change(*kind), (**room).clone());
            Followup::None
        }
        E::UserStatus {
            uid,
            username,
            status,
            status_text,
            status_text_cut,
            status_expires_at,
        } => {
            ws.apply_user_status_marked(
                uid,
                Some(username),
                *status,
                status_text.as_deref(),
                *status_text_cut,
            );
            ws.apply_status_expiry(uid, *status_expires_at);
            Followup::None
        }
        E::AvatarUpdated { username, rid, .. } => Followup::AvatarChanged {
            username: username.clone(),
            uid: username.as_deref().and_then(|u| user_id_of(ws, u)),
            rid: rid.clone(),
        },
        E::EmojiCustomUpdated(e) => {
            ws.apply_custom_emoji(Change::Updated, (**e).clone());
            Followup::None
        }
        E::EmojiCustomDeleted(e) => {
            ws.apply_custom_emoji(Change::Removed, (**e).clone());
            Followup::None
        }
        E::CustomUserStatusUpdated(s) => {
            ws.apply_custom_status(Change::Updated, (**s).clone());
            Followup::None
        }
        E::CustomUserStatusDeleted(s) => {
            ws.apply_custom_status(Change::Removed, (**s).clone());
            Followup::None
        }
        E::RolesChanged(r) => {
            if let Some(u) = &r.user {
                let added = r.kind != "removed";
                ws.apply_user_role_change(&u.id, &r.role, added, r.scope.as_deref());
            }
            Followup::None
        }
        E::RoleChanged { kind, role } => {
            ws.apply_role(change(*kind), (**role).clone());
            Followup::None
        }
        E::PermissionChanged { kind, permission } => {
            ws.apply_permission(change(*kind), (**permission).clone());
            Followup::None
        }
        E::SettingChanged {
            kind,
            setting,
            public,
        } => {
            ws.apply_setting_event(change(*kind), (**setting).clone(), *public);
            Followup::None
        }
        E::Notification(n) => Followup::Notification(n.clone()),
        // Not modelled in the workspace yet (later phases): own-document
        // diffs, UIKit, video conferences, E2E, banners.
        // Re-read from `/me` by the session (the raw `userData` is never
        // delivered: other room members can forge it).
        E::MeChanged(me, asked) => {
            ws.apply_me_read((**me).clone(), *asked);
            Followup::None
        }
        E::UserNameChanged {
            uid,
            username,
            name,
            username_over,
            name_cut: _,
        } => {
            // A cut name is shown as delivered (with its "…"): messages carry
            // no mark for it and nothing edits it from here.
            let username = if *username_over {
                NewUsername::Clear
            } else {
                username
                    .as_deref()
                    .map_or(NewUsername::Keep, NewUsername::Set)
            };
            user_renamed(ws, uid, username, name.as_deref());
            Followup::None
        }
        E::UserDeleted {
            uid,
            message_erasure_type,
            replace_by_user,
        } => {
            user_deleted(
                ws,
                uid,
                message_erasure_type.as_deref(),
                replace_by_user.as_ref(),
            );
            Followup::None
        }
        E::UserData(_) => Followup::None,
        E::UiInteraction(si) => Followup::UiKit(crate::uikit::SessionHook::Interaction(si.clone())),
        E::Banner(_) | E::BannerChanged { .. } => {
            Followup::UiKit(crate::uikit::SessionHook::Banners)
        }
        E::Unknown { .. } if crate::uikit::apps_event(ev).is_some() => {
            crate::uikit::apps_event(ev).map_or(Followup::None, Followup::UiKit)
        }
        E::RoomVideoConference { .. }
        | E::CustomSoundUpdated(_)
        | E::CustomSoundDeleted(_)
        | E::VideoConference(_)
        | E::E2EKeyRequest { .. }
        | E::Calendar(_)
        | E::Webdav(_)
        | E::Omnichannel(_)
        | E::Unknown { .. } => Followup::None,
    }
}

/// The username a `Users:NameChanged` gives.
#[derive(Clone, Copy)]
enum NewUsername<'a> {
    /// Not in the event: the loaded one stays.
    Keep,
    Set(&'a str),
    /// Over its bound: the old one is cleared, never kept (another account
    /// may hold it now).
    Clear,
}

impl NewUsername<'_> {
    /// What a field holding `old` becomes.
    fn apply(self, old: &Option<String>) -> Option<String> {
        match self {
            Self::Keep => old.clone(),
            Self::Set(u) => Some(u.to_owned()),
            Self::Clear => None,
        }
    }
}

/// `Users:NameChanged` (web `useUsersNameChanged`): authors, editors and
/// mentions of the loaded messages take the new name and username.
fn user_renamed(ws: &mut Workspace, uid: &str, username: NewUsername<'_>, name: Option<&str>) {
    for rid in ws.rooms_with_timelines() {
        ws.rewrite_messages(&rid, &mut |m| {
            let mut changed = false;
            if m.u.id == uid {
                let new_username = username.apply(&m.u.username);
                if m.u.username != new_username {
                    m.u.username = new_username;
                    changed = true;
                }
                if m.u.name.as_deref() != name {
                    m.u.name = name.map(str::to_owned);
                    changed = true;
                }
            }
            if let Some(e) = m.edited_by.as_mut().filter(|e| e.id == uid) {
                let new_username = username.apply(&e.username);
                if e.username != new_username {
                    e.username = new_username;
                    changed = true;
                }
            }
            for mention in m.mentions.iter_mut().flatten().filter(|x| x.id == uid) {
                let new_username = username.apply(&mention.username);
                let new_name = name.map(str::to_owned);
                if mention.username != new_username || mention.name != new_name {
                    mention.username = new_username;
                    mention.name = new_name;
                    changed = true;
                }
            }
            changed
        });
    }
}

/// `Users:Deleted` (web `useDeleteUser`): with `Unlink` the messages now
/// belong to `replaceByUser`; otherwise the server removed them in bulk
/// (no per-message event) and the loaded ones go too.
fn user_deleted(
    ws: &mut Workspace,
    uid: &str,
    erasure: Option<&str>,
    replace_by: Option<&rocketchat::session::ReplaceBy>,
) {
    let rids = ws.rooms_with_timelines();
    if erasure == Some("Unlink")
        && let Some(r) = replace_by
    {
        let new_id = r.id.as_str();
        let new_username = r.username.as_deref();
        let alias = r.alias.as_deref();
        for rid in rids {
            ws.rewrite_messages(&rid, &mut |m| {
                if m.u.id != uid {
                    return false;
                }
                m.u.id = new_id.to_owned();
                // The old username names the deleted account: never kept
                // under the new id (`None` when the protocol dropped it).
                m.u.username = new_username.map(str::to_owned);
                m.u.name = None;
                m.alias = alias.map(str::to_owned);
                true
            });
        }
        return;
    }
    for rid in rids {
        let mut ids = Vec::new();
        ws.rewrite_messages(&rid, &mut |m| {
            if m.u.id == uid {
                ids.push(m.id.clone());
            }
            false
        });
        for id in ids {
            ws.apply_message_deleted(&rid, &id);
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::Dirty;
    use rocketchat::models::{Message, Room, RoomType, Subscription as Sub, User, UserRef};
    use rocketchat::session::BulkDelete;
    use rocketchat::{RcDate, models::UserStatus};
    use std::time::Duration;

    fn me() -> User {
        User {
            id: "me".into(),
            username: Some("alice".into()),
            ..Default::default()
        }
    }

    fn sub(rid: &str) -> Sub {
        Sub {
            id: format!("s-{rid}"),
            rid: rid.into(),
            name: rid.into(),
            t: RoomType::Channel,
            open: true,
            u: UserRef {
                id: "me".into(),
                username: Some("alice".into()),
                name: None,
            },
            ..Default::default()
        }
    }

    fn msg(rid: &str, id: &str, ms: i64, user: &str) -> Message {
        Message {
            id: id.into(),
            rid: rid.into(),
            msg: "hi".into(),
            ts: Some(RcDate::from_millis(ms).unwrap()),
            u: UserRef {
                id: user.into(),
                username: Some(user.into()),
                name: None,
            },
            ..Default::default()
        }
    }

    fn ws_with(msgs: &[(&str, &str)]) -> Workspace {
        let mut ws = Workspace::new();
        ws.apply_subscription(Change::Inserted, sub("r1"));
        ws.open_room("r1");
        ws.open_thread("r1", "t");
        for (i, (id, user)) in msgs.iter().enumerate() {
            let mut m = msg("r1", id, 1000 + i as i64, user);
            if id.starts_with("reply") {
                m.tmid = Some("t".into());
            }
            ws.apply_message(m);
        }
        ws
    }

    fn all_ids(ws: &Workspace) -> Vec<String> {
        let mut v: Vec<String> = ws
            .timeline("r1")
            .unwrap()
            .messages()
            .map(|m| m.id.clone())
            .collect();
        v.extend(ws.thread("t").unwrap().messages().map(|m| m.id.clone()));
        v
    }

    #[test]
    fn deleted_user_messages_leave_open_timelines() {
        let mut ws = ws_with(&[("a", "bob"), ("b", "spam"), ("reply1", "spam")]);
        assert!(all_ids(&ws).contains(&"reply1".to_owned()));
        apply_event(
            &mut ws,
            &SessionEvent::UserDeleted {
                uid: "spam".into(),
                message_erasure_type: Some("Delete".into()),
                replace_by_user: None,
            },
        );
        assert_eq!(all_ids(&ws), ["a"]);
    }

    #[test]
    fn unlinked_user_messages_get_the_new_author() {
        let mut ws = ws_with(&[("a", "bob"), ("b", "spam")]);
        apply_event(
            &mut ws,
            &SessionEvent::UserDeleted {
                uid: "spam".into(),
                message_erasure_type: Some("Unlink".into()),
                replace_by_user: Some(rocketchat::session::ReplaceBy {
                    id: "rocket.cat".into(),
                    username: Some("rocket.cat".into()),
                    alias: Some("spam".into()),
                }),
            },
        );
        let m = ws.timeline("r1").unwrap().get("b").unwrap().message.clone();
        assert_eq!(m.u.id, "rocket.cat");
        assert_eq!(m.u.username.as_deref(), Some("rocket.cat"));
        assert_eq!(m.alias.as_deref(), Some("spam"));
        assert_eq!(all_ids(&ws).len(), 2);
    }

    /// A stream event as the protocol decodes it from its JSON.
    fn decoded(collection: &str, name: &str, args: serde_json::Value) -> SessionEvent {
        rocketchat::session::decode_stream(collection, name, args).unwrap()
    }

    /// A new username over its bound clears the old one everywhere (it may be
    /// taken by someone else now); a cut name is shown cut.
    #[test]
    fn user_renamed_over_clears_username() {
        use rocketchat::session::streams::NOTIFY_LOGGED;
        let mut ws = ws_with(&[("a", "bob"), ("reply1", "bob")]);
        let mut m = msg("r1", "c", 2000, "carol");
        m.mentions = Some(vec![rocketchat::models::Mention {
            id: "bob".into(),
            username: Some("bob".into()),
            ..Default::default()
        }]);
        m.edited_by = Some(UserRef {
            id: "bob".into(),
            username: Some("bob".into()),
            name: None,
        });
        ws.apply_message(m);
        let ev = decoded(
            NOTIFY_LOGGED,
            "Users:NameChanged",
            serde_json::json!([{"_id": "bob", "username": "b".repeat(256), "name": "N".repeat(400)}]),
        );
        assert_eq!(apply_event(&mut ws, &ev), Followup::None);
        let cut = format!("{}…", "N".repeat(299));
        let t = ws.timeline("r1").unwrap();
        let a = &t.get("a").unwrap().message;
        assert_eq!(a.u.username, None);
        assert_eq!(a.u.name.as_deref(), Some(cut.as_str()));
        let c = &t.get("c").unwrap().message;
        let mention = &c.mentions.as_ref().unwrap()[0];
        assert_eq!(mention.username, None);
        assert_eq!(mention.name.as_deref(), Some(cut.as_str()));
        assert_eq!(c.edited_by.as_ref().unwrap().username, None);
        assert_eq!(c.u.username.as_deref(), Some("carol"));
        let reply = &ws.thread("t").unwrap().get("reply1").unwrap().message;
        assert_eq!(reply.u.username, None);
    }

    /// `Unlink` moves the messages to the typed replacement; its username, when
    /// the protocol dropped it, never leaves the deleted user's in place. An
    /// over-long replacement id is no event at all, so nothing is deleted.
    #[test]
    fn user_deleted_typed_replacement_relinks() {
        use rocketchat::session::streams::NOTIFY_LOGGED;
        let mut ws = ws_with(&[("a", "bob"), ("b", "spam"), ("reply1", "spam")]);
        let ev = decoded(
            NOTIFY_LOGGED,
            "Users:Deleted",
            serde_json::json!([{"userId": "spam", "messageErasureType": "Unlink",
                "replaceByUser": {"_id": "rocket.cat", "username": "r".repeat(256), "alias": "spam"}}]),
        );
        apply_event(&mut ws, &ev);
        let b = &ws.timeline("r1").unwrap().get("b").unwrap().message;
        assert_eq!(b.u.id, "rocket.cat");
        assert_eq!(b.u.username, None);
        assert_eq!(b.alias.as_deref(), Some("spam"));
        let reply = &ws.thread("t").unwrap().get("reply1").unwrap().message;
        assert_eq!(reply.u.id, "rocket.cat");
        assert_eq!(all_ids(&ws).len(), 3);
        let ev = decoded(
            NOTIFY_LOGGED,
            "Users:Deleted",
            serde_json::json!([{"userId": "bob", "messageErasureType": "Unlink",
                "replaceByUser": {"_id": "rocket.cat", "username": "rocket.cat"}}]),
        );
        apply_event(&mut ws, &ev);
        let a = &ws.timeline("r1").unwrap().get("a").unwrap().message;
        assert_eq!(
            (a.u.id.as_str(), a.u.username.as_deref()),
            ("rocket.cat", Some("rocket.cat"))
        );
        assert!(
            rocketchat::session::decode_stream(
                NOTIFY_LOGGED,
                "Users:Deleted",
                serde_json::json!([{"userId": "rocket.cat", "messageErasureType": "Unlink",
                    "replaceByUser": {"_id": "x".repeat(256), "username": "x"}}]),
            )
            .is_none()
        );
    }

    /// A bulk deletion over its bounds arrives as `MessagesImported`: the room
    /// is reset and reloaded, nothing is deleted one by one; the page brings
    /// what is left.
    #[test]
    fn bulk_delete_reset_reloads_room() {
        use rocketchat::session::streams::NOTIFY_ROOM;
        let mut ws = ws_with(&[("a", "bob"), ("b", "carol")]);
        let ev = decoded(
            NOTIFY_ROOM,
            "r1/deleteMessageBulk",
            serde_json::json!([{"rid": "r1", "ts": {}, "users": ["bob", "u".repeat(256)]}]),
        );
        assert_eq!(apply_event(&mut ws, &ev), Followup::RoomReset("r1".into()));
        let t = ws.timeline("r1").unwrap();
        assert!(t.has_seeded() && !t.pagination.loaded);
        let (c, ticket) = ws.begin_load_older_ticket("r1").unwrap();
        let left = vec![msg("r1", "b", 2, "carol")];
        assert!(ws.finish_load_older_ticket("r1", ticket, c, Ok(left)));
        assert_eq!(ids(&ws, "r1"), ["b"]);
    }

    #[test]
    fn renamed_user_shows_the_new_name() {
        let mut ws = ws_with(&[("a", "bob"), ("reply1", "bob")]);
        let mut m = msg("r1", "c", 2000, "carol");
        m.mentions = Some(vec![rocketchat::models::Mention {
            id: "bob".into(),
            username: Some("bob".into()),
            ..Default::default()
        }]);
        m.edited_by = Some(UserRef {
            id: "bob".into(),
            username: Some("bob".into()),
            name: None,
        });
        ws.apply_message(m);
        apply_event(
            &mut ws,
            &SessionEvent::UserNameChanged {
                uid: "bob".into(),
                username: Some("robert".into()),
                name: Some("Robert".into()),
                username_over: false,
                name_cut: false,
            },
        );
        let t = ws.timeline("r1").unwrap();
        let a = &t.get("a").unwrap().message;
        assert_eq!(a.u.username.as_deref(), Some("robert"));
        assert_eq!(a.u.name.as_deref(), Some("Robert"));
        let c = &t.get("c").unwrap().message;
        let mention = &c.mentions.as_ref().unwrap()[0];
        assert_eq!(mention.username.as_deref(), Some("robert"));
        assert_eq!(mention.name.as_deref(), Some("Robert"));
        assert_eq!(
            c.edited_by.as_ref().unwrap().username.as_deref(),
            Some("robert")
        );
        let reply = &ws.thread("t").unwrap().get("reply1").unwrap().message;
        assert_eq!(reply.u.username.as_deref(), Some("robert"));
    }

    /// Accepted without the user record: loaded as after `Ready`, and who was
    /// known stays known.
    #[test]
    fn ready_without_the_user_loads_and_keeps_the_saved_one() {
        let mut ws = Workspace::new();
        ws.apply_me(me());
        let ev = SessionEvent::ReadyWithoutUser;
        assert_eq!(apply_event(&mut ws, &ev), Followup::InitialLoad);
        assert_eq!(*ws.connection(), ConnectionState::Connected);
        assert_eq!(ws.user_id(), Some("me"));
    }

    /// Whether the user is the one of before belongs to the session: from its
    /// start without `/me` until one is read, whatever a load brings.
    #[test]
    fn the_user_is_unconfirmed_from_the_start_until_me_is_read() {
        use crate::sync::{InitialData, Owed, Parts};
        let limited = || InitialData {
            owed: Owed {
                parts: Parts::ME,
                retry: Parts::ME,
                ..Owed::default()
            },
            ..InitialData::default()
        };
        let mut ws = Workspace::new();
        // The session brought the user: the load's limited `/me` changes nothing.
        let ready = SessionEvent::Ready { me: Box::new(me()) };
        apply_event(&mut ws, &ready);
        ws.apply_initial(limited());
        assert!(!ws.me_unconfirmed());
        for by_session in [true, false] {
            // Over loaded rooms, before the load is in.
            apply_event(&mut ws, &SessionEvent::ReadyWithoutUser);
            assert!(ws.me_unconfirmed());
            ws.apply_initial(limited());
            assert!(ws.me_unconfirmed());
            if by_session {
                ws.apply_me_read(me(), std::time::Instant::now());
            } else {
                apply_event(&mut ws, &ready);
            }
            assert!(!ws.me_unconfirmed());
        }
    }

    /// The login brings the user to the status they chose: the "offline" of
    /// before does not stand until `/me` is read. One that ran out meanwhile
    /// is over, and any other status stays.
    #[test]
    fn ready_without_the_user_shows_the_chosen_status() {
        use UserStatus::{Away, Busy, Offline, Online};
        let now = rocketchat::RcDate::now().timestamp_millis();
        let at = |ms: i64| rocketchat::RcDate::from_millis(now + ms);
        for (status, chosen, expires, want) in [
            (Offline, Some(Busy), None, Busy),
            (Offline, Some(Busy), at(3_600_000), Busy),
            (Offline, Some(Busy), at(-3_600_000), Online),
            (Offline, Some(Offline), None, Offline),
            (Offline, None, None, Online),
            (Away, Some(Busy), None, Away),
        ] {
            let mut ws = Workspace::new();
            ws.apply_me(User {
                status: Some(status),
                status_default: chosen,
                status_expires_at: expires,
                ..me()
            });
            apply_event(&mut ws, &SessionEvent::ReadyWithoutUser);
            assert_eq!(ws.my_status(), want, "{status:?} {chosen:?} {expires:?}");
            // The load's own `/me` still says otherwise.
            ws.apply_me_read(
                User {
                    status: Some(Away),
                    ..me()
                },
                std::time::Instant::now(),
            );
            assert_eq!(ws.my_status(), Away);
        }
    }

    /// So does a saved user who is read only after the session is up.
    #[test]
    fn a_user_saved_and_read_late_shows_the_chosen_status() {
        for (up, want) in [(true, UserStatus::Busy), (false, UserStatus::Offline)] {
            let mut ws = Workspace::new();
            if up {
                apply_event(&mut ws, &SessionEvent::ReadyWithoutUser);
            }
            assert!(ws.apply_cached(crate::cache::CachedState {
                me: Some(User {
                    status_default: Some(UserStatus::Busy),
                    ..me()
                }),
                ..Default::default()
            }));
            assert_eq!(ws.my_status(), want);
        }
    }

    /// Of data saved and read after the server told of a room only the user is
    /// taken, and only where none is known.
    #[test]
    fn a_room_event_before_the_saved_data_leaves_its_user() {
        use rocketchat::session::ChangeKind;
        let saved = || crate::cache::CachedState {
            me: Some(User {
                status_default: Some(UserStatus::Busy),
                ..me()
            }),
            subscriptions: vec![sub("saved")],
            ..Default::default()
        };
        for known in [None, Some("somebody")] {
            let mut ws = Workspace::new();
            if let Some(id) = known {
                let (id, name) = (id.to_owned(), Some("known".to_owned()));
                ws.apply_me(User {
                    id,
                    username: name,
                    ..me()
                });
            }
            apply_event(&mut ws, &SessionEvent::ReadyWithoutUser);
            let told = SessionEvent::SubscriptionChanged {
                kind: ChangeKind::Inserted,
                sub: Box::new(sub("told")),
            };
            apply_event(&mut ws, &told);
            ws.take_changes();
            assert!(!ws.apply_cached(saved()));
            assert!(ws.room("told").is_some() && ws.room("saved").is_none());
            assert!(!ws.from_cache() && ws.me_unconfirmed());
            let changed = ws.take_changes().areas.contains(Dirty::ME);
            if known.is_none() {
                assert_eq!(ws.user_id(), Some("me"));
                assert_eq!(ws.my_status(), UserStatus::Busy);
                assert!(changed);
            } else {
                assert_eq!(ws.user_id(), known);
                assert!(!changed);
            }
        }
    }

    #[test]
    fn dispatcher_applies_events() {
        let mut ws = Workspace::new();
        assert_eq!(
            apply_event(&mut ws, &SessionEvent::Ready { me: Box::new(me()) }),
            Followup::InitialLoad
        );
        assert_eq!(ws.username(), Some("alice"));
        assert_eq!(*ws.connection(), ConnectionState::Connected);

        apply_event(
            &mut ws,
            &SessionEvent::SubscriptionChanged {
                kind: ChangeKind::Inserted,
                sub: Box::new(sub("r1")),
            },
        );
        apply_event(
            &mut ws,
            &SessionEvent::RoomChanged {
                kind: ChangeKind::Inserted,
                room: Box::new(Room {
                    id: "r1".into(),
                    t: RoomType::Channel,
                    name: Some("general".into()),
                    ..Default::default()
                }),
            },
        );
        assert!(
            ws.room("r1")
                .is_some_and(|e| e.sub.is_some() && e.room.is_some())
        );

        ws.open_room("r1");
        for (i, id) in ["a", "b", "c"].iter().enumerate() {
            apply_event(
                &mut ws,
                &SessionEvent::Message {
                    message: Box::new(msg("r1", id, 1000 + i as i64, "bob")),
                    room_participant: true,
                },
            );
        }
        assert_eq!(ws.timeline("r1").unwrap().len(), 3);
        // Ephemeral messages are flagged as such.
        apply_event(
            &mut ws,
            &SessionEvent::EphemeralMessage(Box::new(msg("r1", "e", 1003, "rocket.cat"))),
        );
        assert!(ws.is_ephemeral("r1", "e"));
        assert!(!ws.is_ephemeral("r1", "c"));
        apply_event(
            &mut ws,
            &SessionEvent::MessageDeleted {
                rid: "r1".into(),
                id: "e".into(),
            },
        );
        apply_event(
            &mut ws,
            &SessionEvent::MessageDeleted {
                rid: "r1".into(),
                id: "a".into(),
            },
        );
        assert_eq!(ws.timeline("r1").unwrap().len(), 2);

        // Bulk delete by time range (exclusive bounds).
        let bulk = BulkDelete {
            rid: "r1".into(),
            ts: rocketchat::session::TimeRange {
                gt: Some(RcDate::from_millis(1000).unwrap()),
                lt: Some(RcDate::from_millis(1002).unwrap()),
                ..Default::default()
            },
            ..Default::default()
        };
        apply_event(&mut ws, &SessionEvent::MessagesDeletedBulk(Box::new(bulk)));
        let ids: Vec<_> = ws
            .timeline("r1")
            .unwrap()
            .messages()
            .map(|m| m.id.clone())
            .collect();
        assert_eq!(ids, vec!["c".to_owned()]);

        apply_event(
            &mut ws,
            &SessionEvent::UserActivity {
                rid: "r1".into(),
                username: "bob".into(),
                activities: vec!["user-typing".into()],
                tmid: None,
            },
        );
        assert!(
            ws.typing_label("r1", None, std::time::Instant::now())
                .is_some()
        );

        apply_event(
            &mut ws,
            &SessionEvent::UserStatus {
                uid: "bob-id".into(),
                username: "bob".into(),
                status: UserStatus::Busy,
                status_text: None,
                status_text_cut: false,
                status_expires_at: None,
            },
        );
        let changes = ws.take_changes();
        assert!(
            changes
                .areas
                .contains(Dirty::ROOMS | Dirty::TIMELINES | Dirty::TYPING)
        );
        assert!(changes.areas.contains(Dirty::PRESENCE));

        // Subscription removal drops the room.
        apply_event(
            &mut ws,
            &SessionEvent::SubscriptionChanged {
                kind: ChangeKind::Removed,
                sub: Box::new(sub("r1")),
            },
        );
        assert!(ws.room("r1").is_none());
    }

    #[test]
    fn user_data_is_ignored_and_me_changed_applied() {
        let mut ws = Workspace::new();
        apply_event(&mut ws, &SessionEvent::Ready { me: Box::new(me()) });
        let name = ws.me().and_then(|m| m.name.clone());
        apply_event(
            &mut ws,
            &SessionEvent::UserData(serde_json::json!({
                "id": "me", "type": "updated", "diff": {"name": "SPOOF", "username": "spoof"}
            })),
        );
        assert_eq!(ws.username(), Some("alice"));
        assert_eq!(ws.me().and_then(|m| m.name.clone()), name);
        let mut fetched = me();
        fetched.name = Some("Alice Renamed".into());
        apply_event(
            &mut ws,
            &SessionEvent::MeChanged(Box::new(fetched), std::time::Instant::now()),
        );
        assert_eq!(
            ws.me().and_then(|m| m.name.as_deref()),
            Some("Alice Renamed")
        );
    }

    #[test]
    fn user_status_events_carry_my_status_expiry() {
        let mut ws = Workspace::new();
        apply_event(&mut ws, &SessionEvent::Ready { me: Box::new(me()) });
        let at = rocketchat::RcDate::parse_iso("2026-11-27T21:00:00.000Z");
        let status =
            |uid: &str, text: &str, expires: Option<rocketchat::RcDate>| SessionEvent::UserStatus {
                uid: uid.into(),
                username: "x".into(),
                status: UserStatus::Busy,
                status_text: Some(text.into()),
                status_text_cut: false,
                status_expires_at: expires,
            };
        // Set from another client.
        apply_event(&mut ws, &status("me", "Vacation", at));
        assert_eq!(ws.me().and_then(|m| m.status_expires_at), at);
        assert_eq!(ws.my_status_expiry(0), at);
        assert_eq!(ws.my_status(), UserStatus::Busy);
        // Another user's expiry is not mine.
        apply_event(&mut ws, &status("bob-id", "Away", None));
        assert_eq!(ws.me().and_then(|m| m.status_expires_at), at);
        // Only the expiry changes (same status and text): still applied.
        let later = rocketchat::RcDate::parse_iso("2026-11-28T21:00:00.000Z");
        ws.take_changes();
        apply_event(&mut ws, &status("me", "Vacation", later));
        assert_eq!(ws.me().and_then(|m| m.status_expires_at), later);
        assert!(ws.take_changes().areas.contains(Dirty::ME));
        // Cleared (by the server when it expired, or by another client).
        apply_event(&mut ws, &status("me", "", None));
        assert_eq!(ws.me().and_then(|m| m.status_expires_at), None);
        assert_eq!(ws.me().and_then(|m| m.status_text.clone()), None);
    }

    #[test]
    fn dispatcher_followups() {
        let mut ws = Workspace::new();
        assert_eq!(
            apply_event(
                &mut ws,
                &SessionEvent::Resync {
                    reason: ResyncReason::Reconnected,
                    complete: true,
                }
            ),
            Followup::Resync { reconnected: true }
        );
        assert_eq!(
            apply_event(
                &mut ws,
                &SessionEvent::Resync {
                    reason: ResyncReason::Overflow,
                    complete: true,
                }
            ),
            Followup::Resync { reconnected: false }
        );
        assert_eq!(
            apply_event(
                &mut ws,
                &SessionEvent::Connection(RcConn::Reconnecting {
                    attempt: 2,
                    retry_in: Duration::from_secs(1),
                    reason: "x".into(),
                    failure: None,
                })
            ),
            Followup::None
        );
        assert_eq!(
            *ws.connection(),
            ConnectionState::Reconnecting {
                attempt: 2,
                reason: None
            }
        );
        assert_eq!(
            apply_event(
                &mut ws,
                &SessionEvent::LoggedOut {
                    reason: "revoked".into()
                }
            ),
            Followup::LoggedOut("revoked".into())
        );
        // A later Closed does not hide the logged-out state.
        apply_event(&mut ws, &SessionEvent::Connection(RcConn::Closed));
        assert_eq!(*ws.connection(), ConnectionState::LoggedOut);
        assert_eq!(
            apply_event(
                &mut ws,
                &SessionEvent::AvatarUpdated {
                    username: Some("bob".into()),
                    rid: None,
                    etag: None
                }
            ),
            Followup::AvatarChanged {
                username: Some("bob".into()),
                uid: None,
                rid: None
            }
        );
        // With bob's id known (presence), `/avatar/uid/` copies go too.
        ws.apply_user_status(
            "B1",
            Some("bob"),
            rocketchat::models::UserStatus::Online,
            None,
        );
        assert_eq!(
            apply_event(
                &mut ws,
                &SessionEvent::AvatarUpdated {
                    username: Some("bob".into()),
                    rid: None,
                    etag: None
                }
            ),
            Followup::AvatarChanged {
                username: Some("bob".into()),
                uid: Some("B1".into()),
                rid: None
            }
        );
    }

    fn ready() -> Workspace {
        let mut ws = Workspace::new();
        apply_event(&mut ws, &SessionEvent::Ready { me: Box::new(me()) });
        for rid in ["r1", "r2"] {
            apply_event(
                &mut ws,
                &SessionEvent::SubscriptionChanged {
                    kind: ChangeKind::Inserted,
                    sub: Box::new(sub(rid)),
                },
            );
        }
        ws
    }

    fn ids(ws: &Workspace, rid: &str) -> Vec<String> {
        ws.timeline(rid)
            .map(|t| t.messages().map(|m| m.id.clone()).collect())
            .unwrap_or_default()
    }

    fn put(ws: &mut Workspace, m: Message) {
        apply_event(
            ws,
            &SessionEvent::Message {
                message: Box::new(m),
                room_participant: true,
            },
        );
    }

    #[test]
    fn private_setting_events_stay_out_of_the_workspace() {
        use rocketchat::models::Setting;
        let setting = |kind, id: &str, value: &str, public| SessionEvent::SettingChanged {
            kind,
            setting: Box::new(Setting {
                id: id.into(),
                value: value.into(),
                ..Default::default()
            }),
            public,
        };
        let mut ws = ready();
        apply_event(
            &mut ws,
            &setting(ChangeKind::Updated, "Site_Name", "Public", true),
        );
        let _ = ws.take_changes();
        let rev = ws.revision(Dirty::SETTINGS);
        // `private-settings-changed` carries server secrets in clear.
        for kind in [ChangeKind::Inserted, ChangeKind::Updated] {
            apply_event(&mut ws, &setting(kind, "SMTP_Password", "hunter2", false));
        }
        // The private copy of a public change is not applied either.
        apply_event(
            &mut ws,
            &setting(ChangeKind::Updated, "Site_Name", "Private copy", false),
        );
        apply_event(
            &mut ws,
            &setting(ChangeKind::Removed, "Site_Name", "", false),
        );
        assert_eq!(ws.settings().get("SMTP_Password"), None);
        assert_eq!(ws.settings().str("Site_Name"), Some("Public"));
        assert_eq!(ws.settings().len(), 1);
        assert_eq!(ws.revision(Dirty::SETTINGS), rev);
        assert!(!ws.pending_changes().areas.contains(Dirty::SETTINGS));
    }

    #[test]
    fn force_logout_and_roles() {
        let mut ws = ready();
        assert_eq!(
            apply_event(&mut ws, &SessionEvent::ForceLogout { session_id: None }),
            Followup::LoggedOut("force_logout".into())
        );
        assert_eq!(*ws.connection(), ConnectionState::LoggedOut);

        // `sessions/logout` of another device reaches every connection of the
        // user: only the named session is logged out.
        let mut ws = ready();
        let other = SessionEvent::ForceLogout {
            session_id: Some("other-ddp-session".into()),
        };
        assert_eq!(
            apply_event_for(&mut ws, &other, Some("my-ddp-session")),
            Followup::None
        );
        assert_eq!(apply_event(&mut ws, &other), Followup::None);
        assert_eq!(*ws.connection(), ConnectionState::Connected);
        let mine = SessionEvent::ForceLogout {
            session_id: Some("my-ddp-session".into()),
        };
        assert_eq!(
            apply_event_for(&mut ws, &mine, Some("my-ddp-session")),
            Followup::LoggedOut("force_logout".into())
        );
        assert_eq!(*ws.connection(), ConnectionState::LoggedOut);
        // Without a session id (key reset): every session.
        let mut ws = ready();
        assert_eq!(
            apply_event_for(
                &mut ws,
                &SessionEvent::ForceLogout { session_id: None },
                Some("my-ddp-session")
            ),
            Followup::LoggedOut("force_logout".into())
        );

        let mut ws = ready();
        let role = |kind: &str| {
            SessionEvent::RolesChanged(Box::new(rocketchat::session::RoleAssignment {
                kind: kind.into(),
                role: "moderator".into(),
                user: Some(UserRef {
                    id: "me".into(),
                    username: Some("alice".into()),
                    name: None,
                }),
                scope: Some("r1".into()),
            }))
        };
        apply_event(&mut ws, &role("added"));
        assert!(
            ws.subscription("r1")
                .and_then(|s| s.roles.clone())
                .is_some_and(|r| r.contains(&"moderator".to_owned()))
        );
        apply_event(&mut ws, &role("removed"));
        assert!(
            !ws.subscription("r1")
                .and_then(|s| s.roles.clone())
                .unwrap_or_default()
                .contains(&"moderator".to_owned())
        );
    }

    #[test]
    fn bulk_delete_variants() {
        let mut ws = ready();
        ws.open_room("r1");
        let mut pinned = msg("r1", "pinned", 10, "bob");
        pinned.pinned = Some(true);
        let mut disc = msg("r1", "disc", 11, "bob");
        disc.drid = Some("d1".into());
        for m in [
            msg("r1", "a", 1, "bob"),
            msg("r1", "b", 2, "eve"),
            pinned,
            disc,
            msg("r1", "c", 12, "bob"),
        ] {
            put(&mut ws, m);
        }
        let all = rocketchat::session::TimeRange::default();
        // ids win over the range.
        let by_ids = BulkDelete {
            rid: "r1".into(),
            ids: Some(vec!["a".into()]),
            ts: all.clone(),
            ..Default::default()
        };
        apply_event(
            &mut ws,
            &SessionEvent::MessagesDeletedBulk(Box::new(by_ids)),
        );
        assert!(!ids(&ws, "r1").contains(&"a".to_owned()));
        // users filter + excludePinned + ignoreDiscussion.
        let filtered = BulkDelete {
            rid: "r1".into(),
            ts: all.clone(),
            users: vec!["bob".into()],
            exclude_pinned: true,
            ignore_discussion: true,
            ..Default::default()
        };
        apply_event(
            &mut ws,
            &SessionEvent::MessagesDeletedBulk(Box::new(filtered)),
        );
        assert_eq!(ids(&ws, "r1"), vec!["b", "pinned", "disc"]);
        // filesOnly: nothing removed, resync requested.
        let files = BulkDelete {
            rid: "r1".into(),
            ts: all,
            files_only: Some(true),
            ..Default::default()
        };
        assert_eq!(
            apply_event(&mut ws, &SessionEvent::MessagesDeletedBulk(Box::new(files))),
            Followup::Resync { reconnected: false }
        );
        assert_eq!(ids(&ws, "r1").len(), 3);
    }

    #[test]
    fn non_participant_messages_and_imports() {
        let mut ws = ready();
        // A public channel the user never joined and has not opened: ignored.
        apply_event(
            &mut ws,
            &SessionEvent::Message {
                message: Box::new(msg("foreign", "x", 1, "bob")),
                room_participant: false,
            },
        );
        assert!(ws.timeline("foreign").is_none());
        // ... but kept while that room is open (previewed).
        ws.open_room("foreign");
        apply_event(
            &mut ws,
            &SessionEvent::Message {
                message: Box::new(msg("foreign", "y", 2, "bob")),
                room_participant: false,
            },
        );
        assert_eq!(ids(&ws, "foreign"), vec!["y"]);
        // MessagesRead clears the unread flag before `until`; without `until`
        // it changes nothing.
        let mut unread = msg("foreign", "z", 3, "bob");
        unread.unread = Some(true);
        put(&mut ws, unread);
        let read = |until: Option<RcDate>| SessionEvent::MessagesRead {
            rid: "foreign".into(),
            until,
            tmid: None,
        };
        let version = ws.timeline("foreign").unwrap().version();
        apply_event(&mut ws, &read(None));
        let t = ws.timeline("foreign").unwrap();
        assert_eq!(t.version(), version);
        assert_eq!(t.get("z").unwrap().message.unread, Some(true));
        apply_event(&mut ws, &read(RcDate::from_millis(4)));
        assert!(
            ws.timeline("foreign")
                .unwrap()
                .messages()
                .all(|m| m.unread.is_none())
        );
        // MessagesImported resets the room's timeline.
        assert_eq!(
            apply_event(
                &mut ws,
                &SessionEvent::MessagesImported {
                    rid: "foreign".into()
                }
            ),
            Followup::RoomReset("foreign".into())
        );
        let t = ws.timeline("foreign").unwrap();
        assert!(t.has_seeded() && !t.pagination.loaded);
    }

    #[test]
    fn uikit_events_route_to_hooks() {
        use crate::uikit::SessionHook;
        use rocketchat::uikit::ServerInteraction;
        let mut ws = Workspace::new();
        let si = ServerInteraction::from_value(serde_json::json!({
            "type": "modal.open", "triggerId": "t1", "appId": "app1",
            "view": {"id": "v1", "appId": "app1", "blocks": []}
        }));
        assert_eq!(
            apply_event(&mut ws, &SessionEvent::UiInteraction(Box::new(si.clone()))),
            Followup::UiKit(SessionHook::Interaction(Box::new(si)))
        );
        for ev in [
            SessionEvent::Banner(serde_json::json!({})),
            SessionEvent::BannerChanged {
                banner_id: "b".into(),
            },
        ] {
            assert_eq!(
                apply_event(&mut ws, &ev),
                Followup::UiKit(SessionHook::Banners)
            );
        }
        let apps = SessionEvent::Unknown {
            collection: "stream-apps".into(),
            event_name: "apps".into(),
            args: serde_json::json!([["actions/changed", []]]),
        };
        assert_eq!(
            apply_event(&mut ws, &apps),
            Followup::UiKit(SessionHook::Apps(Box::new(
                rocketchat::models::AppsStreamEvent::ActionsChanged
            )))
        );
        let other = SessionEvent::Unknown {
            collection: "stream-x".into(),
            event_name: "y".into(),
            args: serde_json::json!([]),
        };
        assert_eq!(apply_event(&mut ws, &other), Followup::None);
    }
}
