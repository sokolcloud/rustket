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
use crate::permissions as perm;

/// One message action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Act {
    React,
    ReplyInThread,
    Quote,
    /// Who reacted (dialog).
    Reactions,
    CopyText,
    CopyLink,
    /// Forward to another room (quick switcher in forward mode).
    Forward,
    /// Start selecting messages (room timeline only); the timeline handles it.
    Select,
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
    if perm::can_edit_message(ws, m, now) {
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
        let starred = me.is_some_and(|id| m.is_starred_by(id));
        v.push(if starred { Act::Unstar } else { Act::Star });
    }
    let omni = ws
        .room(rid)
        .is_some_and(|e| matches!(e.room_type(), RoomType::Livechat | RoomType::Voip));
    if ws.later_tracking() && !omni && me.is_some_and(|id| m.is_starred_by(id)) {
        let status = ws.later().status_of(&m.id, crate::later::ts_ms(m));
        v.push(if status == crate::later::LaterStatus::InProgress {
            Act::LaterDone
        } else {
            Act::LaterReopen
        });
    }
    if me.is_some() && subscribed && !omni {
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
        let replies = match m.tmid.as_deref() {
            Some(tmid) => ws
                .thread(tmid)
                .and_then(|t| t.parent())
                .or_else(|| {
                    ws.timeline(rid)
                        .and_then(|t| t.get(tmid))
                        .map(|p| &p.message)
                })
                .and_then(|p| p.replies.as_ref()),
            None => m.replies.as_ref(),
        };
        let following = me.is_some_and(|id| replies.is_some_and(|r| r.iter().any(|u| u == id)));
        v.push(if following {
            Act::Unfollow
        } else {
            Act::Follow
        });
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
        v.push(Act::ReportUser);
    }
    if perm::can_delete_message(ws, m, now) {
        v.push(Act::Delete);
    }
    v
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
        Mode::Encrypt(_) if outgoing::settings(ws).allow_unencrypted => None,
        Mode::Encrypt(_) => Some(EditBlock::PlaintextRefused),
    }
}

/// Whether `m` can be edited as far as encryption goes: an encrypted message
/// only when it is shown decrypted (`decrypted`, which the caller knows) and
/// the room key is ready; a plaintext message in an encrypted room only where
/// unencrypted messages are allowed (it cannot be turned into an encrypted
/// one).
pub fn check_edit(ws: &Workspace, m: &Message, decrypted: bool) -> Result<(), EditBlock> {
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

/// The actions [`available`] lists that `m` keeps as far as encryption goes:
/// none of copy link, forward and selecting for an encrypted message (§10,
/// like the web), edit only where [`check_edit`] allows it, and quoting and
/// copying the text of an encrypted message only when it is shown decrypted
/// (`decrypted`).
pub fn encryption_keeps(ws: &Workspace, m: &Message, decrypted: bool) -> impl Fn(Act) -> bool {
    let e2e = is_e2e(m);
    let editable = check_edit(ws, m, decrypted).is_ok();
    move |a| match a {
        Act::Edit => editable,
        Act::CopyLink | Act::Forward | Act::Select => !e2e,
        Act::Quote | Act::CopyText => !e2e || decrypted,
        _ => true,
    }
}
