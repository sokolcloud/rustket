//! What a user may do about other people's content and what it changes
//! for them: which message is collapsed for its author (ignored in the
//! room, the blocked partner of a direct room), what a user's card offers
//! (block, report) and the rule a report's description follows. The
//! desktop's rules, shared with the mobile facade; blocking a person from
//! any room ([`person_block`]) is the facade's only.

use rocketchat::models::{Message, RoomType};

use crate::permissions;
use crate::room_admin::{UserAction, available_actions};
use crate::workspace::Workspace;

/// Why a message is collapsed for its author.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AuthorMark {
    /// The author is ignored in this room (`subscription.ignored`).
    Ignored,
    /// The author is the partner of a direct room the user blocked
    /// (`subscription.blocker`).
    Blocked,
}

/// Whether `m` comes from a user the current user ignores in room `rid`
/// (`subscription.ignored`); system messages are never hidden (web
/// `MessageListItem`).
pub fn is_ignored_author(ws: &Workspace, rid: &str, m: &Message) -> bool {
    !m.is_system()
        && ws
            .subscription(rid)
            .and_then(|s| s.ignored.as_ref())
            .is_some_and(|list| list.contains(&m.u.id))
}

/// Why `m` in room `rid` is collapsed for its author, if it is: an ignored
/// author first, then the blocked partner of a direct room (never the
/// user's own message). System messages never are.
pub fn author_mark(ws: &Workspace, rid: &str, m: &Message) -> Option<AuthorMark> {
    if m.is_system() {
        return None;
    }
    if is_ignored_author(ws, rid, m) {
        return Some(AuthorMark::Ignored);
    }
    if permissions::is_blocked_author(ws, rid, &m.u.id) {
        return Some(AuthorMark::Blocked);
    }
    None
}

/// Whether Block/Unblock is offered for `uid` (`username`) in `rid`, and if
/// so whether they are blocked now: the other member of a 1:1 direct room,
/// whose partner the caller names (`partner`, by user name).
pub fn block_offer(
    ws: &Workspace,
    rid: &str,
    uid: &str,
    username: &str,
    partner: Option<&str>,
) -> Option<bool> {
    (ws.user_id() != Some(uid) && permissions::can_block_in(ws, rid) && partner == Some(username))
        .then(|| permissions::blocked_by_me(ws, rid))
}

/// Blocking a person wherever they are met. The server blocks only inside a
/// one-to-one direct room (`im.blockUser`), so it is that room's state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PersonBlock {
    /// The user's direct room with them, and whether they are blocked in it.
    Direct { rid: String, blocked: bool },
    /// No such room is known and the user may create one: block them in the
    /// room `im.create` answers.
    Create,
}

/// The user's one-to-one direct room with the person `uid`: one the user is
/// subscribed to whose `uids` are exactly the two (`is_direct_of`). A name
/// never decides: a renamed user keeps their room, and a direct room of
/// several people is nobody's.
pub fn direct_with(ws: &Workspace, uid: &str) -> Option<String> {
    let me = ws.user_id()?;
    ws.rooms()
        .values()
        .filter(|e| {
            e.sub.is_some()
                && e.room_type() == RoomType::Direct
                && e.room
                    .as_ref()
                    .and_then(|r| r.uids.as_deref())
                    .is_some_and(|uids| is_direct_of(uids, me, uid))
        })
        .map(|e| e.rid())
        .min()
        .map(str::to_owned)
}

/// Whether a direct room whose members are `uids` is the one of `me` and
/// the other person `uid` alone.
pub fn is_direct_of(uids: &[String], me: &str, uid: &str) -> bool {
    me != uid && matches!(uids, [a, b] if (a == me && b == uid) || (a == uid && b == me))
}

/// Whether Block or Unblock is offered for the person `uid` (`username`),
/// and in which room it acts. `None` for the user themselves (by the id or
/// by the name), signed out, for a person without an id or a name, and
/// where no direct room is known and the user may not create one.
pub fn person_block(ws: &Workspace, uid: &str, username: &str) -> Option<PersonBlock> {
    let me = ws.user_id()?;
    let own_name = ws
        .username()
        .is_some_and(|n| n.to_lowercase() == username.to_lowercase());
    if uid.is_empty() || username.is_empty() || uid == me || own_name {
        return None;
    }
    if let Some(rid) = direct_with(ws, uid) {
        let blocked = permissions::blocked_by_me(ws, &rid);
        return Some(PersonBlock::Direct { rid, blocked });
    }
    permissions::can_create_dm(ws).then_some(PersonBlock::Create)
}

/// Whether blocking the person `uid` (`username`) from room `rid` also
/// ignores them there: where Ignore is offered (a channel or a private
/// group the user is in) and they are not ignored yet.
pub fn block_ignores(ws: &Workspace, rid: &str, uid: &str, username: &str) -> bool {
    available_actions(ws, rid, uid, username, None).contains(&UserAction::Ignore(true))
}

/// Whether "Report user" is offered for `uid`: anyone but oneself, when
/// signed in.
pub fn can_report(ws: &Workspace, uid: &str) -> bool {
    ws.user_id().is_some_and(|me| me != uid)
}

/// The description a report sends: `text` trimmed, `None` when nothing is
/// left (the server refuses a blank one).
pub fn report_description(text: &str) -> Option<&str> {
    Some(text.trim()).filter(|t| !t.is_empty())
}

/// The longest description, in characters (Unicode scalar values), a
/// client with a bound sends: a few paragraphs a moderator reads at once.
/// The server stores a description whole and sets no bound of its own.
pub const MAX_REPORT_CHARS: usize = 2000;

/// Whether `description` has at most [`MAX_REPORT_CHARS`] characters; reads
/// at most that many and one more.
pub fn report_fits(description: &str) -> bool {
    description.len() <= MAX_REPORT_CHARS || description.chars().nth(MAX_REPORT_CHARS).is_none()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::workspace::Change;
    use rocketchat::models::{Permission, Room, RoomType, Subscription, UserRef};

    fn user(id: &str) -> UserRef {
        UserRef {
            id: id.into(),
            username: Some(id.into()),
            name: None,
        }
    }

    fn sub(rid: &str, t: RoomType, name: &str) -> Subscription {
        Subscription {
            id: format!("s-{rid}"),
            rid: rid.into(),
            name: name.into(),
            t,
            u: user("me"),
            ..Default::default()
        }
    }

    fn base() -> Workspace {
        let mut ws = Workspace::new();
        ws.apply_me(
            serde_json::from_value(serde_json::json!({"_id": "me", "username": "me"})).unwrap(),
        );
        ws.apply_subscription(Change::Inserted, sub("r", RoomType::Channel, "general"));
        ws.apply_subscription(Change::Inserted, sub("d", RoomType::Direct, "bob"));
        ws
    }

    fn msg(rid: &str, author: &str, t: Option<&str>) -> Message {
        Message {
            id: "m".into(),
            rid: rid.into(),
            t: t.map(str::to_owned),
            u: user(author),
            ..Default::default()
        }
    }

    fn set_sub(ws: &mut Workspace, rid: &str, f: impl FnOnce(&mut Subscription)) {
        let mut s = ws.subscription(rid).unwrap().clone();
        f(&mut s);
        ws.apply_subscription(Change::Updated, s);
    }

    #[test]
    fn ignored_authors_of_a_room() {
        let mut ws = base();
        set_sub(&mut ws, "r", |s| s.ignored = Some(vec!["troll".into()]));
        assert!(is_ignored_author(&ws, "r", &msg("r", "troll", None)));
        assert!(!is_ignored_author(&ws, "r", &msg("r", "bob", None)));
        // System messages stay (e.g. "troll joined").
        assert!(!is_ignored_author(&ws, "r", &msg("r", "troll", Some("uj"))));
        assert!(!is_ignored_author(&ws, "d", &msg("d", "troll", None)));
        assert!(!is_ignored_author(&ws, "nowhere", &msg("r", "troll", None)));
    }

    #[test]
    fn author_marks() {
        let mut ws = base();
        // Neither.
        assert_eq!(author_mark(&ws, "d", &msg("d", "bob", None)), None);
        assert_eq!(author_mark(&ws, "r", &msg("r", "bob", None)), None);
        // Ignored, in its room only.
        set_sub(&mut ws, "r", |s| s.ignored = Some(vec!["bob".into()]));
        assert_eq!(
            author_mark(&ws, "r", &msg("r", "bob", None)),
            Some(AuthorMark::Ignored)
        );
        assert_eq!(author_mark(&ws, "d", &msg("d", "bob", None)), None);
        // A system message never.
        assert_eq!(author_mark(&ws, "r", &msg("r", "bob", Some("uj"))), None);
        // The blocked partner; the user's own messages stay.
        set_sub(&mut ws, "d", |s| s.blocker = Some(true));
        assert_eq!(
            author_mark(&ws, "d", &msg("d", "bob", None)),
            Some(AuthorMark::Blocked)
        );
        assert_eq!(author_mark(&ws, "d", &msg("d", "me", None)), None);
        assert_eq!(author_mark(&ws, "d", &msg("d", "bob", Some("au"))), None);
        // Both: ignored first.
        set_sub(&mut ws, "d", |s| s.ignored = Some(vec!["bob".into()]));
        assert_eq!(
            author_mark(&ws, "d", &msg("d", "bob", None)),
            Some(AuthorMark::Ignored)
        );
        // Blocked by the partner: nothing hidden.
        set_sub(&mut ws, "d", |s| {
            s.ignored = None;
            s.blocker = None;
            s.blocked = Some(true);
        });
        assert_eq!(author_mark(&ws, "d", &msg("d", "bob", None)), None);
        // An own message the user ignores themselves in stays hidden: the
        // list is the server's.
        set_sub(&mut ws, "r", |s| s.ignored = Some(vec!["me".into()]));
        assert_eq!(
            author_mark(&ws, "r", &msg("r", "me", None)),
            Some(AuthorMark::Ignored)
        );
    }

    #[test]
    fn a_direct_room_of_three() {
        let mut ws = base();
        ws.apply_subscription(Change::Inserted, sub("g", RoomType::Direct, "bob, carol"));
        ws.apply_room(
            Change::Inserted,
            Room {
                id: "g".into(),
                t: RoomType::Direct,
                uids: Some(vec!["me".into(), "bob".into(), "carol".into()]),
                ..Default::default()
            },
        );
        assert!(!permissions::can_block_in(&ws, "g"));
        assert_eq!(block_offer(&ws, "g", "bob", "bob", Some("bob")), None);
        // Nothing is blocked there; a stray flag hides as in a 1:1 room.
        assert_eq!(author_mark(&ws, "g", &msg("g", "bob", None)), None);
        set_sub(&mut ws, "g", |s| s.blocker = Some(true));
        assert_eq!(
            author_mark(&ws, "g", &msg("g", "carol", None)),
            Some(AuthorMark::Blocked)
        );
        // Ignoring works in any room.
        set_sub(&mut ws, "g", |s| {
            s.blocker = None;
            s.ignored = Some(vec!["carol".into()]);
        });
        assert_eq!(
            author_mark(&ws, "g", &msg("g", "carol", None)),
            Some(AuthorMark::Ignored)
        );
    }

    #[test]
    fn block_is_offered_for_the_dm_partner_only() {
        let mut ws = base();
        assert_eq!(
            block_offer(&ws, "d", "u-bob", "bob", Some("bob")),
            Some(false)
        );
        assert_eq!(
            block_offer(&ws, "d", "me", "me", Some("me")),
            None,
            "never oneself"
        );
        assert_eq!(block_offer(&ws, "d", "u-x", "someone", Some("bob")), None);
        assert_eq!(block_offer(&ws, "d", "u-bob", "bob", None), None);
        set_sub(&mut ws, "d", |s| s.blocker = Some(true));
        assert_eq!(
            block_offer(&ws, "d", "u-bob", "bob", Some("bob")),
            Some(true)
        );
        // Channels: report, no block.
        assert_eq!(block_offer(&ws, "r", "u-bob", "bob", Some("bob")), None);
        assert!(can_report(&ws, "u-bob"));
        assert!(!can_report(&ws, "me"));
        assert!(!can_report(&Workspace::new(), "u-bob"), "signed out");
    }

    /// A direct room `rid` of the user `me` whose record lists `uids`.
    fn direct(ws: &mut Workspace, rid: &str, name: &str, uids: &[&str]) {
        ws.apply_subscription(Change::Inserted, sub(rid, RoomType::Direct, name));
        ws.apply_room(
            Change::Inserted,
            Room {
                id: rid.into(),
                t: RoomType::Direct,
                uids: Some(uids.iter().map(|u| (*u).to_owned()).collect()),
                ..Default::default()
            },
        );
    }

    /// Who may create direct rooms.
    fn set_create_d(ws: &mut Workspace, roles: &[&str]) {
        let p = Permission {
            id: "create-d".into(),
            roles: roles.iter().map(|r| (*r).to_owned()).collect(),
            ..Default::default()
        };
        ws.apply_permission(Change::Updated, p);
    }

    fn allow_direct(ws: &mut Workspace) {
        ws.apply_me(
            serde_json::from_value(serde_json::json!({
                "_id": "me", "username": "me", "roles": ["user"]
            }))
            .unwrap(),
        );
        set_create_d(ws, &["user"]);
    }

    fn known(rid: &str, blocked: bool) -> Option<PersonBlock> {
        Some(PersonBlock::Direct {
            rid: rid.into(),
            blocked,
        })
    }

    #[test]
    fn a_person_is_blocked_in_the_direct_room_of_the_two() {
        let mut ws = base();
        // "d" is named bob but its record is not known: no room of theirs yet.
        assert_eq!(person_block(&ws, "u-bob", "bob"), None, "no permission");
        allow_direct(&mut ws);
        assert_eq!(person_block(&ws, "u-bob", "bob"), Some(PersonBlock::Create));
        // Rooms of several people, with oneself, of two others, of a partner
        // who left: never "the" room, whatever their names and ids are.
        direct(&mut ws, "a-three", "bob", &["me", "u-bob", "u-carol"]);
        direct(&mut ws, "a-self", "me", &["me"]);
        direct(&mut ws, "a-left", "bob", &["me"]);
        direct(&mut ws, "a-twice", "bob", &["u-bob", "u-bob"]);
        direct(&mut ws, "a-others", "bob", &["u-bob", "u-carol"]);
        // A user named as bob's id.
        direct(&mut ws, "a-named", "u-bob", &["me", "u-dave"]);
        assert_eq!(person_block(&ws, "u-bob", "bob"), Some(PersonBlock::Create));
        // The room of the two, by the ids: under an old name too.
        direct(&mut ws, "z", "robert-before", &["u-bob", "me"]);
        assert_eq!(person_block(&ws, "u-bob", "bob"), known("z", false));
        assert_eq!(person_block(&ws, "u-dave", "dave"), known("a-named", false));
        set_sub(&mut ws, "z", |s| s.blocker = Some(true));
        assert_eq!(person_block(&ws, "u-bob", "bob"), known("z", true));
        // Known: no permission is needed.
        set_create_d(&mut ws, &[]);
        assert_eq!(person_block(&ws, "u-bob", "bob"), known("z", true));
        assert_eq!(person_block(&ws, "u-carol", "carol"), None);
        // The user left it: not theirs any more.
        let gone = ws.subscription("z").unwrap().clone();
        ws.apply_subscription(Change::Removed, gone);
        assert_eq!(person_block(&ws, "u-bob", "bob"), None);
    }

    #[test]
    fn a_direct_room_without_a_subscription_is_not_the_users() {
        let mut ws = base();
        allow_direct(&mut ws);
        let uids = Some(vec!["me".to_owned(), "u-carol".to_owned()]);
        ws.apply_room(
            Change::Inserted,
            Room {
                id: "dc".into(),
                t: RoomType::Direct,
                uids,
                ..Default::default()
            },
        );
        assert!(ws.room("dc").is_some_and(|e| e.sub.is_none()));
        assert_eq!(direct_with(&ws, "u-carol"), None);
        assert_eq!(
            person_block(&ws, "u-carol", "carol"),
            Some(PersonBlock::Create)
        );
        ws.apply_subscription(Change::Inserted, sub("dc", RoomType::Direct, "carol"));
        assert_eq!(person_block(&ws, "u-carol", "carol"), known("dc", false));
    }

    #[test]
    fn nobody_blocks_themselves_or_nobody() {
        let mut ws = base();
        allow_direct(&mut ws);
        direct(&mut ws, "self", "me", &["me", "me"]);
        assert_eq!(person_block(&ws, "me", "me"), None);
        assert_eq!(person_block(&ws, "me", "someone"), None, "by the id");
        assert_eq!(person_block(&ws, "u-x", "ME"), None, "by the name");
        assert_eq!(person_block(&ws, "", "ghost"), None);
        assert_eq!(person_block(&ws, "u-x", ""), None);
        assert_eq!(person_block(&Workspace::new(), "u-x", "x"), None);
    }

    #[test]
    fn blocking_ignores_where_ignore_is_offered() {
        let mut ws = base();
        assert!(block_ignores(&ws, "r", "u-bob", "bob"));
        assert!(!block_ignores(&ws, "d", "u-bob", "bob"), "a direct room");
        assert!(!block_ignores(&ws, "nowhere", "u-bob", "bob"));
        assert!(!block_ignores(&ws, "r", "me", "me"));
        set_sub(&mut ws, "r", |s| s.ignored = Some(vec!["u-bob".into()]));
        assert!(!block_ignores(&ws, "r", "u-bob", "bob"), "already");
    }

    #[test]
    fn descriptions() {
        assert_eq!(report_description("  spam \n"), Some("spam"));
        assert_eq!(report_description(" \t\n "), None);
        assert_eq!(report_description(""), None);
        let at = "é".repeat(MAX_REPORT_CHARS);
        assert!(report_fits(&at));
        assert!(!report_fits(&format!("{at}x")));
        assert!(report_fits(&"x".repeat(MAX_REPORT_CHARS)));
        assert!(!report_fits(&"x".repeat(MAX_REPORT_CHARS + 1)));
    }
}
