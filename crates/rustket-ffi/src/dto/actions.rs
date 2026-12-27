//! Actions on a message (`Room.message_actions` and the calls it lists) and
//! the list of who reacted (`Room.who_reacted`).

use rocketchat::ServerUrl;
use rocketchat::models::Message;
use rustket_core::Workspace;
use rustket_core::emoji::ResolvedEmoji;
use rustket_core::own_state::{self, OwnState};

use super::room_list::AVATAR_PX;
use super::text::{MAX_ID_LEN, MAX_LABEL, label, shown_label};

/// One thing the user may do with a message now, in the order a menu lists
/// them. Later versions add kinds: give each its own entry (no `else`
/// branch that would hide one).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum MessageAction {
    /// Set or remove a reaction (`Room.react`).
    React,
    /// Quote the message in a new one (`SendOptions.quoting`).
    Quote,
    /// Show who reacted (`Room.who_reacted`).
    Reactions,
    /// Copy the message's link (`Room.message_link`).
    CopyLink,
    /// Edit the text (`Room.edit_source`, then `Room.edit`).
    Edit,
    /// Delete the message (`Room.delete_message`); ask the user first.
    Delete,
    /// Reply in the message's thread: open `Account.open_thread(rid, id)`
    /// and focus the composer. Offered on sent top-level messages where
    /// the user may post, while threads are on and not in an omnichannel
    /// room.
    ReplyInThread,
    /// Follow the message's thread (its own, or its parent's for a reply):
    /// `Room.follow_thread(id, true)`. Offered while threads are on, not in
    /// an omnichannel room, when the user is not known to follow it.
    Follow,
    /// Stop following it: `Room.follow_thread(id, false)`. Offered when the
    /// user may follow it; both are listed when the thread's followers were
    /// too many to keep (`FollowState::Unknown`).
    Unfollow,
    /// Report the message to the server's moderators
    /// (`Room.report_message`): asks the user for a description first.
    /// Offered on someone else's sent message in a room the user is in
    /// (not an omnichannel room).
    Report,
    /// Report the message's author to the server's moderators
    /// (`Room.report_author`): asks the user for a description first.
    /// Offered with `Report` when the author is known by id.
    ReportUser,
    /// Forward the message to another room or person:
    /// `Room.forward_message`, pick one (`Account.forward_targets`,
    /// `Account.open_target_for`), then send there with
    /// `SendOptions.forwarding`. Never offered on an end-to-end encrypted
    /// message or in an omnichannel room.
    Forward,
    /// Pin the message for the room (`Room.pin_message(id, true)`).
    Pin,
    /// Take the pin away (`Room.pin_message(id, false)`).
    Unpin,
    /// Star the message for the user alone (`Room.star_message(id, true)`).
    Star,
    /// Take the star away (`Room.star_message(id, false)`). Both are listed
    /// when more people starred the message than a client keeps.
    Unstar,
    /// Mark the room unread from this message on (`Room.mark_unread`), then
    /// leave the room. Offered on room handles only, on someone else's
    /// message, not in an omnichannel room.
    MarkUnread,
    /// Start a discussion from the message: `Room.discussion_draft(id)`,
    /// ask for the name, then `Room.create_discussion`. Offered on room
    /// handles only, on a top-level message.
    StartDiscussion,
}

/// The users who reacted to a message, by reaction (`Room.who_reacted`).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct WhoReacted {
    /// The reactions, the most given first (then by key), at most
    /// [`MAX_WHO_REACTIONS`]. The reactions a row's `more_reactions` counts
    /// are here too, as far as the bounds go.
    pub reactions: Vec<ReactionUsers>,
    /// Reactions not listed: past the bounds, with a key longer than 255
    /// bytes, or past the 256 keys the core keeps. The user's own reactions are listed first on the row
    /// (`MessageRow.reactions`), whose keys remove them.
    pub more_reactions: u32,
}

/// One reaction and the users who gave it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReactionUsers {
    /// The server's key, as `ReactionStub.key`: what `Room.react` takes.
    pub key: String,
    /// As `ReactionStub.emoji`.
    pub emoji: String,
    /// As `ReactionStub.image_url`.
    pub image_url: Option<String>,
    /// How many users gave it (all of them, listed or not; the server's
    /// count, also when the core kept only part of the list).
    pub count: u32,
    /// The signed-in user is known to be one of them (as
    /// `ReactionStub.mine`).
    pub mine: bool,
    /// The first users, in the server's order, at most [`MAX_WHO_USERS`].
    pub users: Vec<Reactor>,
    /// Users not listed (`count` less `users`): past the bounds, or with a
    /// user name longer than 255 bytes.
    pub more_users: u32,
}

/// A user who reacted.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Reactor {
    /// The user name (cleaned of bidi controls).
    pub username: String,
    /// What to show: the real name when real names are on and it is known,
    /// otherwise the user name; one line of at most 300 characters.
    pub name: String,
    /// The avatar, loaded with `Account.fetch_asset`.
    pub avatar_url: String,
}

/// The most reactions [`WhoReacted`] lists.
pub(crate) const MAX_WHO_REACTIONS: usize = 50;
/// The most users one reaction lists.
pub(crate) const MAX_WHO_USERS: usize = 50;
/// The most user names of one reaction looked at (names over 255 bytes are
/// skipped): the work per reaction is bounded whatever the list holds.
const LOOK_USERS: usize = 4 * MAX_WHO_USERS;
/// What a [`WhoReacted`] may read of keys, user names and names, in bytes:
/// past it the rest is counted, not listed.
pub(crate) const WHO_BUDGET: usize = 256 * 1024;

/// The users who reacted to `m`, bounded: at most [`MAX_WHO_REACTIONS`]
/// reactions of at most [`MAX_WHO_USERS`] users, the rest counted (with the
/// reaction keys the core dropped); what is read of keys and names is
/// charged to [`WHO_BUDGET`]. The count of a list the core cut is its
/// original one; `mine` is set only when the user is known to be in it.
pub(crate) fn who_reacted(
    m: &Message,
    ws: &Workspace,
    url: &ServerUrl,
    real_names: bool,
) -> WhoReacted {
    let me = ws.username();
    let given: Vec<(&String, &rocketchat::models::Reaction)> = m
        .reactions
        .iter()
        .flatten()
        .filter(|(_, r)| !r.usernames.is_empty())
        .collect();
    let total = given.len();
    let mut fit: Vec<(&String, &rocketchat::models::Reaction)> = given
        .into_iter()
        .filter(|(k, _)| k.len() <= MAX_ID_LEN)
        .collect();
    // The most given first, then by key: the first ones picked in linear
    // time, only they sorted.
    let order = |a: &(&String, &rocketchat::models::Reaction),
                 b: &(&String, &rocketchat::models::Reaction)| {
        own_state::reaction_count(m, b.0)
            .cmp(&own_state::reaction_count(m, a.0))
            .then_with(|| a.0.cmp(b.0))
    };
    if fit.len() > MAX_WHO_REACTIONS {
        fit.select_nth_unstable_by(MAX_WHO_REACTIONS - 1, order);
        fit.truncate(MAX_WHO_REACTIONS);
    }
    fit.sort_unstable_by(order);
    let mut budget = WHO_BUDGET;
    let mut reactions = Vec::with_capacity(fit.len());
    for (key, r) in fit {
        let Some(left) = budget.checked_sub(key.len()) else {
            break;
        };
        budget = left;
        let resolved = ws.emoji().resolve(key);
        let names = r.names.as_ref().filter(|n| n.len() == r.usernames.len());
        let mut users = Vec::new();
        for (i, username) in r.usernames.iter().take(LOOK_USERS).enumerate() {
            if users.len() == MAX_WHO_USERS {
                break;
            }
            if username.len() > MAX_ID_LEN {
                continue;
            }
            let real = real_names
                .then(|| {
                    // An empty aligned name is no name (as the core's
                    // `reactions::groups`): presence first.
                    names
                        .and_then(|n| n.get(i))
                        .map(String::as_str)
                        .filter(|n| !n.is_empty())
                        .or_else(|| {
                            ws.presence()
                                .get_by_username(username)
                                .and_then(|p| p.name.as_deref())
                        })
                })
                .flatten();
            // A name is read up to what `label` reads.
            let read = username.len() + real.map_or(0, |n| n.len().min(16 * MAX_LABEL));
            let Some(left) = budget.checked_sub(read) else {
                break;
            };
            budget = left;
            let shown = real
                .map(|n| label(n, MAX_LABEL))
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| label(username, MAX_LABEL));
            users.push(Reactor {
                username: shown_label(username).into_owned(),
                name: shown,
                avatar_url: url.avatar_user(username, Some(AVATAR_PX)),
            });
        }
        let count = own_state::reaction_count(m, key);
        reactions.push(ReactionUsers {
            key: key.clone(),
            emoji: match &resolved {
                Some(ResolvedEmoji::Unicode(u)) => (*u).to_owned(),
                _ => shown_label(key).into_owned(),
            },
            image_url: resolved.as_ref().and_then(|e| e.custom_url(url)),
            count: u32::try_from(count).unwrap_or(u32::MAX),
            mine: own_state::reaction(m, key, me) == OwnState::Yes,
            more_users: u32::try_from(count.saturating_sub(users.len())).unwrap_or(u32::MAX),
            users,
        });
    }
    WhoReacted {
        more_reactions: u32::try_from(total - reactions.len())
            .unwrap_or(u32::MAX)
            .saturating_add(m.bounded.more_reactions),
        reactions,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn message(reactions: Value) -> Message {
        serde_json::from_value(json!({
            "_id": "m", "rid": "r", "msg": "", "u": {"_id": "u"}, "reactions": reactions
        }))
        .unwrap()
    }

    /// [`message`] without the core's size gate (the inherent
    /// `Message::deserialize`): for the facade's own bounds, which the
    /// gate's smaller lists would otherwise never reach.
    fn ungated(reactions: Value) -> Message {
        Message::deserialize(json!({
            "_id": "m", "rid": "r", "msg": "", "u": {"_id": "u"}, "reactions": reactions
        }))
        .unwrap()
    }

    fn url() -> ServerUrl {
        ServerUrl::parse("https://chat.example.com").unwrap()
    }

    fn signed_in(username: &str) -> Workspace {
        let mut ws = Workspace::new();
        ws.apply_initial(rustket_core::sync::InitialData {
            me: rocketchat::models::User {
                id: "me".into(),
                username: Some(username.into()),
                ..Default::default()
            },
            ..Default::default()
        });
        ws
    }

    /// A list the core cut keeps its original count, and the user's own
    /// reaction is known only from the kept tail; reaction keys the core
    /// dropped count as more.
    #[test]
    fn who_reacted_reads_cut_lists() {
        let ws = signed_in("me");
        let many = |me_first: bool| {
            let mut users: Vec<String> = (0..10_004).map(|i| format!("u{i}")).collect();
            if me_first {
                users.insert(0, "me".into());
            } else {
                users.push("me".into());
            }
            json!({"usernames": users})
        };
        let mut map = serde_json::Map::new();
        map.insert(":early:".into(), many(true));
        map.insert(":late:".into(), many(false));
        for i in 0..300 {
            map.insert(format!(":r{i:03}:"), json!({"usernames": ["bob"]}));
        }
        let m = message(Value::Object(map));
        assert!(m.bounded.more_reactions > 0);
        let w = who_reacted(&m, &ws, &url(), false);
        let get = |k: &str| w.reactions.iter().find(|r| r.key == k).unwrap();
        assert_eq!((get(":early:").count, get(":early:").mine), (10_005, false));
        assert_eq!((get(":late:").count, get(":late:").mine), (10_005, true));
        assert_eq!(get(":late:").more_users, 10_005 - MAX_WHO_USERS as u32);
        let kept = m.reactions.as_ref().unwrap().len();
        assert_eq!(
            w.more_reactions,
            (kept - w.reactions.len()) as u32 + m.bounded.more_reactions
        );
        assert_eq!(kept + m.bounded.more_reactions as usize, 302);
    }

    #[test]
    fn who_reacted_lists_the_most_given_first() {
        let ws = Workspace::new();
        let m = message(json!({
            ":smile:": {"usernames": ["bob"]},
            ":+1:": {"usernames": ["bob", "carol"], "names": ["Bob B", "\u{202E}Carol"]},
            ":party:": {"usernames": ["dave", "eve"]},
            ":empty:": {"usernames": []},
        }));
        let w = who_reacted(&m, &ws, &url(), true);
        let keys: Vec<&str> = w.reactions.iter().map(|r| r.key.as_str()).collect();
        assert_eq!(keys, [":+1:", ":party:", ":smile:"]);
        assert_eq!(w.more_reactions, 0);
        let up = &w.reactions[0];
        assert_eq!(up.emoji, "👍\u{fe0f}");
        assert_eq!(up.count, 2);
        let names: Vec<&str> = up.users.iter().map(|u| u.name.as_str()).collect();
        assert_eq!(names, ["Bob B", "Carol"]);
        assert_eq!(
            up.users[0].avatar_url,
            "https://chat.example.com/avatar/bob?size=128"
        );
        // Without real names: the user names.
        let w = who_reacted(&m, &ws, &url(), false);
        assert_eq!(w.reactions[0].users[1].name, "carol");
        // Names not aligned with the users are not used.
        let m = message(json!({":+1:": {"usernames": ["bob", "carol"], "names": ["Bob B"]}}));
        let w = who_reacted(&m, &ws, &url(), true);
        assert_eq!(w.reactions[0].users[0].name, "bob");
        // An empty aligned name (the facade's own reaction patch pushes one
        // when the user's name is unknown) falls back to presence.
        let mut ws = Workspace::new();
        ws.apply_initial(rustket_core::sync::InitialData {
            me: rocketchat::models::User {
                id: "me".into(),
                username: Some("me".into()),
                ..Default::default()
            },
            presence: vec![rocketchat::models::UserSummary {
                id: "b".into(),
                username: Some("bob".into()),
                name: Some("Bob P".into()),
                ..Default::default()
            }],
            ..Default::default()
        });
        let m = message(json!({":+1:": {"usernames": ["bob"], "names": [""]}}));
        let w = who_reacted(&m, &ws, &url(), true);
        assert_eq!(w.reactions[0].users[0].name, "Bob P");
    }

    /// Every bound: reactions, users per reaction, overlong keys and user
    /// names (counted), and the bytes read, also with hostile sizes. Built
    /// without the gate, whose bounds would otherwise come first.
    #[test]
    fn who_reacted_is_bounded() {
        let ws = Workspace::new();
        let mut map = serde_json::Map::new();
        for i in 0..500 {
            map.insert(format!(":r{i:03}:"), json!({"usernames": ["bob"]}));
        }
        map.insert(
            format!(":{}:", "k".repeat(300)),
            json!({"usernames": ["bob"]}),
        );
        let users: Vec<String> = (0..10_000).map(|i| format!("u{i}")).collect();
        map.insert(":many:".into(), json!({"usernames": users}));
        let w = who_reacted(&ungated(Value::Object(map)), &ws, &url(), false);
        assert_eq!(w.reactions.len(), MAX_WHO_REACTIONS);
        assert_eq!(w.more_reactions, 502 - 50);
        assert_eq!(w.reactions[0].key, ":many:");
        assert_eq!(w.reactions[0].users.len(), MAX_WHO_USERS);
        assert_eq!(w.reactions[0].more_users, 10_000 - 50);
        assert_eq!(w.reactions[1].key, ":r000:");
        // Overlong user names are skipped and counted; only so many are
        // looked at.
        let mut users: Vec<String> = (0..1000).map(|_| "x".repeat(256)).collect();
        users.push("bob".into());
        let w = who_reacted(
            &ungated(json!({":a:": {"usernames": users}})),
            &ws,
            &url(),
            false,
        );
        assert!(w.reactions[0].users.is_empty());
        assert_eq!(w.reactions[0].more_users, 1001);
        // Long real names are charged up to what a label reads: the budget
        // ends the list, the rest is counted.
        let users: Vec<String> = (0..50).map(|i| format!("u{i}")).collect();
        let names: Vec<String> = (0..50).map(|_| "N".repeat(1 << 20)).collect();
        let mut map = serde_json::Map::new();
        for i in 0..50 {
            map.insert(
                format!(":r{i:02}:"),
                json!({"usernames": users, "names": names}),
            );
        }
        let w = who_reacted(&ungated(Value::Object(map)), &ws, &url(), true);
        let listed: usize = w.reactions.iter().map(|r| r.users.len()).sum();
        let read: usize = w
            .reactions
            .iter()
            .map(|r| r.key.len() + r.users.len() * (3 + 16 * MAX_LABEL))
            .sum();
        assert!(read <= WHO_BUDGET, "{read}");
        assert!(listed < 50 * 50 && listed > 0, "{listed}");
        let counted: u32 = w.reactions.iter().map(|r| r.more_users).sum::<u32>();
        assert_eq!(listed as u32 + counted, 50 * w.reactions.len() as u32);
        assert!(
            w.reactions
                .iter()
                .all(|r| r.users.iter().all(|u| u.name.chars().count() <= MAX_LABEL))
        );
    }
}
