//! What a person has not sent yet, kept over the end of the process for a
//! host that asks for it (`Rustket.set_keep_unsent`): the messages on their
//! way or failed (the core's outbox), the drafts (`cache::drafts`) and which
//! uploads were under way; each of the three only where the host says so
//! (`KeepUnsent`), and what it does not keep is deleted at the open.
//!
//! - Written after every batch that changed it, beside the pass's own batch
//!   and, where the host asks for it, also while the account is at rest: an
//!   upload that ends or an answer that comes during a suspension must not be
//!   told as unsent later. For the others ([`rests`]) the suspension writes
//!   everything, nothing is written, read or deleted until the resume, and
//!   its pass writes what changed. A failed write's hold is not waited for by a
//!   send, a suspension or a resume.
//! - A message is on the disk before its request leaves and before the call
//!   that sent it returns ([`gate`], at most [`GATE_WAIT`] on a slow disk).
//! - A message that waited or was on its way comes back waiting, under the
//!   rule of `rooms::sends`; one that failed for good or was left to the person
//!   comes back failed. One that may have arrived is marked so
//!   (`MessageRow.maybe_sent`) and looked for before it is sent again.
//! - Of an encrypted room nothing is written: `outbox::persistable` and
//!   `drafts::room_plaintext_on_disk` decide, asked at every write. An upload
//!   leaves only its room there, without the file's name.
//! - A message whose room went is off the disk and out of the outbox;
//!   `Account.kept_messages` names it on from the workspace's memory
//!   (`Workspace::gone_unsent`). So is one that this process read from the disk
//!   and that was sent or discarded since ([`Read`]).

use std::collections::{HashMap, HashSet};
use std::sync::PoisonError;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

use futures::FutureExt;
use futures::future::{BoxFuture, Shared};
use rocketchat::RcDate;
use rustket_core::cache::drafts::room_plaintext_on_disk;
use rustket_core::cache::outbox::persistable;
use rustket_core::cache::{Batch, CacheHandle, CachedDraft, Opened, OutboxEntry};
use rustket_core::timeline::{DeliveryState, TimelineItem, WaitFor};
use rustket_core::workspace::GoneUnsent;
use tokio::sync::oneshot;
use tokio::time::Instant;

use super::super::actor::{Actor, Cmd, Done, Reply};
use super::super::rooms::quick::Answers;
use super::super::rooms::{self, RoomCmd, RoomDone};
use super::super::{Account, lifecycle, signout};
use super::HOLD_FIRST;
use crate::Rustket;
use crate::dto::account::{
    AccountNotice, AccountPhase, KeepUnsent, KeptMessage, LostUnsent, Unsent,
};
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

/// The app's [`KeepUnsent`], read and set from any thread.
#[derive(Default)]
pub(crate) struct Choice(AtomicU8);

impl Choice {
    const MESSAGES: u8 = 1;
    const DRAFTS: u8 = 2;
    const UPLOADS: u8 = 4;
    const WHILE_SUSPENDED: u8 = 8;

    pub(crate) fn set(&self, keep: KeepUnsent) {
        let bit = |on: bool, bit: u8| if on { bit } else { 0 };
        let bits = bit(keep.messages, Self::MESSAGES)
            | bit(keep.drafts, Self::DRAFTS)
            | bit(keep.uploads, Self::UPLOADS)
            | bit(keep.while_suspended, Self::WHILE_SUSPENDED);
        self.0.store(bits, Ordering::SeqCst);
    }

    fn get(&self) -> KeepUnsent {
        let bits = self.0.load(Ordering::SeqCst);
        KeepUnsent {
            messages: bits & Self::MESSAGES != 0,
            drafts: bits & Self::DRAFTS != 0,
            uploads: bits & Self::UPLOADS != 0,
            while_suspended: bits & Self::WHILE_SUSPENDED != 0,
        }
    }
}

/// The ids of the messages on the disk, read once.
type Ids = Shared<BoxFuture<'static, HashSet<String>>>;

/// A call of `Account.kept_messages`.
pub(crate) struct KeptAsk {
    reply: Reply<Vec<KeptMessage>>,
    /// When it is answered at the latest.
    until: Instant,
    /// `None`: the disk is still to be asked.
    ids: Option<HashSet<String>>,
}

/// What `Account.kept_messages` names, as the last state counted it: kept in
/// `AccountShared` over a restart of the actor.
#[derive(Default)]
pub(crate) struct Named {
    /// `AccountSnapshot.kept_revision`.
    revision: u64,
    /// How the message stands, by its id.
    ids: HashMap<String, Standing>,
    /// A question was answered `Storage` since, or the saved data was read.
    again: bool,
    /// Whose session the messages of `gone` are of.
    user: Option<String>,
    gone: Vec<GoneUnsent>,
    read: Option<Read>,
}

/// What a host is told of a named message that the state counts.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Standing {
    /// On its way, or it goes out by itself.
    Pending,
    /// Left to the person: its row says `Delivery::Failed`.
    Failed,
    /// Its room went.
    Gone,
}

impl Standing {
    fn of(message: &TimelineItem) -> Self {
        if message.needs_user() {
            Self::Failed
        } else {
            Self::Pending
        }
    }
}

/// The messages that the first read of a session found on the disk, by which a
/// host tells one that was sent since from one the disk never held.
struct Read {
    user: String,
    messages: Vec<ReadMessage>,
}

#[derive(Clone)]
struct ReadMessage {
    ts: Option<RcDate>,
    rid: String,
    tmid: Option<String>,
    id: String,
}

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
    /// What the host asked for when the saved data was opened.
    on: KeepUnsent,
    /// The messages on the disk.
    written: Vec<Written>,
    /// The uploads on the disk.
    written_cuts: Vec<Cut>,
    /// Written at the next look also without a change.
    dirty: bool,
    /// Something may have changed at rest: the resume writes, past a hold.
    owed: bool,
    /// The messages the last suspension left on the disk ([`rests_soon`]), or
    /// an open that ended after it found there.
    at_rest: Option<Ids>,
    /// Calls that wait for the ids on the disk.
    listing: Vec<KeptAsk>,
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

    /// The saved data goes; what a sign-out dropped stays to be told, and who
    /// asked has an answer.
    pub(super) fn purged(&mut self) {
        let old = std::mem::take(self);
        self.lost = old.lost;
        self.lost_waits = old.lost_waits;
        // Answered all the same.
        self.listing = old.listing;
    }
}

/// The host's choice (`Rustket.set_keep_unsent`).
pub(in crate::account) fn wanted(actor: &Actor) -> KeepUnsent {
    actor
        .with_app(|app| app.keep_unsent.get())
        .unwrap_or_default()
}

/// Whether the account is at rest and what is unsent rests with it: not
/// written, read or deleted until the resume.
pub(super) fn rests(actor: &Actor) -> bool {
    let also_then = actor.cache.unsent.on.while_suspended || wanted(actor).while_suspended;
    lifecycle::at_rest(actor) && !also_then
}

/// Whether the saved data of the signed-in user is still to be read, and the
/// host keeps `what`.
fn opening(actor: &Actor, what: impl Fn(&KeepUnsent) -> bool) -> bool {
    to_open(actor) && what(&wanted(actor))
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

/// Ends once the messages this batch changed are on the disk; `None` when
/// none are kept or written now. Wait for it with [`passed`].
pub(in crate::account) fn gate(actor: &mut Actor) -> Option<oneshot::Receiver<()>> {
    let kept = actor.cache.unsent.on.messages && actor.cache.cache.is_open() && !rests(actor);
    if !kept && !opening(actor, |k| k.messages) {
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

/// Ends once the saved data was read; `None` when nobody has to wait, or the
/// host does not keep `what`.
pub(in crate::account) fn opened(
    actor: &mut Actor,
    what: impl Fn(&KeepUnsent) -> bool,
) -> Option<oneshot::Receiver<()>> {
    if !opening(actor, what) {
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

/// Saved data that could not be opened is tried again: who asks waits for it
/// as after a start.
pub(super) fn unsettled(actor: &mut Actor) {
    actor.cache.unsent.settled = false;
}

/// Gives back what an earlier process left, and deletes what the host does not
/// keep.
pub(super) fn restore(
    actor: &mut Actor,
    outbox: Vec<OutboxEntry>,
    drafts: Vec<CachedDraft>,
    cuts: &[String],
) {
    let keep = wanted(actor);
    actor.cache.unsent.on = keep;
    let gone = Batch {
        outbox: (!keep.messages && !outbox.is_empty()).then(Vec::new),
        drafts: (!keep.drafts && !drafts.is_empty()).then(Vec::new),
        ..Batch::default()
    };
    if !gone.is_empty() {
        let gone = Batch {
            scrub: true,
            ..gone
        };
        // An open that ended at rest: with the first pass after it.
        if rests(actor) {
            super::hold(actor, gone);
        } else {
            actor.cache.cache.write(gone);
        }
    }
    if keep.messages {
        restore_messages(actor, outbox);
    }
    if keep.drafts {
        let c = &mut actor.cache;
        c.cache.restore_drafts(&mut actor.ws, drafts);
    }
    if !keep.uploads {
        // The read took them off the disk.
        return;
    }
    let mut cut: Vec<Cut> = cuts.iter().filter_map(|c| Cut::from_json(c)).collect();
    let over = cut.len().saturating_sub(MAX_CUT);
    cut.drain(..over);
    let u = &mut actor.cache.unsent;
    u.cut = cut;
    if !u.cut.is_empty() {
        actor.shared.notice(AccountNotice::UploadsCut);
    }
}

fn restore_messages(actor: &mut Actor, outbox: Vec<OutboxEntry>) {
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
    if rests(actor) {
        // The open ended at rest: nothing is read until the resume.
        let u = &mut actor.cache.unsent;
        let ids: HashSet<String> = u.written.iter().map(|w| w.id.clone()).collect();
        u.at_rest = Some(futures::future::ready(ids).boxed().shared());
    }
    let found = outbox.len();
    let mut left = Bounds::default();
    let mut kept: Vec<OutboxEntry> = outbox
        .into_iter()
        .rev()
        .filter(|e| e.message.id.len() <= MAX_ID_LEN && left.takes(&e.message.msg))
        .collect();
    kept.reverse();
    tracing::debug!(server = %actor.sid, found, kept = kept.len(), "unsent messages found");
    remember_read(actor, &kept);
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
    if rustket_core::cache::account::live(&actor.ws) {
        rooms_known(actor);
    }
}

/// The first read of a session: one after a restart of the actor finds what
/// this process wrote, and no longer what was sent since.
fn remember_read(actor: &Actor, kept: &[OutboxEntry]) {
    let Some(user) = named_user(actor) else {
        return;
    };
    let mut named = actor.shared.named();
    if named.read.as_ref().is_some_and(|r| r.user == user) {
        return;
    }
    named.again |= !kept.is_empty();
    let messages = kept.iter().map(|e| ReadMessage {
        ts: e.message.ts,
        rid: e.message.rid.clone(),
        tmid: e.message.tmid.clone(),
        id: e.message.id.clone(),
    });
    named.read = Some(Read {
        user,
        messages: messages.collect(),
    });
}

/// The server's rooms are in: a message read from the disk whose room is not
/// among them goes as one whose room went.
pub(in crate::account) fn rooms_known(actor: &mut Actor) {
    actor.ws.drop_unsent_of_unknown_rooms();
}

/// A restarted actor goes on with the session of `uid`: the messages whose
/// rooms went are named on.
pub(in crate::account) fn session_goes_on(actor: &mut Actor, uid: &str) {
    let named = actor.shared.named();
    let ours = named.user.as_deref() == Some(uid);
    let gone = if ours { named.gone.clone() } else { Vec::new() };
    drop(named);
    actor.ws.restore_gone_unsent(gone);
}

/// The session a restarted actor was to go on with is over: nothing of it is
/// named any more.
pub(in crate::account) fn session_ended(actor: &mut Actor) {
    actor.ws.restore_gone_unsent(Vec::new());
    forget_read(actor);
}

/// The session ends with its saved data.
pub(super) fn forget_read(actor: &Actor) {
    actor.shared.named().read = None;
}

/// Whose messages are named: the signed-in user's, or the one's whose session
/// is about to go on.
fn named_user(actor: &Actor) -> Option<String> {
    let user = actor.credentials.as_ref().map(|c| c.user_id.clone());
    user.or_else(|| actor.restore.user().map(str::to_owned))
}

/// `AccountSnapshot.kept_revision` for the state about to be published. Reads
/// the outbox once; no disk.
pub(in crate::account) fn kept_revision(actor: &Actor) -> u64 {
    // Asked before the lock: it may drop the app's last reference.
    let unread = is_unread(actor, |k| k.messages);
    let mut named = actor.shared.named();
    // Nothing is named now: the question is answered `Storage`.
    if unread {
        return named.revision;
    }
    let ws = &actor.ws;
    let now = || {
        let pending = ws.outbox_items().map(|i| (&i.message.id, Standing::of(i)));
        pending.chain(ws.gone_unsent().iter().map(|g| (&g.id, Standing::Gone)))
    };
    let same = now().count() == named.ids.len()
        && now().all(|(id, standing)| named.ids.get(id) == Some(&standing));
    if !same {
        named.ids = now().map(|(id, standing)| (id.clone(), standing)).collect();
        named.gone = ws.gone_unsent().to_vec();
        named.user = named_user(actor);
    }
    if !same || named.again {
        named.again = false;
        named.revision += 1;
    }
    named.revision
}

impl super::super::AccountShared {
    /// A leaf lock: the actor compares and copies ids under it.
    fn named(&self) -> std::sync::MutexGuard<'_, Named> {
        self.named.lock().unwrap_or_else(PoisonError::into_inner)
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
/// write holds the writes. The first failure is mended at once, and what
/// changed at rest is written by the resume's pass.
pub(super) fn pass(actor: &mut Actor, rewrote: bool, may_write: bool) {
    let first = rewrote && actor.cache.hold.step == Some(HOLD_FIRST);
    let resting = rests(actor);
    let u = &mut actor.cache.unsent;
    u.dirty |= rewrote;
    if may_write || first || resting || u.owed || !u.gates.is_empty() {
        write(actor);
    }
}

/// Queues what changed since the last write, in one transaction: a text that
/// turns from a draft into a message is never both or neither. Nothing while
/// it [`rests`].
pub(super) fn write(actor: &mut Actor) {
    let on = actor.cache.unsent.on;
    if !on.any() || !actor.cache.cache.is_open() {
        return;
    }
    let resting = rests(actor);
    let u = &mut actor.cache.unsent;
    u.owed = resting;
    if resting {
        return;
    }
    u.at_rest = None;
    let mut batch = Batch::default();
    let dirty = std::mem::take(&mut u.dirty);
    if on.messages {
        messages(actor, dirty, &mut batch);
    }
    if on.uploads {
        uploads(actor, dirty, &mut batch);
    }
    let c = &mut actor.cache;
    if on.drafts {
        c.cache.collect_drafts(&actor.ws, &mut batch);
    }
    c.cache.write(batch);
}

/// The suspension is about to be answered and wrote its last batch: which
/// messages stand on the disk is read now, for a host that asks at rest.
pub(super) fn rests_soon(actor: &mut Actor, handle: &CacheHandle) {
    let u = &mut actor.cache.unsent;
    if u.on.messages && !u.on.while_suspended {
        u.at_rest = Some(handle.unsent_ids().boxed().shared());
    }
}

/// Whether the account is suspended with unsent work of the person's that the
/// host keeps, before the saved data was opened: it cannot be written.
pub(in crate::account) fn is_unwritten(actor: &Actor) -> bool {
    let keep = wanted(actor);
    let Unsent {
        messages,
        drafts,
        files,
    } = held(actor);
    let any = keep.messages && messages > 0 || keep.drafts && drafts > 0;
    (any || keep.uploads && files > 0) && !actor.cache.unsent.settled && !actor.cache.closed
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
    if opening(actor, |k| k.any()) {
        return;
    }
    let resting = rests(actor);
    let u = &mut actor.cache.unsent;
    u.openers.clear();
    let asked = std::mem::take(&mut u.asked);
    let listing = std::mem::take(&mut u.listing);
    if !listing.is_empty() {
        let ids = if resting {
            u.at_rest.clone()
        } else {
            let handle = actor.cache.cache.handle().filter(|_| u.on.messages);
            handle.map(|h| h.unsent_ids().boxed().shared())
        };
        for ask in listing {
            let (tx, ids) = (actor.done_tx.clone(), ids.clone());
            super::spawn(async move {
                let ids = match ids {
                    Some(ids) => tokio::time::timeout_at(ask.until, ids).await,
                    None => Ok(HashSet::new()),
                };
                // Not known in time: not said to be there.
                let ids = Some(ids.unwrap_or_default());
                let ask = KeptAsk { ids, ..ask };
                let _ = tx.send(Done::Room(RoomDone::Kept(ask)));
            });
        }
    }
    let u = &mut actor.cache.unsent;
    if u.on.messages
        && !resting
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
    if gates.is_empty() || !u.on.messages {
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
    match opened(actor, |k| k.any()) {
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
    let told = if is_unread(actor, |k| k.any()) {
        Err(unread())
    } else {
        Ok(held(actor))
    };
    rooms::answer(actor, reply, told);
}

/// Whether the disk may hold more of `what` the host keeps than is known.
fn is_unread(actor: &Actor, what: impl Fn(&KeepUnsent) -> bool) -> bool {
    let c = &actor.cache;
    (c.cache.open_failed() || !c.unsent.settled && !c.closed && !c.waiting)
        && signout::has_user(actor)
        && what(&wanted(actor))
}

fn unread() -> FfiError {
    FfiError::Storage {
        failure: StorageFailure::Other,
    }
}

/// `Account.kept_messages`: as [`ask`], and then what the disk holds.
pub(in crate::account) fn ask_kept(actor: &mut Actor, reply: Reply<Vec<KeptMessage>>) {
    let ask = KeptAsk {
        reply,
        until: Instant::now() + GATE_WAIT,
        ids: None,
    };
    match opened(actor, |k| k.messages) {
        None => tell_kept(actor, ask),
        opened => {
            let tx = actor.done_tx.clone();
            tokio::spawn(async move {
                passed(opened).await;
                let _ = tx.send(Done::Room(RoomDone::Kept(ask)));
            });
        }
    }
}

/// The messages of now, with what the disk said of them ([`after_pass`]).
pub(in crate::account) fn tell_kept(actor: &mut Actor, ask: KeptAsk) {
    let KeptAsk { reply, until, ids } = ask;
    if is_unread(actor, |k| k.messages) {
        actor.shared.named().again = true;
        return rooms::answer(actor, reply, Err(unread()));
    }
    let Some(on_disk) = ids else {
        let ids = None;
        let listing = &mut actor.cache.unsent.listing;
        return listing.push(KeptAsk { reply, until, ids });
    };
    let pending = actor.ws.outbox_items().map(|i| {
        let m = &i.message;
        let told = KeptMessage {
            rid: m.rid.clone(),
            id: m.id.clone(),
            on_disk: on_disk.contains(&m.id),
            room_gone: false,
            room_name: None,
            settled: false,
            tmid: m.tmid.clone(),
            failed: Standing::of(i) == Standing::Failed,
        };
        (m.ts, told)
    });
    let gone = actor.ws.gone_unsent().iter().map(|g| {
        let name = g.room_name.as_deref().map(|n| label(n, MAX_LABEL));
        let told = KeptMessage {
            rid: g.rid.to_string(),
            id: g.id.clone(),
            on_disk: false,
            room_gone: true,
            room_name: name.filter(|n| !n.is_empty()),
            settled: false,
            tmid: g.tmid.clone(),
            failed: false,
        };
        (g.ts, told)
    });
    let mut told: Vec<_> = pending.chain(gone).collect();
    let there: HashSet<String> = told.iter().map(|(_, m)| m.id.clone()).collect();
    let user = named_user(actor);
    let read = match &actor.shared.named().read {
        Some(r) if user.as_deref() == Some(r.user.as_str()) => r.messages.clone(),
        _ => Vec::new(),
    };
    let settled = read.into_iter().filter(|m| !there.contains(&m.id));
    told.extend(settled.map(|m| {
        let told = KeptMessage {
            rid: m.rid,
            id: m.id,
            on_disk: false,
            room_gone: false,
            room_name: None,
            settled: true,
            tmid: m.tmid,
            failed: false,
        };
        (m.ts, told)
    }));
    told.sort_by(|(a, m), (b, n)| (a, &m.id).cmp(&(b, &n.id)));
    let told = told.into_iter().map(|(_, m)| m).collect();
    rooms::answer(actor, reply, Ok(told));
}

/// The server ended the session of `uid`, whose workspace is about to go:
/// counts what goes with it.
pub(in crate::account) fn count_lost(actor: &mut Actor, uid: &str) {
    let Unsent {
        messages, drafts, ..
    } = held(actor);
    let lost = LostUnsent { messages, drafts };
    let reading = !actor.cache.unsent.settled && actor.cache.in_flight && wanted(actor).any();
    let u = &mut actor.cache.unsent;
    u.lost = lost;
    u.lost_waits = reading.then(|| uid.to_owned());
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// An open that ended after its user's session: what it found goes too.
pub(super) fn late(actor: &mut Actor, user: &str, result: &Result<Opened, String>) {
    let keep = wanted(actor);
    let u = &mut actor.cache.unsent;
    if u.lost_waits.take_if(|w| w == user).is_some()
        && let Ok(o) = result
    {
        if keep.messages {
            u.lost.messages = u.lost.messages.saturating_add(count(o.outbox.len()));
        }
        if keep.drafts {
            u.lost.drafts = u.lost.drafts.saturating_add(count(o.drafts.len()));
        }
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
    /// observer is set. Always empty unless the host keeps them
    /// (`KeepUnsent.uploads`). The message of an upload may have been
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

    /// Every message of the person's that the server has not confirmed, in
    /// all rooms, encrypted ones too: on its way, waiting or failed, in the
    /// order of writing, ids only. One whose room went is named on
    /// (`KeptMessage.room_gone`, the newest 500), until the server has it, the
    /// session or the process ends. One that this process read from the saved
    /// data is named on after it was sent or discarded too
    /// (`KeptMessage.settled`). One that was named and is not any more was sent
    /// or discarded, unless the session ended or another user signed in: the
    /// list is empty then, and `state()` read after this call says it already
    /// (`phase`, `me`; `LoginScreen.lost`). One that no answer names was never
    /// in the saved data.
    ///
    /// `AccountSnapshot.kept_revision` says when to ask again: when it is
    /// higher than it was in the `state()` read before this call. Not than after
    /// it: the answer may be older than the state published last. By the time a
    /// `room_gone` is told, the room list published last is without the room.
    ///
    /// After a start it answers once the saved data was read, at most 2
    /// seconds later, with `Storage` where `unsent` has it. It changes
    /// nothing.
    pub async fn kept_messages(&self) -> Result<Vec<KeptMessage>, FfiError> {
        self.ask(|reply| Cmd::Room(RoomCmd::KeptMessages { reply }))
            .await
    }
}

/// An id for `SendOptions.id`, as the core makes them for messages.
#[uniffi::export]
pub fn new_message_id() -> String {
    rocketchat::ids::random_id()
}

#[uniffi::export]
impl Rustket {
    /// What of a person's unsent work outlives the process (`KeepUnsent`);
    /// nothing by default, and not saved: call it before `start`, each time. It
    /// is read when an account's saved data is opened.
    ///
    /// The messages on their way or failed, the drafts (`Room.draft`)
    /// and the names of unfinished uploads stand in the account's saved data,
    /// never those of an encrypted room (of an upload there only its room).
    /// At the next start the messages are back in their rooms: one that waited
    /// or was on its way as `Waiting`, sent by itself once the rooms are up to
    /// date (looked for first when it may have arrived); one that had failed as
    /// `Failed` (`MessageRow.maybe_sent` when it may have arrived), for
    /// `retry_send` or `discard`. At most the newest 500
    /// messages and 4 MiB of text of an account are kept, and drafts of at
    /// most 32,000 characters and 1 MiB in all. `send` and `retry_send`
    /// answer once the message is on the disk (after at most 2 seconds; at
    /// once while the app is suspended and nothing is written then).
    ///
    /// Of what is not kept nothing is written, and what an earlier process
    /// kept is deleted.
    pub fn set_keep_unsent(&self, keep: KeepUnsent) {
        self.shared.keep_unsent.set(keep);
    }
}

#[cfg(test)]
mod tests;
