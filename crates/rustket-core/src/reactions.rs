//! Who reacted to a message: reactions grouped by emoji and by user, with
//! the real names the client knows.

use std::collections::HashMap;

use rocketchat::models::{Message, Reaction};

use crate::presence::Presence;

/// One user who reacted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reactor {
    pub username: String,
    /// Real name, when known.
    pub name: Option<String>,
}

/// The users who reacted with one emoji.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReactionGroup {
    /// Shortcode as stored (`:thumbsup:`).
    pub emoji: String,
    pub users: Vec<Reactor>,
    /// Users who reacted: the original count when the gate cut `users` (`own_state::reaction_count`).
    pub count: usize,
}

/// Non-empty reactions of `m`, by count (descending), then emoji key. Names
/// come from `Reaction.names` when it is aligned with the usernames (REST
/// results with `UI_Use_Real_Name`), else from `presence`.
pub fn groups(m: &Message, presence: &Presence) -> Vec<ReactionGroup> {
    let Some(map) = &m.reactions else {
        return Vec::new();
    };
    let mut out: Vec<ReactionGroup> = map
        .iter()
        .filter(|(_, r)| !r.usernames.is_empty())
        .map(|(emoji, r)| {
            let aligned = r.names.as_ref().filter(|n| n.len() == r.usernames.len());
            let users = r
                .usernames
                .iter()
                .enumerate()
                .map(|(i, u)| Reactor {
                    username: u.clone(),
                    name: aligned
                        .and_then(|n| n.get(i))
                        .filter(|n| !n.is_empty())
                        .cloned()
                        .or_else(|| presence.get_by_username(u).and_then(|e| e.name.clone())),
                })
                .collect();
            ReactionGroup {
                emoji: emoji.clone(),
                users,
                count: crate::own_state::reaction_count(m, emoji),
            }
        })
        .collect();
    out.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.emoji.cmp(&b.emoji)));
    out
}

/// Each reactor once, with the emojis they used, in first-seen order.
pub fn by_user(groups: &[ReactionGroup]) -> Vec<(Reactor, Vec<String>)> {
    let mut out: Vec<(Reactor, Vec<String>)> = Vec::new();
    // Position in `out` per username.
    let mut seen: HashMap<&str, usize> = HashMap::new();
    for g in groups {
        for u in &g.users {
            match seen.get(u.username.as_str()) {
                Some(&i) => {
                    let (r, emojis) = &mut out[i];
                    if r.name.is_none() {
                        r.name.clone_from(&u.name);
                    }
                    if !emojis.contains(&g.emoji) {
                        emojis.push(g.emoji.clone());
                    }
                }
                None => {
                    seen.insert(&u.username, out.len());
                    out.push((u.clone(), vec![g.emoji.clone()]));
                }
            }
        }
    }
    out
}

/// Total number of reactions (one per user and emoji).
pub fn total(groups: &[ReactionGroup]) -> usize {
    groups.iter().map(|g| g.count).sum()
}

/// `shouldReact` of a click on reaction `emoji` (with or without colons) of
/// `m` by user `me`: the opposite of the own reaction the client shows, so
/// the server never flips a state the user did not see; `None` (the server
/// toggles) when the message or the own username is not known.
pub fn should_react(m: Option<&Message>, me: Option<&str>, emoji: &str) -> Option<bool> {
    let (m, me) = (m?, me?);
    // Stored keys carry colons; the server adds them the same way.
    let key = format!(":{}:", emoji.replace(':', ""));
    let mine = m
        .reactions
        .as_ref()
        .and_then(|map| map.get(&key))
        .is_some_and(|r| reacted_by(r, me));
    Some(!mine)
}

/// User `me` is among the users of reaction `r`.
pub fn reacted_by(r: &Reaction, me: &str) -> bool {
    r.usernames.iter().any(|u| u == me)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use rocketchat::models::{UserStatus, UserSummary};

    fn msg(json: serde_json::Value) -> Message {
        serde_json::from_value(
            serde_json::json!({"_id": "m", "rid": "r", "msg": "", "reactions": json}),
        )
        .unwrap()
    }

    fn presence() -> Presence {
        let mut p = Presence::new();
        p.update_from_summary(&UserSummary {
            id: "u-carol".into(),
            username: Some("carol".into()),
            name: Some("Carol C".into()),
            status: Some(UserStatus::Online),
            ..UserSummary::default()
        });
        p
    }

    #[test]
    fn groups_sorted_and_named() {
        let m = msg(serde_json::json!({
            ":tada:": {"usernames": ["carol"]},
            ":thumbsup:": {"usernames": ["alice", "bob"], "names": ["Alice A", "Bob B"]},
            ":eyes:": {"usernames": ["bob"]},
            ":empty:": {"usernames": []},
            // Misaligned names fall back to presence, then nothing.
            ":zzz:": {"usernames": ["carol", "dave"], "names": ["only one"]},
        }));
        let g = groups(&m, &presence());
        let keys: Vec<&str> = g.iter().map(|g| g.emoji.as_str()).collect();
        assert_eq!(keys, [":thumbsup:", ":zzz:", ":eyes:", ":tada:"]);
        assert_eq!(g[0].users[1].name.as_deref(), Some("Bob B"));
        assert_eq!(g[1].users[0].name.as_deref(), Some("Carol C"));
        assert_eq!(g[1].users[1].name, None);
        assert_eq!(total(&g), 6);
        assert!(groups(&Message::default(), &presence()).is_empty());
    }

    #[test]
    fn by_user_dedupes_in_first_seen_order() {
        let m = msg(serde_json::json!({
            ":thumbsup:": {"usernames": ["alice", "bob"]},
            ":eyes:": {"usernames": ["bob"]},
            ":tada:": {"usernames": ["carol", "alice"]},
        }));
        let u = by_user(&groups(&m, &presence()));
        let rows: Vec<(&str, Vec<&str>)> = u
            .iter()
            .map(|(r, e)| (r.username.as_str(), e.iter().map(String::as_str).collect()))
            .collect();
        assert_eq!(
            rows,
            [
                ("carol", vec![":tada:"]),
                ("alice", vec![":tada:", ":thumbsup:"]),
                ("bob", vec![":thumbsup:", ":eyes:"]),
            ]
        );
    }

    /// A click asks for the opposite of the own state shown, whichever way
    /// the call site writes the emoji; unknown message or user: a toggle.
    #[test]
    fn should_react_follows_the_own_state() {
        let m = msg(serde_json::json!({
            ":tada:": {"usernames": ["alice", "bob"]},
            ":eyes:": {"usernames": ["carol"]},
            ":empty:": {"usernames": []},
        }));
        for emoji in [":tada:", "tada"] {
            assert_eq!(should_react(Some(&m), Some("bob"), emoji), Some(false));
        }
        // Another user's reaction with the same emoji.
        for emoji in [":eyes:", "eyes"] {
            assert_eq!(should_react(Some(&m), Some("bob"), emoji), Some(true));
        }
        // No such reaction yet, an emptied one, a message without reactions.
        assert_eq!(should_react(Some(&m), Some("bob"), ":smile:"), Some(true));
        assert_eq!(should_react(Some(&m), Some("bob"), "empty"), Some(true));
        let bare = Message::default();
        assert_eq!(should_react(Some(&bare), Some("bob"), "tada"), Some(true));
        // A username is matched exactly.
        assert_eq!(should_react(Some(&m), Some("Bob"), "tada"), Some(true));
        // Unknown message or own username.
        assert_eq!(should_react(None, Some("bob"), ":tada:"), None);
        assert_eq!(should_react(Some(&m), None, ":tada:"), None);
    }
}
