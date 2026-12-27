//! Which actions a message allows: the desktop's message menu (hover
//! toolbar, "more" menu, right-click menu) without its icons, labels and
//! menus, shared with the mobile facade. Every entry is gated with the
//! [`crate::permissions`] helpers; the encryption rules of
//! [`encryption_keeps`] are applied on top by the caller, which knows
//! whether it decrypted a message.

use chrono::{DateTime, Utc};
use rocketchat::models::{Message, RoomType};

use crate::Workspace;
use crate::e2e::outgoing::{self, Mode};
use crate::own_state::{self, OwnState};
use crate::permissions as perm;
use crate::service_sync::valid_id;

/// One message action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Act {
    React,
    ReplyInThread,
    Quote,
    /// Quote it in the direct message with its author.
    ReplyInDm,
    /// Who reacted (dialog).
    Reactions,
    CopyText,
    CopyLink,
    /// Forward to another room (quick switcher in forward mode).
    Forward,
    /// Start selecting messages (room timeline only); the timeline handles it.
    Select,
    /// Who has read it (dialog).
    ReadReceipts,
    Edit,
    Pin,
    Unpin,
    Star,
    Unstar,
    /// Star a thread parent while starred threads are listed in Favorites:
    /// the same call, worded for what the user sees.
    StarThread,
    UnstarThread,
    /// "Remind me…" / "Edit reminder…" (the reminder dialog).
    Remind,
    EditReminder,
    /// Later status of a message the user starred.
    LaterDone,
    LaterReopen,
    MarkUnread,
    StartDiscussion,
    Follow,
    Unfollow,
    /// Keep the thread listed in the sidebar's Threads section (local, not
    /// the server-side pin).
    KeepInSidebar,
    RemoveFromSidebar,
    Report,
    /// Report the message's author to the workspace's moderators.
    ReportUser,
    Delete,
}

/// Actions the current user may take on `m` (sent messages only; pending and
/// failed messages have retry/discard instead), in menu order. `has_text`
/// says whether the message has text to copy (asked only for a message that
/// is not a system message): this function reads no message text.
pub fn available(
    ws: &Workspace,
    m: &Message,
    now: DateTime<Utc>,
    has_text: impl FnOnce() -> bool,
) -> Vec<Act> {
    let mut v = Vec::new();
    if m.is_system() {
        return v;
    }
    let rid = m.rid.as_str();
    let me = ws.user_id();
    let own = me.is_some_and(|id| id == m.u.id);
    let subscribed = ws.subscription(rid).is_some();
    if perm::can_react(ws, rid) {
        v.push(Act::React);
    }
    if m.tmid.is_none() && perm::can_reply_in_thread(ws, m) {
        v.push(Act::ReplyInThread);
    }
    if perm::can_post(ws, rid) {
        v.push(Act::Quote);
    }
    if can_reply_in_dm(ws, m) {
        v.push(Act::ReplyInDm);
    }
    if m.reactions
        .as_ref()
        .is_some_and(|r| r.values().any(|x| !x.usernames.is_empty()))
    {
        v.push(Act::Reactions);
    }
    if has_text() {
        v.push(Act::CopyText);
    }
    v.push(Act::CopyLink);
    let omnichannel = ws
        .room(rid)
        .is_some_and(|e| e.room_type() == RoomType::Livechat);
    if !omnichannel {
        v.push(Act::Forward);
        v.push(Act::Select);
    }
    if crate::receipts::offers_list(ws, m) {
        v.push(Act::ReadReceipts);
    }
    // Never for a message the gate shortened: the edit would save the kept
    // beginning over the original.
    if perm::can_edit_message(ws, m, now) && perm::bound_edit_refusal(m).is_none() {
        v.push(Act::Edit);
    }
    if perm::can_pin(ws, rid) {
        v.push(if m.pinned == Some(true) {
            Act::Unpin
        } else {
            Act::Pin
        });
    }
    if let Some(starred) = star_thread_offer(ws, m) {
        v.push(if starred {
            Act::UnstarThread
        } else {
            Act::StarThread
        });
    } else if perm::can_star(ws, rid) {
        // Both when a cut `starred` leaves the user's own state unknown.
        let starred = own_state::star(m, me);
        if starred.may_be_out() {
            v.push(Act::Star);
        }
        if starred.may_be_in() {
            v.push(Act::Unstar);
        }
    }
    let omni = ws
        .room(rid)
        .is_some_and(|e| matches!(e.room_type(), RoomType::Livechat | RoomType::Voip));
    if ws.later_tracking() && !omni && later_ids(m) && me.is_some_and(|id| m.is_starred_by(id)) {
        let status = ws.later().status_of(&m.id, crate::later::ts_ms(m));
        v.push(if status == crate::later::LaterStatus::InProgress {
            Act::LaterDone
        } else {
            Act::LaterReopen
        });
    }
    if me.is_some() && subscribed && !omni && reminder_ids(m) {
        v.push(if ws.reminders().get(&m.id).is_some() {
            Act::EditReminder
        } else {
            Act::Remind
        });
    }
    if subscribed && !own && !omnichannel {
        v.push(Act::MarkUnread);
    }
    // The web client's "Start a discussion" (prefills the parent room and
    // the message); not offered on thread replies, as in the web.
    if m.tmid.is_none() && perm::can_start_discussion_from(ws, m) {
        v.push(Act::StartDiscussion);
    }
    if ws.settings().threads_enabled() && !omnichannel {
        // Like the web: any message; a reply follows its parent thread.
        let parent = match m.tmid.as_deref() {
            Some(tmid) => ws.thread(tmid).and_then(|t| t.parent()).or_else(|| {
                ws.timeline(rid)
                    .and_then(|t| t.get(tmid))
                    .map(|p| &p.message)
            }),
            None => Some(m),
        };
        // Both when a cut `replies` leaves the user's own state unknown.
        let following = parent.map_or(OwnState::No, |p| own_state::follow(p, me));
        if following.may_be_out() {
            v.push(Act::Follow);
        }
        if following.may_be_in() {
            v.push(Act::Unfollow);
        }
    }
    if let Some(kept) = kept_thread_of(m).and_then(|tmid| keep_offer(ws, rid, tmid)) {
        v.push(if kept {
            Act::RemoveFromSidebar
        } else {
            Act::KeepInSidebar
        });
    }
    if subscribed && !own && me.is_some() && !omnichannel {
        v.push(Act::Report);
        // The gate empties an author id over its bound.
        if !m.u.id.is_empty() {
            v.push(Act::ReportUser);
        }
    }
    if perm::can_delete_message(ws, m, now) {
        v.push(Act::Delete);
    }
    v
}

/// Whether `m` can be answered in the direct message with its author, as in
/// the web: a message of somebody else in a channel, a group, a team or a
/// discussion the user is in, whose author has an id and a user name (the gate
/// drops ones over their bounds). The user may create direct messages, or is
/// in one with the author already.
pub fn can_reply_in_dm(ws: &Workspace, m: &Message) -> bool {
    let rid = m.rid.as_str();
    let kind = ws.room(rid).map(|e| e.room_type());
    !m.is_system()
        && ws.subscription(rid).is_some()
        && matches!(kind, Some(RoomType::Channel | RoomType::Private))
        && ws.user_id().is_some_and(|me| me != m.u.id)
        && !m.u.id.is_empty()
        && m.u.username.as_deref().is_some_and(|u| !u.is_empty())
        && (perm::can_create_dm(ws) || crate::moderation::direct_with(ws, &m.u.id).is_some())
}

/// Whether Later can record a status for `m`: its room and message ids can
/// key a synced entry (`service_sync::valid_id`; otherwise the edit fails
/// with `InvalidId`).
pub fn later_ids(m: &Message) -> bool {
    valid_id(&m.rid) && valid_id(&m.id)
}

/// Whether a reminder can be set on `m`: as [`later_ids`], and its thread id
/// when it is a reply.
pub fn reminder_ids(m: &Message) -> bool {
    later_ids(m) && m.tmid.as_deref().is_none_or(valid_id)
}

/// Whether threads of room `rid` can be kept in the sidebar: threads on,
/// a sidebar Threads mode that lists kept threads, a signed-in user and no
/// omnichannel room.
pub fn can_keep_threads(ws: &Workspace, rid: &str) -> bool {
    ws.settings().threads_enabled()
        && ws.thread_index().kept_enabled()
        && ws.user_id().is_some()
        && !ws
            .room(rid)
            .is_some_and(|e| e.room_type() == RoomType::Livechat)
}

/// Whether thread `tmid` of room `rid` gets a keep/remove toggle, and if
/// so whether it is kept now. Keeping needs a subscription (kept threads
/// are listed only for subscribed rooms); an already kept thread can always
/// be removed.
pub fn keep_offer(ws: &Workspace, rid: &str, tmid: &str) -> Option<bool> {
    if !can_keep_threads(ws, rid) {
        return None;
    }
    let kept = ws.thread_index().is_kept(tmid);
    (kept || ws.subscription(rid).is_some()).then_some(kept)
}

/// Whether `m` is a thread parent whose star puts the thread into the
/// sidebar's Favorites, and if so whether it is starred now (as the sidebar
/// shows it).
pub fn star_thread_offer(ws: &Workspace, m: &Message) -> Option<bool> {
    let idx = ws.thread_index();
    let parent = m.tmid.is_none() && m.tcount.is_some_and(|c| c > 0);
    let omnichannel = ws
        .room(&m.rid)
        .is_some_and(|e| matches!(e.room_type(), RoomType::Livechat | RoomType::Voip));
    (parent && idx.pins_enabled() && !omnichannel && perm::can_star(ws, &m.rid))
        .then(|| idx.is_starred(&m.id))
}

/// The thread "Keep in sidebar" acts on for `m`: its thread for a reply,
/// itself for a parent with replies.
pub fn kept_thread_of(m: &Message) -> Option<&str> {
    match m.tmid.as_deref() {
        Some(tmid) => Some(tmid),
        None => m.tcount.is_some_and(|c| c > 0).then_some(m.id.as_str()),
    }
}

/// Why a message cannot be edited as far as encryption goes ([`check_edit`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditBlock {
    /// The gate shortened it ([`perm::bound_edit_refusal`]): an edit would
    /// save the kept part over the original.
    Bound(perm::BoundEditRefusal),
    /// An encrypted message that is not shown decrypted.
    Unreadable,
    /// An encrypted message whose room cannot be written to encrypted now.
    Unavailable,
    /// A plaintext message in a room that must stay encrypted.
    PlaintextRefused,
    /// A plaintext message in an encrypted room without its key, or whose
    /// state is unknown (the composer's blocked state).
    Blocked,
}

/// Whether `m` is an end-to-end encrypted message (`t: e2e`).
fn is_e2e(m: &Message) -> bool {
    m.t.as_deref() == Some("e2e")
}

/// Why a plaintext message of `rid` cannot be edited (with plaintext), if it
/// cannot: the room must stay encrypted, or its state is unknown.
pub fn plain_edit_block(ws: &Workspace, rid: &str) -> Option<EditBlock> {
    match outgoing::mode(ws, rid) {
        Mode::Plain | Mode::Unencrypted => None,
        Mode::Blocked => Some(EditBlock::Blocked),
        Mode::Encrypt(_) => Some(EditBlock::PlaintextRefused),
    }
}

/// Whether `m` can be edited: never when the gate shortened it
/// ([`perm::bound_edit_refusal`], checked first); an encrypted message only
/// when it is shown decrypted (`decrypted`, which the caller knows) and the
/// room key is ready; a plaintext message where a new message would go out
/// readable too ([`plain_edit_block`]: it cannot be turned into an encrypted
/// one).
pub fn check_edit(ws: &Workspace, m: &Message, decrypted: bool) -> Result<(), EditBlock> {
    if let Some(r) = perm::bound_edit_refusal(m) {
        return Err(EditBlock::Bound(r));
    }
    if !is_e2e(m) {
        return match plain_edit_block(ws, &m.rid) {
            Some(b) => Err(b),
            None => Ok(()),
        };
    }
    if !decrypted {
        return Err(EditBlock::Unreadable);
    }
    match outgoing::mode(ws, &m.rid) {
        Mode::Encrypt(_) => Ok(()),
        _ => Err(EditBlock::Unavailable),
    }
}

/// The text an edit of `m` starts from and replaces, as the server takes it
/// (`updateMessage`: `msgText = attachments?.[0]?.description ?? msg`, and an
/// edit's text goes into that description when it is not `undefined`): the
/// first attachment's description when it has one (a file's caption, also
/// an empty one), otherwise `msg`. An encrypted message always `msg`: its
/// edit replaces the payload's `msg`, never the description.
pub fn edit_source(m: &Message) -> &str {
    if m.is_encrypted() {
        return &m.msg;
    }
    m.attachments
        .as_ref()
        .and_then(|a| a.first())
        .and_then(|a| a.description.as_deref())
        .unwrap_or(&m.msg)
}

/// The actions [`available`] lists that `m` keeps as far as encryption goes:
/// none of copy link, forward, replying in a direct message and selecting for
/// an encrypted message (§10, like the web), edit only where [`check_edit`] allows it, and quoting and
/// copying the text of an encrypted message only when it is shown decrypted
/// (`decrypted`). A stub whose `content` the gate removed counts as not
/// decrypted, whatever its marker says; the web's confirm-upload edge (a
/// stub without the mark) keeps its actions as before.
pub fn encryption_keeps(ws: &Workspace, m: &Message, decrypted: bool) -> impl Fn(Act) -> bool {
    let decrypted = decrypted && !(crate::e2e::shown::is_stub(m) && m.bounded.encrypted_too_large);
    let e2e = is_e2e(m);
    let editable = check_edit(ws, m, decrypted).is_ok();
    move |a| match a {
        Act::Edit => editable,
        Act::CopyLink | Act::Forward | Act::ReplyInDm | Act::Select => !e2e,
        Act::Quote | Act::CopyText => !e2e || decrypted,
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use serde_json::{Value, json};

    fn msg(extra: Value) -> Message {
        let mut v = json!({"_id": "m1", "rid": "r1", "msg": "hello", "u": {"_id": "me"}});
        for (k, x) in extra.as_object().unwrap() {
            v[k] = x.clone();
        }
        serde_json::from_value(v).unwrap()
    }

    /// A room `r1` of the kind `t` with a message of `bob`; `create`: the user
    /// may create direct messages; `dm`: is in one with `bob`.
    fn dm_ws(t: RoomType, create: bool, dm: bool) -> Workspace {
        use rocketchat::models::{Permission, Room, Subscription, User};
        let mut rooms = vec![("r1", t, None)];
        if dm {
            let uids = vec!["bob".to_owned(), "me".to_owned()];
            rooms.push(("d1", RoomType::Direct, Some(uids)));
        }
        let mut ws = Workspace::new();
        ws.apply_initial(crate::sync::InitialData {
            me: User {
                id: "me".into(),
                username: Some("me".into()),
                roles: Some(vec!["user".into()]),
                ..Default::default()
            },
            subscriptions: rooms
                .iter()
                .map(|(rid, t, _)| Subscription {
                    rid: (*rid).into(),
                    t: *t,
                    ..Default::default()
                })
                .collect(),
            permissions: Some(vec![Permission {
                id: "create-d".into(),
                roles: if create { vec!["user".into()] } else { vec![] },
                updated_at: None,
            }]),
            rooms: rooms
                .into_iter()
                .map(|(rid, t, uids)| Room {
                    id: rid.into(),
                    t,
                    uids,
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        });
        ws
    }

    /// Who may answer a message in the direct message with its author.
    #[test]
    fn a_reply_in_a_direct_message_follows_the_web() {
        let offered = |ws: &Workspace, m: &Message| {
            let listed = available(ws, m, Utc::now(), || true).contains(&Act::ReplyInDm);
            assert_eq!(listed, can_reply_in_dm(ws, m));
            listed
        };
        let bob = |extra: Value| {
            let mut m = msg(json!({"u": {"_id": "bob", "username": "bob"}}));
            let v: Message = msg(extra);
            (m.t, m.tmid) = (v.t, v.tmid);
            m
        };
        let plain = bob(json!({}));
        for (t, room) in [
            (RoomType::Channel, true),
            (RoomType::Private, true),
            (RoomType::Direct, false),
            (RoomType::Livechat, false),
            (RoomType::Voip, false),
        ] {
            for (create, dm) in [(true, false), (false, true), (true, true), (false, false)] {
                let ws = dm_ws(t, create, dm);
                let want = room && (create || dm);
                assert_eq!(offered(&ws, &plain), want, "{t:?} {create} {dm}");
            }
        }
        let ws = dm_ws(RoomType::Channel, true, true);
        assert!(offered(&ws, &bob(json!({"tmid": "p"}))), "a thread's reply");
        assert!(!offered(&ws, &bob(json!({"t": "uj"}))), "a system message");
        for (who, what) in [
            (json!({"_id": "me", "username": "me"}), "an own message"),
            (json!({"_id": "bob"}), "no user name"),
            (json!({"_id": "bob", "username": ""}), "an empty user name"),
            (json!({"_id": "", "username": "bob"}), "no id"),
        ] {
            assert!(!offered(&ws, &msg(json!({ "u": who }))), "{what}");
        }
        // Another person's direct message is none with this author.
        let ws = dm_ws(RoomType::Channel, false, true);
        let carol = msg(json!({"u": {"_id": "carol", "username": "carol"}}));
        assert!(!offered(&ws, &carol));
        // A room that is only looked at.
        let mut ws = dm_ws(RoomType::Channel, true, true);
        let gone = ws.subscription("r1").unwrap().clone();
        let room = ws.room("r1").unwrap().room.clone().unwrap();
        ws.apply_subscription(crate::workspace::Change::Removed, gone);
        ws.apply_room(crate::workspace::Change::Updated, room);
        assert!(ws.room("r1").is_some() && !offered(&ws, &plain));
    }

    /// Its link would show an encrypted message to nobody, decrypted or not.
    #[test]
    fn an_encrypted_message_is_not_answered_in_a_direct_message() {
        let ws = dm_ws(RoomType::Private, true, true);
        for decrypted in [false, true] {
            assert!(!encryption_keeps(&ws, &msg(json!({"t": "e2e"})), decrypted)(Act::ReplyInDm));
            assert!(encryption_keeps(&ws, &msg(json!({})), decrypted)(
                Act::ReplyInDm
            ));
        }
    }

    /// What an edit replaces: a file's caption when the message has one
    /// (also an empty one, as the server's `??`), otherwise `msg`; for an
    /// encrypted message always `msg`, whatever its decrypted copy holds.
    #[test]
    fn edit_source_follows_the_server() {
        let caption =
            msg(json!({"msg": "", "attachments": [{"title": "f", "description": "the caption"}]}));
        assert_eq!(edit_source(&caption), "the caption");
        let both = msg(json!({"msg": "visible", "attachments": [{"description": "hidden"}]}));
        assert_eq!(edit_source(&both), "hidden");
        let empty = msg(json!({"msg": "text", "attachments": [{"description": ""}]}));
        assert_eq!(edit_source(&empty), "");
        let plain = msg(json!({"attachments": [{"title": "t"}]}));
        assert_eq!(edit_source(&plain), "hello");
        let none = msg(json!({}));
        assert_eq!(edit_source(&none), "hello");
        let encrypted = msg(json!({
            "t": "e2e",
            "msg": "the payload's text",
            "content": {"algorithm": "rc.v2.aes-sha2", "kid": "k", "iv": "aXY=", "ciphertext": "Y2lwaGVy"},
            "attachments": [{"title": "f", "description": "the decrypted caption"}],
        }));
        assert_eq!(edit_source(&encrypted), "the payload's text");
    }
}
