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
//! attachments and files the payload does not have) is never shown as part
//! of the decrypted message; the message gets the plaintext note instead
//! (§4). The names of its mentions come from what the account knows
//! ([`names`]). A quote is built here from the quoted message, never taken
//! from the payload; one of a message that was not encrypted brings the
//! same note.
//! Messages that could not be decrypted yet are tried again when keys change
//! ([`Shown::keys_changed`]). An instance that keeps texts
//! ([`Shown::keeping_texts`]) opens a copy of a message that a manager
//! opened before while there is no manager, or none with the key yet; that
//! row is tried again as well, so the manager still opens it itself. What a
//! manager could not open says so meanwhile, in place of waiting.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use rocketchat::ServerUrl;
use rocketchat::bound::text::{cut_copy, text_cut};
use rocketchat::e2e::{DecryptedMessage, EncryptedContent};
use rocketchat::models::{Message, MessageAttachment};

use super::kept::Kept;
use super::{
    DECRYPTED, DECRYPTED_PLAINTEXT, KEY_ERROR, LOCKED, NO_KEY, UNSUPPORTED, WAITING,
    envelope_marks, has_marker_prefix, marker_and_tag, merge_payload_marks, stored_by,
};
use crate::Workspace;
use crate::deeplink::Addresses;
use crate::e2e::crypt::{plaintext_beside, without_removed_files};
use crate::e2e::{AccountE2eState, DecryptFailure, DecryptResult, E2eManager, RoomE2eState};

mod names;

use names::Names;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Seen {
    updated: Option<i64>,
    marker: &'static str,
    /// The server message carried plaintext next to `content` (§11.14), or
    /// a quote of the copy processed last is of a message that was not
    /// encrypted. A decrypted copy's own marker says it for that copy.
    plain: bool,
    /// The epoch when it was processed (non-final results are retried
    /// after a change).
    epoch: u64,
    /// Decrypted with all its quotes resolved: never processed again.
    done: bool,
    /// Opened with a text kept from an earlier manager ([`Kept`]): never
    /// `done`.
    kept: bool,
    /// The epoch and the marker of the last copy of this version that could
    /// not be opened, while the record is a decrypted copy's.
    closed: Option<(u64, &'static str)>,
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

/// Most bytes of a quoted message's text kept in a quote. A message of the
/// server's default `Message_MaxAllowedSize` (5,000) fits in any script; the
/// quote of a longer one is cut and says so (`cut_attachments`), so that
/// short messages that quote long ones stay short.
const MAX_QUOTE_TEXT: usize = 16 * 1024;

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
///
/// One made by [`Self::keeping_texts`] also keeps the texts managers opened
/// and what they could not open.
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
    /// The texts opened before and the refusals ([`Shown::keeping_texts`]);
    /// `None`: none is ever kept.
    kept: Option<Mutex<Kept>>,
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
    /// `Site_Url` as the server gives it (permalinks of quotes); empty
    /// while it is not known.
    pub site_url: String,
    pub quotes: &'a dyn Quotes,
    pub hooks: Hooks<'a>,
    /// The signed-in user's name.
    username: Option<String>,
    /// Where the names of mentions are looked up for each message; `None`:
    /// the caller does it once for all of them ([`Shown::name_mentions`]).
    names: Option<&'a Workspace>,
}

impl<'a> Env<'a> {
    /// The manager and `Site_Url` of `ws`, no hooks.
    pub fn new(ws: &'a Workspace, server: &'a ServerUrl, quotes: &'a dyn Quotes) -> Self {
        Self {
            mgr: ws.e2e().cloned(),
            server,
            site_url: site_url(ws),
            quotes,
            hooks: Hooks::default(),
            username: ws.username().map(str::to_owned),
            names: Some(ws),
        }
    }

    pub fn with_hooks(mut self, hooks: Hooks<'a>) -> Self {
        self.hooks = hooks;
        self
    }
}

fn site_url(ws: &Workspace) -> String {
    ws.settings().str("Site_Url").unwrap_or_default().to_owned()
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

impl Visit<'_> {
    /// Calls `f` for every message visited; returns whether any changed.
    fn each(self, ws: &mut Workspace, f: &mut dyn FnMut(&mut Message) -> bool) -> bool {
        let mut changed = false;
        match self {
            Self::All => {
                for rid in ws.rooms_with_timelines() {
                    changed |= ws.rewrite_messages(&rid, f);
                }
                changed |= ws.rewrite_last_messages(f);
            }
            Self::Rooms(rooms) => {
                for rid in rooms {
                    changed |= ws.rewrite_messages(rid, f);
                }
            }
        }
        changed
    }
}

/// A quote built for a message.
#[derive(Clone)]
struct Quote {
    shown: MessageAttachment,
    /// Its text is only a beginning ([`MAX_QUOTE_TEXT`]).
    cut: bool,
}

/// The first [`MAX_QUOTE_TEXT`] bytes of `text`, and whether more followed.
fn quote_text(text: String) -> (String, bool) {
    match text_cut(&text, MAX_QUOTE_TEXT) {
        Some(at) => (cut_copy(&text, at, Some('…')), true),
        None => (text, false),
    }
}

/// What [`Shown::add_quotes`] did.
struct Added {
    /// Every quote was resolved.
    all: bool,
    /// A quoted message was not encrypted.
    plain: bool,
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

/// The marker of what a manager cannot open.
fn refusal_marker(f: &DecryptFailure) -> &'static str {
    match f {
        DecryptFailure::NoKey => NO_KEY,
        DecryptFailure::KeyError => KEY_ERROR,
        DecryptFailure::Unsupported(_) | DecryptFailure::Malformed => UNSUPPORTED,
    }
}

/// Whether no key opens `m`: a manager says so without any.
fn is_unreadable(m: &Message) -> bool {
    matches!(
        m.encrypted_content(),
        Some(Err(_) | Ok(EncryptedContent::Unsupported { .. }))
    )
}

/// Whether the keys for a message of room `rid` are still to come: a missing
/// answer of `mgr` says nothing yet.
fn keys_to_come(mgr: Option<&E2eManager>, rid: &str) -> bool {
    let Some(mgr) = mgr else {
        return true;
    };
    match mgr.account_state() {
        AccountE2eState::Disabled | AccountE2eState::LoadingKeys | AccountE2eState::Error(_) => {
            true
        }
        AccountE2eState::EnterPassword { .. } => false,
        AccountE2eState::DisabledReadOnly
        | AccountE2eState::SavePassword
        | AccountE2eState::Ready => match mgr.room_state(rid) {
            RoomE2eState::NotStarted
            | RoomE2eState::Establishing
            | RoomE2eState::CreatingKeys
            | RoomE2eState::KeysReceived => true,
            RoomE2eState::WaitingKeys
            | RoomE2eState::Ready
            | RoomE2eState::Disabled
            | RoomE2eState::Error(_) => false,
        },
    }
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

/// The placeholder of a deleted file: of the server's attachment `a` only
/// what it is and which file it stands for.
fn placeholder(a: &MessageAttachment) -> MessageAttachment {
    MessageAttachment {
        kind: a.kind.clone(),
        file_id: a.file_id.clone(),
        ..Default::default()
    }
}

/// Whether the server's copy `m` shows more than its decrypted payload `p`:
/// attachments where `p` has none, or a file where `p` has none at all. The
/// server's own record of an encrypted upload is no such thing.
fn has_server_plaintext(m: &Message, p: &DecryptedMessage) -> bool {
    let list = m.attachments.as_deref().unwrap_or_default();
    if m.content.is_some() && p.attachments.is_some() {
        return false;
    }
    let named = m.file.is_some() || m.files.as_ref().is_some_and(|f| !f.is_empty());
    let removed = list.iter().any(is_removed_file);
    list.iter().any(|a| !is_removed_file(a))
        || (named && !removed && p.file.is_none() && p.files.is_none())
}

/// The places `cut` of a payload's attachments, after some were left out.
fn moved(cut: &[u32], kept: &[(usize, MessageAttachment)]) -> Vec<u32> {
    (0u32..)
        .zip(kept)
        .filter(|(_, (was, _))| u32::try_from(*was).is_ok_and(|was| cut.contains(&was)))
        .map(|(now, _)| now)
        .collect()
}

/// The server's quote of a pinned encrypted message without what the server
/// says of its content.
fn pinned_quote(a: MessageAttachment, env: &Env<'_>) -> MessageAttachment {
    let removed: Vec<_> = a
        .attachments
        .iter()
        .flatten()
        .filter(|n| is_removed_file(n))
        .map(placeholder)
        .collect();
    let link = a
        .message_link
        .filter(|l| crate::deeplink::ours(env.server, Some(&env.site_url), l));
    MessageAttachment {
        author_name: a.author_name,
        author_icon: a.author_icon,
        ts: a.ts,
        message_link: link,
        content: a.content,
        attachments: (!removed.is_empty()).then_some(removed),
        ..Default::default()
    }
}

/// The names of the files of a pinned message's payload `p` that are not
/// among the `removed` ones. Names only: a file opens from its own message.
fn pinned_files(p: &DecryptedMessage, removed: &[MessageAttachment]) -> Vec<MessageAttachment> {
    let main = p.file.as_ref().map(|f| f.id.as_str());
    p.attachments
        .iter()
        .flatten()
        .filter(|a| a.kind.as_deref() == Some("file"))
        .filter(|a| {
            let id = a.file_id.as_deref().or(main);
            !removed
                .iter()
                .any(|r| r.file_id.is_none() || r.file_id.as_deref() == id)
        })
        .map(|a| MessageAttachment {
            kind: a.kind.clone(),
            file_id: a.file_id.clone(),
            title: a.title.clone(),
            description: a.description.clone(),
            ..Default::default()
        })
        .collect()
}

/// Whether `a` stands for a file.
fn is_file(a: &MessageAttachment) -> bool {
    matches!(a.kind.as_deref(), Some("file" | "removed-file"))
        || [&a.title_link, &a.image_url, &a.audio_url, &a.video_url]
            .into_iter()
            .any(Option::is_some)
}

/// Makes `a`, an attachment of a decrypted payload, one that names nobody;
/// `false` when nothing is left of it. A member writes a payload freely, so
/// a card that names an author is dropped (a quote's is built from the
/// quoted message), and a file keeps only what is the file's.
fn without_authors(a: &mut MessageAttachment) -> bool {
    let named = [
        &a.message_link,
        &a.author_name,
        &a.author_icon,
        &a.author_link,
    ]
    .into_iter()
    .any(Option::is_some);
    if named && !is_file(a) {
        return false;
    }
    a.message_link = None;
    a.author_name = None;
    a.author_icon = None;
    a.author_link = None;
    if let Some(nested) = &mut a.attachments {
        nested.retain_mut(without_authors);
    }
    true
}

/// The attachments of a decrypted payload (or of a message without an
/// envelope) that are shown, each with its place in the list.
fn shown_attachments(list: &[MessageAttachment]) -> Vec<(usize, MessageAttachment)> {
    list.iter()
        .cloned()
        .enumerate()
        .filter_map(|(i, mut a)| without_authors(&mut a).then_some((i, a)))
        .collect()
}

/// `(address, message id)` of the messages quoted in `text`: links to a
/// message of a room on our own server ([`crate::deeplink::ours`]) that name
/// exactly one id. The first [`MAX_QUOTES`] of them; the text is not read
/// further.
pub fn quoted_ids(text: &str, site_url: &str, server: &ServerUrl) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let ours = Addresses::new(server, Some(site_url));
    for word in
        text.split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | '[' | ']' | '<' | '>'))
    {
        if let Some(id) = ours.room_message(word)
            && !out.iter().any(|(_, i)| *i == id)
        {
            out.push((word.to_owned(), id));
            if out.len() == MAX_QUOTES {
                break;
            }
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

/// What an envelope gave: the manager's answer, or a kept text in place of
/// an answer it cannot give yet.
struct Opened {
    result: DecryptResult,
    kept: bool,
    /// With `Pending`: the marker of an earlier manager's refusal, shown until
    /// this one answers.
    refused: Option<&'static str>,
}

impl Shown {
    /// Keeps no texts: for an instance that serves several accounts, where a
    /// server's message must never open with another account's text.
    pub fn new() -> Self {
        Self {
            seen: Mutex::default(),
            epoch: AtomicU64::new(1),
            forgotten: AtomicU64::new(0),
            uses: AtomicU64::new(1),
            tag: NEXT_TAG.fetch_add(1, Ordering::Relaxed),
            kept: None,
        }
    }

    /// Keeps the texts that managers open (at most 2,000 and 8 MiB, the
    /// oldest go first), so that a copy of an open message with the same
    /// room, id and envelope opens while there is no manager, or none with
    /// the key yet; and what managers could not open (at most 2,000), so that
    /// such a copy shows that refusal while the keys are still to come; one
    /// that is found waiting for its room's key loses it. For an instance of
    /// one account only, which calls [`Self::forget_texts`] when the account
    /// becomes somebody else's.
    pub fn keeping_texts() -> Self {
        Self {
            kept: Some(Mutex::default()),
            ..Self::new()
        }
    }

    /// Drops every kept text and every refusal ([`Self::keeping_texts`]).
    pub fn forget_texts(&self) {
        if let Some(mut kept) = self.kept_lock() {
            kept.clear();
        }
    }

    /// Drops every refusal: the account waits for its passphrase (a pass that
    /// finds it so does this too) or has no keys, and its next keys may be
    /// others.
    pub fn forget_refusals(&self) {
        if let Some(mut kept) = self.kept_lock() {
            kept.forget_refusals();
        }
    }

    fn kept_lock(&self) -> Option<MutexGuard<'_, Kept>> {
        let kept = self.kept.as_ref()?;
        Some(kept.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// What the envelope of `raw` (a copy as the server sends it) gives now,
    /// `ask` putting it to the manager `mgr`. What a manager opened is kept,
    /// what it says it cannot open is dropped and remembered as refused, until
    /// a manager whose keys are there has no answer.
    fn open(
        &self,
        raw: &Message,
        mgr: Option<&E2eManager>,
        ask: fn(&E2eManager, &Message) -> DecryptResult,
    ) -> Opened {
        // Read before the manager is asked: its keys may come in between.
        let to_come = self.kept.is_some() && keys_to_come(mgr, &raw.rid);
        let mut opened = Opened {
            result: mgr.map_or(DecryptResult::Pending, |g| ask(g, raw)),
            kept: false,
            refused: None,
        };
        let Some(mut kept) = self.kept_lock() else {
            return opened;
        };
        if mgr.is_some_and(|g| matches!(g.account_state(), AccountE2eState::EnterPassword { .. })) {
            kept.forget_refusals();
        }
        match &opened.result {
            DecryptResult::Decrypted(d) => kept.keep(raw, d),
            DecryptResult::Failed(f) => kept.refuse(raw, refusal_marker(f)),
            DecryptResult::Pending => {
                if let Some(d) = kept.find(raw) {
                    opened.result = DecryptResult::Decrypted(d);
                    opened.kept = true;
                } else if !to_come {
                    // The row waits by now: the next return must not show an
                    // older answer again.
                    kept.forget_refusal(raw);
                } else if raw.t.as_deref() == Some("e2e") {
                    // A manager without keys says itself what is unreadable.
                    opened.refused = kept
                        .refusal(raw)
                        .or_else(|| (mgr.is_none() && is_unreadable(raw)).then_some(UNSUPPORTED));
                }
            }
            DecryptResult::NotEncrypted => {}
        }
        opened
    }

    /// Whether `m`, whose record is `prior`, stays as it is although nothing
    /// opens it now: it is shown decrypted, and this instance keeps texts
    /// (its own is no longer among them). Asked once per epoch.
    fn stays_open(
        &self,
        m: &Message,
        prior: Option<Seen>,
        result: &DecryptResult,
        epoch: u64,
    ) -> bool {
        let Some(prior) = prior.filter(|s| {
            self.kept.is_some()
                && matches!(result, DecryptResult::Pending)
                && is_decrypted_marker(s.marker)
        }) else {
            return false;
        };
        self.record(m, Seen { epoch, ..prior }, false);
        true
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

    /// The record of this version of `m`, with the own marker `m` carries. A
    /// decrypted copy shares the record of every decrypted copy: whether it
    /// has the note depends on the quotes at hand when it was processed.
    fn prior_record(&self, m: &Message, updated: Option<i64>) -> Option<Seen> {
        let marker = self.own_marker(m)?;
        let decrypted = is_decrypted_marker(marker);
        let mut table = self.seen_lock();
        let s = table
            .get_mut(&(m.rid.clone(), m.id.clone()))?
            .iter_mut()
            .find(|s| {
                s.updated == updated
                    && (s.marker == marker || (decrypted && is_decrypted_marker(s.marker)))
            })?;
        s.used = self.next_use();
        Some(Seen {
            marker,
            plain: if decrypted {
                marker == DECRYPTED_PLAINTEXT
            } else {
                s.plain
            },
            ..*s
        })
    }

    /// Whether `m` is a copy that this instance could not open in this epoch
    /// while another copy of its version is shown decrypted (the record is
    /// that one's, [`Self::record`]).
    fn stays_closed(&self, m: &Message, updated: Option<i64>, epoch: u64) -> bool {
        let Some(marker) = self.own_marker(m) else {
            return false;
        };
        self.seen_lock()
            .get(&(m.rid.clone(), m.id.clone()))
            .and_then(|v| v.iter().find(|s| s.updated == updated))
            .is_some_and(|s| s.closed == Some((epoch, marker)))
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

    /// `failed`: a manager said that it cannot open the message.
    fn record(&self, m: &Message, seen: Seen, failed: bool) {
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
            // no plaintext. A row opened with a kept text gives way to the
            // manager's answer.
            Some(old)
                if is_decrypted_marker(old.marker)
                    && !is_decrypted_marker(seen.marker)
                    && !(old.kept && failed) =>
            {
                old.used = seen.used;
                old.closed = Some((seen.epoch, seen.marker));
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
            Some("e2e") => {
                let changed = self.process_e2e(m, env, true);
                self.process_mentions(m, env, changed) || changed
            }
            Some("message_pinned_e2e") => {
                let changed = self.process_pinned(m, env);
                self.process_mentions(m, env, changed) || changed
            }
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

    /// Whether this instance wrote into `m` that it is decrypted (a processed
    /// copy; no look at the record).
    fn holds_decrypted(&self, m: &Message) -> bool {
        self.own_marker(m).is_some_and(is_decrypted_marker)
    }

    /// The mentions of a processed message. Only a decrypted one shows any:
    /// another keeps its lists whole until its text is known, without the
    /// server's names, and they are read only when it was processed anew
    /// (`fresh`).
    fn process_mentions(&self, m: &mut Message, env: &Env<'_>, fresh: bool) -> bool {
        if m.mentions.is_none() && m.channels.is_none() {
            return false;
        }
        if !self.holds_decrypted(m) {
            return fresh && Names::default().apply(m);
        }
        let uid = env.mgr.as_ref().map(E2eManager::user_id);
        let cut = names::shorten(m, uid, env.username.as_deref());
        let Some(ws) = env.names else {
            return cut;
        };
        let mut names = Names::default();
        names.want(m);
        names.find(ws);
        names.apply(m) || cut
    }

    /// The names the decrypted messages of `visit` mention.
    fn wanted_names(&self, ws: &mut Workspace, visit: Visit<'_>) -> Names {
        let mut names = Names::default();
        visit.each(ws, &mut |m| {
            if self.holds_decrypted(m) {
                names.want(m);
            }
            false
        });
        names
    }

    /// Gives the mentions of the decrypted messages of `visit` the names `ws`
    /// knows; returns whether any changed. Done in every pass: a name may be
    /// known only later, and a `Users:NameChanged` writes into the entries.
    fn name_mentions(&self, ws: &mut Workspace, visit: Visit<'_>) -> bool {
        let mut names = self.wanted_names(ws, visit);
        if !names.any_entries() {
            return false;
        }
        names.find(ws);
        visit.each(ws, &mut |m| self.holds_decrypted(m) && names.apply(m))
    }

    fn process_e2e(&self, m: &mut Message, env: &Env<'_>, with_quotes: bool) -> bool {
        let epoch = self.epoch.load(Ordering::SeqCst);
        let updated = updated_ms(m);
        if self.foreign_marker(m) {
            // Another instance's copy: its text and markers are not ours;
            // processed from the envelope as a server message.
            *m = raw_view(m);
        }
        let recorded = self.prior_record(m, updated);
        if recorded.is_none() && self.stays_closed(m, updated, epoch) {
            return false;
        }
        let prior = recorded.or_else(|| {
            // Processed by this instance, but the record is gone.
            self.own_marker(m).map(|marker| Seen {
                updated,
                marker,
                plain: marker == DECRYPTED_PLAINTEXT,
                epoch: 0,
                done: false,
                kept: false,
                closed: None,
                used: 0,
            })
        });
        // The attachments are still the server's (not yet replaced by a
        // decrypted payload and local quotes in an earlier pass).
        let server_attachments = prior.is_none_or(|s| !is_decrypted_marker(s.marker));
        let open = |raw: &Message| self.open(raw, env.mgr.as_ref(), E2eManager::decrypt_message);
        let mut before = None;
        let (opened, mut plain) = match prior {
            Some(s) if s.done || s.epoch == epoch => return false,
            Some(s) => {
                let raw = raw_view(m);
                let opened = open(&raw);
                if self.stays_open(m, recorded, &opened.result, epoch) {
                    return false;
                }
                // The manager mostly gives the text the row shows already, or
                // refuses it again.
                let refused =
                    self.kept.is_some() && matches!(s.marker, NO_KEY | KEY_ERROR | UNSUPPORTED);
                before = (s.kept || refused).then(|| m.clone());
                (opened, s.plain)
            }
            None => {
                // Straight from the server (any marker on it is not ours).
                let plain = plaintext_beside(m);
                let extras = drop_server_extras(m);
                m.e2e = None;
                m.md = None;
                let opened = open(m);
                // Keep a legacy v1 ciphertext with the envelope.
                if m.content.is_none() && !m.msg.is_empty() {
                    m.content = Some(serde_json::json!({
                        "algorithm": "rc.v1.aes-sha2",
                        "ciphertext": m.msg,
                    }));
                }
                (opened, plain || extras)
            }
        };
        let Opened {
            result,
            kept,
            refused,
        } = opened;
        let mut done = false;
        let failed = matches!(result, DecryptResult::Failed(_));
        let marker = match result {
            DecryptResult::Decrypted(d) => {
                // What was deleted since, and whether a readable text stands
                // beside the envelope, is this copy's.
                let (d, edited) = if kept {
                    (without_removed_files(d, m), false)
                } else {
                    let edited = d.plaintext_edit;
                    (d, edited)
                };
                let p = &d.message;
                let was_cut = m.bounded.cut_attachments.clone();
                merge_payload_marks(m, p);
                m.msg = p.text().to_owned();
                let md = crate::markdown::parse(&m.msg);
                m.md = (!md.is_empty()).then_some(md);
                plain |= server_attachments && has_server_plaintext(m, p);
                let mut built = Vec::new();
                if m.content.is_some() {
                    // Of the server's own only the placeholders stay, and
                    // the quotes an earlier pass built here.
                    let own = m.attachments.take().unwrap_or_default();
                    let mut shown = Vec::new();
                    if let Some(atts) = &p.attachments {
                        let kept = shown_attachments(atts);
                        m.bounded.cut_attachments = moved(&m.bounded.cut_attachments, &kept);
                        shown.extend(kept.into_iter().map(|(_, a)| a));
                        if let Some(mark) = env.hooks.mark_attachment {
                            for (i, a) in shown.iter_mut().enumerate() {
                                mark(a, env.server, &m.rid, &m.id, i);
                            }
                        }
                    } else {
                        shown.extend(own.iter().filter(|a| is_removed_file(a)).map(placeholder));
                    }
                    if !server_attachments {
                        let own = (0u32..).zip(own).filter(|(_, a)| a.is_quote());
                        built.extend(own.map(|(i, shown)| Quote {
                            shown,
                            cut: was_cut.contains(&i),
                        }));
                    }
                    m.attachments = (!shown.is_empty()).then_some(shown);
                    m.files = p.files.clone();
                    m.file = p.file.clone();
                } else if let Some(own) = m.attachments.take() {
                    // Without an envelope (§11.13) the server's attachment is
                    // all there is, shown with the note; it names nobody.
                    let kept = shown_attachments(&own);
                    m.bounded.cut_attachments = moved(&m.bounded.cut_attachments, &kept);
                    let kept: Vec<_> = kept.into_iter().map(|(_, a)| a).collect();
                    m.attachments = (!kept.is_empty()).then_some(kept);
                }
                done = !with_quotes || {
                    let quotes = self.add_quotes(m, env, built);
                    plain |= quotes.plain;
                    quotes.all
                };
                done &= !kept;
                if edited || plain {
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
                refused.unwrap_or(if has_keys { WAITING } else { LOCKED })
            }
            DecryptResult::Failed(f) => {
                m.msg.clear();
                m.md = None;
                refusal_marker(&f)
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
                kept,
                closed: None,
                used: 0,
            },
            failed,
        );
        before.is_none_or(|b| b != *m)
    }

    /// `message_pinned_e2e`: the pinned message's text is decrypted into the
    /// first attachment (§7.7).
    fn process_pinned(&self, m: &mut Message, env: &Env<'_>) -> bool {
        let epoch = self.epoch.load(Ordering::SeqCst);
        let updated = updated_ms(m);
        let prior = self.prior_record(m, updated);
        if prior.is_some_and(|s| s.done || s.epoch == epoch)
            || (prior.is_none() && self.stays_closed(m, updated, epoch))
        {
            return false;
        }
        let raw = raw_view(m);
        let Opened { result, kept, .. } =
            self.open(&raw, env.mgr.as_ref(), E2eManager::decrypt_pinned);
        if self.stays_open(m, prior, &result, epoch) {
            return false;
        }
        let before = prior.is_some_and(|s| s.kept).then(|| m.clone());
        let failed = matches!(result, DecryptResult::Failed(_));
        // The pin message has no text of its own, and of the server's quote
        // only who wrote the pinned message and when, and the placeholders of
        // its deleted files, are shown.
        drop_server_extras(m);
        m.msg.clear();
        m.md = None;
        m.file = None;
        m.files = None;
        m.bounded = envelope_marks(&m.bounded);
        let first = m.attachments.take().and_then(|a| a.into_iter().next());
        let mut quote = first.map(|a| pinned_quote(a, env));
        let (marker, done) = match result {
            DecryptResult::Decrypted(d) => {
                let p = &d.message;
                if let Some(q) = &mut quote {
                    q.text = Some(p.text().to_owned());
                    let files = pinned_files(p, q.attachments.as_deref().unwrap_or_default());
                    if !files.is_empty() {
                        q.attachments.get_or_insert_default().extend(files);
                    }
                    if p.bounded.text_cut.is_some() {
                        m.bounded.cut_attachments = vec![0];
                    }
                }
                (DECRYPTED, !kept)
            }
            _ => {
                if let Some(q) = &mut quote {
                    q.text = env.hooks.pinned_text.map(|f| f());
                }
                (LOCKED, false)
            }
        };
        m.attachments = quote.map(|q| vec![q]);
        self.set_marker(m, marker);
        self.record(
            m,
            Seen {
                updated,
                marker,
                plain: false,
                epoch,
                done,
                kept,
                closed: None,
                used: 0,
            },
            failed,
        );
        before.is_none_or(|b| b != *m)
    }

    /// Appends quote attachments for the permalinks in `m.msg` (the server
    /// cannot build them for encrypted text, §7.7), each built from the
    /// message its address names. `built`: the quotes an earlier pass built
    /// for `m`; one is kept while its message is not at hand.
    fn add_quotes(&self, m: &mut Message, env: &Env<'_>, built: Vec<Quote>) -> Added {
        let mut added = Added {
            all: true,
            plain: false,
        };
        for (url, id) in quoted_ids(&m.msg, &env.site_url, env.server) {
            if id == m.id {
                continue;
            }
            let found = env.quotes.get(&id);
            let known = found.is_some();
            // An answer with another id is another message.
            let quote = found
                .filter(|q| q.id == id)
                .and_then(|q| self.quote_of(q, &url, env));
            let quote = match quote {
                Some((quote, plain)) => {
                    added.plain |= plain;
                    quote
                }
                None => {
                    let old = built
                        .iter()
                        .find(|q| q.shown.message_link.as_deref() == Some(url.as_str()));
                    let Some(old) = old else {
                        if !known {
                            env.quotes.want(&id, &m.rid);
                        }
                        added.all = false;
                        continue;
                    };
                    old.clone()
                }
            };
            let list = m.attachments.get_or_insert_default();
            if quote.cut
                && let Ok(i) = u32::try_from(list.len())
            {
                // Behind every other mark: the list stays sorted.
                m.bounded.cut_attachments.push(i);
            }
            list.push(quote.shown);
        }
        added
    }

    /// The quote of `q` at the address `url`, and whether it shows what was
    /// not encrypted; `None` while `q` cannot be decrypted. A deleted message
    /// (`rm`: the server keeps it without its text, encrypted or not) gives a
    /// quote without a text and says nothing of encryption.
    fn quote_of(&self, mut q: Message, url: &str, env: &Env<'_>) -> Option<(Quote, bool)> {
        let encrypted = q.t.as_deref() == Some("e2e");
        let removed = q.t.as_deref() == Some("rm");
        if encrypted && !self.is_decrypted(&q) {
            self.process_e2e(&mut q, env, false);
            if !self.is_decrypted(&q) {
                return None;
            }
        }
        let username = q.u.username.clone().unwrap_or_default();
        let (text, cut) = if removed {
            (None, false)
        } else {
            let (text, cut) = quote_text(q.msg);
            (Some(text), cut)
        };
        let shown = MessageAttachment {
            text,
            message_link: Some(url.to_owned()),
            author_icon: (!username.is_empty()).then(|| format!("/avatar/{username}")),
            author_name: Some(q.u.username.or(q.u.name).unwrap_or_default()),
            ts: q.ts,
            ..Default::default()
        };
        Some((Quote { shown, cut }, !encrypted && !removed))
    }

    /// Processes every message of the open timelines and the last messages
    /// of every room of `ws` (all of them on each call; the record makes a
    /// message already processed in this epoch cost one lookup, and the names
    /// of its mentions, `names::MAX_LISTED` at most, one each). Quotes come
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
        let (changed, wants) = self.decrypt(ws, server, cache, hooks, visit);
        (self.name_mentions(ws, visit) || changed, wants)
    }

    /// A pass without the names of the mentions.
    fn decrypt(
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
                site_url: site_url(ws),
                quotes: &quotes,
                hooks,
                username: ws.username().map(str::to_owned),
                names: None,
            };
            let changed = visit.each(ws, &mut |m| self.process(m, &env));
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
        let env = Env {
            names: None,
            ..Env::new(ws, server, &quotes).with_hooks(hooks)
        };
        let mut names = Names::default();
        for m in list.iter_mut() {
            self.process(m, &env);
            if self.holds_decrypted(m) {
                names.want(m);
            }
        }
        names.find(ws);
        for m in list {
            if self.holds_decrypted(m) {
                names.apply(m);
            }
        }
    }
}

#[cfg(test)]
mod tests;
