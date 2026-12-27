//! Message actions (hover toolbar, "more" menu, right-click menu) and their
//! permission gating; permalinks.

use crate::i18n::t;
use chrono::{DateTime, Utc};
use rocketchat::ServerUrl;
use rocketchat::models::Message;
#[cfg(test)]
use rocketchat::models::RoomType;
use rustket_core::Workspace;
use rustket_core::actions as core;
use rustket_ui::icon::Icon;
use rustket_ui::widget::{MenuEntry, MenuItem};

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

impl Act {
    pub fn icon(self) -> Icon {
        match self {
            Act::React => Icon::SmilePlus,
            Act::ReplyInThread => Icon::MessageCircle,
            Act::Quote => Icon::Quote,
            Act::ReplyInDm => Icon::Reply,
            Act::Reactions => Icon::Users,
            Act::CopyText => Icon::Copy,
            Act::CopyLink => Icon::Link,
            Act::Forward => Icon::Forward,
            Act::Select => Icon::SquareCheck,
            Act::ReadReceipts => Icon::CheckCheck,
            Act::Edit => Icon::Pencil,
            Act::Pin => Icon::Pin,
            Act::Unpin => Icon::PinOff,
            Act::Star | Act::StarThread => Icon::Star,
            Act::Unstar | Act::UnstarThread => Icon::StarOff,
            Act::Remind => Icon::Clock,
            Act::EditReminder => Icon::AlarmClock,
            Act::LaterDone => Icon::CircleCheck,
            Act::LaterReopen => Icon::RotateCcw,
            Act::MarkUnread => Icon::MailOpen,
            Act::StartDiscussion => Icon::MessagesSquare,
            Act::Follow => Icon::Bell,
            Act::Unfollow => Icon::BellOff,
            Act::KeepInSidebar => Icon::Bookmark,
            Act::RemoveFromSidebar => Icon::BookmarkX,
            Act::Report => Icon::Flag,
            Act::ReportUser => Icon::UserX,
            Act::Delete => Icon::Trash2,
        }
    }

    pub fn label(self) -> String {
        let key = match self {
            Act::React => "room_timeline.act_react",
            Act::ReplyInThread => "room_timeline.act_reply_thread",
            Act::Quote => "room_timeline.act_quote",
            Act::ReplyInDm => "room_timeline.act_reply_in_dm",
            Act::Reactions => "room_timeline.act_reactions",
            Act::CopyText => "room_timeline.act_copy_text",
            Act::CopyLink => "room_timeline.act_copy_link",
            Act::Forward => "room_timeline.act_forward",
            Act::Select => "room_timeline.act_select",
            Act::ReadReceipts => "room_timeline.act_read_receipts",
            Act::Edit => "room_timeline.act_edit",
            Act::Pin => "room_timeline.act_pin",
            Act::Unpin => "room_timeline.act_unpin",
            Act::Star => "room_timeline.act_star",
            Act::Unstar => "room_timeline.act_unstar",
            Act::StarThread => "sidebar.star_thread",
            Act::UnstarThread => "sidebar.unstar_thread",
            Act::Remind => "later.act_remind",
            Act::EditReminder => "later.act_edit_reminder",
            Act::LaterDone => "later.act_done",
            Act::LaterReopen => "later.act_reopen",
            Act::MarkUnread => "room_timeline.act_mark_unread",
            Act::StartDiscussion => "room_timeline.act_start_discussion",
            Act::Follow => "room_timeline.act_follow",
            Act::Unfollow => "room_timeline.act_unfollow",
            Act::KeepInSidebar => "sidebar.keep_thread",
            Act::RemoveFromSidebar => "sidebar.unkeep_thread",
            Act::Report => "room_timeline.act_report",
            Act::ReportUser => "moderation.act_report_user",
            Act::Delete => "room_timeline.act_delete",
        };
        t!(key).into_owned()
    }

    /// Shown directly in the hover toolbar (the rest is in the "more" menu).
    pub fn in_toolbar(self) -> bool {
        matches!(self, Act::React | Act::ReplyInThread | Act::Quote)
    }

    /// Menu group; menus put a separator between groups. Respond, share,
    /// organise (Star, then Later's Mark as done and Remind me…),
    /// destructive.
    pub fn group(self) -> u8 {
        match self {
            Act::React | Act::ReplyInThread | Act::Quote | Act::ReplyInDm | Act::Reactions => 0,
            Act::CopyText | Act::CopyLink | Act::Forward | Act::Select | Act::ReadReceipts => 1,
            Act::Report | Act::ReportUser | Act::Delete => 3,
            _ => 2,
        }
    }
}

/// Actions the current user may take on `m` (sent messages only; pending and
/// failed messages have retry/discard instead), in menu order: the core's
/// [`rustket_core::actions::available`].
pub fn available(ws: &Workspace, m: &Message, now: DateTime<Utc>) -> Vec<Act> {
    core::available(ws, m, now, || {
        !super::super::render::plain_text(m).trim().is_empty()
    })
    .into_iter()
    .map(Act::from)
    .collect()
}

impl From<core::Act> for Act {
    fn from(a: core::Act) -> Self {
        match a {
            core::Act::React => Act::React,
            core::Act::ReplyInThread => Act::ReplyInThread,
            core::Act::Quote => Act::Quote,
            core::Act::ReplyInDm => Act::ReplyInDm,
            core::Act::Reactions => Act::Reactions,
            core::Act::CopyText => Act::CopyText,
            core::Act::CopyLink => Act::CopyLink,
            core::Act::Forward => Act::Forward,
            core::Act::Select => Act::Select,
            core::Act::ReadReceipts => Act::ReadReceipts,
            core::Act::Edit => Act::Edit,
            core::Act::Pin => Act::Pin,
            core::Act::Unpin => Act::Unpin,
            core::Act::Star => Act::Star,
            core::Act::Unstar => Act::Unstar,
            core::Act::StarThread => Act::StarThread,
            core::Act::UnstarThread => Act::UnstarThread,
            core::Act::Remind => Act::Remind,
            core::Act::EditReminder => Act::EditReminder,
            core::Act::LaterDone => Act::LaterDone,
            core::Act::LaterReopen => Act::LaterReopen,
            core::Act::MarkUnread => Act::MarkUnread,
            core::Act::StartDiscussion => Act::StartDiscussion,
            core::Act::Follow => Act::Follow,
            core::Act::Unfollow => Act::Unfollow,
            core::Act::KeepInSidebar => Act::KeepInSidebar,
            core::Act::RemoveFromSidebar => Act::RemoveFromSidebar,
            core::Act::Report => Act::Report,
            core::Act::ReportUser => Act::ReportUser,
            core::Act::Delete => Act::Delete,
        }
    }
}

impl From<Act> for core::Act {
    fn from(a: Act) -> Self {
        match a {
            Act::React => core::Act::React,
            Act::ReplyInThread => core::Act::ReplyInThread,
            Act::Quote => core::Act::Quote,
            Act::ReplyInDm => core::Act::ReplyInDm,
            Act::Reactions => core::Act::Reactions,
            Act::CopyText => core::Act::CopyText,
            Act::CopyLink => core::Act::CopyLink,
            Act::Forward => core::Act::Forward,
            Act::Select => core::Act::Select,
            Act::ReadReceipts => core::Act::ReadReceipts,
            Act::Edit => core::Act::Edit,
            Act::Pin => core::Act::Pin,
            Act::Unpin => core::Act::Unpin,
            Act::Star => core::Act::Star,
            Act::Unstar => core::Act::Unstar,
            Act::StarThread => core::Act::StarThread,
            Act::UnstarThread => core::Act::UnstarThread,
            Act::Remind => core::Act::Remind,
            Act::EditReminder => core::Act::EditReminder,
            Act::LaterDone => core::Act::LaterDone,
            Act::LaterReopen => core::Act::LaterReopen,
            Act::MarkUnread => core::Act::MarkUnread,
            Act::StartDiscussion => core::Act::StartDiscussion,
            Act::Follow => core::Act::Follow,
            Act::Unfollow => core::Act::Unfollow,
            Act::KeepInSidebar => core::Act::KeepInSidebar,
            Act::RemoveFromSidebar => core::Act::RemoveFromSidebar,
            Act::Report => core::Act::Report,
            Act::ReportUser => core::Act::ReportUser,
            Act::Delete => core::Act::Delete,
        }
    }
}

pub use rustket_core::actions::later_ids;
#[cfg(test)]
use rustket_core::actions::reminder_ids;

/// The toast after "Copy text" of `m`: the copy holds only the beginning
/// when the text it reads was cut (the body, or the first attachment's
/// text when the body is empty, as [`super::super::render::plain_text`]).
pub fn copied_toast(m: &Message) -> String {
    if super::super::render::plain_text_cut(m) {
        t!("room_timeline.copied_beginning").into_owned()
    } else {
        t!("room_timeline.copied").into_owned()
    }
}

/// Whether thread `tmid` of room `rid` gets a keep/remove toggle, and if
/// so whether it is kept now ([`rustket_core::actions::keep_offer`]).
pub fn keep_offer(ws: &Workspace, rid: &str, tmid: &str) -> Option<bool> {
    core::keep_offer(ws, rid, tmid)
}

/// Whether `m` is a thread parent whose star puts the thread into the
/// sidebar's Favorites, and if so whether it is starred now
/// ([`rustket_core::actions::star_thread_offer`]).
pub fn star_thread_offer(ws: &Workspace, m: &Message) -> Option<bool> {
    core::star_thread_offer(ws, m)
}

/// The thread "Keep in sidebar" acts on for `m`
/// ([`rustket_core::actions::kept_thread_of`]).
pub fn kept_thread_of(m: &Message) -> Option<&str> {
    core::kept_thread_of(m)
}

/// Menu entries for `acts`, with a separator between groups ([`Act::group`]).
pub fn menu_entries<M: Clone>(acts: &[Act], msg: impl Fn(Act) -> M) -> Vec<MenuEntry<M>> {
    let mut out = Vec::new();
    let mut last: Option<u8> = None;
    for a in acts {
        if last.is_some_and(|g| g != a.group()) {
            out.push(MenuEntry::Separator);
        }
        last = Some(a.group());
        out.push(MenuEntry::Item(
            MenuItem::new(a.label(), msg(*a))
                .icon(a.icon())
                .danger(matches!(a, Act::Delete | Act::Report | Act::ReportUser)),
        ));
    }
    out
}

/// Base of links shared with others: the `Site_Url` setting (the server
/// turns only links containing it into quotes), else the connection URL.
fn site_base(server: &ServerUrl, ws: &Workspace) -> String {
    rustket_core::compose::site_base(server, ws)
}

/// Percent-encodes one path segment (spaces as `%20`).
fn segment(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes())
        .collect::<String>()
        .replace('+', "%20")
}

/// Web URL of channel `name` (for channels the user has not joined).
pub fn channel_url(server: &ServerUrl, ws: &Workspace, name: &str) -> Option<String> {
    let name = name.trim().trim_start_matches('#');
    (!name.is_empty()).then(|| format!("{}/channel/{}", site_base(server, ws), segment(name)))
}

/// `{Site_Url}/{channel|group|direct|live}/{name or rid}?msg={id}` like the
/// web client's `getPermaLink`.
pub fn permalink(server: &ServerUrl, ws: &Workspace, m: &Message) -> String {
    rustket_core::compose::message_link(ws, server, &m.rid, &m.id)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use rocketchat::RcDate;
    use rocketchat::models::{Permission, Room, Setting, Subscription, User, UserRef};
    use rustket_core::sync::InitialData;

    const NOW: i64 = 1_800_000_000_000;

    fn ws(
        perms: &[(&str, &[&str])],
        settings: &[(&str, serde_json::Value)],
        t: RoomType,
    ) -> Workspace {
        let mut ws = Workspace::new();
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
                name: "dev-team".into(),
                t,
                open: true,
                u: UserRef {
                    id: "me".into(),
                    username: Some("me".into()),
                    name: None,
                },
                updated_at: RcDate::from_millis(NOW),
                ..Default::default()
            }],
            rooms: vec![Room {
                id: "r1".into(),
                t,
                name: Some("dev-team".into()),
                updated_at: RcDate::from_millis(NOW),
                ..Default::default()
            }],
            permissions: Some(
                perms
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
                    .iter()
                    .map(|(k, v)| Setting {
                        id: (*k).into(),
                        value: v.clone(),
                        ..Default::default()
                    })
                    .collect(),
            ),
            next_since: RcDate::from_millis(NOW),
            ..Default::default()
        });
        ws
    }

    fn msg(id: &str, uid: &str) -> Message {
        Message {
            id: id.into(),
            rid: "r1".into(),
            msg: "hello".into(),
            ts: RcDate::from_millis(NOW - 60_000),
            u: UserRef {
                id: uid.into(),
                username: Some(uid.into()),
                name: None,
            },
            ..Default::default()
        }
    }

    fn now() -> DateTime<Utc> {
        RcDate::from_millis(NOW).unwrap().0
    }

    #[test]
    fn gating_follows_permissions() {
        use serde_json::json;
        let w = ws(
            &[
                ("delete-own-message", &["user"]),
                ("pin-message", &["owner"]),
            ],
            &[
                ("Message_AllowEditing", json!(true)),
                ("Message_AllowDeleting", json!(true)),
                ("Message_AllowPinning", json!(true)),
                ("Message_AllowStarring", json!(true)),
                ("Threads_enabled", json!(true)),
            ],
            RoomType::Channel,
        );
        let own = available(&w, &msg("a", "me"), now());
        assert!(own.contains(&Act::Edit));
        assert!(own.contains(&Act::Delete));
        assert!(own.contains(&Act::Star));
        assert!(!own.contains(&Act::Pin), "pin needs pin-message");
        assert!(!own.contains(&Act::Report), "no reporting own messages");
        assert!(!own.contains(&Act::ReportUser), "no reporting oneself");
        assert!(!own.contains(&Act::MarkUnread));
        let other = available(&w, &msg("b", "bob"), now());
        assert!(!other.contains(&Act::Edit));
        assert!(!other.contains(&Act::Delete));
        assert!(other.contains(&Act::Report));
        assert!(other.contains(&Act::ReportUser), "next to Report");
        assert!(other.contains(&Act::MarkUnread));
        assert!(other.contains(&Act::CopyLink));
        // Any message can be followed; following shows unfollow.
        assert!(other.contains(&Act::Follow));
        let mut parent = msg("c", "bob");
        parent.tcount = Some(2);
        parent.replies = Some(vec!["me".into()]);
        assert!(available(&w, &parent, now()).contains(&Act::Unfollow));
        parent.replies = Some(vec!["bob".into()]);
        assert!(available(&w, &parent, now()).contains(&Act::Follow));
        // System messages have no actions.
        let mut sys = msg("d", "bob");
        sys.t = Some("uj".into());
        assert!(available(&w, &sys, now()).is_empty());
    }

    #[test]
    fn gating_respects_settings() {
        use serde_json::json;
        let w = ws(
            &[
                ("delete-own-message", &["user"]),
                ("pin-message", &["user"]),
            ],
            &[
                ("Message_AllowEditing", json!(false)),
                ("Message_AllowDeleting", json!(false)),
                ("Message_AllowPinning", json!(true)),
                ("Message_AllowStarring", json!(false)),
            ],
            RoomType::Channel,
        );
        let mut own = msg("a", "me");
        own.pinned = Some(true);
        let acts = available(&w, &own, now());
        assert!(!acts.contains(&Act::Edit));
        assert!(!acts.contains(&Act::Delete));
        assert!(!acts.contains(&Act::Star) && !acts.contains(&Act::Unstar));
        assert!(acts.contains(&Act::Unpin));
    }

    #[test]
    fn permalinks() {
        let server = ServerUrl::parse("https://chat.example.com/sub").unwrap();
        let w = ws(&[], &[], RoomType::Channel);
        assert_eq!(
            permalink(&server, &w, &msg("abc", "me")),
            "https://chat.example.com/sub/channel/dev-team?msg=abc"
        );
        let w = ws(&[], &[], RoomType::Private);
        assert_eq!(
            permalink(&server, &w, &msg("abc", "me")),
            "https://chat.example.com/sub/group/dev-team?msg=abc"
        );
        let w = ws(&[], &[], RoomType::Direct);
        assert_eq!(
            permalink(&server, &w, &msg("abc", "me")),
            "https://chat.example.com/sub/direct/r1?msg=abc"
        );
        // Site_Url wins over the connection URL.
        let w = ws(
            &[],
            &[("Site_Url", serde_json::json!("https://chat.example.org/"))],
            RoomType::Channel,
        );
        assert_eq!(
            permalink(&server, &w, &msg("abc", "me")),
            "https://chat.example.org/channel/dev-team?msg=abc"
        );
        assert_eq!(
            channel_url(&server, &w, "my room").as_deref(),
            Some("https://chat.example.org/channel/my%20room")
        );
        // Omnichannel rooms: no mark unread, report or follow.
        let w = ws(
            &[],
            &[("Threads_enabled", serde_json::json!(true))],
            RoomType::Livechat,
        );
        let acts = available(&w, &msg("x", "bob"), now());
        assert!(!acts.contains(&Act::MarkUnread));
        assert!(!acts.contains(&Act::Report));
        assert!(!acts.contains(&Act::ReportUser));
        assert!(!acts.contains(&Act::Follow));
    }

    #[test]
    fn start_discussion_not_on_thread_replies() {
        use serde_json::json;
        let w = ws(
            &[("start-discussion", &["user"])],
            &[("Discussion_enabled", json!(true))],
            RoomType::Channel,
        );
        let own = msg("a", "me");
        assert!(available(&w, &own, now()).contains(&Act::StartDiscussion));
        let mut reply = own.clone();
        reply.tmid = Some("p".into());
        assert!(!available(&w, &reply, now()).contains(&Act::StartDiscussion));
    }

    #[test]
    fn keep_in_sidebar_needs_a_mode_that_keeps_threads() {
        use rustket_core::config::ThreadsMode;
        use serde_json::json;
        let threads = |on: bool, t: RoomType| ws(&[], &[("Threads_enabled", json!(on))], t);
        let mut parent = msg("p", "bob");
        parent.tcount = Some(1);
        let mut reply = msg("a", "bob");
        reply.tmid = Some("p".into());
        let has = |w: &Workspace, m: &Message, a: Act| available(w, m, now()).contains(&a);

        // Mode Off or Unread: never offered.
        let mut w = threads(true, RoomType::Channel);
        assert!(!has(&w, &parent, Act::KeepInSidebar));
        w.set_thread_config(ThreadsMode::Unread, []);
        assert!(!has(&w, &parent, Act::KeepInSidebar));
        // Unread + kept: on parents with replies and on replies, not on plain
        // messages.
        w.set_thread_config(ThreadsMode::UnreadKept, []);
        assert!(has(&w, &parent, Act::KeepInSidebar));
        assert!(has(&w, &reply, Act::KeepInSidebar));
        assert!(!has(&w, &msg("x", "bob"), Act::KeepInSidebar));
        assert_eq!(kept_thread_of(&reply), Some("p"));
        assert_eq!(kept_thread_of(&parent), Some("p"));
        assert_eq!(kept_thread_of(&msg("x", "bob")), None);
        // Kept (also through a reply): remove instead.
        w.set_thread_config(ThreadsMode::Following, [("r1", "p")]);
        assert!(has(&w, &parent, Act::RemoveFromSidebar));
        assert!(has(&w, &reply, Act::RemoveFromSidebar));
        assert!(!has(&w, &reply, Act::KeepInSidebar));
        // Not subscribed (preview): no Keep, but a kept thread can be removed.
        let mut other = parent.clone();
        other.rid = "r2".into();
        w.set_thread_config(ThreadsMode::UnreadKept, []);
        assert!(!has(&w, &other, Act::KeepInSidebar));
        assert_eq!(keep_offer(&w, "r2", "p"), None);
        w.set_thread_config(ThreadsMode::UnreadKept, [("r2", "p")]);
        assert!(has(&w, &other, Act::RemoveFromSidebar));
        assert_eq!(keep_offer(&w, "r2", "p"), Some(true));
        // Threads off on the server, or an omnichannel room: never offered.
        let mut w = threads(false, RoomType::Channel);
        w.set_thread_config(ThreadsMode::UnreadKept, []);
        assert!(!has(&w, &parent, Act::KeepInSidebar));
        let mut w = threads(true, RoomType::Livechat);
        w.set_thread_config(ThreadsMode::UnreadKept, []);
        assert!(!has(&w, &parent, Act::KeepInSidebar));
        // Labels are this feature's own, distinct from the server pin.
        assert!(matches!(Act::KeepInSidebar.icon(), Icon::Bookmark));
        assert!(matches!(Act::RemoveFromSidebar.icon(), Icon::BookmarkX));
        assert_ne!(Act::KeepInSidebar.label(), Act::Pin.label());
    }

    /// Review: timeline rows are `lazy`; their key must change with the
    /// keep/remove entry of the context menu.
    #[test]
    fn row_key_follows_the_keep_entry() {
        use crate::room::timeline::list::keep_key;
        use rustket_core::config::ThreadsMode;
        let mut w = ws(
            &[],
            &[("Threads_enabled", serde_json::json!(true))],
            RoomType::Channel,
        );
        let mut reply = msg("a", "bob");
        reply.tmid = Some("p".into());
        let entries = |w: &Workspace| available(w, &reply, now());
        assert_eq!(keep_key(&w, &reply), 0);
        assert!(!entries(&w).contains(&Act::KeepInSidebar));
        w.set_thread_config(ThreadsMode::UnreadKept, []);
        assert_eq!(keep_key(&w, &reply), 1);
        assert!(entries(&w).contains(&Act::KeepInSidebar));
        w.set_thread_config(ThreadsMode::UnreadKept, [("r1", "p")]);
        assert_eq!(keep_key(&w, &reply), 2);
        assert!(entries(&w).contains(&Act::RemoveFromSidebar));
        // Unrelated messages keep their key.
        assert_eq!(keep_key(&w, &msg("x", "bob")), 0);
        w.set_thread_config(ThreadsMode::Off, []);
        assert_eq!(keep_key(&w, &reply), 0);
        // A thread parent's star entry.
        let mut parent = msg("p", "bob");
        parent.tcount = Some(1);
        assert_eq!(keep_key(&w, &parent), 0);
        w.set_starred_threads(true);
        assert_eq!(keep_key(&w, &parent), 3);
        w.set_thread_starred("r1", "p", true);
        assert_eq!(keep_key(&w, &parent), 6);
    }

    /// While starred threads are listed in Favorites, a thread parent's star
    /// is worded for the thread and follows the sidebar's state.
    #[test]
    fn thread_parents_star_the_thread() {
        use serde_json::json;
        let mut w = ws(&[], &[("Threads_enabled", json!(true))], RoomType::Channel);
        let mut parent = msg("p", "bob");
        parent.tcount = Some(1);
        let plain = msg("x", "bob");
        let mut reply = msg("a", "bob");
        reply.tmid = Some("p".into());
        let has = |w: &Workspace, m: &Message, a: Act| available(w, m, now()).contains(&a);
        assert!(has(&w, &parent, Act::Star));
        assert_eq!(star_thread_offer(&w, &parent), None);
        w.set_starred_threads(true);
        assert!(has(&w, &parent, Act::StarThread) && !has(&w, &parent, Act::Star));
        assert!(has(&w, &plain, Act::Star) && has(&w, &reply, Act::Star));
        w.set_thread_starred("r1", "p", true);
        assert_eq!(star_thread_offer(&w, &parent), Some(true));
        assert!(has(&w, &parent, Act::UnstarThread));
        assert_ne!(Act::StarThread.label(), Act::Star.label());
        // Not in a room the user is not subscribed to (no star at all there).
        let mut other = parent.clone();
        other.rid = "r2".into();
        assert_eq!(star_thread_offer(&w, &other), None);
        // Starring disallowed: nothing.
        let mut w = ws(
            &[],
            &[("Message_AllowStarring", json!(false))],
            RoomType::Channel,
        );
        w.set_starred_threads(true);
        assert_eq!(star_thread_offer(&w, &parent), None);
        assert!(!has(&w, &parent, Act::Star));
    }

    #[test]
    fn menu_separates_destructive() {
        let entries = menu_entries(&[Act::CopyLink, Act::Report, Act::Delete], |a| a);
        assert_eq!(entries.len(), 4);
        assert!(matches!(entries[1], MenuEntry::Separator));
    }

    /// Respond, share, organise, destructive: one separator between groups.
    #[test]
    fn menu_groups_are_separated() {
        let acts = [
            Act::Quote,
            Act::Reactions,
            Act::CopyLink,
            Act::Forward,
            Act::Select,
            Act::Edit,
            Act::Star,
            Act::Delete,
        ];
        let entries = menu_entries(&acts, |a| a);
        let seps: Vec<usize> = entries
            .iter()
            .enumerate()
            .filter(|(_, e)| matches!(e, MenuEntry::Separator))
            .map(|(i, _)| i)
            .collect();
        assert_eq!(seps, [2, 6, 9]);
    }

    /// Later's entries follow the star and its status; Remind me… becomes
    /// Edit reminder… with a reminder set; neither in omnichannel rooms.
    #[test]
    fn later_and_reminder_entries() {
        use rustket_core::later::{LaterBlob, LaterEdit, LaterStatus};
        use rustket_core::reminders::{ReminderBlob, ReminderEdit};
        use serde_json::json;
        let starring = [("Message_AllowStarring", json!(true))];
        let mut w = ws(&[], &starring, RoomType::Channel);
        w.set_later_tracking(true);
        let has = |w: &Workspace, m: &Message, a: Act| available(w, m, now()).contains(&a);
        let plain = msg("a", "bob");
        let mut starred = msg("b", "bob");
        starred.starred = Some(vec![rocketchat::models::IdRef { id: "me".into() }]);
        // Not starred: no Later status; a reminder is offered.
        assert!(!has(&w, &plain, Act::LaterDone) && !has(&w, &plain, Act::LaterReopen));
        assert!(has(&w, &plain, Act::Remind) && !has(&w, &plain, Act::EditReminder));
        // Starred, in progress: Mark as done, right after Unstar.
        let acts = available(&w, &starred, now());
        let at = acts.iter().position(|a| *a == Act::Unstar).unwrap();
        assert_eq!(acts[at + 1], Act::LaterDone);
        assert!(!acts.contains(&Act::LaterReopen));
        // Done: Move to In progress.
        let mut later = LaterBlob::default();
        let done = LaterEdit::Status {
            rid: "r1".into(),
            mid: "b".into(),
            ts_ms: None,
            status: LaterStatus::Done,
        };
        later
            .edit(&LaterBlob::default(), &done, NOW, "dev")
            .unwrap();
        w.set_later_overlay(later);
        assert!(has(&w, &starred, Act::LaterReopen) && !has(&w, &starred, Act::LaterDone));
        // A reminder set: Edit reminder….
        let mut reminders = ReminderBlob::default();
        let set = ReminderEdit::Set {
            rid: "r1".into(),
            tmid: None,
            mid: "a".into(),
            at_ms: NOW + 60_000,
        };
        reminders
            .edit(&ReminderBlob::default(), &set, NOW, "dev")
            .unwrap();
        w.set_reminder_overlay(reminders);
        assert!(has(&w, &plain, Act::EditReminder) && !has(&w, &plain, Act::Remind));
        // Later does not track (starring off): no status entries.
        let mut off = ws(
            &[],
            &[("Message_AllowStarring", json!(false))],
            RoomType::Channel,
        );
        off.set_later_tracking(true);
        assert!(!has(&off, &starred, Act::LaterDone) && !has(&off, &starred, Act::LaterReopen));
        assert!(has(&off, &plain, Act::Remind), "reminders still work");
        // Omnichannel: neither.
        let mut live = ws(&[], &starring, RoomType::Livechat);
        live.set_later_tracking(true);
        for a in [
            Act::Remind,
            Act::EditReminder,
            Act::LaterDone,
            Act::LaterReopen,
        ] {
            assert!(!has(&live, &starred, a), "{a:?}");
        }
    }

    #[test]
    fn forward_select_and_who_reacted() {
        let w = ws(&[], &[], RoomType::Channel);
        let mut m = msg("a", "bob");
        let acts = available(&w, &m, now());
        // Share group, right after Copy link, in this order.
        let at = acts.iter().position(|a| *a == Act::CopyLink).unwrap();
        assert_eq!(acts[at + 1..at + 3], [Act::Forward, Act::Select]);
        assert!(!acts.contains(&Act::Reactions));
        m.reactions =
            Some(serde_json::from_value(serde_json::json!({":x:": {"usernames": []}})).unwrap());
        assert!(!available(&w, &m, now()).contains(&Act::Reactions));
        m.reactions = Some(
            serde_json::from_value(serde_json::json!({":x:": {"usernames": ["me"]}})).unwrap(),
        );
        assert!(available(&w, &m, now()).contains(&Act::Reactions));
        // Not in omnichannel rooms.
        let live = ws(&[], &[], RoomType::Livechat);
        let acts = available(&live, &msg("a", "bob"), now());
        assert!(!acts.contains(&Act::Forward) && !acts.contains(&Act::Select));
    }

    /// "Reply in direct message" stands after Quote in the first group, in the
    /// menu only; without the permission and a direct message it is absent.
    #[test]
    fn reply_in_a_direct_message_stands_after_quote() {
        use crate::room::timeline::interact::{self, Source};
        let w = ws(
            &[("create-d", &["user"]), ("post-readonly", &["user"])],
            &[],
            RoomType::Private,
        );
        let m = msg("a", "bob");
        for source in [Source::Room, Source::Thread("p".into())] {
            let acts = interact::available(&w, &source, &m, now());
            let at = acts.iter().position(|a| *a == Act::Quote).unwrap();
            assert_eq!(acts[at + 1], Act::ReplyInDm, "{source:?}");
            let entries = menu_entries(&acts, |a| a);
            assert!(matches!(&entries[at + 1], MenuEntry::Item(i)
                if i.on_select == Act::ReplyInDm && i.label == "Reply in direct message"));
            let mut e2e = m.clone();
            e2e.t = Some("e2e".into());
            let acts = interact::available(&w, &source, &e2e, now());
            assert!(!acts.contains(&Act::ReplyInDm), "{source:?}");
        }
        assert!(!Act::ReplyInDm.in_toolbar());
        assert_eq!(Act::ReplyInDm.group(), Act::Quote.group());
        let without = ws(&[("create-d", &["admin"])], &[], RoomType::Private);
        assert!(!available(&without, &m, now()).contains(&Act::ReplyInDm));
    }

    fn receipts(enabled: bool, stored: bool, t: RoomType) -> Workspace {
        use serde_json::json;
        ws(
            &[],
            &[
                ("Message_Read_Receipt_Enabled", json!(enabled)),
                ("Message_Read_Receipt_Store_Users", json!(stored)),
                ("Message_AllowEditing", json!(true)),
            ],
            t,
        )
    }

    /// Offered when the server keeps receipts and who read: own messages
    /// and others', not system messages.
    #[test]
    fn read_receipts_entry_needs_both_settings() {
        let has = |w: &Workspace, m: &Message| available(w, m, now()).contains(&Act::ReadReceipts);
        let on = receipts(true, true, RoomType::Channel);
        assert!(has(&on, &msg("a", "me")) && has(&on, &msg("b", "bob")));
        let mut sys = msg("c", "bob");
        sys.t = Some("uj".into());
        assert!(!has(&on, &sys));
        for (enabled, stored) in [(true, false), (false, true), (false, false)] {
            let w = receipts(enabled, stored, RoomType::Channel);
            assert!(!has(&w, &msg("a", "me")), "{enabled} {stored}");
        }
        assert!(matches!(Act::ReadReceipts.icon(), Icon::CheckCheck));
        assert!(!Act::ReadReceipts.in_toolbar());
    }

    /// The share group's last entry: after Copy text … Select, a separator,
    /// then Edit (the web's place, between Copy text and Edit).
    #[test]
    fn read_receipts_between_copy_and_edit() {
        let w = receipts(true, true, RoomType::Channel);
        let acts = available(&w, &msg("a", "me"), now());
        let at = acts.iter().position(|a| *a == Act::ReadReceipts).unwrap();
        assert_eq!(
            acts[at - 4..at],
            [Act::CopyText, Act::CopyLink, Act::Forward, Act::Select]
        );
        assert_eq!(acts[at + 1], Act::Edit);
        assert_eq!(Act::ReadReceipts.group(), 1);
        let entries = menu_entries(&acts, |a| a);
        let at = entries
            .iter()
            .position(|e| matches!(e, MenuEntry::Item(i) if i.on_select == Act::ReadReceipts))
            .unwrap();
        assert!(matches!(entries[at + 1], MenuEntry::Separator));
        assert!(matches!(&entries[at + 2], MenuEntry::Item(i) if i.on_select == Act::Edit));
        assert!(matches!(&entries[at - 1], MenuEntry::Item(i) if i.on_select == Act::Select));
    }

    #[test]
    fn no_read_receipts_entry_in_omnichannel() {
        for t in [RoomType::Livechat, RoomType::Voip] {
            let w = receipts(true, true, t);
            assert!(
                !available(&w, &msg("a", "bob"), now()).contains(&Act::ReadReceipts),
                "{t:?}"
            );
        }
    }

    /// Receipts are metadata: an encrypted message keeps the entry (the
    /// E2E filter takes Copy link, Forward and Select away).
    #[test]
    fn read_receipts_entry_kept_for_e2e() {
        use crate::room::timeline::interact::{self, Source};
        let w = receipts(true, true, RoomType::Private);
        let mut m = msg("a", "bob");
        m.t = Some("e2e".into());
        m.e2e = Some("pending".into());
        let acts = interact::available(&w, &Source::Room, &m, now());
        assert!(acts.contains(&Act::ReadReceipts), "{acts:?}");
        assert!(!acts.contains(&Act::Forward));
        let thread = interact::available(&w, &Source::Thread("p".into()), &m, now());
        assert!(thread.contains(&Act::ReadReceipts));
    }

    fn full_ws() -> Workspace {
        use serde_json::json;
        ws(
            &[
                ("delete-own-message", &["user"]),
                ("pin-message", &["user"]),
                ("start-discussion", &["user"]),
            ],
            &[
                ("Message_AllowEditing", json!(true)),
                ("Message_AllowDeleting", json!(true)),
                ("Message_AllowPinning", json!(true)),
                ("Message_AllowStarring", json!(true)),
                ("Threads_enabled", json!(true)),
                ("Discussion_enabled", json!(true)),
            ],
            RoomType::Channel,
        )
    }

    /// A message the gate shortened offers no Edit (the edit would save
    /// the kept part over the original); every action by id stays.
    #[test]
    fn a_shortened_message_keeps_its_id_actions_but_not_edit() {
        let w = full_ws();
        let ordinary = available(&w, &msg("a", "me"), now());
        assert!(ordinary.contains(&Act::Edit));
        let mut cut = msg("a", "me");
        cut.bounded.text_cut = Some(3 << 20);
        let mut pruned = msg("a", "me");
        pruned.bounded.payload_pruned = true;
        let mut described = msg("a", "me");
        described.attachments = Some(vec![rocketchat::models::MessageAttachment {
            description: Some("the kept beginning".into()),
            ..Default::default()
        }]);
        described.bounded.cut_attachments = vec![0];
        for m in [&cut, &pruned, &described] {
            let acts = available(&w, m, now());
            assert!(!acts.contains(&Act::Edit), "{:?}", m.bounded);
            let mut expected = ordinary.clone();
            expected.retain(|a| *a != Act::Edit);
            assert_eq!(acts, expected, "{:?}", m.bounded);
        }
        for a in [
            Act::React,
            Act::ReplyInThread,
            Act::Quote,
            Act::CopyText,
            Act::CopyLink,
            Act::Forward,
            Act::Select,
            Act::Pin,
            Act::Star,
            Act::Remind,
            Act::StartDiscussion,
            Act::Follow,
            Act::Delete,
        ] {
            assert!(available(&w, &cut, now()).contains(&a), "{a:?}");
        }
        let other = available(&w, &msg("b", "bob"), now());
        assert!(other.contains(&Act::Report) && other.contains(&Act::MarkUnread));
    }

    /// Remind, Later and thread flags key synced entries by id: hidden for
    /// an id `service_sync::valid_id` refuses (the edit would fail); the
    /// star itself stays.
    #[test]
    fn synced_entries_are_hidden_for_ids_they_cannot_key() {
        let mut w = full_ws();
        w.set_later_tracking(true);
        let starred = |id: &str| {
            let mut m = msg(id, "bob");
            m.starred = Some(vec![rocketchat::models::IdRef { id: "me".into() }]);
            m
        };
        let ok = available(&w, &starred("a"), now());
        assert!(ok.contains(&Act::Remind) && ok.contains(&Act::LaterDone));
        for bad in ["a.b", "a$b", "a\u{7}b"] {
            let acts = available(&w, &starred(bad), now());
            assert!(!acts.contains(&Act::Remind), "{bad:?}");
            assert!(!acts.contains(&Act::LaterDone), "{bad:?}");
            assert!(acts.contains(&Act::Unstar), "{bad:?}");
        }
        let long = "x".repeat(rustket_core::service_sync::MAX_ID_CHARS + 1);
        let acts = available(&w, &starred(&long), now());
        assert!(!acts.contains(&Act::Remind) && !acts.contains(&Act::LaterDone));
        // A reply whose thread id cannot key a reminder.
        let mut reply = msg("a", "bob");
        reply.tmid = Some(long.clone());
        assert!(!available(&w, &reply, now()).contains(&Act::Remind));
        assert!(!reminder_ids(&reply) && later_ids(&reply));
        // Thread flags: the thread id too.
        assert!(crate::workspace::flag_menu::can_flag_thread(&w, "r1", "p"));
        assert!(!crate::workspace::flag_menu::can_flag_thread(
            &w, "r1", &long
        ));
        assert!(!crate::workspace::flag_menu::can_flag_thread(
            &w, "r1", "p.q"
        ));
    }

    /// A cut `replies` or `starred` without the user leaves the own state
    /// unknown: both actions are offered.
    #[test]
    fn an_unknown_own_state_offers_both_actions() {
        let w = full_ws();
        let mut m = msg("a", "bob");
        m.replies = Some(vec!["bob".into()]);
        m.starred = Some(vec![rocketchat::models::IdRef { id: "bob".into() }]);
        let plain = available(&w, &m, now());
        assert!(plain.contains(&Act::Follow) && !plain.contains(&Act::Unfollow));
        assert!(plain.contains(&Act::Star) && !plain.contains(&Act::Unstar));
        m.bounded.replies_total = Some(30_000);
        m.bounded.starred_total = Some(30_000);
        let acts = available(&w, &m, now());
        assert!(acts.contains(&Act::Follow) && acts.contains(&Act::Unfollow));
        assert!(acts.contains(&Act::Star) && acts.contains(&Act::Unstar));
        // The user in the kept tail: known.
        m.replies = Some(vec!["me".into()]);
        m.starred = Some(vec![rocketchat::models::IdRef { id: "me".into() }]);
        let acts = available(&w, &m, now());
        assert!(!acts.contains(&Act::Follow) && acts.contains(&Act::Unfollow));
        assert!(!acts.contains(&Act::Star) && acts.contains(&Act::Unstar));
        // A reply follows its parent's state.
        let mut parent = msg("p", "bob");
        parent.tcount = Some(1);
        parent.replies = Some(vec!["bob".into()]);
        parent.bounded.replies_total = Some(30_000);
        let mut w = w;
        w.open_room("r1");
        w.apply_message(parent);
        let mut reply = msg("c", "bob");
        reply.tmid = Some("p".into());
        let acts = available(&w, &reply, now());
        assert!(acts.contains(&Act::Follow) && acts.contains(&Act::Unfollow));
    }

    /// A message whose author id the gate emptied (over its bound) can be
    /// reported, but there is no user to report.
    #[test]
    fn no_report_user_without_a_user() {
        let w = full_ws();
        let mut m = msg("a", "bob");
        m.u.id = String::new();
        let acts = available(&w, &m, now());
        assert!(acts.contains(&Act::Report));
        assert!(!acts.contains(&Act::ReportUser));
    }

    /// A stub whose envelope the gate removed (`encrypted_too_large`) is
    /// treated as an undecrypted message even when processed as decrypted:
    /// no Edit, Copy text, Quote or Forward. The web's confirm-upload edge (a
    /// stub without the mark) keeps its actions as before.
    #[test]
    fn only_a_stub_the_gate_made_loses_its_actions() {
        use crate::room::timeline::interact::{self, Source};
        use rustket_core::e2e::shown as mark;
        let w = full_ws();
        let mut stub = msg("a", "me");
        stub.t = Some("e2e".into());
        stub.msg.clear();
        stub.attachments = Some(vec![rocketchat::models::MessageAttachment {
            title: Some("server-file.bin".into()),
            ..Default::default()
        }]);
        mark::set_marker(&mut stub, mark::DECRYPTED);
        let mut decrypted = stub.clone();
        decrypted.content = Some(serde_json::json!({"algorithm": "rc.v2.aes-sha2"}));
        decrypted.msg = "plain".into();
        let shown = interact::available(&w, &Source::Room, &decrypted, now());
        assert!(shown.contains(&Act::CopyText) && shown.contains(&Act::Quote));

        let mut marked = stub.clone();
        marked.bounded.encrypted_too_large = true;
        let acts = interact::available(&w, &Source::Room, &marked, now());
        for a in [Act::Edit, Act::CopyText, Act::Quote, Act::Forward] {
            assert!(!acts.contains(&a), "marked: {a:?}");
        }
        assert!(acts.contains(&Act::React) && acts.contains(&Act::Delete));
        assert_eq!(
            crate::e2e::room::check_edit(&w, &marked).unwrap_err(),
            t!("room_composer.cannot_edit_too_long")
        );

        let acts = interact::available(&w, &Source::Room, &stub, now());
        assert!(acts.contains(&Act::Quote), "unmarked: no Quote");
        assert!(acts.contains(&Act::CopyText), "unmarked: no CopyText");
        assert_eq!(crate::room::render::plain_text(&stub), "server-file.bin");
        // No room key in `full_ws`: no Edit; encrypted, so no Forward.
        assert!(!acts.contains(&Act::Forward) && !acts.contains(&Act::Edit));
        assert_eq!(
            crate::e2e::room::check_edit(&w, &stub).unwrap_err(),
            t!("e2e.edit_unavailable")
        );
    }
}
