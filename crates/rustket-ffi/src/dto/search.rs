//! Searching the messages of one room (`Room.search`, the server's
//! `chat.search`): a page of small hit records, not timeline rows; and of
//! every room at once (`MessageSearch`): the same records, grouped by room.
//!
//! A hit carries what a host lists (the author, the time, the text on one
//! line, the count of files, the edited mark) and what `Room.reveal` needs
//! to show the message (its id, its time, its thread). Its text is the
//! user's data: [`SearchHit`]'s `Debug` leaves it out.

use std::cell::OnceCell;
use std::fmt;

use rocketchat::ServerUrl;
use rocketchat::models::{Message, md};
use rustket_core::Workspace;
use rustket_core::e2e::shown::Shown;
use rustket_core::room_list::RoomListItem;

use super::find::RoomTarget;
use super::rich::{is_quote_link, mention_names, quote_links_of, without_quote_lines};
use super::room_list::{RoomKind, avatar_url};
use super::text::{MAX_ID_LEN, MAX_LABEL, MAX_LINE, label, line};
use super::timeline::{Author, author_of, shown_filter, ts_ms};

/// Hits a page asks for and holds at most (the desktop's panel pages by 25).
pub(crate) const SEARCH_PAGE: u32 = 25;

/// Characters of a message's flattened text a hit's line is made from.
const SOURCE_CHARS: usize = 16 * MAX_LINE;

/// One page of `Room.search`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SearchPage {
    /// At most 25, in the server's order (newest first unless the text
    /// asks otherwise). Fewer than the
    /// server sent when some were left out (system messages, messages the
    /// timeline does not show, ids longer than 255 bytes, messages of
    /// another room).
    pub hits: Vec<SearchHit>,
    /// The `offset` of the next page, `None` at the end. A search has one
    /// when the server filled this page (there may be more); a message list
    /// (`Room.message_list`) while the server counts more messages, also
    /// after a page shorter than 25. Count from it, never from the number of
    /// hits (left-out messages count).
    pub next_offset: Option<u32>,
}

/// A message a search found. Show it with `Room.reveal(message_id, ts_ms)`:
/// on the room's handle when `thread_id` is `None`, otherwise on a handle of
/// that thread (`Account.open_thread(rid, thread_id)`).
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct SearchHit {
    /// At most 255 bytes.
    pub message_id: String,
    /// The thread the message is a reply of (at most 255 bytes); `None` for
    /// a message of the room's own timeline.
    pub thread_id: Option<String>,
    /// The message's time (Unix milliseconds).
    pub ts_ms: i64,
    /// As the timeline names the sender.
    pub author: Author,
    /// The message's text as plain text on one line (markup not rendered,
    /// a mentioned user named as the timeline does,
    /// white space collapsed, bidi controls removed), at most 1,000
    /// characters (a cut one ends with `…`). Empty for a message without
    /// text (a file alone) or one that is encrypted.
    pub text: String,
    /// The count of files attached to the message.
    pub files: u32,
    /// The message was edited.
    pub edited: bool,
}

/// Never the text: it is the user's message.
impl fmt::Debug for SearchHit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SearchHit")
            .field("message_id", &self.message_id)
            .field("thread_id", &self.thread_id)
            .field("ts_ms", &self.ts_ms)
            .field("text_chars", &self.text.chars().count())
            .field("files", &self.files)
            .field("edited", &self.edited)
            .finish_non_exhaustive()
    }
}

/// How `Room.reveal` ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum Reveal {
    /// The message is a row of the handle's timeline (for a thread's parent
    /// on a thread handle: its `ThreadInfo.parent`), published before the
    /// answer: scroll to it and mark it.
    Shown,
    /// The message could not be loaded: it is older than what 20 pages
    /// brought, the room's start was reached without it, it was not where
    /// its time says (deleted, or a thread reply shown only in its thread),
    /// or it is loaded but not shown (a hidden system message).
    NotLoaded,
    /// The timeline holds the message as removed (`MessageBody::Removed`,
    /// when the server keeps removed messages): it was deleted. Its row may
    /// be on screen.
    Gone,
}

/// What `Account.link_target` found a link to name: a message of this
/// account's server. No `Debug`: the room's name is the user's.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct LinkTarget {
    /// The room to open with `Account.open_target`: `RoomTarget::Room` for a
    /// room of the account, `RoomTarget::Name` for a channel or private
    /// group it does not have (it opens as a preview when the server lets
    /// the user see it).
    pub target: RoomTarget,
    /// The linked message (at most 64 bytes): ask `Room.locate` where it is
    /// shown, then `Room.reveal` it.
    pub message_id: String,
}

/// Where `Room.locate` found a message shown.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct MessagePlace {
    /// The thread the message is a reply of (at most 255 bytes): reveal it
    /// on a handle of that thread (`Account.open_thread(rid, thread_id)`),
    /// also when it was sent to the room as well. `None`: reveal it on the
    /// room's handle.
    pub thread_id: Option<String>,
    /// The message's time (Unix milliseconds), for `Room.reveal`'s `ts_ms`.
    pub ts_ms: i64,
}

/// Where a search of every room is (`MessageSearchSnapshot.phase`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SearchPhase {
    /// No query: nothing is searched (an empty text, or none set yet).
    Idle,
    /// The rooms are being asked; more hits may come.
    Searching,
    /// The server's rate limit paused the search; it goes on by itself.
    Waiting,
    /// Every room was asked (some may have failed: `rooms_failed`).
    Done,
    /// The search ended before every room was asked; the hits found so far
    /// stay.
    Stopped { why: SearchStop },
}

/// Why a search of every room stopped (`SearchPhase::Stopped`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SearchStop {
    /// The server keeps rejecting the query (three rooms in a row), or its
    /// server-wide search failed: change the query, or search a room.
    Rejected,
    /// An answer of the server was too large to load.
    TooLarge,
    /// The search holds its most hits (1,000): narrow the query.
    TooMany,
    /// The account could not ask the server any more (the app was suspended,
    /// or the account has no client): ask again with `set_query`.
    NotConnected,
}

/// Why a `MessageSearch` ended without `detach` (`on_closed`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SearchClosedReason {
    /// The account signed out, the server ended its session, or it signed
    /// in again.
    SignedOut,
    /// `Account.open_message_search` opened another search of the account.
    Replaced,
}

/// The hits of one room (`MessageSearchSnapshot.groups`). No `Debug` of its
/// name: it is the user's.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct SearchGroup {
    /// At most 255 bytes.
    pub rid: String,
    /// The room's name as the room list shows it: on one line, at most 300
    /// characters.
    pub name: String,
    pub kind: RoomKind,
    /// The room's picture as the room list shows it (same-origin; load it
    /// with `Account.fetch_asset`).
    pub avatar_url: String,
    /// The room's newest hits, newest first, at most five; all of them with
    /// `MessageSearch.room_hits(rid, serial)`.
    pub hits: Vec<SearchHit>,
    /// How many hits the search holds for the room.
    pub count: u32,
    /// The server's answer for the room reached its limit (25 a room, 100
    /// for a server-wide search): there may be more, which the room's own
    /// search (`Room.search`) finds.
    pub cut: bool,
}

/// Counts and kinds, never the name or a text.
impl fmt::Debug for SearchGroup {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SearchGroup")
            .field("rid", &self.rid)
            .field("kind", &self.kind)
            .field("name_chars", &self.name.chars().count())
            .field("hits", &self.hits)
            .field("count", &self.count)
            .field("cut", &self.cut)
            .finish_non_exhaustive()
    }
}

/// A search of every room of the account (`MessageSearch`), as last
/// published.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct MessageSearchSnapshot {
    /// The number `MessageSearch.set_query` returned for the query this
    /// snapshot shows; 0 before the first.
    pub serial: u64,
    pub phase: SearchPhase,
    /// Rooms asked and answered, or given up after being asked (failed
    /// ones included). A server-wide search asks every room at once: 0,
    /// then `rooms_total`. The rooms a stop left unasked, or whose request
    /// it dropped, are `rooms_total - rooms_done`.
    pub rooms_done: u32,
    /// Rooms the search asks: at most 200 one by one (the most recently
    /// active), every room of the account for a server-wide search.
    pub rooms_total: u32,
    /// Rooms given up after being asked (no access, repeated failures, a
    /// rejection); never the rooms a stop left unasked.
    pub rooms_failed: u32,
    /// End-to-end encrypted rooms, not asked one by one (the server holds
    /// only their ciphertext; a server-wide answer may bring their
    /// unencrypted messages).
    pub rooms_encrypted: u32,
    /// Rooms left out of a one-by-one search beyond its 200: an `in:`
    /// filter searches any room.
    pub rooms_skipped: u32,
    /// Hits the search holds, at most 1,000.
    pub hits_total: u32,
    /// Rooms with hits, by their newest hit (newest first), at most 100.
    pub groups: Vec<SearchGroup>,
    /// Rooms with hits beyond the 100 of `groups` (rooms gone from the
    /// account among them).
    pub groups_more: u32,
}

impl MessageSearchSnapshot {
    /// The snapshot of a search without a query.
    pub(crate) fn idle(serial: u64) -> Self {
        Self {
            serial,
            phase: SearchPhase::Idle,
            rooms_done: 0,
            rooms_total: 0,
            rooms_failed: 0,
            rooms_encrypted: 0,
            rooms_skipped: 0,
            hits_total: 0,
            groups: Vec::new(),
            groups_more: 0,
        }
    }
}

/// The group of `item`'s room (a room of the workspace, as the room list
/// builds its row): `None` for a room id longer than [`MAX_ID_LEN`].
pub(crate) fn group(
    item: &RoomListItem,
    server: &ServerUrl,
    hits: Vec<SearchHit>,
    count: usize,
    cut: bool,
) -> Option<SearchGroup> {
    if item.rid.len() > MAX_ID_LEN {
        return None;
    }
    Some(SearchGroup {
        rid: item.rid.clone(),
        name: label(&item.display_name, MAX_LABEL),
        kind: item.kind.into(),
        avatar_url: avatar_url(server, &item.avatar, &item.rid),
        hits,
        count: u32::try_from(count).unwrap_or(u32::MAX),
        cut,
    })
}

/// The hits of room `rid` among `messages` (a `chat.search` answer): at most
/// [`SEARCH_PAGE`], each built once; system messages, messages the timeline
/// would not show, messages of another room and ids longer than
/// [`MAX_ID_LEN`] are left out. Each kept hit reads at most
/// [`SOURCE_CHARS`] of its text; a message left out is not read. `shown`:
/// the account's decryption, when the page was processed with it.
pub(crate) fn hits(
    ws: &Workspace,
    url: &ServerUrl,
    rid: &str,
    messages: &[Message],
    real_names: bool,
    decrypting: Option<&Shown>,
) -> Vec<SearchHit> {
    let shown = shown_filter(ws, rid);
    messages
        .iter()
        .filter(|m| listed(m, rid, &shown))
        .take(SEARCH_PAGE as usize)
        .map(|m| hit(ws, url, m, real_names, decrypting))
        .collect()
}

/// Whether `m` is a hit of room `rid` (`shown`: the timeline's rule for
/// `rid`, `timeline::shown_filter`): of that room, not a system message,
/// shown by the timeline, its ids at most [`MAX_ID_LEN`].
pub(crate) fn listed(m: &Message, rid: &str, shown: &impl Fn(&Message) -> bool) -> bool {
    m.rid == rid
        && !m.is_system()
        && m.tmid.as_ref().is_none_or(|t| t.len() <= MAX_ID_LEN)
        // `shown` tests the ids' lengths first.
        && shown(m)
}

/// The record of hit `m` (a message [`listed`] keeps), read once: at most
/// [`SOURCE_CHARS`] of its text. An encrypted message has no text unless
/// `shown` (the account's) decrypted it.
pub(crate) fn hit(
    ws: &Workspace,
    url: &ServerUrl,
    m: &Message,
    real_names: bool,
    shown: Option<&Shown>,
) -> SearchHit {
    let readable = shown.map_or(!m.is_encrypted(), |s| super::encryption::readable(s, m));
    let text = if !readable {
        String::new()
    } else {
        line(&one_line_source(m, SOURCE_CHARS, real_names), MAX_LINE)
    };
    let files = match &m.files {
        // The server lists its thumbnail of a picture right behind it.
        Some(f) if !f.is_empty() => {
            let thumbs = f
                .windows(2)
                .filter(|w| w[1].name.strip_prefix("thumb-") == Some(w[0].name.as_str()));
            f.len() - thumbs.count()
        }
        _ => usize::from(m.file.is_some()),
    };
    SearchHit {
        message_id: m.id.clone(),
        // An empty `tmid`, or the message's own id, is no thread (as
        // `Room.locate`).
        thread_id: m.tmid.clone().filter(|t| !t.is_empty() && *t != m.id),
        ts_ms: ts_ms(m),
        author: author_of(m, ws, url, real_names),
        text,
        files: u32::try_from(files).unwrap_or(u32::MAX),
        edited: m.is_edited(),
    }
}

/// The first `max_chars` characters of `m`'s plain text, read only as far
/// as they go, without the quote links the timeline
/// leaves out of its text (`rich::is_quote_link`: a blank-labelled link to
/// one of the message's quotes). Without a usable tree, the raw text's
/// first `max_chars` characters without their leading `[ ](link)` lines
/// (`rich::without_quote_lines`). `real_names`: the mentions of the tree
/// name their users as the timeline does.
pub(crate) fn one_line_source(m: &Message, max_chars: usize, real_names: bool) -> String {
    if !matches!(&m.md, Some(md) if !md.is_empty()) {
        let read = match m.msg.char_indices().nth(max_chars) {
            Some((cut, _)) => &m.msg[..cut],
            None => &m.msg,
        };
        return without_quote_lines(read).to_owned();
    }
    let attachments = m.attachments.as_deref().unwrap_or_default();
    let links = OnceCell::new();
    let skip = |src: &str, label: &[md::Inline]| {
        is_quote_link(src, label, || {
            links.get_or_init(|| quote_links_of(attachments))
        })
    };
    let names = real_names.then(|| {
        let mut names = mention_names(m.mentions.as_deref().unwrap_or_default());
        // These two are no users.
        names.remove("all");
        names.remove("here");
        names
    });
    m.plain_text_prefix_without(max_chars, &skip, names.as_ref())
}

/// The next page's offset after a page asked at `offset` for which the
/// server sent `sent` messages: only when it filled the page, and never
/// further than a page on.
pub(crate) fn next_offset(offset: u32, sent: usize) -> Option<u32> {
    (sent >= SEARCH_PAGE as usize)
        .then(|| offset.checked_add(SEARCH_PAGE))
        .flatten()
}

/// The next page's offset in a list whose answer tells its `total`: past the
/// `sent` messages of the page asked at `offset` (at most a page on), while
/// there are more. A page may be shorter than asked
/// (`rocketchat::models::Paginated::has_more`).
pub(crate) fn next_offset_of(offset: u32, sent: usize, total: u64) -> Option<u32> {
    let sent = u32::try_from(sent).map_or(SEARCH_PAGE, |n| n.min(SEARCH_PAGE));
    offset
        .checked_add(sent)
        .filter(|next| sent > 0 && u64::from(*next) < total)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_next_offset_of_a_counted_list_follows_what_was_sent() {
        assert_eq!(next_offset_of(0, 25, 40), Some(25));
        assert_eq!(next_offset_of(0, 12, 40), Some(12));
        assert_eq!(next_offset_of(24, 1, 40), Some(25));
        assert_eq!(next_offset_of(0, 10_000, 40), Some(25));
        assert_eq!(next_offset_of(25, 15, 40), None);
        assert_eq!(next_offset_of(0, 25, 25), None);
        assert_eq!(next_offset_of(12, 0, 40), None);
        assert_eq!(next_offset_of(u32::MAX - 3, 25, u64::MAX), None);
    }

    #[test]
    fn the_next_offset_needs_a_full_page() {
        assert_eq!(next_offset(0, 24), None);
        assert_eq!(next_offset(0, 25), Some(25));
        assert_eq!(next_offset(25, 10_000), Some(50));
        assert_eq!(next_offset(u32::MAX - 3, 25), None);
    }
}
