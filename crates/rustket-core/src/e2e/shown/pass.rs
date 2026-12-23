//! Decrypting shown messages in place (§7.7).
//!
//! Every `t: 'e2e'` message an account shows passes through
//! [`Shown::process`] before it is drawn: the decrypted `msg` (with an `md`
//! tree parsed here), attachments and files replace the server values,
//! `content` keeps the envelope (a legacy v1 ciphertext in `msg` is moved
//! there), and `Message::e2e` gets a marker. Markers carry a per-process
//! nonce and the instance's tag (`super::stored_by`), so a marker the server
//! stored is never believed; what was processed is also recorded per
//! `(rid, _id)` with `_updatedAt` (the last few versions: copies of one
//! message in the timeline, the room's last message and the panels can hold
//! different versions), so an edit is decrypted again.
//! Server-side plaintext stored next to the envelope (`blocks`, `urls`,
//! attachments the payload does not have) is never shown as part of the
//! decrypted message; the message gets the plaintext note instead (§4).
//! Messages that could not be decrypted yet are tried again when keys change
//! ([`Shown::keys_changed`]).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use rocketchat::ServerUrl;
use rocketchat::models::{Message, MessageAttachment};
use serde_json::Value;

use super::{
    DECRYPTED, DECRYPTED_PLAINTEXT, KEY_ERROR, LOCKED, NO_KEY, UNSUPPORTED, WAITING,
    has_marker_prefix, marker_and_tag, merge_payload_marks, stored_by,
};
use crate::Workspace;
use crate::e2e::{DecryptFailure, DecryptResult, E2eManager};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Seen {
    updated: Option<i64>,
    marker: &'static str,
    /// The server message carried plaintext next to `content` (§11.14).
    plain: bool,
    /// The epoch when it was processed (non-final results are retried
    /// after a change).
    epoch: u64,
    /// Decrypted with all its quotes resolved: never processed again.
    done: bool,
    /// The use counter at the last lookup or write (the least recently used
    /// version is forgotten first).
    used: u64,
}

/// Processed versions of one message (newest last).
type Versions = Vec<Seen>;

/// Versions remembered per message. Every copy that is shown is looked up
/// on each pass, so copies in use are never the least recently used one
/// unless more than this many versions are shown at once.
const MAX_VERSIONS: usize = 16;

/// Most messages remembered; the table starts over beyond that (processed
/// copies keep their markers, see [`Shown::process`]).
const MAX_SEEN: usize = 50_000;

/// Most quotes resolved per message (the web's default
/// `Message_QuoteChainLimit` is 2 levels; a message rarely quotes more).
const MAX_QUOTES: usize = 5;

/// Tags of [`Shown`] instances (distinct within the process).
static NEXT_TAG: AtomicU64 = AtomicU64::new(1);

/// The in-place decryption of the messages one account shows, and its
/// record of what it processed. One instance per account: two accounts (or
/// two tests) in one process never share a record or an epoch.
///
/// It remembers, per message `(rid, _id)`, the versions (`_updatedAt`) it
/// processed: the marker it wrote, whether the server copy carried
/// plaintext, the epoch of the pass and whether the message is done. At
/// most 16 versions per message (the least recently used one is forgotten
/// first) and 50,000 messages: beyond that the record starts over, and
/// copies processed before keep their markers (they are processed again
/// from their envelope). The epoch is bumped by [`Self::keys_changed`]:
/// messages that are not done are processed again in the next pass.
///
/// Markers it writes carry this process's nonce and the instance's tag. An
/// instance believes a marker only if it carries the nonce and its own tag
/// (or no tag: [`super::set_marker`]), whatever its record says: a marker
/// the server stored, and one another instance wrote, is never believed by
/// [`Self::is_decrypted`], and a message carrying another instance's marker
/// is processed from its envelope as if it came from the server.
#[derive(Debug)]
pub struct Shown {
    seen: Mutex<HashMap<(String, String), Versions>>,
    /// Bumped whenever keys, the account state or fetched quotes change.
    epoch: AtomicU64,
    /// Messages to be marked again ([`Shown::forget_file`]).
    forgotten: AtomicU64,
    /// Lookup counter for [`Seen::used`].
    uses: AtomicU64,
    tag: u64,
}

impl Default for Shown {
    fn default() -> Self {
        Self::new()
    }
}

/// Inputs of [`Shown::process`] that only the caller has.
#[derive(Clone, Copy, Default)]
pub struct Hooks<'a> {
    /// Called for every attachment of a decrypted payload (the attachment,
    /// the server, `rid`, the message id, its index): the caller registers
    /// its file key and rewrites its file URLs. `None` leaves the payload's
    /// attachments as they are.
    pub mark_attachment: Option<&'a MarkAttachment<'a>>,
    /// The text put into the quote of a pinned message
    /// (`message_pinned_e2e`) that could not be decrypted. `None` leaves
    /// that text empty; [`Shown::pinned_undecrypted`] tells such a message
    /// either way.
    pub pinned_text: Option<&'a dyn Fn() -> String>,
}

/// See [`Hooks::mark_attachment`].
pub type MarkAttachment<'a> = dyn Fn(&mut MessageAttachment, &ServerUrl, &str, &str, usize) + 'a;

/// Where quoted messages come from.
pub trait Quotes {
    /// A quoted message by id (decrypted when it is encrypted), if known.
    fn get(&self, mid: &str) -> Option<Message>;
    /// A quoted message `mid` that is not known locally (fetched by the
    /// caller), quoted by a message of room `rid`.
    fn want(&self, _mid: &str, _rid: &str) {}
}

/// Inputs of [`Shown::process`].
pub struct Env<'a> {
    pub mgr: Option<E2eManager>,
    pub server: &'a ServerUrl,
    /// `Site_Url` (permalinks of quotes), else the server URL.
    pub site_url: String,
    pub quotes: &'a dyn Quotes,
    pub hooks: Hooks<'a>,
}

impl<'a> Env<'a> {
    /// The manager and `Site_Url` of `ws`, no hooks.
    pub fn new(ws: &'a Workspace, server: &'a ServerUrl, quotes: &'a dyn Quotes) -> Self {
        Self {
            mgr: ws.e2e().cloned(),
            server,
            site_url: site_url(ws, server),
            quotes,
            hooks: Hooks::default(),
        }
    }

    pub fn with_hooks(mut self, hooks: Hooks<'a>) -> Self {
        self.hooks = hooks;
        self
    }
}

fn site_url(ws: &Workspace, server: &ServerUrl) -> String {
    ws.settings()
        .str("Site_Url")
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(server.as_str())
        .trim_end_matches('/')
        .to_owned()
}

/// Quotes looked up in the workspace only.
pub struct WorkspaceQuotes<'a>(pub &'a Workspace);

impl Quotes for WorkspaceQuotes<'_> {
    fn get(&self, mid: &str) -> Option<Message> {
        find_local(self.0, mid)
    }
}

/// A message of any open timeline of `ws`.
pub fn find_local(ws: &Workspace, mid: &str) -> Option<Message> {
    for rid in ws.rooms_with_timelines() {
        if let Some(i) = ws.timeline(&rid).and_then(|t| t.get(mid)) {
            return Some(i.message.clone());
        }
    }
    None
}

/// A quoted message a pass found nowhere: the caller fetches it by `id`
/// (`chat.getMessage`), puts it into the quote cache it passes in and calls
/// [`Shown::keys_changed`]; the messages that quote it are in `rooms` (each
/// once), so a caller of [`Shown::process_rooms`] knows which rooms to pass
/// again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WantedQuote {
    pub id: String,
    pub rooms: Vec<String>,
}

/// Quotes from a map, recording the ids it does not have (in order) and the
/// rooms that quote each.
struct MapQuotes<'a> {
    map: &'a HashMap<String, Message>,
    wants: std::cell::RefCell<Vec<String>>,
    rooms: std::cell::RefCell<HashMap<String, Vec<String>>>,
}

impl MapQuotes<'_> {
    fn into_wanted(self) -> Vec<WantedQuote> {
        let mut rooms = self.rooms.into_inner();
        self.wants
            .into_inner()
            .into_iter()
            .map(|id| WantedQuote {
                rooms: rooms.remove(&id).unwrap_or_default(),
                id,
            })
            .collect()
    }
}

impl Quotes for MapQuotes<'_> {
    fn get(&self, mid: &str) -> Option<Message> {
        self.map.get(mid).cloned()
    }

    fn want(&self, mid: &str, rid: &str) {
        let mut w = self.wants.borrow_mut();
        if !w.iter().any(|x| x == mid) {
            w.push(mid.to_owned());
        }
        let mut rooms = self.rooms.borrow_mut();
        let r = rooms.entry(mid.to_owned()).or_default();
        if !r.iter().any(|x| x == rid) {
            r.push(rid.to_owned());
        }
    }
}

/// Which messages a workspace pass visits.
#[derive(Clone, Copy)]
enum Visit<'r> {
    /// Every open timeline and every room's last message.
    All,
    /// These rooms' timelines, threads, feeds and last messages.
    Rooms(&'r [String]),
}

fn updated_ms(m: &Message) -> Option<i64> {
    m.updated_at
        .as_ref()
        .map(rocketchat::RcDate::timestamp_millis)
}

/// The raw form of a message processed before (for re-decryption).
pub fn raw_view(m: &Message) -> Message {
    let mut raw = m.clone();
    if has_marker_prefix(m) {
        raw.msg.clear();
        raw.md = None;
        raw.e2e = None;
    }
    raw
}

fn is_decrypted_marker(marker: &str) -> bool {
    matches!(marker, DECRYPTED | DECRYPTED_PLAINTEXT)
}

fn is_removed_file(a: &MessageAttachment) -> bool {
    a.kind.as_deref() == Some("removed-file")
}

/// Drops server-side plaintext the client never shows on an `e2e` message
/// (UIKit blocks, URL previews); `true` if there was any.
fn drop_server_extras(m: &mut Message) -> bool {
    let blocks = m
        .blocks
        .take()
        .is_some_and(|b| !(b.is_null() || b.as_array().is_some_and(Vec::is_empty)));
    let urls = m.urls.take().is_some_and(|u| !u.is_empty());
    blocks || urls
}

/// Message ids quoted by permalinks to this server in `text` (`?msg=<id>`).
pub fn quoted_ids(text: &str, site_url: &str, server: &ServerUrl) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let bases = [
        site_url.trim_end_matches('/'),
        server.as_str().trim_end_matches('/'),
    ];
    for word in
        text.split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | '[' | ']' | '<' | '>'))
    {
        if !bases.iter().any(|b| !b.is_empty() && word.starts_with(b)) {
            continue;
        }
        let Some((_, query)) = word.split_once('?') else {
            continue;
        };
        let ids: Vec<&str> = query
            .split('&')
            .filter_map(|kv| kv.strip_prefix("msg="))
            .filter(|v| !v.is_empty())
            .collect();
        if let [id] = ids.as_slice()
            && !out.iter().any(|(_, i): &(String, String)| i == id)
        {
            out.push((word.to_owned(), (*id).to_owned()));
        }
    }
    out
}

/// The marker as a short state for views.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Decrypted {
        plaintext: bool,
    },
    Locked,
    Waiting,
    NoKey,
    KeyError,
    Unsupported,
    /// Not processed (e.g. drawn outside the app).
    Raw,
}

impl Shown {
    pub fn new() -> Self {
        Self {
            seen: Mutex::default(),
            epoch: AtomicU64::new(1),
            forgotten: AtomicU64::new(0),
            uses: AtomicU64::new(1),
            tag: NEXT_TAG.fetch_add(1, Ordering::Relaxed),
        }
    }

    fn next_use(&self) -> u64 {
        self.uses.fetch_add(1, Ordering::Relaxed)
    }

    fn seen_lock(&self) -> MutexGuard<'_, HashMap<(String, String), Versions>> {
        self.seen.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Room keys, the account state or the quote cache changed: messages
    /// that were not decrypted (or had unresolved quotes) are processed
    /// again in the next pass.
    pub fn keys_changed(&self) {
        self.epoch.fetch_add(1, Ordering::SeqCst);
    }

    /// The caller's registry forgot every file key: decrypted messages are
    /// processed again so their attachments are marked again
    /// ([`Hooks::mark_attachment`]).
    pub fn forget_files(&self) {
        for s in self.seen_lock().values_mut().flatten() {
            s.done = false;
        }
        self.keys_changed();
    }

    /// The caller's registry dropped a file key of message `mid` in `rid`:
    /// the next pass processes this message again, so its attachments are
    /// marked again; the others are left alone.
    pub fn forget_file(&self, rid: &str, mid: &str) {
        if let Some(versions) = self.seen_lock().get_mut(&(rid.to_owned(), mid.to_owned())) {
            for s in versions {
                s.done = false;
                s.epoch = 0;
            }
        }
        self.forgotten.fetch_add(1, Ordering::SeqCst);
    }

    /// A number that grows with every [`Self::keys_changed`] and
    /// [`Self::forget_file`]: a caller that skips a pass when nothing
    /// changed compares it with the last one it saw.
    pub fn epoch(&self) -> u64 {
        self.epoch.load(Ordering::SeqCst) + self.forgotten.load(Ordering::SeqCst)
    }

    /// The marker of `m` if this instance wrote it: it carries this
    /// process's nonce and this instance's tag, or no tag (written by
    /// [`super::set_marker`]); another instance's is never believed.
    fn own_marker(&self, m: &Message) -> Option<&'static str> {
        let (marker, tag) = marker_and_tag(m)?;
        tag.is_none_or(|t| t == self.tag).then_some(marker)
    }

    /// Whether `m` carries a marker another instance of this process wrote.
    fn foreign_marker(&self, m: &Message) -> bool {
        marker_and_tag(m).is_some_and(|(_, tag)| tag.is_some_and(|t| t != self.tag))
    }

    /// The marker of `m` if this instance wrote it for this version
    /// ([`Self::own_marker`]) and the record has this version; when the
    /// record has no version of the message at all (it started over, or
    /// never saw it), the own marker alone.
    pub fn verified_marker(&self, m: &Message) -> Option<&'static str> {
        let marker = self.own_marker(m)?;
        let updated = updated_ms(m);
        let mut table = self.seen_lock();
        let Some(versions) = table.get_mut(&(m.rid.clone(), m.id.clone())) else {
            return Some(marker);
        };
        let s = versions.iter_mut().find(|s| s.updated == updated)?;
        s.used = self.next_use();
        Some(marker)
    }

    /// The record of this version of `m` whose own marker `m` carries.
    fn prior_record(&self, m: &Message, updated: Option<i64>) -> Option<Seen> {
        let marker = self.own_marker(m)?;
        let mut table = self.seen_lock();
        let s = table
            .get_mut(&(m.rid.clone(), m.id.clone()))?
            .iter_mut()
            .find(|s| s.updated == updated && s.marker == marker)?;
        s.used = self.next_use();
        Some(*s)
    }

    /// Whether `m` is shown decrypted (verified, [`Self::verified_marker`]):
    /// the test that decides whether its text may be shown as decrypted.
    pub fn is_decrypted(&self, m: &Message) -> bool {
        matches!(
            self.verified_marker(m),
            Some(DECRYPTED | DECRYPTED_PLAINTEXT)
        )
    }

    /// Whether `m` is encrypted and not shown decrypted by this instance:
    /// its server text (an old format's ciphertext, or plaintext next to an
    /// envelope) must not be shown as the message.
    pub fn undecrypted(&self, m: &Message) -> bool {
        m.is_encrypted() && !self.is_decrypted(m)
    }

    /// Whether `m` is a pinned encrypted message (`message_pinned_e2e`)
    /// whose quote this instance has not decrypted: its quote's text is the
    /// caller's [`Hooks::pinned_text`], empty, or the server's, never the
    /// pinned message's text.
    pub fn pinned_undecrypted(&self, m: &Message) -> bool {
        m.t.as_deref() == Some("message_pinned_e2e") && self.verified_marker(m) != Some(DECRYPTED)
    }

    /// How an `e2e` message is shown; `None` for other messages.
    pub fn state(&self, m: &Message) -> Option<State> {
        if m.t.as_deref() != Some("e2e") {
            return None;
        }
        Some(match self.verified_marker(m) {
            Some(DECRYPTED) => State::Decrypted { plaintext: false },
            Some(DECRYPTED_PLAINTEXT) => State::Decrypted { plaintext: true },
            Some(LOCKED) => State::Locked,
            Some(WAITING) => State::Waiting,
            Some(NO_KEY) => State::NoKey,
            Some(KEY_ERROR) => State::KeyError,
            Some(UNSUPPORTED) => State::Unsupported,
            _ => State::Raw,
        })
    }

    fn set_marker(&self, m: &mut Message, kind: &str) {
        m.e2e = Some(stored_by(kind, self.tag));
    }

    fn record(&self, m: &Message, seen: Seen) {
        let mut table = self.seen_lock();
        if table.len() >= MAX_SEEN {
            table.clear();
        }
        let versions = table.entry((m.rid.clone(), m.id.clone())).or_default();
        let seen = Seen {
            used: self.next_use(),
            ..seen
        };
        match versions.iter_mut().find(|s| s.updated == seen.updated) {
            // Another copy of this version (a panel list, the thread view) is
            // shown decrypted: keep that record, so its plaintext is never
            // mistaken for a server message. Copies that are not decrypted hold
            // no plaintext.
            Some(old) if is_decrypted_marker(old.marker) && !is_decrypted_marker(seen.marker) => {
                old.used = seen.used;
            }
            Some(old) => *old = seen,
            None => {
                if versions.len() >= MAX_VERSIONS
                    && let Some(lru) = versions
                        .iter()
                        .enumerate()
                        .min_by_key(|(_, s)| s.used)
                        .map(|(i, _)| i)
                {
                    versions.remove(lru);
                }
                versions.push(seen);
            }
        }
    }

    /// Processes one message; returns whether it changed.
    pub fn process(&self, m: &mut Message, env: &Env<'_>) -> bool {
        match m.t.as_deref() {
            Some("e2e") => self.process_e2e(m, env, true),
            Some("message_pinned_e2e") => self.process_pinned(m, env),
            _ => {
                // A marker on anything else came from the server.
                if has_marker_prefix(m) {
                    m.e2e = None;
                    return true;
                }
                false
            }
        }
    }

    fn process_e2e(&self, m: &mut Message, env: &Env<'_>, with_quotes: bool) -> bool {
        let epoch = self.epoch.load(Ordering::SeqCst);
        let updated = updated_ms(m);
        if self.foreign_marker(m) {
            // Another instance's copy: its text and markers are not ours;
            // processed from the envelope as a server message.
            *m = raw_view(m);
        }
        let prior = self.prior_record(m, updated).or_else(|| {
            // Processed by this instance, but the record is gone.
            self.own_marker(m).map(|marker| Seen {
                updated,
                marker,
                plain: marker == DECRYPTED_PLAINTEXT,
                epoch: 0,
                done: false,
                used: 0,
            })
        });
        // The attachments are still the server's (not yet replaced by a
        // decrypted payload and local quotes in an earlier pass).
        let server_attachments = prior.is_none_or(|s| !is_decrypted_marker(s.marker));
        let (result, mut plain) = match prior {
            Some(s) if s.done || s.epoch == epoch => return false,
            Some(s) => {
                let r = match &env.mgr {
                    Some(mgr) => mgr.decrypt_message(&raw_view(m)),
                    None => DecryptResult::Pending,
                };
                (r, s.plain)
            }
            None => {
                // Straight from the server (any marker on it is not ours).
                let ciphertext = m
                    .content
                    .as_ref()
                    .and_then(|c| c.get("ciphertext"))
                    .and_then(Value::as_str);
                let plain = m.content.is_some() && !m.msg.is_empty() && ciphertext != Some(&m.msg);
                let extras = drop_server_extras(m);
                m.e2e = None;
                m.md = None;
                let r = match &env.mgr {
                    Some(mgr) => mgr.decrypt_message(m),
                    None => DecryptResult::Pending,
                };
                // Keep a legacy v1 ciphertext with the envelope.
                if m.content.is_none() && !m.msg.is_empty() {
                    m.content = Some(serde_json::json!({
                        "algorithm": "rc.v1.aes-sha2",
                        "ciphertext": m.msg,
                    }));
                }
                (r, plain || extras)
            }
        };
        let mut done = false;
        let marker = match result {
            DecryptResult::Decrypted(d) => {
                let p = &d.message;
                merge_payload_marks(m, p);
                m.msg = p.text().to_owned();
                let md = crate::markdown::parse(&m.msg);
                m.md = (!md.is_empty()).then_some(md);
                if let Some(atts) = &p.attachments {
                    let mut atts = atts.clone();
                    if let Some(mark) = env.hooks.mark_attachment {
                        for (i, a) in atts.iter_mut().enumerate() {
                            mark(a, env.server, &m.rid, &m.id, i);
                        }
                    }
                    m.attachments = Some(atts);
                } else if server_attachments && let Some(server) = m.attachments.take() {
                    // Attachments only the server has: plaintext anyone with
                    // database access could add. With an envelope only the
                    // `removed-file` placeholders stay; without one (§11.13) the
                    // server's attachment is all there is, shown with the note.
                    let unencrypted = server.iter().any(|a| !is_removed_file(a));
                    if m.content.is_some() {
                        let kept: Vec<_> = server.into_iter().filter(is_removed_file).collect();
                        m.attachments = (!kept.is_empty()).then_some(kept);
                    } else {
                        m.attachments = Some(server);
                    }
                    plain |= unencrypted;
                }
                if let Some(f) = &p.files {
                    m.files = Some(f.clone());
                }
                if let Some(f) = &p.file {
                    m.file = Some(f.clone());
                }
                done = !with_quotes || self.add_quotes(m, env);
                if d.plaintext_edit || plain {
                    DECRYPTED_PLAINTEXT
                } else {
                    DECRYPTED
                }
            }
            DecryptResult::Pending | DecryptResult::NotEncrypted => {
                m.msg.clear();
                m.md = None;
                let has_keys = env
                    .mgr
                    .as_ref()
                    .is_some_and(|g| g.account_state().has_keys());
                if has_keys { WAITING } else { LOCKED }
            }
            DecryptResult::Failed(f) => {
                m.msg.clear();
                m.md = None;
                match f {
                    DecryptFailure::NoKey => NO_KEY,
                    DecryptFailure::KeyError => KEY_ERROR,
                    DecryptFailure::Unsupported(_) | DecryptFailure::Malformed => UNSUPPORTED,
                }
            }
        };
        self.set_marker(m, marker);
        self.record(
            m,
            Seen {
                updated,
                marker,
                plain,
                epoch,
                done,
                used: 0,
            },
        );
        true
    }

    /// `message_pinned_e2e`: the pinned message's text is decrypted into the
    /// first attachment (§7.7).
    fn process_pinned(&self, m: &mut Message, env: &Env<'_>) -> bool {
        let epoch = self.epoch.load(Ordering::SeqCst);
        let updated = updated_ms(m);
        let prior = self.prior_record(m, updated);
        if prior.is_some_and(|s| s.done || s.epoch == epoch) {
            return false;
        }
        let result = match &env.mgr {
            Some(mgr) => mgr.decrypt_pinned(&raw_view(m)),
            None => DecryptResult::Pending,
        };
        let (text, marker, done) = match result {
            DecryptResult::Decrypted(d) => (Some(d.message.text().to_owned()), DECRYPTED, true),
            _ => (env.hooks.pinned_text.map(|f| f()), LOCKED, false),
        };
        if let Some(a) = m.attachments.as_mut().and_then(|a| a.first_mut()) {
            a.text = text;
            a.md = None;
        }
        self.set_marker(m, marker);
        self.record(
            m,
            Seen {
                updated,
                marker,
                plain: false,
                epoch,
                done,
                used: 0,
            },
        );
        true
    }

    /// Appends quote attachments for the permalinks in `m.msg` (the server
    /// cannot build them for encrypted text, §7.7). Returns whether every
    /// quote was resolved.
    fn add_quotes(&self, m: &mut Message, env: &Env<'_>) -> bool {
        let links = quoted_ids(&m.msg, &env.site_url, env.server);
        if links.is_empty() {
            return true;
        }
        let mut all = true;
        for (url, id) in links.into_iter().take(MAX_QUOTES) {
            let present = m
                .attachments
                .iter()
                .flatten()
                .any(|a| a.message_link.as_deref() == Some(url.as_str()));
            if present || id == m.id {
                continue;
            }
            let Some(mut q) = env.quotes.get(&id) else {
                env.quotes.want(&id, &m.rid);
                all = false;
                continue;
            };
            if q.t.as_deref() == Some("e2e") && !self.is_decrypted(&q) {
                self.process_e2e(&mut q, env, false);
                if !self.is_decrypted(&q) {
                    all = false;
                    continue;
                }
            }
            let username = q.u.username.clone().unwrap_or_default();
            let quote = MessageAttachment {
                text: Some(q.msg.clone()),
                message_link: Some(url),
                author_name: Some(
                    q.u.username
                        .clone()
                        .or_else(|| q.u.name.clone())
                        .unwrap_or_default(),
                ),
                author_icon: (!username.is_empty()).then(|| format!("/avatar/{username}")),
                ts: q.ts,
                ..Default::default()
            };
            m.attachments.get_or_insert_with(Vec::new).push(quote);
        }
        all
    }

    /// Processes every message of the open timelines and the last messages
    /// of every room of `ws` (all of them on each call; the record makes a
    /// message already processed in this epoch cost one lookup). Quotes come
    /// from the open timelines and `cache`; returns whether anything changed
    /// and the quoted ids found nowhere (to fetch).
    pub fn process_workspace(
        &self,
        ws: &mut Workspace,
        server: &ServerUrl,
        cache: &HashMap<String, Message>,
        hooks: Hooks<'_>,
    ) -> (bool, Vec<String>) {
        let (changed, wants) = self.pass(ws, server, cache, hooks, Visit::All);
        (changed, wants.into_iter().map(|w| w.id).collect())
    }

    /// [`Self::process_workspace`] for the rooms `rooms` only: their
    /// timelines, threads, feeds, Later messages, thread index and last
    /// messages. For a caller that knows which rooms changed (and those
    /// whose keys changed). The wanted quotes come with the rooms that
    /// quote them ([`WantedQuote`]).
    ///
    /// [`Self::keys_changed`] and [`Self::forget_files`] act on the whole
    /// instance, but this form processes only the rooms passed: after an
    /// account state change, new keys of a room, a fetched quote,
    /// `forget_files` or [`Self::forget_file`], the caller passes the rooms concerned (or calls
    /// [`Self::process_workspace`]), else their messages wait for their
    /// next change.
    pub fn process_rooms(
        &self,
        ws: &mut Workspace,
        server: &ServerUrl,
        cache: &HashMap<String, Message>,
        hooks: Hooks<'_>,
        rooms: &[String],
    ) -> (bool, Vec<WantedQuote>) {
        self.pass(ws, server, cache, hooks, Visit::Rooms(rooms))
    }

    fn pass(
        &self,
        ws: &mut Workspace,
        server: &ServerUrl,
        cache: &HashMap<String, Message>,
        hooks: Hooks<'_>,
        visit: Visit<'_>,
    ) -> (bool, Vec<WantedQuote>) {
        let run = |ws: &mut Workspace, map: &HashMap<String, Message>| {
            let quotes = MapQuotes {
                map,
                wants: Default::default(),
                rooms: Default::default(),
            };
            let env = Env {
                mgr: ws.e2e().cloned(),
                server,
                site_url: site_url(ws, server),
                quotes: &quotes,
                hooks,
            };
            let mut changed = false;
            match visit {
                Visit::All => {
                    for rid in ws.rooms_with_timelines() {
                        changed |= ws.rewrite_messages(&rid, &mut |m| self.process(m, &env));
                    }
                    changed |= ws.rewrite_last_messages(&mut |m| self.process(m, &env));
                }
                Visit::Rooms(rooms) => {
                    for rid in rooms {
                        changed |= ws.rewrite_messages(rid, &mut |m| self.process(m, &env));
                    }
                }
            }
            drop(env);
            (changed, quotes.into_wanted())
        };
        let (mut changed, wants) = run(ws, cache);
        if wants.is_empty() {
            return (changed, wants);
        }
        let found: HashMap<String, Message> = wants
            .iter()
            .filter_map(|w| find_local(ws, &w.id).map(|m| (w.id.clone(), m)))
            .collect();
        if found.is_empty() {
            return (changed, wants);
        }
        let mut map = cache.clone();
        map.extend(found);
        self.keys_changed();
        let (again, wants) = run(ws, &map);
        changed |= again;
        (changed, wants)
    }

    /// Processes a list (panel results, a fetched page); quotes come from
    /// the open timelines of `ws`.
    pub fn process_list(
        &self,
        ws: &Workspace,
        server: &ServerUrl,
        list: &mut [Message],
        hooks: Hooks<'_>,
    ) {
        let quotes = WorkspaceQuotes(ws);
        let env = Env::new(ws, server, &quotes).with_hooks(hooks);
        for m in list {
            self.process(m, &env);
        }
    }
}

#[cfg(test)]
mod tests;
