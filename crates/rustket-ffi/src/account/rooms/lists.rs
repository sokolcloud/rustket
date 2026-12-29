//! Open thread lists (design F4 part 2): `Room.thread_list`, its pages
//! (`chat.getThreadsList`), its live rows and its end.
//!
//! A list lives in its room's [`OpenRoom::lists`] and keeps the room open
//! ("kept" when nothing else holds it) for the room's watch, which brings the
//! parents' new copies. It keeps rows, not messages: each row is built once
//! per version of its parent, when its page arrives or when a newer copy
//! comes through `Changes::parents` (T2); a publish copies the rows and adds
//! the unread marks of the room's subscription (T3) and the unsent marks. No row is added or
//! moved after its page. A page and a new copy are decrypted with the
//! account's `Shown` before their rows are built; a row whose parent is
//! encrypted and not decrypted keeps that parent, read again when the
//! room's keys or the account's state change ([`reread`]), and only then.

use std::collections::HashMap;

use rustket_core::Workspace;
use rustket_core::e2e::files::FileRegistry;
use rustket_core::e2e::shown::{self, Shown};
use rustket_core::indicators::ThreadMarks;

use super::*;
use crate::dto::encryption;
use crate::dto::room_list::RoomPreview;
use crate::dto::text::MAX_LINE;
use crate::dto::thread_list::{self as tl, MAX_LIST_THREADS, ThreadListRow, ThreadListSnapshot};
use crate::dto::timeline::{ThreadMark, author_of};

/// Threads a page asks for (never 0).
const PAGE_SIZE: u64 = 25;

/// One open thread list.
pub(in crate::account) struct OpenList {
    shared: Arc<ListShared>,
    filter: ThreadFilter,
    /// The trimmed search text, `None` for none. Never logged.
    text: Option<String>,
    rows: Vec<Entry>,
    /// Row index by thread id.
    index: HashMap<String, usize>,
    /// Threads the server listed so far (the next page's offset).
    offset: u64,
    total: u64,
    /// No page is left (the server's end, or `MAX_LIST_THREADS` rows).
    end: bool,
    /// Numbers the list's requests.
    requests: u64,
    /// The request in flight.
    loading: Option<u64>,
    error: Option<ErrorInfo>,
    /// `load_more` callers waiting for the page in flight.
    waiters: Vec<Reply<bool>>,
    version: u64,
    /// Changed since the last publish (rows or state).
    dirty: bool,
    /// What the rows were last published from (the room's entry, the
    /// scheme and the real-names preference), and their unread marks.
    marks_from: Option<(u64, IndicatorScheme, bool)>,
    marks: Vec<Option<ThreadMark>>,
    /// The room's threads with an unsent reply at the last publish.
    unsent: ThreadsUnsent,
}

/// A row and what it was built from.
struct Entry {
    /// The parent's `_updatedAt` (ms).
    stamp: Option<i64>,
    /// The core kept only part of the parent's followers.
    cut: bool,
    /// The row, its author and the users it mentions named as without real
    /// names.
    row: ThreadListRow,
    /// The author's name with real names, when it differs from the row's
    /// (bounded as the row's); picked at each publish.
    real_name: Option<String>,
    /// The preview with real names, when it differs from the row's.
    real_preview: Option<RoomPreview>,
    /// The parent as the server sent it, while it is encrypted and not
    /// decrypted: read again when it may decrypt ([`reread`]).
    undecrypted: Option<Box<Message>>,
}

impl Entry {
    /// The row as published under `real_names`, without its unread mark.
    fn shown(&self, real_names: bool) -> ThreadListRow {
        let mut row = self.row.clone();
        if real_names && let Some(n) = &self.real_name {
            row.author.name.clone_from(n);
        }
        if real_names && let Some(p) = &self.real_preview {
            row.preview.clone_from(p);
        }
        row
    }
}

impl OpenList {
    /// Whether the list shows thread `id`.
    pub(super) fn holds(&self, id: &str) -> bool {
        self.index.contains_key(id)
    }
}

fn stamp(m: &Message) -> Option<i64> {
    m.updated_at.map(|d| d.timestamp_millis())
}

/// Whether a copy stamped `new` is not older than a row stamped `old`.
fn not_older(new: Option<i64>, old: Option<i64>) -> bool {
    match (new, old) {
        (Some(n), Some(o)) => n >= o,
        _ => true,
    }
}

/// The entry of parent `m` (processed by `shown`; `raw`: the server's copy
/// of it): its row with both of its author's names and, where it mentions
/// somebody, both previews (see [`tl::list_row`]), so that a change of the
/// real-names preference needs no copy of the parent.
fn entry(ws: &Workspace, url: &ServerUrl, shown: &Shown, m: &Message, raw: &Message) -> Entry {
    let row = tl::list_row(ws, url, m, false, shown);
    let real = author_of(m, ws, url, true).name;
    let mentions = m.mentions.as_ref().is_some_and(|x| !x.is_empty());
    let real_preview = mentions
        .then(|| tl::list_row(ws, url, m, true, shown).preview)
        .filter(|p| *p != row.preview);
    let waits = m.is_encrypted() && !shown::is_stub(m) && !encryption::readable(shown, m);
    Entry {
        stamp: stamp(m),
        cut: m.bounded.replies_total.is_some(),
        real_name: (real != row.author.name).then_some(real),
        real_preview,
        row,
        undecrypted: waits.then(|| Box::new(raw.clone())),
    }
}

/// The entry of parent `raw` (the server's copy), decrypted first.
fn entry_of(
    ws: &Workspace,
    url: &ServerUrl,
    (shown, files): (&Shown, &FileRegistry),
    raw: &Message,
) -> Entry {
    if !raw.is_encrypted() && raw.t.as_deref() != Some("message_pinned_e2e") {
        return entry(ws, url, shown, raw, raw);
    }
    let mut m = raw.clone();
    encryption::process_list(shown, ws, url, files, std::slice::from_mut(&mut m));
    entry(ws, url, shown, &m, raw)
}

/// Rows of the lists of `rooms` (every room for `None`) whose parent was
/// encrypted and not decrypted are built again once it decrypts. Work: one
/// pass over such rows, only after a key or state change.
pub(super) fn reread(actor: &mut Actor, rooms: Option<&std::collections::BTreeSet<String>>) {
    let (ws, url) = (&actor.ws, &actor.url);
    let shown = (&actor.e2e.shown, &actor.shared.e2e_files);
    for (rid, room) in &mut actor.rooms.rooms {
        if room.lists.is_empty() || rooms.is_some_and(|r| !r.contains(rid)) {
            continue;
        }
        for l in room.lists.values_mut() {
            for e in &mut l.rows {
                let Some(raw) = e.undecrypted.take() else {
                    continue;
                };
                let next = entry_of(ws, url, shown, &raw);
                if next.undecrypted.is_none() {
                    *e = next;
                    l.dirty = true;
                } else {
                    e.undecrypted = Some(raw);
                }
            }
        }
    }
}

/// The refusals of `Room.thread_list` on handle `room`, and the room and
/// trimmed text of the list.
fn checks(actor: &Actor, room: u64, text: &str) -> Result<(String, Option<String>), FfiError> {
    if !actor.is_signed_in() {
        return Err(FfiError::NotSignedIn);
    }
    let (rid, _) = handle_of(actor, room)?;
    threads::room_checks(actor, &rid)?;
    let text = text.trim();
    if text.chars().nth(MAX_LINE).is_some() {
        return Err(FfiError::invalid_argument(
            "the search text is longer than 1000 characters",
        ));
    }
    if text.is_empty() {
        return Ok((rid, None));
    }
    encryption::check_search(&actor.ws, &rid)?;
    Ok((rid, Some(text.to_owned())))
}

/// `RoomCmd::OpenList`: the list opens (its room kept open), its first
/// snapshot (loading, no rows) is published with the batch and the answer
/// follows it; the first page is asked for at once.
pub(super) fn open(
    actor: &mut Actor,
    room: u64,
    handle: u64,
    filter: ThreadFilter,
    text: &str,
    shared: Arc<ListShared>,
    reply: Reply<()>,
) {
    let (rid, text) = match checks(actor, room, text) {
        Ok(v) => v,
        Err(e) => return answer(actor, reply, Err(e)),
    };
    ensure_room(actor, &rid, false);
    let Some(r) = actor.rooms.rooms.get_mut(&rid) else {
        return answer(actor, reply, Err(FfiError::UnknownRoom));
    };
    r.lists.insert(
        handle,
        OpenList {
            shared,
            filter,
            text,
            rows: Vec::new(),
            index: HashMap::new(),
            offset: 0,
            total: 0,
            end: false,
            requests: 0,
            loading: None,
            error: None,
            waiters: Vec::new(),
            version: 0,
            dirty: true,
            marks_from: None,
            marks: Vec::new(),
            unsent: ThreadsUnsent::new(),
        },
    );
    actor.rooms.lists.insert(handle, rid.clone());
    tracing::debug!(server = %actor.sid, rid, handle, filter = ?filter, "thread list opened");
    // Without a client the list shows `NotConnected`; `load_more` retries.
    let _ = start(actor, &rid, handle);
    answer(actor, reply, Ok(()));
}

/// Asks for the list's next page: `Ok(false)` while one loads or at the end;
/// refused for a list with a text where the room is not searched.
fn start(actor: &mut Actor, rid: &str, handle: u64) -> Result<bool, FfiError> {
    let rest = actor.rest.clone();
    let (tx, epoch) = (actor.done_tx.clone(), actor.epoch);
    let Some(l) = actor
        .rooms
        .rooms
        .get_mut(rid)
        .and_then(|r| r.lists.get_mut(&handle))
    else {
        return Err(FfiError::UnknownRoom);
    };
    if l.loading.is_some() || l.end {
        return Ok(false);
    }
    if l.text.is_some()
        && let Err(e) = encryption::check_search(&actor.ws, rid)
    {
        l.error = Some(ErrorInfo::from(&e));
        l.dirty = true;
        return Err(e);
    }
    let Some(rest) = rest else {
        l.error = Some(ErrorInfo::from(&FfiError::NotConnected));
        l.dirty = true;
        return Err(FfiError::NotConnected);
    };
    l.requests += 1;
    let ticket = l.requests;
    l.loading = Some(ticket);
    l.dirty = true;
    let (kind, text, offset, rid) = (l.filter.param(), l.text.clone(), l.offset, rid.to_owned());
    tokio::spawn(async move {
        let result = Box::new(
            rest.threads_list(&rid, kind, text.as_deref(), offset, PAGE_SIZE)
                .await,
        );
        let _ = tx.send(Done::Room(RoomDone::ListPage {
            epoch,
            rid,
            handle,
            ticket,
            result,
        }));
    });
    Ok(true)
}

/// `RoomCmd::MoreThreads` (`ThreadList.load_more`): the refusals of
/// `Room.thread_list` (threads turned off since) come before any request.
pub(super) fn more(actor: &mut Actor, handle: u64, reply: Reply<bool>) {
    let Some(rid) = actor.rooms.lists.get(&handle).cloned() else {
        return answer(actor, reply, Err(FfiError::UnknownRoom));
    };
    if let Err(e) = threads::room_checks(actor, &rid) {
        return answer(actor, reply, Err(e));
    }
    match start(actor, &rid, handle) {
        Ok(true) => {
            if let Some(l) = actor
                .rooms
                .rooms
                .get_mut(&rid)
                .and_then(|r| r.lists.get_mut(&handle))
            {
                l.waiters.push(reply);
            }
        }
        Ok(false) => answer(actor, reply, Ok(false)),
        Err(e) => answer(actor, reply, Err(e)),
    }
}

/// A page of list `handle` came back (T1): its threads of this room that the
/// room shows and the list does not hold yet become rows, up to
/// [`MAX_LIST_THREADS`]; the messages are dropped.
pub(super) fn page_done(
    actor: &mut Actor,
    rid: &str,
    handle: u64,
    ticket: u64,
    result: rocketchat::Result<Paginated<Message>>,
) {
    let (ws, url, sid) = (&actor.ws, &actor.url, &actor.sid);
    let Some(l) = actor
        .rooms
        .rooms
        .get_mut(rid)
        .and_then(|r| r.lists.get_mut(&handle))
        .filter(|l| l.loading == Some(ticket))
    else {
        return;
    };
    l.loading = None;
    l.dirty = true;
    let waiters = std::mem::take(&mut l.waiters);
    // The room may have become encrypted meanwhile.
    let searched = match &l.text {
        Some(_) => encryption::check_search(ws, rid),
        None => Ok(()),
    };
    let outcome = match (searched, result) {
        (Err(error), _) => {
            l.error = Some(ErrorInfo::from(&error));
            Err(error)
        }
        (Ok(()), Ok(page)) => {
            let decrypting = (&actor.e2e.shown, &actor.shared.e2e_files);
            let shown = dto::shown_filter(ws, rid);
            for m in &page.items {
                if l.rows.len() >= MAX_LIST_THREADS {
                    break;
                }
                // `shown` tests the id's length before it is hashed.
                if m.rid != rid || !shown(m) || l.index.contains_key(&m.id) {
                    continue;
                }
                l.index.insert(m.id.clone(), l.rows.len());
                // Outside the workspace: decrypted here, before its row.
                l.rows.push(entry_of(ws, url, decrypting, m));
            }
            l.offset += page.raw_len as u64;
            l.total = page.total;
            l.end = page.raw_len == 0 || l.offset >= page.total || l.rows.len() >= MAX_LIST_THREADS;
            l.error = None;
            Ok(true)
        }
        (Ok(()), Err(e)) => {
            let error = FfiError::of_action(&e);
            let kind = ErrorInfo::from(&error).kind;
            // Never the search text: the error's address is not logged.
            tracing::warn!(server = %sid, rid, kind = ?kind, "thread list page failed");
            l.error = Some(ErrorInfo::from(&error));
            Err(error)
        }
    };
    for w in waiters {
        answer(actor, w, outcome.clone());
    }
}

/// T2: rows of room `rid` whose parent has a copy in this batch not older
/// than the row's are built again from it. Work: one lookup per parent and
/// list, one build per parent version.
pub(super) fn changed(actor: &mut Actor, rid: &str, changes: &Changes) {
    if changes.parents.is_empty()
        || actor
            .rooms
            .rooms
            .get(rid)
            .is_none_or(|r| r.lists.is_empty())
    {
        return;
    }
    let (ws, url) = (&actor.ws, &actor.url);
    let decrypting = (&actor.e2e.shown, &actor.shared.e2e_files);
    let shown = dto::shown_filter(ws, rid);
    let Some(room) = actor.rooms.rooms.get_mut(rid) else {
        return;
    };
    for (id, m) in &changes.parents {
        if id.len() > MAX_ID_LEN || m.id != *id || m.rid != rid || !shown(m) {
            continue;
        }
        let mut built: Option<Entry> = None;
        for l in room.lists.values_mut() {
            let Some(&i) = l.index.get(id) else { continue };
            if !not_older(stamp(m), l.rows[i].stamp) {
                continue;
            }
            // The server's copy, applied before the batch's pass.
            let e = built.get_or_insert_with(|| entry_of(ws, url, decrypting, m));
            l.rows[i] = Entry {
                stamp: e.stamp,
                cut: e.cut,
                row: e.row.clone(),
                real_name: e.real_name.clone(),
                real_preview: e.real_preview.clone(),
                undecrypted: e.undecrypted.clone(),
            };
            l.dirty = true;
        }
    }
}

/// A follow of thread `tmid` the server took (T8, F3): each list row of it
/// is built again from `parent`, the facade's patched copy, when that is not
/// older than the row; otherwise the row is patched as far as it tells
/// ([`tl::followed`]). The server's next copy of the parent replaces either.
pub(super) fn followed(
    actor: &mut Actor,
    rid: &str,
    tmid: &str,
    follow: bool,
    parent: Option<&Message>,
) {
    let Some(me) = actor.ws.user_id().map(str::to_owned) else {
        return;
    };
    if actor
        .rooms
        .rooms
        .get(rid)
        .is_none_or(|r| r.lists.values().all(|l| !l.holds(tmid)))
    {
        return;
    }
    let (ws, url) = (&actor.ws, &actor.url);
    let decrypting = (&actor.e2e.shown, &actor.shared.e2e_files);
    let Some(room) = actor.rooms.rooms.get_mut(rid) else {
        return;
    };
    for l in room.lists.values_mut() {
        let Some(&i) = l.index.get(tmid) else {
            continue;
        };
        let e = &mut l.rows[i];
        match parent.filter(|p| not_older(stamp(p), e.stamp)) {
            Some(p) => *e = entry_of(ws, url, decrypting, p),
            None => tl::followed(&mut e.row, url, &me, follow, e.cut),
        }
        l.dirty = true;
    }
}

/// Publishes the lists of `room` whose rows, state, unread marks, unsent
/// marks (`unsent`) or shown names (`real_names` as the workspace resolves it) changed. The marks come
/// from one pass over the subscription's thread lists per room
/// ([`ThreadMarks`]), only when a list needs them.
pub(super) fn publish(
    ws: &Workspace,
    rid: &str,
    room: &mut OpenRoom,
    scheme: IndicatorScheme,
    real_names: bool,
    unsent: &ThreadsUnsent,
) {
    let from = (room.room_rev, scheme, real_names);
    if room
        .lists
        .values()
        .all(|l| !l.dirty && l.marks_from == Some(from) && l.unsent == *unsent)
    {
        return;
    }
    let marks = ws.subscription(rid).map(ThreadMarks::of);
    for l in room.lists.values_mut() {
        if l.unsent != *unsent {
            l.dirty |= l.index.keys().any(|id| l.unsent.get(id) != unsent.get(id));
            l.unsent.clone_from(unsent);
        }
        if !l.dirty && l.marks_from == Some(from) {
            continue;
        }
        let names = l.marks_from.is_none_or(|f| f.2 != real_names);
        l.marks_from = Some(from);
        let now: Vec<Option<ThreadMark>> = l
            .rows
            .iter()
            .map(|e| tl::unread(marks.as_ref(), &e.row.id, scheme))
            .collect();
        if !l.dirty && !names && now == l.marks {
            continue;
        }
        l.marks = now;
        l.dirty = false;
        l.version += 1;
        let rows = l
            .rows
            .iter()
            .zip(&l.marks)
            .map(|(e, m)| ThreadListRow {
                unread: *m,
                unsent: unsent.get(&e.row.id).copied(),
                ..e.shown(real_names)
            })
            .collect();
        l.shared.list.put(ThreadListSnapshot {
            rid: rid.to_owned(),
            filter: l.filter,
            version: l.version,
            rows,
            total: l.total,
            has_more: !l.end,
            loading: l.loading.is_some(),
            error: l.error.clone(),
        });
    }
}

/// `ThreadList.detach` of list `handle` of `rid` (already out of
/// `RoomsState::lists`): its waiters are answered; the caller closes the
/// room when nothing else keeps it.
pub(super) fn close(actor: &mut Actor, rid: &str, handle: u64) {
    if let Some(mut l) = actor
        .rooms
        .rooms
        .get_mut(rid)
        .and_then(|r| r.lists.remove(&handle))
    {
        release(actor, &mut l);
    }
}

/// The list goes with its room: its `load_more` callers answer
/// `UnknownRoom`.
pub(super) fn release(actor: &mut Actor, l: &mut OpenList) {
    for w in std::mem::take(&mut l.waiters) {
        answer(actor, w, Err(FfiError::UnknownRoom));
    }
}

/// Ends the list with `on_closed(reason)` once the batch is published.
pub(super) fn end_later(actor: &mut Actor, l: &OpenList, reason: RoomClosedReason) {
    let shared = l.shared.clone();
    actor
        .rooms
        .answers
        .push(Box::new(move || shared.end(reason)));
}

/// The account signed out: the list ends with `reason`, its waiters get
/// `error`.
pub(super) fn end(actor: &mut Actor, mut l: OpenList, reason: RoomClosedReason, error: FfiError) {
    for w in std::mem::take(&mut l.waiters) {
        answer(actor, w, Err(error.clone()));
    }
    end_later(actor, &l, reason);
}
