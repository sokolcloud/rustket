//! What the user's own state and the counts of a message's membership lists
//! are once the gate may have cut them (design §3.5 "Reactions and
//! membership lists").
//!
//! The server appends to `replies`, `starred` and a reaction's `usernames`,
//! so the gate keeps their tails and records the original length
//! (`replies_total`, `starred_total`, `reaction_totals`) only when it cut
//! one. When a list was cut and the user is not in the kept tail, whether
//! the user is in the whole list is unknown: the UI then offers both
//! actions (Follow and Unfollow, Star and Unstar). The desktop and the
//! mobile facade both ask here. A room's `muted` and `unmuted` lists are
//! read the same way: an unknown own state never blocks the composer.

use rocketchat::models::{Message, Room};

/// The user's own membership in a list of a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnState {
    Yes,
    No,
    /// The list was cut and the user is not in its kept tail.
    Unknown,
}

impl OwnState {
    /// `Yes` when `found`; otherwise `Unknown` when the list was `cut`, else `No`.
    fn of(found: bool, cut: bool) -> Self {
        match (found, cut) {
            (true, _) => Self::Yes,
            (false, true) => Self::Unknown,
            (false, false) => Self::No,
        }
    }

    /// The user may be in the list (offer the action that removes them).
    pub fn may_be_in(self) -> bool {
        self != Self::No
    }

    /// The user may be outside the list (offer the action that adds them).
    pub fn may_be_out(self) -> bool {
        self != Self::Yes
    }
}

/// Whether user `me` (an id) follows the thread of `m` (`replies`).
pub fn follow(m: &Message, me: Option<&str>) -> OwnState {
    let found = crate::thread_index::follows(m, me);
    OwnState::of(found, m.bounded.replies_total.is_some())
}

/// Whether user `me` (an id) starred `m` (`starred`).
pub fn star(m: &Message, me: Option<&str>) -> OwnState {
    let found = me.is_some_and(|me| m.is_starred_by(me));
    OwnState::of(found, m.bounded.starred_total.is_some())
}

/// Whether user `me` (a username) reacted to `m` with reaction `key` (as
/// stored, `:smile:`).
pub fn reaction(m: &Message, key: &str, me: Option<&str>) -> OwnState {
    let r = m.reactions.as_ref().and_then(|map| map.get(key));
    let found = me.is_some_and(|me| r.is_some_and(|r| crate::reactions::reacted_by(r, me)));
    OwnState::of(found, m.bounded.reaction_totals.contains_key(key))
}

/// Whether user `me` (a username) is in the room's `muted` list. The server
/// appends to it, so the gate keeps its tail (`muted_total` when cut).
pub fn muted(room: &Room, me: Option<&str>) -> OwnState {
    let found = in_list(room.muted.as_deref(), me);
    OwnState::of(found, room.bounded.muted_total.is_some())
}

/// Whether user `me` (a username) is in the room's `unmuted` list (as
/// [`muted`]).
pub fn unmuted(room: &Room, me: Option<&str>) -> OwnState {
    let found = in_list(room.unmuted.as_deref(), me);
    OwnState::of(found, room.bounded.unmuted_total.is_some())
}

fn in_list(list: Option<&[String]>, me: Option<&str>) -> bool {
    me.filter(|m| !m.is_empty())
        .is_some_and(|me| list.is_some_and(|l| l.iter().any(|u| u == me)))
}

/// How many users reacted to `m` with reaction `key`: the original count
/// when the gate cut the list, else the users listed.
pub fn reaction_count(m: &Message, key: &str) -> usize {
    match m.bounded.reaction_totals.get(key) {
        Some(n) => *n as usize,
        None => m
            .reactions
            .as_ref()
            .and_then(|map| map.get(key))
            .map_or(0, |r| r.usernames.len()),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use rocketchat::bound;
    use serde_json::{Value, json};

    use super::*;

    fn gated(v: Value) -> Message {
        bound::from_value(v, &bound::MESSAGE).unwrap()
    }

    fn base(extra: Value) -> Value {
        let mut v =
            json!({"_id": "m1", "rid": "r1", "msg": "hi", "u": {"_id": "a", "username": "a"}});
        v.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        v
    }

    /// 30,000 ids: the gate keeps the newest 20,000.
    fn many(prefix: &str) -> Vec<String> {
        (0..30_000).map(|i| format!("{prefix}{i:05}")).collect()
    }

    #[test]
    fn follow_is_unknown_only_when_the_cut_tail_lacks_the_user() {
        let m = gated(base(json!({"replies": many("u")})));
        assert_eq!(m.bounded.replies_total, Some(30_000));
        // In the kept tail.
        assert_eq!(follow(&m, Some("u29999")), OwnState::Yes);
        // In the dropped head, or nowhere: unknown.
        assert_eq!(follow(&m, Some("u00000")), OwnState::Unknown);
        assert_eq!(follow(&m, Some("me")), OwnState::Unknown);
        assert!(OwnState::Unknown.may_be_in() && OwnState::Unknown.may_be_out());
        // A whole list decides.
        let m = gated(base(json!({"replies": ["x", "me"]})));
        assert_eq!(follow(&m, Some("me")), OwnState::Yes);
        assert_eq!(follow(&m, Some("y")), OwnState::No);
        assert_eq!(follow(&m, None), OwnState::No);
    }

    #[test]
    fn star_is_unknown_only_when_the_cut_tail_lacks_the_user() {
        let starred: Vec<Value> = many("u").into_iter().map(|id| json!({"_id": id})).collect();
        let m = gated(base(json!({ "starred": starred })));
        assert!(m.bounded.starred_total.is_some());
        assert_eq!(star(&m, Some("u29999")), OwnState::Yes);
        assert_eq!(star(&m, Some("me")), OwnState::Unknown);
        let m = gated(base(json!({"starred": [{"_id": "me"}]})));
        assert_eq!(star(&m, Some("me")), OwnState::Yes);
        assert_eq!(star(&m, Some("x")), OwnState::No);
    }

    #[test]
    fn reaction_counts_come_from_the_totals_of_cut_lists() {
        let names = many("n");
        let m = gated(base(json!({"reactions": {
            ":big:": {"usernames": names},
            ":small:": {"usernames": ["me", "b"]},
        }})));
        let kept = m.reactions.as_ref().unwrap()[":big:"].usernames.len();
        assert!(kept < 30_000);
        assert_eq!(reaction_count(&m, ":big:"), 30_000);
        assert_eq!(reaction_count(&m, ":small:"), 2);
        assert_eq!(reaction_count(&m, ":none:"), 0);
        assert_eq!(reaction(&m, ":big:", Some("n29999")), OwnState::Yes);
        assert_eq!(reaction(&m, ":big:", Some("me")), OwnState::Unknown);
        assert_eq!(reaction(&m, ":small:", Some("me")), OwnState::Yes);
        assert_eq!(reaction(&m, ":small:", Some("x")), OwnState::No);
    }
}
