//! What a person has not sent yet, kept over the end of the process for a
//! host that asks for it (`Rustket.set_keep_unsent`): the messages on their
//! way or failed (the core's outbox), the drafts (`cache::drafts`) and which
//! uploads were under way.
//!
//! - Written after every batch that changed it, beside the pass's own batch
//!   and also while the account is at rest: an upload that ends or an answer
//!   that comes during a suspension must not be told as unsent later. A
//!   failed write's hold is not waited for by a send or a suspension.
//! - A message is on the disk before its request leaves and before the call
//!   that sent it returns ([`gate`], at most [`GATE_WAIT`] on a slow disk).
//! - A message that waited or was on its way comes back waiting, under the
//!   rule of `rooms::sends`; one that failed for good or was left to the person
//!   comes back failed. One that may have arrived is marked so
//!   (`MessageRow.maybe_sent`) and looked for before it is sent again.
//! - Of an encrypted room nothing is written: `outbox::persistable` and
//!   `drafts::room_plaintext_on_disk` decide, asked at every write. An upload
//!   leaves only its room there, without the file's name.

use std::collections::HashSet;
use std::sync::atomic::Ordering;
use std::time::Duration;

use rustket_core::cache::drafts::room_plaintext_on_disk;
use rustket_core::cache::outbox::persistable;
use rustket_core::cache::{Batch, CachedDraft, Opened, OutboxEntry};
use rustket_core::timeline::{DeliveryState, WaitFor};
use tokio::sync::oneshot;

use super::super::actor::{Actor, Cmd, Done, Reply};
use super::super::rooms::quick::Answers;
use super::super::rooms::{self, RoomCmd, RoomDone};
use super::super::{Account, lifecycle, signout};
use super::HOLD_FIRST;
use crate::Rustket;
use crate::dto::account::{AccountNotice, AccountPhase, LostUnsent, Unsent};
use crate::dto::text::{MAX_ID_LEN, MAX_LABEL, label};
use crate::dto::upload::CutUpload;
use crate::error::{FfiError, StorageFailure};

/// Unsent messages kept on the disk (the newest).
pub(in crate::account) const MAX_MESSAGES: usize = 500;
/// Their texts together, in bytes.
const MAX_MESSAGE_BYTES: usize = 4 << 20;
/// Cut uploads kept until they are told (the newest).
const MAX_CUT: usize = 100;

/// Beside a message on the disk (`OutboxEntry::error`) that waits to be sent by
/// itself. An earlier version wrote `queued` for one that may have arrived,
/// without this word: such a one is failed.
const WAITS: &str = "waits";

/// Beside one that waits and whose room and thread were not looked at yet (a
/// reply from a notification): this, then what it answers as JSON (message id,
/// sender). To an earlier version it is a failed one.
const LOOKS: &str = "looks ";

/// How long a send waits for the disk, and a draft for the saved data.
const GATE_WAIT: Duration = Duration::from_secs(2);

/// An upload the process may leave behind, as it stands on the disk.
#[derive(Clone, PartialEq, Eq)]
pub(in crate::account) struct Cut {
    pub(in crate::account) rid: String,
    pub(in crate::account) tmid: Option<String>,
    /// The file's name; none for a room whose plaintext stays off the disk.
    pub(in crate::account) file: Option<String>,
}

impl Cut {
    fn to_json(&self) -> Option<String> {
        serde_json::to_string(&(&self.rid, &self.tmid, &self.file)).ok()
    }

    /// `None` for what this module did not write.
    fn from_json(json: &str) -> Option<Self> {
        let (rid, tmid, file): (String, Option<String>, Option<String>) =
            serde_json::from_str(json).ok()?;
        let known = |id: &str| !id.is_empty() && id.len() <= MAX_ID_LEN;
        (known(&rid) && tmid.as_deref().is_none_or(known)).then_some(Self { rid, tmid, file })
    }
}

/// What is told of a message on the disk beside itself.
#[derive(Clone, PartialEq, Eq)]
struct Written {
    id: String,
    /// It may have arrived.
    maybe: bool,
    /// It waits to be sent by itself, or was on its way.
    waits: bool,
    /// What it answers, still to be looked for.
    look: Option<Answers>,
}

/// A field of the account's cache state. No `Debug`: it names files.
#[derive(Default)]
pub(in crate::account) struct UnsentState {
    /// An open of the saved data ended, whatever its result.
    settled: bool,
    /// The host asked for it when the saved data was opened.
    on: bool,
    /// The messages on the disk.
    written: Vec<Written>,
    /// The uploads on the disk.
    written_cuts: Vec<Cut>,
    /// Written at the next look also without a change.
    dirty: bool,
    /// Uploads of an earlier process, not told yet.
    cut: Vec<Cut>,
    /// Sends that wait for the disk; dropped when it is done.
    gates: Vec<oneshot::Sender<()>>,
    /// Who asked whether a message is on the disk, by its id.
    asked: Vec<(String, oneshot::Sender<bool>)>,
    /// Callers that wait for the saved data to be read.
    openers: Vec<oneshot::Sender<()>>,
    /// What the server's end of the last session dropped.
    lost: LostUnsent,
    /// The user of that session, while its saved data was still being read.
    lost_waits: Option<String>,
}

impl UnsentState {
    /// Whether message `id` stands on the disk.
    pub(in crate::account) fn holds(&self, id: &str) -> bool {
        self.written.iter().any(|w| w.id == id)
    }

    /// The saved data goes; what a sign-out dropped stays to be told.
    pub(super) fn purged(&mut self) {
        let old = std::mem::take(self);
        self.lost = old.lost;
        self.lost_waits = old.lost_waits;
    }
}

/// The host's choice (`Rustket.set_keep_unsent`).
pub(in crate::account) fn wanted(actor: &Actor) -> bool {
    actor
        .with_app(|app| app.keep_unsent.load(Ordering::SeqCst))
        .unwrap_or(false)
}

/// Whether the saved data of the signed-in user is still to be read, and may
/// hold what the host keeps.
fn opening(actor: &Actor) -> bool {
    to_open(actor) && wanted(actor)
}

/// Whether the saved data of the signed-in user is still to be read.
pub(in crate::account) fn to_open(actor: &Actor) -> bool {
    let c = &actor.cache;
    !c.unsent.settled
        && !c.closed
        && !c.waiting
        && actor.is_signed_in()
        && !lifecycle::at_rest(actor)
}

/// Ends once what this batch changed is on the disk; `None` when nothing is
/// kept. Wait for it with [`passed`].
pub(in crate::account) fn gate(actor: &mut Actor) -> Option<oneshot::Receiver<()>> {
    let kept = actor.cache.unsent.on && actor.cache.cache.is_open();
    if !kept && !opening(actor) {
        return None;
    }
    let (tx, rx) = oneshot::channel();
    actor.cache.unsent.gates.push(tx);
    Some(rx)
}

/// Whether message `id`, made in this batch, is on the disk, read back after
/// the write; a dropped sender says no.
pub(in crate::account) fn stored(actor: &mut Actor, id: &str) -> oneshot::Receiver<bool> {
    let (tx, rx) = oneshot::channel();
    actor.cache.unsent.asked.push((id.to_owned(), tx));
    rx
}

/// Ends once the saved data was read; `None` when nobody has to wait.
pub(in crate::account) fn opened(actor: &mut Actor) -> Option<oneshot::Receiver<()>> {
    if !opening(actor) {
        return None;
    }
    let (tx, rx) = oneshot::channel();
    actor.cache.unsent.openers.push(tx);
    Some(rx)
}

/// Waits for a gate, at most [`GATE_WAIT`].
pub(in crate::account) async fn passed(gate: Option<oneshot::Receiver<()>>) {
    if let Some(gate) = gate {
        let _ = tokio::time::timeout(GATE_WAIT, gate).await;
    }
}

/// The saved data was opened (or could not be).
pub(super) fn settled(actor: &mut Actor) {
    actor.cache.unsent.settled = true;
}

/// Gives back what an earlier process left, or deletes it when the host does
/// not keep it.
pub(super) fn restore(
    actor: &mut Actor,
    outbox: Vec<OutboxEntry>,
    drafts: Vec<CachedDraft>,
    cuts: &[String],
) {
    if !wanted(actor) {
        if !(outbox.is_empty() && drafts.is_empty()) {
            actor.cache.cache.write(Batch {
                outbox: Some(Vec::new()),
                drafts: Some(Vec::new()),
                scrub: true,
                ..Batch::default()
            });
        }
        return;
    }
    actor.cache.unsent.on = true;
    // Rows past the bounds, and those skipped here, go with the next write.
    actor.cache.unsent.written = outbox
        .iter()
        .map(|e| Written {
            id: e.message.id.clone(),
            maybe: e.queued && e.maybe_sent,
            waits: waits(e),
            look: look(e),
        })
        .collect();
    let found = outbox.len();
    let mut left = Bounds::default();
    let mut kept: Vec<OutboxEntry> = outbox
        .into_iter()
        .rev()
        .filter(|e| e.message.id.len() <= MAX_ID_LEN && left.takes(&e.message.msg))
        .collect();
    kept.reverse();
    tracing::debug!(server = %actor.sid, found, kept = kept.len(), "unsent messages found");
    for e in kept {
        let (maybe, waits, look) = (e.queued && e.maybe_sent, waits(&e), look(&e));
        let m = e.message;
        let (id, rid, tmid) = (m.id.clone(), m.rid.clone(), m.tmid.clone());
        let ws = &mut actor.ws;
        let known = ws.outbox_items().any(|i| i.message.id == id)
            || ws.timeline(&rid).is_some_and(|t| t.contains(&id));
        if known {
            continue;
        }
        ws.add_pending(m);
        if waits {
            ws.mark_pending_waiting(&rid, tmid.as_deref(), &id, WaitFor::Connection);
        } else {
            ws.mark_pending_failed(&rid, tmid.as_deref(), &id, "not sent");
        }
        rooms::came_back(actor, &rid, &id, maybe, waits, look);
    }
    let c = &mut actor.cache;
    c.cache.restore_drafts(&mut actor.ws, drafts);
    // The read took them off the disk.
    let mut cut: Vec<Cut> = cuts.iter().filter_map(|c| Cut::from_json(c)).collect();
    let over = cut.len().saturating_sub(MAX_CUT);
    cut.drain(..over);
    c.unsent.cut = cut;
    if !c.unsent.cut.is_empty() {
        actor.shared.notice(AccountNotice::UploadsCut);
    }
}

fn waits(e: &OutboxEntry) -> bool {
    e.queued && (e.error.as_deref() == Some(WAITS) || look(e).is_some())
}

fn look(e: &OutboxEntry) -> Option<Answers> {
    let json = e.error.as_deref()?.strip_prefix(LOOKS)?;
    let (id, sender) = serde_json::from_str(json).ok()?;
    Some(Answers { id, sender })
}

fn word(w: &Written) -> Option<String> {
    let look = w.look.as_ref().filter(|_| w.waits);
    let json = look.and_then(|a| serde_json::to_string(&(&a.id, &a.sender)).ok());
    json.map(|j| format!("{LOOKS}{j}"))
        .or_else(|| w.waits.then(|| WAITS.to_owned()))
}

/// What is left of the messages' bounds.
struct Bounds {
    messages: usize,
    bytes: usize,
}

impl Default for Bounds {
    fn default() -> Self {
        Self {
            messages: MAX_MESSAGES,
            bytes: MAX_MESSAGE_BYTES,
        }
    }
}

impl Bounds {
    fn takes(&mut self, text: &str) -> bool {
        let fits = self.messages > 0 && text.len() <= self.bytes;
        if fits {
            self.messages -= 1;
            self.bytes -= text.len();
        }
        fits
    }
}

/// The cache is open, at the end of its pass: `may_write` unless a failed
/// write holds the writes. The first failure is mended at once.
pub(super) fn pass(actor: &mut Actor, rewrote: bool, may_write: bool) {
    let first = rewrote && actor.cache.hold.step == Some(HOLD_FIRST);
    actor.cache.unsent.dirty |= rewrote;
    if may_write || first || !actor.cache.unsent.gates.is_empty() {
        write(actor);
    }
}

/// Queues what changed since the last write, in one transaction: a text that
/// turns from a draft into a message is never both or neither.
pub(super) fn write(actor: &mut Actor) {
    if !actor.cache.unsent.on || !actor.cache.cache.is_open() {
        return;
    }
    let mut batch = Batch::default();
    let dirty = std::mem::take(&mut actor.cache.unsent.dirty);
    messages(actor, dirty, &mut batch);
    uploads(actor, dirty, &mut batch);
    let c = &mut actor.cache;
    c.cache.collect_drafts(&actor.ws, &mut batch);
    c.cache.write(batch);
}

fn messages(actor: &mut Actor, dirty: bool, batch: &mut Batch) {
    let ws = &actor.ws;
    let u = &mut actor.cache.unsent;
    let on_disk: HashSet<&str> = u.written.iter().map(|w| w.id.as_str()).collect();
    let mut items: Vec<_> = ws.outbox_items().collect();
    items.sort_by(|a, b| (b.message.ts, &b.message.id).cmp(&(a.message.ts, &a.message.id)));
    let mut left = Bounds::default();
    let mut kept: Vec<(&rustket_core::timeline::TimelineItem, Written)> = items
        .iter()
        .filter(|i| persistable(ws, &i.message, on_disk.contains(i.message.id.as_str())))
        .filter(|i| left.takes(&i.message.msg))
        .map(|i| {
            let id = i.message.id.clone();
            let sending = i.state == DeliveryState::Sending;
            let written = Written {
                maybe: sending || rooms::may_have_arrived(&actor.rooms, &id),
                waits: sending || i.is_waiting() && !i.needs_user(),
                look: rooms::quick::answers_of(&actor.rooms, &id).cloned(),
                id,
            };
            (*i, written)
        })
        .collect();
    kept.reverse();
    let written: Vec<Written> = kept.iter().map(|(_, w)| w.clone()).collect();
    if written == u.written && !dirty {
        return;
    }
    // Still waiting, but no longer to be on the disk.
    let kept_ids: HashSet<&str> = written.iter().map(|w| w.id.as_str()).collect();
    batch.scrub |= items.iter().any(|i| {
        let id = i.message.id.as_str();
        on_disk.contains(id) && !kept_ids.contains(id)
    });
    batch.outbox = Some(
        kept.into_iter()
            .map(|(i, w)| OutboxEntry {
                message: i.message.clone(),
                queued: w.maybe || w.waits,
                maybe_sent: w.maybe,
                error: word(&w),
                send_at: None,
                scheduled: false,
                reactions: Vec::new(),
            })
            .collect(),
    );
    u.written = written;
}

fn uploads(actor: &mut Actor, dirty: bool, batch: &mut Batch) {
    let ws = &actor.ws;
    let mut now = actor.cache.unsent.cut.clone();
    now.extend(rooms::unfinished_uploads(&actor.rooms));
    for c in &mut now {
        c.file = c
            .file
            .take()
            .filter(|_| room_plaintext_on_disk(ws, &c.rid) == Some(true))
            .map(|f| label(&f, MAX_LABEL));
    }
    let u = &mut actor.cache.unsent;
    if now == u.written_cuts && !dirty {
        return;
    }
    // A name that has to go.
    batch.scrub |= u.written_cuts.iter().any(|old| {
        old.file.is_some()
            && now
                .iter()
                .any(|c| c.file.is_none() && (&c.rid, &c.tmid) == (&old.rid, &old.tmid))
    });
    batch.interrupted_uploads = Some(now.iter().filter_map(Cut::to_json).collect());
    u.written_cuts = now;
}

/// The end of the pass, also of one that opened or wrote nothing: those who
/// wait for the disk go on once it has what was queued.
pub(super) fn after_pass(actor: &mut Actor) {
    if opening(actor) {
        return;
    }
    let u = &mut actor.cache.unsent;
    u.openers.clear();
    let asked = std::mem::take(&mut u.asked);
    if u.on
        && let Some(handle) = actor.cache.cache.handle()
    {
        for (id, reply) in asked {
            let there = handle.holds_unsent(id);
            super::spawn(async move {
                let _ = reply.send(there.await);
            });
        }
    }
    let u = &mut actor.cache.unsent;
    let gates = std::mem::take(&mut u.gates);
    if gates.is_empty() || !u.on {
        return;
    }
    if let Some(handle) = actor.cache.cache.handle() {
        let written = handle.flushed();
        super::spawn(async move {
            written.await;
            drop(gates);
        });
    }
}

// --- what goes --------------------------------------------------------------

/// What of the workspace goes with a sign-out, encrypted rooms included.
fn held(actor: &Actor) -> Unsent {
    let ws = &actor.ws;
    Unsent {
        messages: count(ws.outbox_items().count()),
        drafts: count(ws.drafts().len()),
        files: count(rooms::unfinished_uploads(&actor.rooms).count()),
    }
}

/// `Account.unsent`: at once, or after the saved data was read.
pub(in crate::account) fn ask(actor: &mut Actor, reply: Reply<Unsent>) {
    match opened(actor) {
        None => tell(actor, reply),
        opened => {
            let tx = actor.done_tx.clone();
            tokio::spawn(async move {
                passed(opened).await;
                let _ = tx.send(Done::Room(RoomDone::Unsent { reply }));
            });
        }
    }
}

/// The numbers of now; an error while the disk may hold more than they say.
pub(in crate::account) fn tell(actor: &mut Actor, reply: Reply<Unsent>) {
    let c = &actor.cache;
    let unread = (c.cache.open_failed() || !c.unsent.settled && !c.closed && !c.waiting)
        && signout::has_user(actor)
        && wanted(actor);
    let told = if unread {
        Err(FfiError::Storage {
            failure: StorageFailure::Other,
        })
    } else {
        Ok(held(actor))
    };
    rooms::answer(actor, reply, told);
}

/// The server ended the session of `uid`, whose workspace is about to go:
/// counts what goes with it.
pub(in crate::account) fn count_lost(actor: &mut Actor, uid: &str) {
    let Unsent {
        messages, drafts, ..
    } = held(actor);
    let lost = LostUnsent { messages, drafts };
    let reading = !actor.cache.unsent.settled && actor.cache.in_flight && wanted(actor);
    let u = &mut actor.cache.unsent;
    u.lost = lost;
    u.lost_waits = reading.then(|| uid.to_owned());
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// An open that ended after its user's session: what it found goes too.
pub(super) fn late(actor: &mut Actor, user: &str, result: &Result<Opened, String>) {
    let u = &mut actor.cache.unsent;
    if u.lost_waits.take_if(|w| w == user).is_some()
        && let Ok(o) = result
    {
        u.lost.messages = u.lost.messages.saturating_add(count(o.outbox.len()));
        u.lost.drafts = u.lost.drafts.saturating_add(count(o.drafts.len()));
    }
}

/// `LoginScreen.lost`.
pub(in crate::account) fn lost(actor: &Actor) -> Option<LostUnsent> {
    let ended = matches!(actor.phase, AccountPhase::SignedOut { reason: Some(_) });
    let lost = &actor.cache.unsent.lost;
    (ended && *lost != LostUnsent::default()).then(|| lost.clone())
}

// --- cut uploads ------------------------------------------------------------

/// `Account.take_cut_uploads`.
pub(in crate::account) fn take_cut(actor: &mut Actor, reply: Reply<Vec<CutUpload>>) {
    let cut = std::mem::take(&mut actor.cache.unsent.cut);
    let real_names = rooms::real_names(actor);
    let ws = &actor.ws;
    let real_names = ws.use_real_names(real_names);
    let told = cut
        .into_iter()
        .map(|c| CutUpload {
            room_name: ws
                .room(&c.rid)
                .map(|e| rustket_core::room_list::display_name(ws, e, real_names))
                .map(|n| label(&n, MAX_LABEL))
                .filter(|n| !n.is_empty()),
            // The room may have been encrypted since.
            file: c
                .file
                .filter(|_| room_plaintext_on_disk(ws, &c.rid) == Some(true))
                .map(|f| label(&f, MAX_LABEL)),
            rid: c.rid,
            tmid: c.tmid,
        })
        .collect();
    rooms::answer(actor, reply, Ok(told));
}

#[uniffi::export]
impl Account {
    /// The uploads that the end of an earlier process cut off (waiting,
    /// running or failed then), each told once: a second call does not name
    /// them again. Ask at `AccountNotice.UploadsCut` and once after the
    /// observer is set. Always empty unless the host keeps what is unsent
    /// (`Rustket.set_keep_unsent`). The message of an upload may have been
    /// posted all the same when the process ended just then.
    pub async fn take_cut_uploads(&self) -> Result<Vec<CutUpload>, FfiError> {
        self.ask(|reply| Cmd::Room(RoomCmd::TakeCutUploads { reply }))
            .await
    }

    /// What `logout` or `Rustket.remove_server` would delete now, for a
    /// question before it: messages on their way or failed, rooms and
    /// threads with a draft, unfinished or failed uploads, those of
    /// encrypted rooms too. In every phase; zeros when nobody is signed in.
    /// While the saved data is still being read (after a start) it answers
    /// after that read, at most 2 seconds later; `Storage` when it could not
    /// be read by then or cannot be yet (`Restoring`, `WaitingForSecrets`, a
    /// start in the background) or could not be opened: there may be some. It
    /// changes nothing.
    pub async fn unsent(&self) -> Result<Unsent, FfiError> {
        self.ask(|reply| Cmd::Room(RoomCmd::Unsent { reply })).await
    }
}

#[uniffi::export]
impl Rustket {
    /// Whether what a person has not sent yet outlives the process; off by
    /// default and not saved: call it before `start`, each time. It is read
    /// when an account's saved data is opened.
    ///
    /// On, the messages on their way or failed, the drafts (`Room.draft`)
    /// and the names of unfinished uploads stand in the account's saved data,
    /// never those of an encrypted room (of an upload there only its room).
    /// At the next start the messages are back in their rooms: one that waited
    /// or was on its way as `Waiting`, sent by itself once the rooms are up to
    /// date (looked for first when it may have arrived); one that had failed as
    /// `Failed` (`MessageRow.maybe_sent` when it may have arrived), for
    /// `retry_send` or `discard`. At most the newest 500
    /// messages and 4 MiB of text of an account are kept, and drafts of at
    /// most 32,000 characters and 1 MiB in all. `send` and `retry_send`
    /// answer once the message is on the disk (after at most 2 seconds).
    /// It is written also while the app is suspended.
    ///
    /// Off, nothing of it is written, and what an earlier process kept is
    /// deleted.
    pub fn set_keep_unsent(&self, keep: bool) {
        self.shared.keep_unsent.store(keep, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests;
