//! The mentions of a decrypted message: which are kept, and their names.
//!
//! The server sends `mentions` and `channels` in clear next to the envelope,
//! and a shown mention takes its label from them. So the names in them are
//! replaced by the ones this account knows from its own lists and from the
//! authors of the messages it has loaded; where it knows none, the entry
//! carries no name and the mention is shown as it was typed.
//!
//! The lists can be far longer than the text has mentions, and every pass
//! reads them again: a long one is cut once, right after decryption, to the
//! entries something reads ([`shorten`]).

use std::collections::{HashMap, HashSet};

use rocketchat::models::{ChannelRef, Mention, Message, RoomType};

use crate::Workspace;

/// Most entries kept of each of the two lists. A client of Rustket sends at
/// most 50 of each (`rocketchat::e2e::MAX_MENTIONS`).
pub(super) const MAX_LISTED: usize = 50;

/// Names looked up in a workspace for the mentions of some messages.
#[derive(Debug, Default)]
pub(super) struct Names {
    /// Real names by user name; `None`: not known (yet).
    users: HashMap<String, Option<String>>,
    /// Shown names of channels and groups by their name.
    rooms: HashMap<String, Option<String>>,
    /// A message seen by [`Self::want`] has entries, maybe only ones that
    /// need no name (a team).
    entries: bool,
}

fn is_team(m: &Mention) -> bool {
    m.kind.as_deref() == Some("team")
}

/// Cuts each of the two lists of the decrypted `m` that is longer than
/// [`MAX_LISTED`]; returns whether one was. Kept are the entries the mention
/// rules look for (the account's own by its id `uid` or `username`, `@all`
/// and `@here`), then those whose name stands in the text, up to the bound.
pub(super) fn shorten(m: &mut Message, uid: Option<&str>, username: Option<&str>) -> bool {
    let long_users = m.mentions.as_ref().is_some_and(|l| l.len() > MAX_LISTED);
    let long_rooms = m.channels.as_ref().is_some_and(|l| l.len() > MAX_LISTED);
    if long_users && let Some(mut list) = m.mentions.take() {
        let rules: [&dyn Fn(&Mention) -> bool; 6] = [
            &|x| uid.is_some_and(|id| x.id == id),
            &|x| username.is_some() && x.username.as_deref() == username,
            &|x| x.id == "all",
            &|x| x.id == "here",
            &|x| x.username.as_deref() == Some("all"),
            &|x| x.username.as_deref() == Some("here"),
        ];
        let first: Vec<usize> = rules
            .iter()
            .filter_map(|rule| list.iter().position(rule))
            .collect();
        let typed = typed(m, '@');
        keep(&mut list, &first, |x| {
            let name = if is_team(x) { &x.name } else { &x.username };
            is_typed(&typed, name.as_deref())
        });
        m.mentions = Some(list);
    }
    if long_rooms && let Some(mut list) = m.channels.take() {
        let typed = typed(m, '#');
        keep(&mut list, &[], |x| is_typed(&typed, x.name.as_deref()));
        m.channels = Some(list);
    }
    long_users || long_rooms
}

/// Keeps the entries at `first` and, in their order, as many of those
/// `named` accepts as fit into [`MAX_LISTED`].
fn keep<T>(list: &mut Vec<T>, first: &[usize], named: impl Fn(&T) -> bool) {
    let first: HashSet<usize> = first.iter().copied().collect();
    let mut left = MAX_LISTED - first.len();
    let mut at = 0;
    list.retain(|x| {
        let must = first.contains(&at);
        at += 1;
        if !must && left > 0 && named(x) {
            left -= 1;
            return true;
        }
        must
    });
    list.shrink_to_fit();
}

/// The names behind `sign` in the decrypted texts of `m`, in lower case (one
/// look of the desktop ignores the case), by the characters the parser
/// ([`crate::markdown`]) takes into a mention. One pass over the texts.
fn typed(m: &Message, sign: char) -> HashSet<String> {
    let parts = m.attachments.iter().flatten();
    let texts = parts
        .flat_map(|a| [&a.text, &a.description])
        .flatten()
        .chain([&m.msg]);
    let mut out = HashSet::new();
    for text in texts {
        for rest in text.split(sign).skip(1) {
            let end = rest
                .find(|c: char| !(c.is_alphanumeric() || matches!(c, '-' | '_' | '.')))
                .unwrap_or(rest.len());
            // A dot ends the sentence; an underscore may end italics.
            let name = rest[..end].trim_end_matches('.');
            for name in [name, name.trim_end_matches(['.', '_'])] {
                if !name.is_empty() {
                    out.insert(name.to_lowercase());
                }
            }
        }
    }
    out
}

fn is_typed(typed: &HashSet<String>, name: Option<&str>) -> bool {
    name.is_some_and(|n| typed.contains(&n.to_lowercase()))
}

impl Names {
    /// How many names are looked for.
    pub(super) fn count(&self) -> usize {
        self.users.len() + self.rooms.len()
    }

    /// Whether [`Self::apply`] has anything to look at.
    pub(super) fn any_entries(&self) -> bool {
        self.entries
    }

    /// Notes the names `m` mentions.
    pub(super) fn want(&mut self, m: &Message) {
        self.entries |= [
            m.mentions.as_ref().map(Vec::len),
            m.channels.as_ref().map(Vec::len),
        ]
        .iter()
        .any(|n| n.is_some_and(|n| n > 0));
        for x in m.mentions.iter().flatten().filter(|x| !is_team(x)) {
            if let Some(u) = x.username.as_deref().filter(|u| !u.is_empty())
                && !self.users.contains_key(u)
            {
                self.users.insert(u.to_owned(), None);
            }
        }
        for c in m.channels.iter().flatten() {
            if let Some(n) = c.name.as_deref().filter(|n| !n.is_empty())
                && !self.rooms.contains_key(n)
            {
                self.rooms.insert(n.to_owned(), None);
            }
        }
    }

    /// Looks the noted names up: users as the account's own user, in the
    /// presence list, among the partners of direct chats and, last, among
    /// the authors of the loaded messages (the name their rows show; after a
    /// start the other lists hold only the partners of direct chats); rooms
    /// among the account's channels and groups. One walk over the rooms, and
    /// one over the messages while a user is not found.
    pub(super) fn find(&mut self, ws: &Workspace) {
        if self.count() == 0 {
            return;
        }
        for e in ws.rooms().values() {
            let names = if e.room_type() == RoomType::Direct {
                &mut self.users
            } else {
                &mut self.rooms
            };
            if let Some(known) = names.get_mut(e.name()) {
                *known = e.fname().map(str::to_owned);
            }
        }
        for (username, known) in &mut self.users {
            let me = ws
                .me()
                .filter(|u| u.username.as_deref() == Some(username.as_str()))
                .and_then(|u| u.name.as_deref());
            let listed = || ws.presence().get_by_username(username)?.name.as_deref();
            if let Some(name) = me.or_else(listed) {
                *known = Some(name.to_owned());
            }
        }
        self.find_authors(ws);
    }

    /// The names of the users not found yet, as their newest loaded message
    /// gives them.
    fn find_authors(&mut self, ws: &Workspace) {
        if self.users.values().all(Option::is_some) {
            return;
        }
        let mut authors: HashMap<&str, (i64, &str)> = HashMap::new();
        for m in ws.loaded_messages() {
            if let Some(username) = m.u.username.as_deref()
                && let Some(name) = m.u.name.as_deref().filter(|n| !n.is_empty())
            {
                let ts = m.ts.map_or(0, |d| d.timestamp_millis());
                let newest = authors.entry(username).or_insert((ts, name));
                if newest.0 <= ts {
                    *newest = (ts, name);
                }
            }
        }
        for (username, known) in self.users.iter_mut().filter(|(_, k)| k.is_none()) {
            *known = authors.get(username.as_str()).map(|(_, n)| (*n).to_owned());
        }
    }

    /// Replaces the names in `m`'s `mentions` and `channels` by the known
    /// ones; returns whether any changed. Who and what is mentioned stays
    /// (`_id`, `username`, `name` of a team or a room: what the text must
    /// hold for the entry to be used).
    pub(super) fn apply(&self, m: &mut Message) -> bool {
        let mut changed = false;
        for x in m.mentions.iter_mut().flatten() {
            changed |= set(&mut x.fname, None);
            changed |= if is_team(x) {
                // Its label is its user name, which the server never gives.
                set(&mut x.username, None)
            } else {
                set(&mut x.name, known(&self.users, x.username.as_deref()))
            };
        }
        for c in m.channels.iter_mut().flatten() {
            let ChannelRef { id: _, name, fname } = c;
            changed |= set(fname, known(&self.rooms, name.as_deref()));
        }
        changed
    }
}

fn known<'a>(names: &'a HashMap<String, Option<String>>, name: Option<&str>) -> Option<&'a str> {
    names.get(name?)?.as_deref()
}

/// Sets `field`; returns whether it changed.
fn set(field: &mut Option<String>, value: Option<&str>) -> bool {
    let changed = field.as_deref() != value;
    if changed {
        *field = value.map(str::to_owned);
    }
    changed
}
