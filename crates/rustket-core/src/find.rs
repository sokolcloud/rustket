//! Finding a room or a person by name: the quick switcher's rules. The
//! user's own rooms that match (hidden and archived ones too; unread first,
//! then score, then activity), then what the server's `spotlight` adds:
//! people without a listed direct room, and rooms not among the user's
//! rows. A `@` prefix limits the search to people and direct messages, `#`
//! to rooms. What a row looks like is the client's.

use rocketchat::RcDate;
use rocketchat::models::{RoomType, SpotlightResult};

use crate::Workspace;
use crate::e2e::outgoing::{Mode, mode};
use crate::open::local_dm;
use crate::permissions;
use crate::room_list::{self, RoomListOptions};
use crate::workspace::RoomEntry;

/// Fuzzy score of `candidate` for `query` (lowercase); 0 = no match.
pub fn score(query: &str, candidate: &str) -> u32 {
    if query.is_empty() {
        return 1;
    }
    let c = candidate.to_lowercase();
    if c == query {
        return 1000;
    }
    if c.starts_with(query) {
        return 800 - c.len().min(200) as u32;
    }
    if let Some(i) = c.find(query) {
        let boundary = c[..i]
            .chars()
            .next_back()
            .is_some_and(|p| matches!(p, '-' | '_' | '.' | ' ' | '/'));
        return if boundary { 600 } else { 400 } - i.min(100) as u32;
    }
    // Subsequence: every query char in order; tighter spans score higher.
    let mut chars = c.char_indices();
    let mut first = None;
    let mut last = 0;
    for q in query.chars() {
        match chars.by_ref().find(|(_, ch)| *ch == q) {
            Some((i, _)) => {
                first.get_or_insert(i);
                last = i;
            }
            None => return 0,
        }
    }
    let span = last - first.unwrap_or(0) + 1;
    (200usize.saturating_sub(span * 4)).max(10) as u32
}

/// What a `@` / `#` prefix limits the search to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scope {
    All,
    People,
    Rooms,
}

/// How many rows [`candidates`] gives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// The user's own rooms, before the spotlight rows are merged.
    pub joined: usize,
    /// All rows.
    pub total: usize,
}

/// One row of [`candidates`].
#[derive(Debug, Clone, PartialEq)]
pub enum Candidate<'a> {
    /// A room the user has a subscription to (hidden and archived ones
    /// too).
    Joined(&'a RoomEntry),
    /// A person from spotlight without a direct room among the rows or
    /// shown in the room list.
    Person {
        username: String,
        /// The display name, else the username.
        name: String,
    },
    /// A room from spotlight that is not among the joined rows (as a rule
    /// one the user has not joined).
    Room {
        rid: String,
        /// The display name, else the name, else the id.
        name: String,
        private: bool,
    },
}

/// Whether messages can be forwarded to joined room `e`: the user may post
/// there, it is not end-to-end encrypted (the server must read the quote
/// links) and has no open question before readable text, and not an
/// omnichannel room.
pub fn forward_target(ws: &Workspace, e: &RoomEntry) -> bool {
    permissions::post_block(ws, e.rid()).is_none()
        && !matches!(e.room_type(), RoomType::Livechat | RoomType::Voip)
        && !matches!(mode(ws, e.rid()), Mode::Encrypt(_) | Mode::Blocked)
}

/// The rows for `query`, in the order to show: the user's matching rooms
/// (at most `limits.joined`), then the people and rooms of `remote` (the
/// `spotlight` answer for `query`, when there is one), at most
/// `limits.total` in all. `only` makes it a picker of joined rooms: only
/// the rooms it accepts, no person whose existing direct room it refuses,
/// and no spotlight rooms. The user and Rustket's service room are never
/// rows.
pub fn candidates<'a>(
    ws: &'a Workspace,
    opts: &RoomListOptions,
    query: &str,
    remote: Option<&SpotlightResult>,
    limits: Limits,
    only: Option<&dyn Fn(&RoomEntry) -> bool>,
) -> Vec<Candidate<'a>> {
    let query = query.trim();
    let scope = if query.starts_with('@') {
        Scope::People
    } else if query.starts_with('#') {
        Scope::Rooms
    } else {
        Scope::All
    };
    let q = query.trim_start_matches(['@', '#']).to_lowercase();
    let mut local: Vec<(bool, u32, Option<RcDate>, &RoomEntry)> = ws
        .rooms()
        .values()
        .filter(|e| e.sub.is_some() && !e.is_service_room())
        .filter(|e| only.is_none_or(|f| f(e)))
        .filter(|e| {
            let direct = e.room_type() == RoomType::Direct;
            match scope {
                Scope::All => true,
                Scope::People => direct,
                Scope::Rooms => !direct,
            }
        })
        .filter_map(|e| {
            let shown = room_list::display_name(ws, e, opts.use_real_names);
            let s = [Some(shown.as_str()), Some(e.name()), e.fname()]
                .into_iter()
                .flatten()
                .map(|c| score(&q, c))
                .max()
                .unwrap_or(0);
            (s > 0).then(|| (room_list::room_is_unread(e), s, e.last_activity(), e))
        })
        .collect();
    local.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then(b.1.cmp(&a.1))
            .then(b.2.cmp(&a.2))
            .then(a.3.rid().cmp(b.3.rid()))
    });
    let joined: Vec<&RoomEntry> = local
        .into_iter()
        .take(limits.joined)
        .map(|(_, _, _, e)| e)
        .collect();
    let mut out: Vec<Candidate<'a>> = joined.iter().map(|e| Candidate::Joined(e)).collect();
    if let Some(r) = remote {
        let me = ws.username().unwrap_or_default();
        let listed = |rid: &str| joined.iter().any(|e| e.rid() == rid);
        if scope != Scope::Rooms {
            for u in &r.users {
                let Some(username) = u.username.as_deref() else {
                    continue;
                };
                // Skip people whose DM is in the room list or in the rows,
                // and for a picker those whose (hidden) DM it refuses.
                let has_dm = local_dm(ws, username).is_some_and(|rid| {
                    listed(&rid)
                        || ws.subscription(&rid).is_some_and(|s| s.open)
                        || only.is_some_and(|f| !ws.room(&rid).is_some_and(f))
                });
                if username == me || has_dm {
                    continue;
                }
                out.push(Candidate::Person {
                    username: username.to_owned(),
                    name: u.name.clone().unwrap_or_else(|| username.to_owned()),
                });
            }
        }
        if scope != Scope::People && only.is_none() {
            for room in &r.rooms {
                if room.t == RoomType::Direct
                    || (ws.subscription(&room.id).is_some() && listed(&room.id))
                    || ws.is_service_room(&room.id)
                {
                    continue;
                }
                out.push(Candidate::Room {
                    rid: room.id.clone(),
                    name: room
                        .fname
                        .clone()
                        .or_else(|| room.name.clone())
                        .unwrap_or_else(|| room.id.clone()),
                    private: room.t == RoomType::Private,
                });
            }
        }
    }
    out.truncate(limits.total);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fuzzy_scores() {
        assert!(score("dev", "dev") > score("dev", "devops"));
        assert!(score("dev", "devops") > score("dev", "my-dev"));
        assert!(score("dev", "my-dev") > score("dev", "mydev"));
        assert!(score("dev", "mydev") > score("dev", "d-e-v"));
        assert!(score("dpb", "dev-public") > 0);
        assert_eq!(score("xyz", "dev-public"), 0);
        assert_eq!(score("", "anything"), 1);
    }
}
