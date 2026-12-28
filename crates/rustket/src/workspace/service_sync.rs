//! Syncs the account's blobs (flags, and the keys later features add) with
//! its hidden service room (`rocketchat::models::service_room`,
//! [`rustket_core::service_sync`]).
//!
//! Every synced key has a [`BlobSync`]: edits go into a pending overlay that
//! the workspace shows at once and the app persists in the config, so
//! offline edits survive a restart. While live, a key's overlay is due
//! [`COALESCE`] after its last edit. The server's keys are then written
//! together ([`take_parts`], [`push_task`]): one [`rustket_core::service_sync::push_all`]
//! over [`ServiceStore`] reads the room's `customFields`, merges every key
//! that has pending entries, writes the whole object and reads again, at
//! most [`PUSH_ATTEMPTS`] times. Pushes of one server hold its lock
//! ([`Shared`]) and remember what they wrote, so a push never starts from
//! fields older than this client's own last write. The first push creates
//! the room (a deterministic name, so a second device racing gets a
//! duplicate-name error and finds it; a random one when a room that is not
//! ours holds that name) and binds it to the account
//! (`ServiceBinding`: a room is only trusted when the user's own preferences
//! name it); hiding it is a flags duty (`super::flags`).
//!
//! An overlay shrinks only when the workspace's blob, which comes from the
//! subscriptions (the server copies the fields into them and notifies them
//! live), holds an entry at least as new: a push's own read does not prune
//! it, so an edit never flickers back while the echo is on its way. Another
//! device that read before this one's write and wrote after its last read
//! drops entries silently; written entries are therefore watched for
//! [`VERIFY_AFTER`] and written again when the subscriptions stop showing
//! them.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use iced::Task;
use rocketchat::models::{
    FLAGS_KEY, LATER_KEY, MENTION_GROUPS_KEY, REMINDERS_KEY, Room, ServiceBinding, ServiceFields,
    ServiceVerdict, service_room_name,
};
use rocketchat::{Error, RestClient};
use rustket_core::flags::{FlagBlob, FlagStore};
use rustket_core::later::LaterBlob;
use rustket_core::mention_groups::MentionGroupBlob;
use rustket_core::reminders::ReminderBlob;
use rustket_core::service_sync::{
    self as core, EditBlob, FieldsStore, KeyCheck, LastWrite, Part, Remembering, SyncBlob,
};
use rustket_core::workspace::ConnectionState;
use rustket_core::{Dirty, Workspace};
use serde_json::Value;

use crate::error::Failure;
use crate::session::SessionHandle;

/// Edits within this time go out in one write (a push makes one
/// `groups.setCustomFields` and one `subscriptions.getOne` call, each rate
/// limited per IP and route, by default to 10 a minute). The overlay shows
/// and persists edits at once, so waiting costs nothing.
pub const COALESCE: Duration = Duration::from_secs(5);
/// Minimum time between the starts of two pushes of a server: steady
/// edits (triaging Later item by item) stay well under both routes'
/// limits, and every device gets the whole fields object less often.
pub const PUSH_SPACING: Duration = Duration::from_secs(20);
/// Read-merge-write rounds of one push before it counts as a conflict.
pub const PUSH_ATTEMPTS: usize = 4;
/// How long written entries are watched for being dropped by another
/// device's write.
pub const VERIFY_AFTER: Duration = Duration::from_secs(30);
/// Names tried for a new service room: the known one, which another room may
/// hold, then random ones.
const NAME_ATTEMPTS: u32 = 3;
/// Rooms of the binding looked up when the known name is taken.
const BOUND_LOOKUPS: usize = 5;
/// Tries of a push whose failure is not recognised before giving up.
const MAX_OTHER_FAILURES: u32 = 3;
/// Pause after a rate-limit response without a reset time.
pub(super) const RATE_LIMIT_PAUSE: Duration = Duration::from_secs(10);
pub(super) const MAX_PAUSE: Duration = Duration::from_secs(300);

/// Wait after `failures` (1-based) failed pushes: 2 s, doubling, at most
/// 5 min.
pub(super) fn retry_delay(failures: u32) -> Duration {
    let secs = 2u64.saturating_mul(1 << failures.saturating_sub(1).min(8));
    Duration::from_secs(secs.min(300))
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// The service room as a [`FieldsStore`]: the primary room, plus the user's
/// other service rooms (two devices created one each), whose blobs are
/// read and so folded into the primary on the next write.
///
/// Reads cost no `rooms.info` (rate limited per IP and route, and shared
/// with other screens): the first read of a room uses the fields its
/// subscription showed when the push started ([`Self::with_seeds`]) unless
/// they predate this client's last write ([`Remembering`]), later ones
/// `subscriptions.getOne`, which the server updates together with the room.
pub struct ServiceStore {
    rest: RestClient,
    uid: String,
    rid: Option<String>,
    extra: Vec<String>,
    /// Fields known without a request, by room: the primary's is used once,
    /// the others' for every read (only the primary is ever written).
    seeds: HashMap<String, ServiceFields>,
    /// The primary's fields as last read: keys this version does not know
    /// are written back.
    fields: Option<ServiceFields>,
    /// The account's binding as the workspace knew it when the push started.
    binding: ServiceBinding,
    /// The rooms were checked against the account's current binding.
    vetted: bool,
    /// What this client last wrote to the server's service fields.
    last: LastWrite,
    /// The synced keys, to tell whether a seed shows `last`.
    keys: Vec<KeyCheck>,
    /// What a push before this one may have left on the server.
    unbound: Arc<std::sync::Mutex<Unbound>>,
}

/// A room this client made, or may have made, that the account's binding does
/// not name: the next push takes it up instead of making another one. Kept
/// in memory only.
#[derive(Debug, Default)]
struct Unbound {
    /// The account the rest belongs to.
    uid: String,
    /// A room that could be neither bound nor deleted.
    rid: Option<String>,
    /// The random name this client tried last. Nobody else knew it before, so
    /// a room of the account that holds it is this client's: the answer to
    /// its creation was lost.
    name: Option<String>,
}

impl ServiceStore {
    /// `rooms`: the user's service rooms, primary first (none yet: the first
    /// write creates one).
    pub fn new(rest: RestClient, uid: impl Into<String>, rooms: &[String]) -> Self {
        Self {
            rest,
            uid: uid.into(),
            rid: rooms.first().cloned(),
            extra: rooms.iter().skip(1).cloned().collect(),
            seeds: HashMap::new(),
            fields: None,
            binding: ServiceBinding::default(),
            vetted: false,
            last: LastWrite::default(),
            unbound: Arc::default(),
            keys: key_checks(),
        }
    }

    /// The account's binding as the workspace shows it. Rooms it names are
    /// used as they are; any other is checked against a fresh `/me` first.
    pub fn with_binding(mut self, binding: ServiceBinding) -> Self {
        self.binding = binding;
        self
    }

    /// Fields the subscriptions currently show for some of the rooms.
    pub fn with_seeds(mut self, seeds: impl IntoIterator<Item = (String, ServiceFields)>) -> Self {
        self.seeds.extend(seeds);
        self
    }

    fn with_unbound(mut self, unbound: Arc<std::sync::Mutex<Unbound>>) -> Self {
        self.unbound = unbound;
        self
    }

    /// What is known of an unbound room of this account. Locked only for
    /// `f`'s own short work.
    fn unbound<T>(&self, f: impl FnOnce(&mut Unbound) -> T) -> T {
        let mut u = self
            .unbound
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if u.uid != self.uid {
            *u = Unbound {
                uid: self.uid.clone(),
                ..Unbound::default()
            };
        }
        f(&mut u)
    }

    /// The primary room (after a write: also one it created or found).
    pub fn rid(&self) -> Option<&str> {
        self.rid.as_deref()
    }

    fn adopt(&mut self, room: &Room) {
        self.rid = Some(room.id.clone());
        self.fields = room.service_fields();
    }

    /// Checks rooms the workspace's binding does not name, once per store,
    /// before anything is read from them. They are rooms from before
    /// bindings existed (the account has none: they are bound now) or rooms
    /// bound since the workspace last read `/me`; a room the account's
    /// current binding does not name is dropped.
    async fn vet(&mut self) -> Result<(), Error> {
        if self.vetted {
            return Ok(());
        }
        let rids: Vec<String> = self.rid.iter().chain(&self.extra).cloned().collect();
        if rids.iter().any(|r| !self.binding.contains(r)) {
            let fresh = self.rest.read_service_binding().await?;
            if fresh.is_empty() {
                self.binding = self.rest.bind_service_rooms(&rids).await?;
                tracing::debug!(rooms = rids.len(), "service sync: service rooms bound");
            } else {
                if self.rid.as_ref().is_some_and(|r| !fresh.contains(r)) {
                    tracing::warn!("service sync: the service room is not bound to the account");
                    self.rid = None;
                    self.fields = None;
                }
                self.extra.retain(|r| fresh.contains(r));
                self.seeds.retain(|r, _| fresh.contains(r));
                if self.rid.is_none() && !self.extra.is_empty() {
                    self.rid = Some(self.extra.remove(0));
                }
                self.binding = fresh;
            }
        }
        self.vetted = true;
        Ok(())
    }

    /// Creates the service room holding `values`, or finds the one another
    /// device just created. A found room is not written: the caller's next
    /// read shows what it holds.
    async fn create(&mut self, values: &[(&'static str, Value)]) -> Result<(), Error> {
        let mut fields = ServiceFields::new(&self.uid);
        for (key, value) in values {
            fields.set(key, value.clone());
        }
        if self.take_up_unbound().await? {
            return Ok(());
        }
        for attempt in 0..NAME_ATTEMPTS {
            let kept = (attempt == 1)
                .then(|| self.unbound(|u| u.name.clone()))
                .flatten();
            // Tried by an earlier push: a room of that name is ours.
            let tried = kept.is_some();
            let name = kept.unwrap_or_else(|| service_room_name(&self.uid, attempt));
            if attempt > 0 {
                self.unbound(|u| u.name = Some(name.clone()));
            }
            match self.rest.create_service_room(&name, &fields).await {
                Ok(room) => {
                    tracing::debug!(rid = %room.id, "service sync: service room created");
                    let bound = self
                        .rest
                        .bind_service_rooms(std::slice::from_ref(&room.id))
                        .await;
                    match bound {
                        Ok(binding) => {
                            self.binding = binding;
                            self.unbound(|u| *u = Unbound::default());
                        }
                        Err(e) => {
                            // Unbound it would never be trusted and would
                            // keep its name taken.
                            if let Err(e) = self.rest.rooms_delete(&room.id).await {
                                tracing::warn!(rid = %room.id, error = %e, "service sync: unbound room kept");
                                self.unbound(|u| u.rid = Some(room.id.clone()));
                            }
                            return Err(e);
                        }
                    }
                    self.adopt(&room);
                    self.last = match &self.fields {
                        Some(f) => LastWrite::Wrote {
                            rid: room.id.clone(),
                            fields: f.clone(),
                        },
                        None => LastWrite::Unknown,
                    };
                    return Ok(());
                }
                Err(e) if e.is_duplicate_room_name() => {
                    // Whoever took the name first: only the account's binding
                    // says whose room it is.
                    let found = self.rest.rooms_info_by_name(&name).await;
                    let fresh = self.rest.read_service_binding().await?;
                    match name_holder(&found, &self.uid, &fresh, tried) {
                        NameHolder::Service => {
                            let room = found?;
                            tracing::debug!(rid = %room.id, "service sync: service room found");
                            self.binding = if fresh.contains(&room.id) {
                                fresh
                            } else {
                                self.rest
                                    .bind_service_rooms(std::slice::from_ref(&room.id))
                                    .await?
                            };
                            self.adopt(&room);
                            self.unbound(|u| *u = Unbound::default());
                            return Ok(());
                        }
                        NameHolder::Other => {
                            tracing::debug!("service sync: another room holds the name");
                            if self.find_bound(fresh).await? {
                                return Ok(());
                            }
                        }
                        NameHolder::Stop => {
                            tracing::warn!("service sync: the room holding the name is unreadable");
                            return Err(lost_marker());
                        }
                        NameHolder::Failed => {
                            return Err(found.err().unwrap_or_else(lost_marker));
                        }
                    }
                }
                Err(e) => return Err(e),
            }
        }
        Err(Error::Protocol("no free name for the service room".into()))
    }

    /// Binds and adopts the room an earlier push could neither bind nor
    /// delete. Fails while that cannot be done: another room would only be
    /// left behind as well.
    async fn take_up_unbound(&mut self) -> Result<bool, Error> {
        let Some(rid) = self.unbound(|u| u.rid.clone()) else {
            return Ok(false);
        };
        let room = match self.rest.rooms_info(&rid).await {
            Ok(room) if room.is_service_room_of(&self.uid) => Some(room),
            Ok(_) => None,
            Err(e) if is_no_room(&e) => None,
            Err(e) => return Err(e),
        };
        if let Some(room) = &room {
            self.binding = self
                .rest
                .bind_service_rooms(std::slice::from_ref(&rid))
                .await?;
            tracing::debug!(%rid, "service sync: room of an earlier push bound");
            self.adopt(room);
        }
        self.unbound(|u| u.rid = None);
        Ok(room.is_some())
    }

    /// Adopts a service room `binding` names that this device does not know
    /// yet: another device made it under a name of its own because the first
    /// one was taken. The newest [`BOUND_LOOKUPS`] entries are looked up by id.
    async fn find_bound(&mut self, binding: ServiceBinding) -> Result<bool, Error> {
        for rid in binding.rids().iter().rev().take(BOUND_LOOKUPS) {
            let found = self.rest.rooms_info(rid).await;
            // The binding names this id: only the server's word that there is
            // no such room says that it is not ours. One the gate refused is.
            match &found {
                Err(Error::Refused) => return Err(lost_marker()),
                Err(e) if is_no_room(e) => continue,
                _ => {}
            }
            match name_holder(&found, &self.uid, &binding, false) {
                NameHolder::Service => {
                    let room = found?;
                    tracing::debug!(rid = %room.id, "service sync: bound service room found");
                    self.binding = binding;
                    self.adopt(&room);
                    return Ok(true);
                }
                NameHolder::Other => {}
                NameHolder::Stop => return Err(lost_marker()),
                NameHolder::Failed => return Err(found.err().unwrap_or_else(lost_marker)),
            }
        }
        Ok(false)
    }

    /// Adds the fields of the other service rooms to `copies` (their seeds,
    /// else `subscriptions.getOne`); one that cannot be read is left out.
    async fn read_extra(&mut self, copies: &mut Vec<ServiceFields>) -> Result<(), Error> {
        for rid in &self.extra {
            if let Some(f) = self.seeds.get(rid) {
                copies.push(f.clone());
                continue;
            }
            match self.rest.read_service_subscription(rid).await {
                Ok(f) => {
                    if let Some(f) = f.flatten() {
                        copies.push(f.clone());
                        self.seeds.insert(rid.clone(), f);
                    }
                }
                Err(e) if e.is_transient() => return Err(e),
                Err(e) => {
                    tracing::debug!(%rid, error = %e, "service sync: extra service room unreadable")
                }
            }
        }
        Ok(())
    }
}

/// The recovery's read ([`core::recover_locked`]): only rooms the binding
/// the store was given names (nothing is bound or looked up), the primary
/// through [`RestClient::read_service_fields_for_recovery`], kept only when
/// its subscription has the shape of the account's own service room and its
/// marker names the account; the other rooms from the server as a push
/// reads them (the store has no seeds: a recovery never starts from the
/// workspace's copies).
impl core::Recovering for ServiceStore {
    async fn read_for_recovery(&mut self) -> Result<Option<Vec<ServiceFields>>, Error> {
        let Some(rid) = self.rid.clone().filter(|r| self.binding.contains(r)) else {
            return Ok(None);
        };
        self.extra.retain(|r| self.binding.contains(r));
        // Every room is bound: a write never looks the binding up.
        self.vetted = true;
        let Some(read) = self.rest.read_service_fields_for_recovery(&rid).await? else {
            tracing::debug!(%rid, "service recovery: the service room is gone");
            return Ok(None);
        };
        if read.rid() != rid {
            tracing::warn!(%rid, "service recovery: the answer is another room's");
            return Ok(None);
        }
        let Some(fields) = read.into_fields_of(&self.uid) else {
            tracing::warn!(%rid, "service recovery: not the account's own service room");
            return Ok(None);
        };
        self.fields = Some(fields.clone());
        let mut copies = vec![fields];
        self.read_extra(&mut copies).await?;
        Ok(Some(copies))
    }
}

impl FieldsStore for ServiceStore {
    type Error = Error;

    async fn read(&mut self) -> Result<Vec<ServiceFields>, Error> {
        self.vet().await?;
        let mut copies = Vec::new();
        if let Some(rid) = self.rid.clone() {
            let now = now_ms();
            let seed = self
                .seeds
                .remove(&rid)
                .filter(|f| self.last.trusts(&rid, f, &self.keys, now));
            let read = match seed {
                Some(f) => Some(Some(f)),
                None => self.rest.read_service_subscription(&rid).await?,
            };
            match read {
                Some(Some(f)) => {
                    copies.push(f.clone());
                    self.fields = Some(f);
                }
                Some(None) => return Err(lost_marker()),
                // Deleted (e.g. from another client): a write makes a new one.
                None => {
                    tracing::debug!(%rid, "service sync: service room gone");
                    self.rid = None;
                    self.fields = None;
                }
            }
        }
        self.read_extra(&mut copies).await?;
        Ok(copies)
    }

    async fn write(&mut self, values: &[(&'static str, Value)]) -> Result<(), Error> {
        self.vet().await?;
        let (Some(rid), Some(mut fields)) = (self.rid.clone(), self.fields.take()) else {
            return self.create(values).await;
        };
        for (key, value) in values {
            fields.set(key, value.clone());
        }
        match self.rest.write_service_fields(&rid, &fields).await {
            Ok(f) => {
                self.last = LastWrite::Wrote {
                    rid,
                    fields: f.clone(),
                };
                self.fields = Some(f);
                Ok(())
            }
            Err(e) => {
                if may_be_stored(&e) {
                    self.last = LastWrite::Unknown;
                }
                Err(e)
            }
        }
    }
}

/// The error that stops the service sync when a service room cannot be
/// read as one.
fn lost_marker() -> Error {
    Error::Protocol("the service room lost its marker".into())
}

/// What the room that holds a service room's name (or that the binding
/// names) is, for `create`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NameHolder {
    /// `uid`'s service room by its shape and marker, trusted by the
    /// account's binding: adopted.
    Service,
    /// Not trusted by the binding, not a service room of `uid`, or not
    /// visible (not a member): the next name is tried. Whatever such a room
    /// holds or lacks, it does not stop the sync.
    Other,
    /// The binding trusts it but it cannot be read: never try the next name
    /// for it (that would make a second service room).
    Stop,
    /// Not known (network, server, an answer that broke off): the push ends
    /// and is tried again.
    Failed,
}

/// The server's own answer that there is no such room, or none the user may
/// see (`rooms.info`).
fn is_no_room(e: &Error) -> bool {
    matches!(e, Error::Api { status, .. } if (400..500).contains(status))
}

/// `tried`: the name is a random one of this client's, see [`Unbound::name`].
fn name_holder(
    found: &Result<Room, Error>,
    uid: &str,
    binding: &ServiceBinding,
    tried: bool,
) -> NameHolder {
    match found {
        Ok(room) if !tried && !binding.trusts(room) => NameHolder::Other,
        Ok(room) => match room.service_verdict(uid) {
            ServiceVerdict::Service(_) => NameHolder::Service,
            ServiceVerdict::NotService => NameHolder::Other,
            ServiceVerdict::Unreadable => NameHolder::Stop,
        },
        // Not a member (someone else's room): not found. Past the client's
        // bounds: found by its name alone, it is nobody's in particular; the
        // rooms the binding names are looked up by id.
        Err(Error::Refused | Error::BodyTooLarge) => NameHolder::Other,
        Err(e) if is_no_room(e) => NameHolder::Other,
        Err(_) => NameHolder::Failed,
    }
}

/// Whether a failed `groups.setCustomFields` may have been stored anyway:
/// not when the server refused it before or while checking it (rate limit,
/// authentication, a 4xx answer).
fn may_be_stored(e: &Error) -> bool {
    match e {
        Error::RateLimited { .. } | Error::Unauthorized { .. } | Error::TwoFactorRequired(_) => {
            false
        }
        Error::Api { status, .. } | Error::Status { status, .. } => !(400..500).contains(status),
        _ => true,
    }
}

/// A seed of the primary that does not show the last write is not used.
impl Remembering for ServiceStore {
    fn remember(&mut self, last: LastWrite) {
        self.last = last;
    }

    fn last(&self) -> &LastWrite {
        &self.last
    }
}

/// The store as the flags alone see it (`rustket_core::flags::push`).
impl FlagStore for ServiceStore {
    type Error = Error;

    async fn read(&mut self) -> Result<FlagBlob, Error> {
        let copies = FieldsStore::read(self).await?;
        Ok(core::stored(&copies, now_ms()))
    }

    async fn write(&mut self, blob: &FlagBlob) -> Result<(), Error> {
        FieldsStore::write(self, &[(FLAGS_KEY, blob.to_value())]).await
    }
}

/// Why a push failed.
#[derive(Debug, Clone)]
pub enum PushFailure {
    Store(Failure),
    /// Other devices kept replacing the blob.
    Conflict,
}

/// A finished push of one key.
#[derive(Debug, Clone)]
pub struct Pushed<B> {
    /// What was pushed.
    pub written: B,
    /// The store's blob after the push (covers `written`).
    pub stored: B,
    /// The primary service room.
    pub rid: Option<String>,
}

/// A key's push result.
pub type PushResult<B> = Result<Pushed<B>, PushFailure>;

/// Messages of a key without duties of its own (flags have theirs,
/// `super::flags::Msg`).
#[derive(Debug, Clone)]
pub enum Msg<B> {
    Pushed {
        epoch: u64,
        res: Result<Pushed<B>, PushFailure>,
    },
    /// The pacing timer set for `at` fired.
    Pace { at: Instant },
}

/// Requests to the app.
#[derive(Debug, Clone)]
pub enum Out {
    /// Pushing was given up (until the next edit or session): tell the user.
    Failed(Failure),
}

/// Sync state, for the UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    /// Nothing pending.
    Synced,
    /// Edits wait to be stored (offline, or on their way).
    Pending,
    /// Pushing was given up: the error. Edits stay pending and are shown.
    Failed(String),
}

/// What [`BlobSync::plan`] wants.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Next {
    Push,
    Wait(Instant),
    Idle,
}

/// One synced key: its blob type and where the workspace keeps it.
pub trait ServiceKey: std::fmt::Debug + Default + Send + 'static {
    type Blob: EditBlob;
    /// The workspace area of the stored blob.
    const DIRTY: Dirty;
    /// Name in log lines.
    const LOG: &'static str;
    /// Edits growing all synced keys together past this are refused.
    const BUDGET: usize = core::BUDGET_BYTES;
    /// The blob as the subscriptions last showed it.
    fn stored(ws: &Workspace) -> &Self::Blob;
    /// The pending edits the workspace shows.
    fn overlay(ws: &Workspace) -> &Self::Blob;
    fn set_overlay(ws: &mut Workspace, overlay: Self::Blob);
    /// The overlay holds bookkeeping only (Later's seed): it does not count
    /// as pending and never creates the service room on its own; it goes
    /// out once a service room exists.
    fn bookkeeping(_overlay: &Self::Blob) -> bool {
        false
    }
    /// Edits the budget lets through (Later's seed: one small entry that
    /// must not be refused and retried on every update when the flags fill
    /// the budget; a removal of a flag).
    fn unbudgeted(_edit: &<Self::Blob as EditBlob>::Edit) -> bool {
        false
    }
}

/// What every synced key as this device shows it (stored entries with its
/// pending edits) charges against [`core::BUDGET_BYTES`]
/// ([`SyncBlob::budget_bytes`]), by key. Keys added later belong here.
fn charged(ws: &Workspace, now_ms: i64) -> Vec<(&'static str, usize)> {
    vec![
        (FLAGS_KEY, shown_bytes::<super::flags::FlagsKey>(ws, now_ms)),
        (
            MENTION_GROUPS_KEY,
            shown_bytes::<super::mention_groups::MentionGroupsKey>(ws, now_ms),
        ),
        (
            LATER_KEY,
            shown_bytes::<super::later_sync::LaterKey>(ws, now_ms),
        ),
        (
            REMINDERS_KEY,
            shown_bytes::<super::later_sync::RemindersKey>(ws, now_ms),
        ),
    ]
}

/// Every synced key, for telling whether a copy of the fields shows this
/// client's last write ([`LastWrite::trusts`]). Keys added later belong here.
pub fn key_checks() -> Vec<KeyCheck> {
    vec![
        KeyCheck::of::<FlagBlob>(),
        KeyCheck::of::<MentionGroupBlob>(),
        KeyCheck::of::<LaterBlob>(),
        KeyCheck::of::<ReminderBlob>(),
    ]
}

/// What all synced keys charge against [`core::BUDGET_BYTES`].
pub fn service_bytes(ws: &Workspace, now_ms: i64) -> usize {
    charged(ws, now_ms).iter().map(|&(_, n)| n).sum()
}

fn shown_bytes<K: ServiceKey>(ws: &Workspace, now_ms: i64) -> usize {
    blob_bytes::<K>(ws, K::overlay(ws), now_ms)
}

fn blob_bytes<K: ServiceKey>(ws: &Workspace, overlay: &K::Blob, now_ms: i64) -> usize {
    K::stored(ws).merged_with(overlay).budget_bytes(now_ms)
}

/// Per-server sync state of one key (`ServerState::flags` holds the flags').
#[derive(Debug, Default)]
pub struct BlobSync<K: ServiceKey> {
    /// The session the state belongs to (`Arc` address).
    pub(super) session: Option<usize>,
    /// Bumped with every new session: older results are dropped.
    pub(super) epoch: u64,
    /// The account whose overlay is loaded.
    pub(super) account: Option<String>,
    /// Edits the subscriptions do not show yet.
    pub(super) overlay: K::Blob,
    /// Bumped with every overlay change; `applied` is the one the workspace
    /// has, `saved` the one the config has.
    pub(super) rev: u64,
    pub(super) applied: Option<u64>,
    pub(super) saved: u64,
    /// `K::DIRTY` revision the overlay was last pruned against.
    pub(super) blob_rev: Option<u64>,
    /// The store's blob as the last push left it: the overlay needs a push
    /// while this does not cover it.
    pub(super) confirmed: K::Blob,
    /// Not before this (coalescing edits).
    pub(super) due: Option<Instant>,
    pub(super) in_flight: bool,
    /// The overlay as the running push writes it.
    pub(super) pushing: Option<K::Blob>,
    pub(super) failures: u32,
    pub(super) retry_at: Option<Instant>,
    /// The server asked to wait until then (rate limits are per IP and
    /// route, so every key of the server keeps the pause, [`pause_on_rate_limit`];
    /// edits do not lift it).
    pub(super) paused_until: Option<Instant>,
    /// No push of the server before this ([`PUSH_SPACING`] after the last
    /// one started).
    pub(super) spaced_until: Option<Instant>,
    /// Given up with this error, until the next edit or session.
    pub(super) failed: Option<String>,
    /// Given up because a service room could not be read
    /// ([`Error::ServiceDataUnreadable`]): also resumed once the workspace,
    /// having shown the room unreadable since, reads it again
    /// ([`Self::observe`]).
    pub(super) failed_unreadable: bool,
    /// The workspace showed the service data unreadable since that give-up.
    pub(super) unreadable_seen: bool,
    /// A service room a push created or found (the subscription may not
    /// have arrived yet).
    pub(super) created: Option<String>,
    /// Entries written recently, watched until `verify_at`.
    pub(super) recent: K::Blob,
    /// The subscriptions showed `recent` since it was written.
    pub(super) recent_seen: bool,
    pub(super) verify_at: Option<Instant>,
    pub(super) timer: Option<Instant>,
    _key: K,
}

impl<K: ServiceKey> BlobSync<K> {
    /// Loads the pending edits of the signed-in account (`uid`) when it
    /// changed; `load` reads them from the config.
    pub fn follow_account(&mut self, uid: Option<&str>, load: impl FnOnce(&str) -> K::Blob) {
        if self.account.as_deref() == uid {
            return;
        }
        self.overlay = uid.map(load).unwrap_or_default();
        self.account = uid.map(str::to_owned);
        self.rev += 1;
        self.saved = self.rev;
        self.applied = None;
        self.blob_rev = None;
        self.confirmed = K::Blob::default();
        self.recent = K::Blob::default();
        self.recent_seen = false;
        self.verify_at = None;
        self.clear_failure();
        self.due = None;
    }

    /// The pending edits.
    pub fn overlay(&self) -> &K::Blob {
        &self.overlay
    }

    pub fn status(&self) -> Status {
        if let Some(e) = &self.failed {
            Status::Failed(e.clone())
        } else if self.overlay.is_empty() || K::bookkeeping(&self.overlay) {
            Status::Synced
        } else {
            Status::Pending
        }
    }

    /// Records a user's edit: shown at once, pushed after [`COALESCE`].
    /// Returns whether anything changed (`false` also while signed out).
    /// Refused when it would grow the synced keys past
    /// [`ServiceKey::BUDGET`].
    pub fn edit(
        &mut self,
        ws: &mut Workspace,
        edit: &<K::Blob as EditBlob>::Edit,
        device: &str,
        now: Instant,
    ) -> Result<bool, <K::Blob as EditBlob>::Error> {
        if self.account.is_none() {
            return Ok(false);
        }
        let now_ms = now_ms();
        let mut next = self.overlay.clone();
        if !next.apply_edit(K::stored(ws), edit, now_ms, device)? {
            return Ok(false);
        }
        if !K::unbudgeted(edit) {
            let key = <K::Blob as SyncBlob>::KEY;
            let others: usize = charged(ws, now_ms)
                .iter()
                .filter(|&&(k, _)| k != key)
                .map(|&(_, n)| n)
                .sum();
            let before = others + blob_bytes::<K>(ws, &self.overlay, now_ms);
            let after = others + blob_bytes::<K>(ws, &next, now_ms);
            if !core::fits_budget(before, after, K::BUDGET) {
                tracing::debug!(
                    key = K::LOG,
                    bytes = after,
                    "service sync: edit over the budget"
                );
                return Err(K::Blob::too_large());
            }
        }
        self.overlay = next;
        self.rev += 1;
        self.due = Some(now + COALESCE);
        self.clear_failure();
        self.apply(ws);
        Ok(true)
    }

    /// The overlay to persist for its account, when it changed since the
    /// last call.
    pub fn take_save(&mut self) -> Option<(String, K::Blob)> {
        if self.saved == self.rev {
            return None;
        }
        self.saved = self.rev;
        Some((self.account.clone()?, self.overlay.clone()))
    }

    /// Logout: everything goes.
    pub fn reset(&mut self) {
        *self = Self {
            epoch: self.epoch + 1,
            ..Self::default()
        };
    }

    fn reset_session(&mut self) {
        self.epoch += 1;
        self.in_flight = false;
        self.pushing = None;
        self.timer = None;
        self.created = None;
        self.clear_failure();
        self.spaced_until = None;
        // The next session reads the store again.
        self.confirmed = K::Blob::default();
    }

    /// Forgets a give-up and the failures before it.
    fn clear_failure(&mut self) {
        self.failed = None;
        self.failed_unreadable = false;
        self.unreadable_seen = false;
        self.failures = 0;
        self.retry_at = None;
    }

    pub(super) fn apply(&mut self, ws: &mut Workspace) {
        if self.applied != Some(self.rev) {
            K::set_overlay(ws, self.overlay.clone());
            self.applied = Some(self.rev);
        }
    }

    /// Whether this device can push now: live, and signed in as the
    /// overlay's account, whose service rooms the server named.
    pub(super) fn live(&self, ws: &Workspace) -> bool {
        !ws.from_cache()
            && !ws.me_unconfirmed()
            && *ws.connection() == ConnectionState::Connected
            && self.account.is_some()
            && ws.me().map(|m| m.id.as_str()) == self.account.as_deref()
    }

    /// Follows the workspace's blob: prunes the overlay and checks recently
    /// written entries. A push given up because a service room could not be
    /// read resumes once the workspace, having shown the service data
    /// unreadable after the give-up, reads it again: each resume needs the
    /// room to turn readable once more (a change on the server), so a room
    /// the push still cannot read costs at most [`MAX_OTHER_FAILURES`]
    /// pushes per such turn.
    pub(super) fn observe(&mut self, ws: &Workspace, now: Instant) {
        if self.failed_unreadable {
            if ws.service_data_unreadable() {
                self.unreadable_seen = true;
            } else if self.unreadable_seen {
                tracing::debug!(key = K::LOG, "service sync: the service room reads again");
                self.clear_failure();
            }
        }
        let now_ms = now_ms();
        let rev = ws.revision(K::DIRTY);
        if self.blob_rev != Some(rev) {
            self.blob_rev = Some(rev);
            let stored = K::stored(ws);
            if self.overlay.prune_covered_at(stored, now_ms) {
                self.rev += 1;
            }
            if !self.recent.is_empty() {
                if stored.covers_at(&self.recent, now_ms) {
                    self.recent_seen = true;
                } else if self.recent_seen {
                    // Shown, then gone: another device's write dropped it.
                    self.verify_at = Some(now);
                }
            }
        }
        if self.verify_at.is_some_and(|t| now >= t) && self.live(ws) {
            self.verify_at = None;
            let lost = std::mem::take(&mut self.recent).uncovered_by_at(K::stored(ws), now_ms);
            self.recent_seen = false;
            if !lost.is_empty() {
                tracing::debug!(
                    key = K::LOG,
                    entries = lost.len(),
                    "service sync: written entries were dropped, writing again"
                );
                self.overlay.merge(&lost);
                self.rev += 1;
                self.confirmed = K::Blob::default();
            }
        }
    }

    /// The overlay has entries to store and nothing keeps it from going out
    /// with the next push of the server (it may still wait for its own
    /// time, [`Self::plan`]). Bookkeeping alone waits for a service room
    /// ([`ServiceKey::bookkeeping`]).
    pub(super) fn ready(&self, ws: &Workspace) -> bool {
        !self.in_flight
            && self.failed.is_none()
            && !self.overlay.is_empty()
            && !(K::bookkeeping(&self.overlay)
                && self.created.is_none()
                && ws.service_rooms().is_empty())
            && !self.confirmed.covers_at(&self.overlay, now_ms())
            && self.live(ws)
    }

    /// Whether the overlay has entries to push, and when.
    pub(super) fn plan(&self, ws: &Workspace, now: Instant) -> Next {
        if !self.ready(ws) {
            return Next::Idle;
        }
        let at = self
            .due
            .into_iter()
            .chain(self.retry_at)
            .chain(self.paused_until)
            .chain(self.spaced_until)
            .max();
        match at {
            Some(at) if now < at => Next::Wait(at),
            _ => Next::Push,
        }
    }

    /// The pending times the planner waits for, for the pacing timer.
    pub(super) fn next_wake(&self, ws: &Workspace, now: Instant) -> Option<Instant> {
        let push = match self.plan(ws, now) {
            Next::Wait(at) => Some(at),
            _ => None,
        };
        push.into_iter()
            .chain(self.verify_at.filter(|_| self.live(ws)))
            .min()
    }

    /// Per update, before the server's push starts: follows the session,
    /// prunes and applies the overlay. Returns whether the session changed.
    pub fn follow(
        &mut self,
        ws: &mut Workspace,
        session: Option<&SessionHandle>,
        now: Instant,
    ) -> bool {
        let ptr = session.map(|h| Arc::as_ptr(&h.0) as usize);
        let changed = self.session != ptr;
        if changed {
            self.reset_session();
            self.session = ptr;
        }
        self.observe(ws, now);
        self.apply(ws);
        changed
    }

    /// Per update of a key without duties of its own: [`Self::follow`] and
    /// the pacing timer. The push itself starts with [`take_parts`].
    pub fn tick(
        &mut self,
        ws: &mut Workspace,
        session: Option<&SessionHandle>,
        now: Instant,
    ) -> Task<Msg<K::Blob>> {
        self.follow(ws, session, now);
        if session.is_none() {
            return Task::none();
        }
        match self.next_wake(ws, now) {
            Some(at) => self.schedule(at, now).map(|at| Msg::Pace { at }),
            None => Task::none(),
        }
    }

    /// Sets the pacing timer unless one fires earlier; the task yields `at`.
    pub(super) fn schedule(&mut self, at: Instant, now: Instant) -> Task<Instant> {
        if self.timer.is_some_and(|t| t <= at && t >= now) {
            return Task::none();
        }
        self.timer = Some(at);
        let wait = at.saturating_duration_since(now);
        Task::perform(tokio::time::sleep(wait), move |_| at)
    }

    /// The pacing timer set for `at` fired.
    pub(super) fn paced(&mut self, at: Instant) {
        if self.timer == Some(at) {
            self.timer = None;
        }
    }

    /// A service room created or found by a push of any key of the server.
    pub fn adopt_created(&mut self, rid: &str) {
        self.created = Some(rid.to_owned());
    }

    /// This key's result of a combined push it took part in, for
    /// [`Self::update`] (`None`: not part of it, or of an older session).
    pub fn finish(&mut self, o: &Outcome) -> Option<(u64, PushResult<K::Blob>)> {
        let epoch = o.epoch_of(<K::Blob as SyncBlob>::KEY)?;
        if epoch != self.epoch {
            return None;
        }
        let written = self.pushing.take().unwrap_or_default();
        let res = match &o.res {
            Ok(s) => {
                let now_ms = now_ms();
                let stored: K::Blob = core::stored(&s.copies, now_ms);
                if stored.covers_at(&written, now_ms) {
                    Ok(Pushed {
                        written,
                        stored,
                        rid: s.rid.clone(),
                    })
                } else {
                    Err(PushFailure::Conflict)
                }
            }
            Err(f) => Err(PushFailure::Store(f.clone())),
        };
        Some((epoch, res))
    }

    /// Applies a result.
    pub fn update(&mut self, msg: Msg<K::Blob>, now: Instant) -> Vec<Out> {
        match msg {
            Msg::Pace { at } => {
                self.paced(at);
                Vec::new()
            }
            Msg::Pushed { epoch, res } => self.pushed(epoch, res, now),
        }
    }

    /// Applies a push result.
    pub(super) fn pushed(
        &mut self,
        epoch: u64,
        res: Result<Pushed<K::Blob>, PushFailure>,
        now: Instant,
    ) -> Vec<Out> {
        if epoch != self.epoch {
            return Vec::new();
        }
        self.in_flight = false;
        self.pushing = None;
        match res {
            Ok(p) => {
                self.failures = 0;
                self.retry_at = None;
                if p.rid.is_some() {
                    self.created = p.rid;
                }
                self.confirmed = p.stored;
                self.recent.merge(&p.written);
                self.recent_seen = false;
                self.verify_at = Some(now + VERIFY_AFTER);
                // The subscriptions' echo prunes the overlay.
                self.blob_rev = None;
                Vec::new()
            }
            Err(PushFailure::Conflict) => {
                tracing::debug!(
                    key = K::LOG,
                    "service sync: push lost to concurrent writes, retrying"
                );
                self.retry(now, None);
                Vec::new()
            }
            Err(PushFailure::Store(f)) => self.failed_push(f, now),
        }
    }

    /// Nothing goes out before `until` (a rate limit of the server).
    pub fn pause_until(&mut self, until: Instant) {
        self.paused_until = self.paused_until.max(Some(until));
    }

    fn retry(&mut self, now: Instant, wait: Option<Duration>) {
        self.failures += 1;
        self.retry_at = Some(now + wait.unwrap_or_else(|| retry_delay(self.failures)));
    }

    fn failed_push(&mut self, f: Failure, now: Instant) -> Vec<Out> {
        let e = f.error();
        if let Some(wait) = rate_limit_wait(e) {
            tracing::debug!(key = K::LOG, error = %f, "service sync: rate limited");
            // Refused before it ran: not a failure of its own.
            self.pause_until(now + wait);
            return Vec::new();
        }
        let give_up = match e {
            e if e.is_transient() || matches!(e, Error::Http(_) | Error::Io(_)) => false,
            // A gateway's page, no answer of the server.
            Error::Unauthorized { code: None, .. } if !e.is_not_logged_in() => false,
            e if e.is_unauthorized()
                || matches!(
                    e.api_error_code(),
                    Some("error-not-allowed" | "error-action-not-allowed" | "unauthorized")
                ) =>
            {
                true
            }
            _ => self.failures + 1 >= MAX_OTHER_FAILURES,
        };
        if give_up {
            tracing::warn!(key = K::LOG, error = %f, "service sync: cannot store on the server");
            self.failed = Some(f.user_text());
            self.failed_unreadable = matches!(e, Error::ServiceDataUnreadable);
            self.unreadable_seen = false;
            self.retry_at = None;
            return vec![Out::Failed(f)];
        }
        tracing::debug!(
            key = K::LOG,
            error = %f,
            failures = self.failures + 1,
            "service sync: push failed, retrying"
        );
        self.retry(now, None);
        Vec::new()
    }
}

/// How long a rate-limit answer asks to wait (`None`: not one).
fn rate_limit_wait(e: &Error) -> Option<Duration> {
    match e {
        Error::RateLimited { retry_after, .. } => Some(
            retry_after
                .unwrap_or(RATE_LIMIT_PAUSE)
                .clamp(Duration::from_secs(1), MAX_PAUSE),
        ),
        _ => None,
    }
}

/// A combined push was rate limited: the limit is per IP and route, not per
/// key, so no key of the server pushes before it ends (call before the keys
/// take their parts).
pub fn pause_on_rate_limit(o: &Outcome, syncs: &mut [&mut dyn Syncing], now: Instant) {
    if let Err(f) = &o.res
        && let Some(wait) = rate_limit_wait(f.error())
    {
        for s in syncs.iter_mut() {
            s.pause(now + wait);
        }
    }
}

/// What every synced key of a server shares (`ServerState::service`).
#[derive(Debug, Default)]
pub struct Shared {
    /// Held by a push for its whole read-merge-write loop, and by a
    /// recovery for its read, check, compaction and write; holds what this
    /// client last wrote ([`core::push_locked`], [`core::recover_locked`]).
    lock: Arc<tokio::sync::Mutex<LastWrite>>,
    /// See [`Unbound`].
    unbound: Arc<std::sync::Mutex<Unbound>>,
    /// The recovery of a service room the gate cannot read ([`take_recovery`]).
    recovery: Recovery,
}

/// Transient failures of a room's recovery after which it is not tried
/// again in the session.
const RECOVERY_ATTEMPTS: u32 = 4;

/// The recovery state of a server: one recovery per session and room, kept
/// in memory only (a new session, an account change or a restart of the app
/// may try once more; a try of a room still past even the recovery's bound
/// costs one read and no write).
#[derive(Debug, Default)]
struct Recovery {
    /// The session and account `done` belongs to.
    session: Option<RecoveryKey>,
    /// Rooms whose recovery ended in this session.
    done: std::collections::BTreeSet<String>,
    /// The room whose recovery runs: no push of the server starts meanwhile.
    running: Option<String>,
    /// Transient failures of `running`'s room, and when it is tried again.
    failures: u32,
    retry_at: Option<Instant>,
    /// The wake-up set for `retry_at`.
    timer: Option<Instant>,
}

/// The session a recovery belongs to: the server's generation, the session
/// handle's `Arc` address and the account. The generation goes up with
/// every sign-out (`ServerState::reset`) and before every new session after
/// one ended (Retry), so every session after the first comes with a higher
/// one; no path of the app is known to start a second session at one
/// generation. The address is a second guard should one appear (the
/// session subscription is keyed by the whole `SessionSpec`, so a spec
/// changed at one generation would start a new session). A freed address
/// can come back with the next session; the generation cannot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveryKey {
    generation: u64,
    session: usize,
    uid: String,
}

/// A recovery [`take_recovery`] started, for [`recovery_task`].
#[derive(Debug, Clone)]
pub struct RecoveryPlan {
    key: RecoveryKey,
    uid: String,
    /// The service rooms, the one to recover first.
    rooms: Vec<String>,
    binding: ServiceBinding,
}

/// What a recovery did, for [`recovery_done`].
#[derive(Debug, Clone)]
pub struct RecoveryOutcome {
    key: RecoveryKey,
    rid: String,
    res: Result<core::Recovered, Failure>,
}

/// Messages of the recovery.
#[derive(Debug, Clone)]
pub enum RecoveryMsg {
    Done(RecoveryOutcome),
    /// The retry time set for `at` came.
    Wake {
        at: Instant,
    },
}

impl Shared {
    /// A recovery runs: no push of the server starts.
    pub fn recovering(&self) -> bool {
        self.recovery.running.is_some()
    }

    /// The session ended (`ServerState::reset`): its recovery state goes,
    /// so a recovery still in flight, whose result is dropped as stale,
    /// leaves nothing running and the next session may push and recover.
    /// The lock stays: that recovery's task may still hold it, as a push
    /// of the old session may, and a push or recovery of the next session
    /// waits for it there. That is enough: every step of the old task runs
    /// under the lock, so nothing of the next session reads or writes the
    /// room between them, and its result changes nothing here
    /// ([`recovery_done`] ignores another session's key).
    pub fn end_session(&mut self) {
        self.recovery = Recovery::default();
    }
}

/// The recovery to start now, if any: the workspace is live (connected,
/// not from the cache, `me` known), shows a service room the gate cannot
/// read, the first of its service rooms is bound to the account and both
/// its subscription and room have the shape of the account's own service
/// room, no push of the server is in flight, no recovery runs, and this
/// room's recovery has not ended in this session (`generation`: the
/// server's, `session`: the session's `Arc` address; see [`RecoveryKey`]).
/// Marks it running.
pub fn take_recovery(
    ws: &Workspace,
    shared: &mut Shared,
    syncs: &[&mut dyn Syncing],
    generation: u64,
    session: usize,
    now: Instant,
) -> Option<RecoveryPlan> {
    let me = ws.me()?;
    let key = RecoveryKey {
        generation,
        session,
        uid: me.id.clone(),
    };
    let r = &mut shared.recovery;
    if r.session.as_ref() != Some(&key) {
        *r = Recovery {
            session: Some(key.clone()),
            ..Recovery::default()
        };
    }
    if r.running.is_some()
        || r.retry_at.is_some_and(|at| now < at)
        || me.id.is_empty()
        || ws.from_cache()
        || ws.me_unconfirmed()
        || *ws.connection() != ConnectionState::Connected
        || !ws.service_data_unreadable()
        || syncs.iter().any(|s| s.busy())
    {
        return None;
    }
    let rid = ws.service_rooms().first()?;
    let binding = ServiceBinding::of(me);
    let entry = ws.room(rid)?;
    let own_unreadable = entry
        .sub
        .as_ref()
        .zip(entry.room.as_ref())
        .is_some_and(|(s, r)| {
            rocketchat::models::own_service_verdict(s, r, &me.id) == ServiceVerdict::Unreadable
        });
    if r.done.contains(rid) || !binding.contains(rid) || !own_unreadable {
        return None;
    }
    r.running = Some(rid.clone());
    r.retry_at = None;
    tracing::debug!(%rid, "service recovery: reading the service room");
    Some(RecoveryPlan {
        key,
        uid: me.id.clone(),
        rooms: ws.service_rooms().to_vec(),
        binding,
    })
}

/// Runs a recovery ([`core::recover_locked`]) over the server's lock.
pub fn recovery_task(
    h: &SessionHandle,
    shared: &Shared,
    plan: RecoveryPlan,
) -> Task<RecoveryOutcome> {
    let store = ServiceStore::new(h.rest().clone(), plan.uid.clone(), &plan.rooms)
        .with_binding(plan.binding);
    let lock = shared.lock.clone();
    let (key, uid) = (plan.key, plan.uid);
    let rid = plan.rooms.first().cloned().unwrap_or_default();
    Task::perform(
        async move {
            let mut store = store;
            core::recover_locked(&lock, &mut store, &uid, &key_checks(), now_ms())
                .await
                .map_err(Failure::from)
        },
        move |res| RecoveryOutcome { key, rid, res },
    )
}

/// Applies a recovery's result: the room's recovery ends, unless a
/// transient failure lets it try again (at most [`RECOVERY_ATTEMPTS`]
/// times, after [`retry_delay`] or the server's rate-limit pause).
pub fn recovery_done(shared: &mut Shared, o: &RecoveryOutcome, now: Instant) {
    let r = &mut shared.recovery;
    if r.session.as_ref() != Some(&o.key) || r.running.as_deref() != Some(o.rid.as_str()) {
        return;
    }
    r.running = None;
    match &o.res {
        Ok(done) => {
            tracing::debug!(rid = %o.rid, ?done, "service recovery: done");
        }
        Err(f) => {
            let e = f.error();
            let wait = rate_limit_wait(e).or_else(|| {
                (e.is_transient() || matches!(e, Error::Http(_) | Error::Io(_)))
                    .then(|| retry_delay(r.failures + 1))
            });
            if let Some(wait) = wait
                && r.failures + 1 < RECOVERY_ATTEMPTS
            {
                tracing::debug!(rid = %o.rid, error = %f, "service recovery: failed, retrying");
                r.failures += 1;
                r.retry_at = Some(now + wait);
                return;
            }
            tracing::debug!(rid = %o.rid, error = %f, "service recovery: given up");
        }
    }
    r.failures = 0;
    r.retry_at = None;
    r.done.insert(o.rid.clone());
}

/// A wake-up at the recovery's retry time ([`recovery_wake_at`]).
pub fn recovery_wake(shared: &mut Shared, now: Instant) -> Task<RecoveryMsg> {
    let Some(at) = recovery_wake_at(shared, now) else {
        return Task::none();
    };
    Task::perform(
        tokio::time::sleep(at.saturating_duration_since(now)),
        move |_| RecoveryMsg::Wake { at },
    )
}

/// The retry time to set a wake-up for, if one is needed: while it is
/// still ahead, no recovery runs and none is set for it. A retry time that
/// has passed needs none: `App::update` runs `after_update`, and with it
/// `ServerState::start_service_recovery`, after every message, so the
/// first update that finds the recovery possible starts it; the wake-up
/// only brings the update that reaches the time.
fn recovery_wake_at(shared: &mut Shared, now: Instant) -> Option<Instant> {
    let r = &mut shared.recovery;
    let at = r.retry_at.filter(|&at| r.running.is_none() && now < at)?;
    if r.timer == Some(at) {
        return None;
    }
    r.timer = Some(at);
    Some(at)
}

/// The wake-up set for `at` fired.
pub fn recovery_woken(shared: &mut Shared, at: Instant) {
    if shared.recovery.timer == Some(at) {
        shared.recovery.timer = None;
    }
}

/// One key's part of a combined push.
pub struct Outgoing {
    key: &'static str,
    epoch: u64,
    account: Option<String>,
    created: Option<String>,
    part: Box<dyn Part>,
}

impl Outgoing {
    /// The key and the epoch of its sync (as an [`Outcome`] lists them).
    pub fn key(&self) -> (&'static str, u64) {
        (self.key, self.epoch)
    }
}

/// The result of a combined push, for every key that took part.
#[derive(Debug, Clone)]
pub struct Outcome {
    /// The keys pushed, with the epoch of their sync.
    keys: Vec<(&'static str, u64)>,
    res: Result<StoredFields, Failure>,
}

/// The service fields after a push.
#[derive(Debug, Clone)]
pub struct StoredFields {
    /// Every copy (several service rooms: one each).
    copies: Vec<ServiceFields>,
    /// The primary service room.
    rid: Option<String>,
}

impl Outcome {
    /// A successful push of `keys` that left `copies` (tests of the keys).
    #[cfg(test)]
    pub(super) fn for_tests(keys: Vec<(&'static str, u64)>, copies: Vec<ServiceFields>) -> Self {
        Self {
            keys,
            res: Ok(StoredFields {
                copies,
                rid: Some("svc".into()),
            }),
        }
    }

    fn epoch_of(&self, key: &str) -> Option<u64> {
        self.keys.iter().find(|(k, _)| *k == key).map(|&(_, e)| e)
    }

    /// The primary service room the push wrote to (or created).
    pub fn rid(&self) -> Option<&str> {
        self.res.as_ref().ok()?.rid.as_deref()
    }
}

/// A key's sync as [`take_parts`] sees it.
pub trait Syncing {
    /// The key's own time to push has come.
    fn wants_push(&self, ws: &Workspace, now: Instant) -> bool;
    /// The key has edits to store and can join a push now.
    fn ready(&self, ws: &Workspace) -> bool;
    /// A push of the key is in flight.
    fn busy(&self) -> bool;
    /// Joins the push: marks it in flight and hands over the overlay.
    fn start(&mut self) -> Outgoing;
    /// No push before `until` ([`pause_on_rate_limit`]).
    fn pause(&mut self, until: Instant);
    /// A push of the server started: none before `until` ([`PUSH_SPACING`]).
    fn space(&mut self, until: Instant);
}

impl<K: ServiceKey> Syncing for BlobSync<K> {
    fn wants_push(&self, ws: &Workspace, now: Instant) -> bool {
        self.plan(ws, now) == Next::Push
    }

    fn ready(&self, ws: &Workspace) -> bool {
        BlobSync::ready(self, ws)
    }

    fn busy(&self) -> bool {
        self.in_flight
    }

    fn start(&mut self) -> Outgoing {
        self.in_flight = true;
        self.due = None;
        self.pushing = Some(self.overlay.clone());
        Outgoing {
            key: <K::Blob as SyncBlob>::KEY,
            epoch: self.epoch,
            account: self.account.clone(),
            created: self.created.clone(),
            part: Box::new(self.overlay.clone()),
        }
    }

    fn pause(&mut self, until: Instant) {
        self.pause_until(until);
    }

    fn space(&mut self, until: Instant) {
        self.spaced_until = Some(until);
    }
}

/// When the time of one key of the server has come, the parts of one push
/// of every key that has edits to store, each marked in flight (a key
/// still coalescing or backing off goes along: the write happens anyway).
/// [`push_task`] runs them.
pub fn take_parts(
    ws: &Workspace,
    syncs: &mut [&mut dyn Syncing],
    now: Instant,
) -> Option<Vec<Outgoing>> {
    if !syncs.iter().any(|s| s.wants_push(ws, now)) {
        return None;
    }
    let parts = syncs
        .iter_mut()
        .filter(|s| s.ready(ws))
        .map(|s| s.start())
        .collect();
    for s in syncs.iter_mut() {
        s.space(now + PUSH_SPACING);
    }
    Some(parts)
}

/// The fields a push starts from without a request: what the rooms'
/// subscriptions show now. Never the workspace's copies of unreadable
/// rooms (`Workspace::service_copies`): they are for display only, and a
/// write merged over them could replace newer data on the server.
fn push_seeds(ws: &Workspace, rooms: &[String]) -> Vec<(String, ServiceFields)> {
    rooms
        .iter()
        .filter_map(|rid| {
            let f = ws.room(rid)?.sub.as_ref()?.service_fields()?;
            Some((rid.clone(), f))
        })
        .collect()
}

/// Runs one combined push of `parts` ([`take_parts`]).
pub fn push_task(
    ws: &Workspace,
    h: &SessionHandle,
    shared: &Shared,
    parts: Vec<Outgoing>,
) -> Task<Outcome> {
    let mut rooms = ws.service_rooms().to_vec();
    if rooms.is_empty() {
        rooms.extend(parts.iter().find_map(|p| p.created.clone()));
    }
    let uid = parts
        .iter()
        .find_map(|p| p.account.clone())
        .unwrap_or_default();
    let seeds = push_seeds(ws, &rooms);
    let binding = ws.me().map(ServiceBinding::of).unwrap_or_default();
    let store = ServiceStore::new(h.rest().clone(), uid, &rooms)
        .with_unbound(shared.unbound.clone())
        .with_seeds(seeds)
        .with_binding(binding);
    let keys: Vec<(&'static str, u64)> = parts.iter().map(|p| (p.key, p.epoch)).collect();
    let parts: Vec<Box<dyn Part>> = parts.into_iter().map(|p| p.part).collect();
    let lock = shared.lock.clone();
    Task::perform(
        async move {
            let mut store = store;
            let res = core::push_locked(&lock, &mut store, &parts, PUSH_ATTEMPTS, now_ms()).await;
            res.map(|copies| StoredFields {
                copies,
                rid: store.rid().map(str::to_owned),
            })
            .map_err(Failure::from)
        },
        move |res| Outcome { keys, res },
    )
}

#[cfg(test)]
pub(crate) mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::workspace::flags::{FlagSync, FlagsKey};
    use rocketchat::models::User;
    use rustket_core::flags::{FlagColor, FlagEdit, FlagError};

    fn ws() -> Workspace {
        let mut ws = Workspace::new();
        ws.apply_me(User {
            id: "me".into(),
            username: Some("me".into()),
            ..Default::default()
        });
        ws.apply_connection(ConnectionState::Connected);
        ws
    }

    fn bound_to(rids: &[&str]) -> ServiceBinding {
        let list: Vec<Value> = rids
            .iter()
            .map(|r| serde_json::json!({ "action": format!("rustket-service-room:{r}") }))
            .collect();
        let mut prefs = serde_json::Map::new();
        prefs.insert(rocketchat::models::BINDING_PREFERENCE.into(), list.into());
        ServiceBinding::from_preferences(Some(&prefs))
    }

    /// A room as `rooms.info` answers it: `me`'s service room by its shape,
    /// its fields padded by `pad` bytes.
    fn info(rid: &str, pad: usize, t: &str) -> Value {
        serde_json::json!({
            "_id": rid, "t": t, "name": "rustket-sync-me", "usersCount": 1,
            "ts": "2026-12-10T10:00:00.000Z",
            "u": {"_id": "me", "username": "me"},
            "customFields": {"rustketService": {"v": 1, "owner": "me"}, "pad": "x".repeat(pad)}
        })
    }

    /// The room that holds a service room's name in `create`: one the
    /// binding trusts whose marker the gate dropped stops the sync (never
    /// the next name: a second service room); any other room, readable or
    /// not, lets it try the next name.
    #[test]
    fn only_a_trusted_unreadable_room_stops_the_sync() {
        let room = |pad: usize, t: &str| -> Result<Room, Error> {
            Ok(serde_json::from_value(info("S", pad, t)).unwrap())
        };
        let (ours, none, other) = (bound_to(&["S"]), bound_to(&[]), bound_to(&["R"]));
        assert_eq!(
            name_holder(&room(10, "p"), "me", &ours, false),
            NameHolder::Service
        );
        let unreadable = room(300 * 1024, "p");
        assert!(unreadable.as_ref().unwrap().bounded.custom_fields_dropped);
        assert_eq!(
            name_holder(&unreadable, "me", &ours, false),
            NameHolder::Stop
        );
        for binding in [&none, &other] {
            assert_eq!(
                name_holder(&unreadable, "me", binding, false),
                NameHolder::Other
            );
            assert_eq!(
                name_holder(&room(10, "p"), "me", binding, false),
                NameHolder::Other
            );
        }
        // From before bindings existed: trusted while the account has none.
        let mut old = unreadable.unwrap();
        old.ts = rocketchat::RcDate::from_millis(rocketchat::models::UNBOUND_CUTOFF_MS - 1);
        assert_eq!(name_holder(&Ok(old), "me", &none, false), NameHolder::Stop);
        assert_eq!(
            name_holder(&Err(Error::Refused), "me", &ours, false),
            NameHolder::Other
        );
        assert_eq!(
            name_holder(&room(300 * 1024, "c"), "me", &ours, false),
            NameHolder::Other
        );
        assert_eq!(
            name_holder(&room(10, "p"), "other", &ours, false),
            NameHolder::Other
        );
        let not_member = Error::Api {
            status: 400,
            error: Some("error-room-not-found".into()),
            error_type: None,
            message: None,
            details: None,
        };
        assert_eq!(
            name_holder(&Err(not_member), "me", &ours, false),
            NameHolder::Other
        );
        let down = Error::Status {
            status: 503,
            body: String::new(),
        };
        for unknown in [
            down,
            Error::Timeout("read"),
            Error::Protocol("cut".into()),
            Error::Json(serde_json::from_str::<Value>("{").unwrap_err()),
        ] {
            assert_eq!(
                name_holder(&Err(unknown), "me", &ours, false),
                NameHolder::Failed
            );
        }
    }

    /// The part of a server `create` talks to: the names held by rooms of
    /// others (with what `rooms.info` shows of them), the rooms by id, and
    /// the binding in the account's preferences.
    #[derive(Default)]
    struct NameServer {
        /// `None`: not visible to the user.
        held: HashMap<String, Option<Value>>,
        rooms: HashMap<String, Value>,
        bound: Vec<Value>,
        created: Vec<String>,
        /// Requests whose path contains one of these are refused.
        refuse: Vec<&'static str>,
        /// The answer to a request whose path contains it breaks off, after
        /// the request was carried out.
        break_off: Option<&'static str>,
    }

    impl NameServer {
        fn bind(&mut self, rid: &str) {
            self.bound
                .push(serde_json::json!({ "action": format!("rustket-service-room:{rid}") }));
        }

        fn answer(&mut self, path: &str, body: &Value) -> (u16, Value) {
            if self.refuse.iter().any(|r| path.contains(r)) {
                return (503, serde_json::json!({ "success": false }));
            }
            let (status, answer) = self.carry_out(path, body);
            match self.break_off {
                // The refusal of a taken name arrives.
                Some(b) if path.contains(b) && !(b == "groups.create" && status == 400) => {
                    (BROKEN, answer)
                }
                _ => (status, answer),
            }
        }

        fn carry_out(&mut self, path: &str, body: &Value) -> (u16, Value) {
            let not_found =
                || serde_json::json!({ "success": false, "error": "error-room-not-found" });
            let query = |k: &str| {
                path.split_once('?')?
                    .1
                    .split('&')
                    .find_map(|p| p.split_once('=').filter(|(n, _)| *n == k))
                    .map(|(_, v)| v.to_owned())
            };
            if path.contains("groups.create") {
                let name = body["name"].as_str().unwrap().to_owned();
                if self.held.contains_key(&name) {
                    return (
                        400,
                        serde_json::json!({
                            "success": false,
                            "error": "taken [error-duplicate-channel-name]",
                            "errorType": "error-duplicate-channel-name",
                        }),
                    );
                }
                let rid = format!("New{}", self.created.len());
                let mut group = info(&rid, 0, "p");
                group["name"] = name.as_str().into();
                group["customFields"] = body["customFields"].clone();
                self.rooms.insert(rid, group.clone());
                self.held.insert(name.clone(), Some(group.clone()));
                self.created.push(name);
                (200, serde_json::json!({ "success": true, "group": group }))
            } else if path.contains("rooms.info") {
                let room = match (query("roomId"), query("roomName")) {
                    (Some(rid), _) => self.rooms.get(&rid).cloned(),
                    (_, Some(name)) => self.held.get(&name).cloned().flatten(),
                    _ => None,
                };
                match room {
                    Some(room) => (200, serde_json::json!({ "success": true, "room": room })),
                    None => (400, not_found()),
                }
            } else if path.contains("users.setPreferences") {
                let list = &body["data"][rocketchat::models::BINDING_PREFERENCE];
                self.bound = list.as_array().unwrap().clone();
                (200, serde_json::json!({ "success": true }))
            } else if path.contains("/me") {
                let mut me = serde_json::json!({
                    "_id": "me", "username": "me", "success": true,
                    "settings": { "preferences": {} },
                });
                me["settings"]["preferences"][rocketchat::models::BINDING_PREFERENCE] =
                    self.bound.clone().into();
                (200, me)
            } else {
                (200, serde_json::json!({ "success": true }))
            }
        }
    }

    /// A store of a device that knows no service room yet, on `server`.
    async fn new_device(server: &Arc<std::sync::Mutex<NameServer>>) -> ServiceStore {
        let server = server.clone();
        let rest = http_server(move |path, body| server.lock().unwrap().answer(path, body)).await;
        ServiceStore::new(rest, "me", &[])
    }

    /// Rooms of others under the known name, whatever they hold and whether
    /// the user sees them or not, do not keep the account from its sync
    /// room; a second device finds that room by the account's binding.
    #[tokio::test]
    async fn foreign_rooms_do_not_stop_the_sync() {
        let known = service_room_name("me", 0);
        let mut foreign = info("Foreign", 0, "p");
        foreign["u"] = serde_json::json!({"_id": "other", "username": "other"});
        foreign["usersCount"] = 2.into();
        let mut refused = foreign.clone();
        refused["_id"] = "i".repeat(300).into();
        for holder in [
            None,
            Some(foreign),
            Some(refused),
            // Made in the user's name by somebody else: the right shape.
            Some(info("InMyName", 0, "p")),
            Some(info("InMyName", 300 * 1024, "p")),
        ] {
            let server = Arc::new(std::sync::Mutex::new(NameServer::default()));
            {
                let mut s = server.lock().unwrap();
                s.held.insert(known.clone(), holder);
                // The names earlier versions tried next are taken too.
                s.held.insert(format!("{known}-2"), None);
                s.held.insert(format!("{known}-3"), None);
            }
            let flags = [(FLAGS_KEY, serde_json::json!({ "rooms": {} }))];
            let mut first = new_device(&server).await;
            FieldsStore::write(&mut first, &flags).await.unwrap();
            assert_eq!(first.rid(), Some("New0"));
            assert!(first.binding.contains("New0"));

            let mut second = new_device(&server).await;
            FieldsStore::write(&mut second, &flags).await.unwrap();
            assert_eq!(second.rid(), Some("New0"), "found by the binding");
            assert_eq!(server.lock().unwrap().created.len(), 1);
        }
    }

    /// An answer about a room the binding names, or that holds the known
    /// name, that breaks off says nothing about whose room it is: the push
    /// fails and no other room is made; the next one finds the room.
    #[tokio::test]
    async fn a_broken_answer_makes_no_second_room() {
        let known = service_room_name("me", 0);
        let flags = [(FLAGS_KEY, serde_json::json!({ "rooms": {} }))];
        for part in ["rooms.info?roomId", "rooms.info?roomName"] {
            let server = Arc::new(std::sync::Mutex::new(NameServer::default()));
            {
                let mut s = server.lock().unwrap();
                s.held.insert(known.clone(), None);
                s.rooms.insert("Bound".into(), info("Bound", 0, "p"));
                s.bind("Bound");
                s.break_off = Some(part);
            }
            let mut store = new_device(&server).await;
            assert!(FieldsStore::write(&mut store, &flags).await.is_err());
            assert!(server.lock().unwrap().created.is_empty(), "{part}");
            server.lock().unwrap().break_off = None;
            FieldsStore::write(&mut store, &flags).await.unwrap();
            assert_eq!(store.rid(), Some("Bound"));
            assert!(server.lock().unwrap().created.is_empty());
        }
    }

    /// Pushes that fail right after they made a room leave no more than one
    /// behind for each name: the next push takes it up.
    #[tokio::test]
    async fn rooms_left_behind_are_taken_up() {
        let flags = [(FLAGS_KEY, serde_json::json!({ "rooms": {} }))];
        // (the known name is taken, refused, broken off, rooms made)
        let cases: [(bool, &[&'static str], Option<&'static str>, usize); 3] = [
            (false, &["setPreferences", "rooms.delete"], None, 1),
            (true, &["setPreferences", "rooms.delete"], None, 1),
            // Not known whether the room was made: its name tells later.
            (false, &[], Some("groups.create"), 2),
        ];
        for (taken, refuse, break_off, made) in cases {
            let server = Arc::new(std::sync::Mutex::new(NameServer::default()));
            {
                let mut s = server.lock().unwrap();
                if taken {
                    s.held.insert(service_room_name("me", 0), None);
                }
                s.refuse = refuse.to_vec();
                s.break_off = break_off;
            }
            let shared = Shared::default();
            for _ in 0..5 {
                let mut store = new_device(&server)
                    .await
                    .with_unbound(shared.unbound.clone());
                let res = FieldsStore::write(&mut store, &flags).await;
                // A name of its own is found again, whatever its answer was.
                assert!(res.is_err() || break_off.is_some());
            }
            {
                let mut s = server.lock().unwrap();
                assert_eq!(s.created.len(), made, "{:?}", s.created);
                s.refuse.clear();
                s.break_off = None;
            }
            let mut store = new_device(&server)
                .await
                .with_unbound(shared.unbound.clone());
            FieldsStore::write(&mut store, &flags).await.unwrap();
            let rid = store.rid().unwrap().to_owned();
            let s = server.lock().unwrap();
            assert_eq!(s.created.len(), made);
            assert!(s.rooms.contains_key(&rid) && store.binding.contains(&rid));
        }
    }

    /// What is left behind belongs to the account it was made for.
    #[tokio::test]
    async fn a_room_left_behind_is_not_another_accounts() {
        let server = Arc::new(std::sync::Mutex::new(NameServer::default()));
        let mut store = new_device(&server).await;
        store.unbound(|u| u.rid = Some("Left".into()));
        assert_eq!(store.unbound(|u| u.rid.clone()).as_deref(), Some("Left"));
        store.uid = "other".into();
        assert_eq!(store.unbound(|u| u.rid.clone()), None);
    }

    /// A room the binding names that cannot be read stops the sync: a second
    /// room would hide what the first one holds.
    #[tokio::test]
    async fn an_unreadable_bound_room_stops_the_sync() {
        let known = service_room_name("me", 0);
        let mut refused = info("Bound", 0, "p");
        refused["_id"] = "i".repeat(300).into();
        for unreadable in [info("Bound", 300 * 1024, "p"), refused] {
            let server = Arc::new(std::sync::Mutex::new(NameServer::default()));
            {
                let mut s = server.lock().unwrap();
                s.held.insert(known.clone(), None);
                s.rooms.insert("Bound".into(), unreadable);
                s.bind("Bound");
            }
            let mut store = new_device(&server).await;
            let flags = [(FLAGS_KEY, serde_json::json!({ "rooms": {} }))];
            assert!(FieldsStore::write(&mut store, &flags).await.is_err());
            assert!(server.lock().unwrap().created.is_empty());
        }
    }

    fn synced() -> FlagSync {
        let mut s = FlagSync::default();
        s.follow_account(Some("me"), |_| FlagBlob::default());
        s
    }

    fn room(rid: &str) -> FlagEdit {
        FlagEdit::Room {
            rid: rid.into(),
            color: Some(FlagColor::Red),
        }
    }

    fn outcome(keys: Vec<(&'static str, u64)>, copies: Vec<ServiceFields>) -> Outcome {
        Outcome {
            keys,
            res: Ok(StoredFields {
                copies,
                rid: Some("svc".into()),
            }),
        }
    }

    #[test]
    fn keys_join_a_push_and_take_their_part_of_the_result() {
        let mut ws = ws();
        let mut s = synced();
        let t0 = Instant::now();
        assert!(s.edit(&mut ws, &room("r1"), "dev", t0).unwrap());
        let flags: &mut BlobSync<FlagsKey> = &mut s;
        assert!(!flags.wants_push(&ws, t0), "still coalescing");
        assert!(Syncing::ready(flags, &ws), "but can go along");
        assert!(flags.wants_push(&ws, t0 + COALESCE));
        let out = flags.start();
        assert_eq!(out.key, FLAGS_KEY);
        assert!(s.in_flight && !Syncing::ready(&*s, &ws));
        let written = s.overlay().clone();
        let mut f = ServiceFields::new("me");
        f.set(FLAGS_KEY, written.to_value());
        // Another key's result, or an older session's: not ours.
        let e = s.epoch;
        assert!(
            s.finish(&outcome(vec![("rustketOther", e)], vec![f.clone()]))
                .is_none()
        );
        assert!(
            s.finish(&outcome(vec![(FLAGS_KEY, e + 1)], vec![f.clone()]))
                .is_none()
        );
        let (epoch, res) = s.finish(&outcome(vec![(FLAGS_KEY, e)], vec![f])).unwrap();
        let p = res.unwrap();
        assert_eq!(
            (p.written, p.rid.as_deref()),
            (written.clone(), Some("svc"))
        );
        let p = Pushed {
            written: written.clone(),
            stored: written.clone(),
            rid: None,
        };
        s.pushed(epoch, Ok(p), t0);
        assert!(!s.in_flight);
        // A result that does not hold the entries lost to another writer.
        s.edit(&mut ws, &room("r2"), "dev", t0).unwrap();
        let flags: &mut BlobSync<FlagsKey> = &mut s;
        flags.start();
        let lost = outcome(vec![(FLAGS_KEY, s.epoch)], vec![ServiceFields::new("me")]);
        let (_, res) = s.finish(&lost).unwrap();
        assert!(matches!(res, Err(PushFailure::Conflict)));
    }

    /// A budgeted key for the tests, with flag-shaped entries; the
    /// workspace never shows it (stored and overlay stay empty there).
    #[derive(Debug, Clone, Default, PartialEq)]
    struct Toy(FlagBlob);

    impl SyncBlob for Toy {
        const KEY: &'static str = "rustketToy";
        const FORMAT: u64 = rustket_core::flags::FLAGS_FORMAT;
        fn from_value_at(v: Option<&Value>, now_ms: i64) -> Self {
            Self(FlagBlob::from_value_at(v, now_ms))
        }
        fn to_value_over_at(&self, copies: &[Self], now_ms: i64) -> Value {
            let copies: Vec<FlagBlob> = copies.iter().map(|c| c.0.clone()).collect();
            self.0.to_value_over_at(&copies, now_ms)
        }
        fn merge(&mut self, other: &Self) -> bool {
            self.0.merge(&other.0)
        }
        fn covers_at(&self, other: &Self, now_ms: i64) -> bool {
            self.0.covers_at(&other.0, now_ms)
        }
        fn uncovered_by_at(&self, stored: &Self, now_ms: i64) -> Self {
            Self(self.0.uncovered_by_at(&stored.0, now_ms))
        }
        fn prune_covered_at(&mut self, stored: &Self, now_ms: i64) -> bool {
            self.0.prune_covered_at(&stored.0, now_ms)
        }
        fn is_empty(&self) -> bool {
            SyncBlob::is_empty(&self.0)
        }
        fn len(&self) -> usize {
            SyncBlob::len(&self.0)
        }
    }

    impl EditBlob for Toy {
        type Edit = FlagEdit;
        type Error = FlagError;
        fn apply_edit(
            &mut self,
            stored: &Self,
            edit: &FlagEdit,
            now_ms: i64,
            device: &str,
        ) -> Result<bool, FlagError> {
            self.0.apply_edit(&stored.0, edit, now_ms, device)
        }
        fn too_large() -> FlagError {
            FlagError::Full
        }
    }

    #[derive(Debug, Default)]
    struct ToyKey;

    static EMPTY: std::sync::LazyLock<Toy> = std::sync::LazyLock::new(Toy::default);

    impl ServiceKey for ToyKey {
        type Blob = Toy;
        const DIRTY: Dirty = Dirty::LATER;
        const LOG: &'static str = "toy";
        fn stored(_: &Workspace) -> &Toy {
            &EMPTY
        }
        fn overlay(_: &Workspace) -> &Toy {
            &EMPTY
        }
        fn set_overlay(_: &mut Workspace, _: Toy) {}
    }

    fn toy_synced() -> BlobSync<ToyKey> {
        let mut s = BlobSync::<ToyKey>::default();
        s.follow_account(Some("me"), |_| Toy::default());
        s
    }

    fn long_id(n: usize) -> String {
        format!("{n:0>120}")
    }

    #[test]
    fn edits_over_the_budget_are_refused() {
        let mut ws = ws();
        let mut s = toy_synced();
        let t0 = Instant::now();
        // Long ids fill the budget long before the item cap.
        let mut n = 0;
        let refused = loop {
            match s.edit(&mut ws, &room(&long_id(n)), "dev", t0) {
                Ok(true) => n += 1,
                Ok(false) => unreachable!(),
                Err(e) => break e,
            }
            assert!(n < rustket_core::flags::MAX_FLAGGED_ITEMS, "never refused");
        };
        assert_eq!(refused, Toy::too_large());
        assert!(s.overlay().budget_bytes(now_ms()) <= core::BUDGET_BYTES);
        // Removing still works.
        let gone = FlagEdit::Room {
            rid: long_id(0),
            color: None,
        };
        assert_eq!(s.edit(&mut ws, &gone, "dev", t0), Ok(true));
    }

    const DAY_MS: i64 = 24 * 3600 * 1000;

    /// Removed thread flags of DMs (real-shaped: 17-character ids, a
    /// 34-character room id, a 17-character device id) stamped `age_ms` ago:
    /// 116 bytes each as written.
    fn removed_flags(count: usize, age_ms: i64) -> FlagBlob {
        let t = now_ms() - age_ms;
        let threads: serde_json::Map<String, Value> = (0..count)
            .map(|n| {
                let rid = format!("u{n:0>16}v{n:0>16}");
                let entry =
                    serde_json::json!({"c": null, "rid": rid, "t": t, "d": "Zx9Yw8Vu7Ts6Rq5Po"});
                (format!("T{n:0>16}"), entry)
            })
            .collect();
        FlagBlob::from_value_at(
            Some(&serde_json::json!({"v": 1, "threads": threads})),
            now_ms(),
        )
    }

    fn flags_with(ws: &mut Workspace, blob: &FlagBlob) -> FlagSync {
        let mut s = FlagSync::default();
        s.follow_account(Some("me"), |_| blob.clone());
        s.apply(ws);
        s
    }

    fn dm_thread(n: usize, color: Option<FlagColor>) -> FlagEdit {
        FlagEdit::Thread {
            rid: format!("a{n:0>16}b{n:0>16}"),
            tmid: format!("N{n:0>16}"),
            color,
        }
    }

    /// Flags removed in the last 30 days count: past
    /// [`core::FLAGS_BUDGET_BYTES`] a new flag is refused with
    /// [`FlagError::Budget`] (not `Full`: far fewer than 1,000 are flagged),
    /// and once those removals are 30 days old it passes.
    #[test]
    fn flag_edits_past_their_budget_are_refused_and_heal_after_expiry() {
        let mut ws = ws();
        let mut flags = flags_with(&mut ws, &removed_flags(1680, DAY_MS));
        let t0 = Instant::now();
        let mut n = 0;
        let refused = loop {
            match flags.edit(&mut ws, &dm_thread(n, Some(FlagColor::Blue)), "dev", t0) {
                Ok(true) => n += 1,
                Ok(false) => unreachable!(),
                Err(e) => break e,
            }
            assert!(n < 100, "never refused");
        };
        assert_eq!(refused, FlagError::Budget);
        assert!(n > 0, "room for some");
        assert_eq!(ws.flags().len(), n);
        let shown = service_bytes(&ws, now_ms());
        assert!(shown <= core::FLAGS_BUDGET_BYTES, "{shown}");
        assert!(shown > core::FLAGS_BUDGET_BYTES - 120, "{shown}");
        // A month on: the removals were 31 days ago.
        let mut later = flags.overlay().clone();
        for m in later.threads.values_mut().filter(|m| m.color.is_none()) {
            m.stamp.t -= 30 * DAY_MS;
        }
        let mut flags = flags_with(&mut ws, &later);
        assert_eq!(ws.flags().len(), n);
        assert_eq!(
            flags.edit(&mut ws, &dm_thread(n, Some(FlagColor::Blue)), "dev", t0),
            Ok(true)
        );
        assert!(service_bytes(&ws, now_ms()) < 64 * 1024);
    }

    /// Removing always passes, also over the budget (written by an older
    /// build) and when the removal makes the stored form longer: an entry
    /// without a stamp (a bare color) becomes a stamped removal.
    #[test]
    fn a_flag_removal_always_passes_over_the_budget() {
        let mut ws = ws();
        let mut over = removed_flags(1700, DAY_MS);
        let stamped = |c: &str, d: &str| serde_json::json!({"c": c, "rid": "u0000000000000001v0000000000000002", "t": now_ms() - DAY_MS, "d": d});
        over.merge(&FlagBlob::from_value_at(
            Some(&serde_json::json!({
                "rooms": {"Rbare": "red", "Rgreen": {"c": "green", "t": 5, "d": "x"}},
                "threads": {"Tother": stamped("purple", "x"), "Tmine": stamped("orange", "dev")},
                "names": {"blue": {"n": "Срочно", "t": 5, "d": "x"}},
            })),
            now_ms(),
        ));
        let mut flags = flags_with(&mut ws, &over);
        assert!(service_bytes(&ws, now_ms()) > core::FLAGS_BUDGET_BYTES);
        let t0 = Instant::now();
        assert_eq!(
            flags.edit(&mut ws, &dm_thread(0, Some(FlagColor::Red)), "dev", t0),
            Err(FlagError::Budget)
        );
        let removals = [
            room_off("Rbare"),
            FlagEdit::Thread {
                rid: "u0000000000000001v0000000000000002".into(),
                tmid: "Tother".into(),
                color: None,
            },
            FlagEdit::Thread {
                rid: "u0000000000000001v0000000000000002".into(),
                tmid: "Tmine".into(),
                color: None,
            },
            FlagEdit::ClearColor(FlagColor::Green),
            FlagEdit::Rename {
                color: FlagColor::Blue,
                name: None,
            },
        ];
        let mut grew = false;
        for e in &removals {
            let before = service_bytes(&ws, now_ms());
            assert_eq!(
                flags.edit(&mut ws, e, "dev-of-a-longer-id", t0),
                Ok(true),
                "{e:?}"
            );
            grew |= service_bytes(&ws, now_ms()) > before;
        }
        assert!(grew, "a removal that grows the stored form passed too");
        assert!(ws.flags().is_empty());
        assert_eq!(ws.flags().name(FlagColor::Blue), None);
    }

    fn room_off(rid: &str) -> FlagEdit {
        FlagEdit::Room {
            rid: rid.into(),
            color: None,
        }
    }

    /// Later's edits (64 KiB of all keys) count the flags' removals of the
    /// last 30 days, and no longer once they expired.
    #[test]
    fn later_edits_count_flag_tombstones() {
        use rustket_core::later::{LaterBlob, LaterEdit, LaterStatus};
        let done = LaterEdit::Status {
            rid: "r1".into(),
            mid: "m1".into(),
            ts_ms: None,
            status: LaterStatus::Done,
        };
        let t0 = Instant::now();
        // 600 removals (about 68 KiB), no flag left.
        for (age, fits) in [(DAY_MS, false), (31 * DAY_MS, true)] {
            let mut ws = ws();
            let _flags = flags_with(&mut ws, &removed_flags(600, age));
            assert!(ws.flags().is_empty());
            let mut later = super::super::later_sync::LaterSync::default();
            later.follow_account(Some("me"), |_| LaterBlob::default());
            let res = later.edit(&mut ws, &done, "dev", t0);
            assert_eq!(res.is_ok(), fits, "{age}: {res:?}");
        }
    }

    #[test]
    fn seeds_older_than_the_last_write_are_not_used() {
        let before = ServiceFields::new("me");
        let mut mine = FlagBlob::default();
        mine.edit(&FlagBlob::default(), &room("r1"), 5, "dev")
            .unwrap();
        let mut after = before.clone();
        after.set(FLAGS_KEY, mine.to_value());
        let last = LastWrite::Wrote {
            rid: "svc".into(),
            fields: after.clone(),
        };
        let (keys, now) = (key_checks(), now_ms());
        assert!(!last.trusts("svc", &before, &keys, now));
        assert!(last.trusts("svc", &after, &keys, now));
        assert!(LastWrite::Nothing.trusts("svc", &before, &keys, now));
        // Another device's flag on top of the write: used as it is.
        let mut theirs = mine.clone();
        theirs.edit(&mine, &room("r2"), 6, "other").unwrap();
        let mut newer = after.clone();
        newer.set(FLAGS_KEY, theirs.to_value());
        assert!(last.trusts("svc", &newer, &keys, now));
        let mut flagged = LastWrite::Wrote {
            rid: "svc".into(),
            fields: newer.clone(),
        };
        assert!(!flagged.trusts("svc", &after, &keys, now));
        flagged = LastWrite::Unknown;
        assert!(!flagged.trusts("svc", &newer, &keys, now));
    }

    #[test]
    fn refused_writes_keep_what_was_last_written() {
        let limited = Error::RateLimited {
            retry_after: None,
            message: None,
        };
        assert!(!may_be_stored(&limited));
        let denied = Error::from_response(
            400,
            None,
            br#"{"success":false,"error":"Not allowed [error-action-not-allowed]","errorType":"error-action-not-allowed"}"#,
        );
        assert!(!may_be_stored(&denied));
        assert!(!may_be_stored(&Error::Unauthorized {
            message: None,
            code: None
        }));
        assert!(may_be_stored(&Error::Timeout("write")));
        assert!(may_be_stored(&Error::Status {
            status: 502,
            body: String::new()
        }));
    }

    /// `me`, live, with the service room `svc` bound and as `readable`
    /// says: its fields, or dropped by the gate (`customFields` past their
    /// bounds).
    fn bound_ws(readable: bool) -> Workspace {
        let mut me = User {
            id: "me".into(),
            username: Some("me".into()),
            ..Default::default()
        };
        me.settings = serde_json::from_value(serde_json::json!({
            "preferences": { "dontAskAgainList": [
                { "action": "rustket-service-room:svc", "label": "Rustket sync" },
            ] },
        }))
        .unwrap();
        let mut ws = Workspace::new();
        ws.apply_me(me);
        ws.apply_connection(ConnectionState::Connected);
        set_svc(&mut ws, readable);
        ws
    }

    fn set_svc(ws: &mut Workspace, readable: bool) {
        use rocketchat::models::{RoomType, Subscription, UserRef};
        use rustket_core::workspace::Change;
        let mut f = ServiceFields::new("me");
        f.set(
            FLAGS_KEY,
            serde_json::json!({ "rooms": { "A": { "c": "red", "t": 5 } } }),
        );
        let fields = readable.then(|| f.to_custom_fields());
        let me = UserRef {
            id: "me".into(),
            username: Some("me".into()),
            name: None,
        };
        let mut sub = Subscription {
            id: "sub-svc".into(),
            rid: "svc".into(),
            name: "rustket-sync-me".into(),
            t: RoomType::Private,
            u: me.clone(),
            roles: Some(vec!["owner".into()]),
            custom_fields: fields.clone(),
            ..Default::default()
        };
        sub.bounded.custom_fields_dropped = !readable;
        let mut room = Room {
            id: "svc".into(),
            t: RoomType::Private,
            u: Some(me),
            users_count: Some(1),
            custom_fields: fields,
            ..Default::default()
        };
        room.bounded.custom_fields_dropped = !readable;
        ws.apply_subscription(Change::Updated, sub);
        ws.apply_room(Change::Updated, room);
        assert_eq!(ws.service_data_unreadable(), !readable);
    }

    /// A push starts from what the subscriptions show: the copy the
    /// workspace shows for an unreadable room is never a seed.
    #[test]
    fn fallback_never_seeds_a_push() {
        let mut ws = bound_ws(true);
        let rooms = ws.service_rooms().to_vec();
        assert_eq!(push_seeds(&ws, &rooms).len(), 1, "a readable room seeds");
        set_svc(&mut ws, false);
        assert_eq!(ws.service_copies().count(), 1);
        assert_eq!(
            ws.room_flag("A"),
            Some(rustket_core::flags::FlagColor::Red),
            "shown from the copy"
        );
        let rooms = ws.service_rooms().to_vec();
        assert_eq!(rooms, ["svc"]);
        assert!(push_seeds(&ws, &rooms).is_empty());
    }

    /// Runs the pushes of `s` until it gives up, each failing with `e`
    /// (the planner's times, as `take_parts` sees them; `follow` between,
    /// as every update calls it). Returns the time of the last.
    fn fail_until_given_up(
        s: &mut BlobSync<ToyKey>,
        ws: &mut Workspace,
        e: fn() -> Error,
        mut now: Instant,
    ) -> Instant {
        for _ in 0..MAX_OTHER_FAILURES {
            now = match s.plan(ws, now) {
                Next::Push => now,
                Next::Wait(at) => at,
                Next::Idle => panic!("idle before giving up: {:?}", s.status()),
            };
            let parts = take_parts(ws, &mut [&mut *s], now).unwrap();
            assert_eq!(parts.len(), 1);
            let out = s.pushed(s.epoch, Err(PushFailure::Store(Failure::from(e()))), now);
            s.follow(ws, None, now);
            if !out.is_empty() {
                break;
            }
        }
        assert!(matches!(s.status(), Status::Failed(_)), "{:?}", s.status());
        assert_eq!(s.plan(ws, now + MAX_PAUSE), Next::Idle);
        now
    }

    /// A push given up because the service room could not be read goes out
    /// again, without a new edit, once the workspace (which showed the room
    /// unreadable) reads it again: on the next `follow`, which every update
    /// runs (`App::after_update` → `tick`). Each resume needs such a turn:
    /// a push that keeps failing while the room reads gives up for good.
    #[test]
    fn a_sync_stopped_by_an_unreadable_room_resumes_when_it_reads() {
        let mut ws = bound_ws(false);
        let mut s = toy_synced();
        let t0 = Instant::now();
        s.edit(&mut ws, &room("r1"), "dev", t0).unwrap();
        let now = fail_until_given_up(&mut s, &mut ws, || Error::ServiceDataUnreadable, t0);
        s.follow(&mut ws, None, now);
        assert!(matches!(s.status(), Status::Failed(_)));
        // The room reads again.
        set_svc(&mut ws, true);
        s.follow(&mut ws, None, now);
        assert_eq!(s.status(), Status::Pending);
        assert_eq!(s.plan(&ws, now + PUSH_SPACING), Next::Push);
        // Its pushes fail the same way while the workspace reads it: given
        // up, and no resume without a new turn.
        let now = fail_until_given_up(
            &mut s,
            &mut ws,
            || Error::ServiceDataUnreadable,
            now + PUSH_SPACING,
        );
        s.follow(&mut ws, None, now + MAX_PAUSE);
        assert!(matches!(s.status(), Status::Failed(_)));
        set_svc(&mut ws, false);
        s.follow(&mut ws, None, now);
        assert!(matches!(s.status(), Status::Failed(_)));
        set_svc(&mut ws, true);
        s.follow(&mut ws, None, now);
        assert_eq!(s.status(), Status::Pending);
    }

    /// A gateway's 401 page is no refusal of the server: tried on.
    #[test]
    fn a_gateways_page_gives_nothing_up() {
        let mut ws = bound_ws(true);
        let mut s = toy_synced();
        let mut now = Instant::now();
        s.edit(&mut ws, &room("r1"), "dev", now).unwrap();
        for _ in 0..=MAX_OTHER_FAILURES {
            now = match s.plan(&ws, now) {
                Next::Push => now,
                Next::Wait(at) => at,
                Next::Idle => panic!("given up"),
            };
            take_parts(&ws, &mut [&mut s], now).unwrap();
            let page = Error::Unauthorized {
                message: Some("<html>sign in</html>".into()),
                code: None,
            };
            let failed = PushFailure::Store(Failure::from(page));
            assert!(s.pushed(s.epoch, Err(failed), now).is_empty());
            s.follow(&mut ws, None, now);
        }
    }

    /// Other give-ups keep waiting for an edit, a session or an account
    /// change, also when the service room turns unreadable and reads again:
    /// a refusal of the server, and a refused own record (an own `/me` past
    /// the bound from `read_service_binding`, `Error::Refused`; before 9a a
    /// serde error, which gave up the same way).
    #[test]
    fn other_give_ups_still_wait_for_an_edit() {
        let unauthorized = || Error::Unauthorized {
            message: Some("You must be logged in to do this.".into()),
            code: None,
        };
        for (n, e) in [unauthorized as fn() -> Error, || Error::Refused]
            .into_iter()
            .enumerate()
        {
            let mut ws = bound_ws(true);
            let mut s = toy_synced();
            let t0 = Instant::now();
            s.edit(&mut ws, &room("r1"), "dev", t0).unwrap();
            let now = fail_until_given_up(&mut s, &mut ws, e, t0);
            for readable in [false, true] {
                set_svc(&mut ws, readable);
                s.follow(&mut ws, None, now);
                assert!(matches!(s.status(), Status::Failed(_)), "{n}");
                assert_eq!(s.plan(&ws, now + MAX_PAUSE), Next::Idle, "{n}");
            }
            s.edit(&mut ws, &room("r2"), "dev", now).unwrap();
            assert_eq!(s.status(), Status::Pending, "{n}");
        }
    }

    /// One service room in memory, shared by the stores of pushes and of a
    /// recovery, written like the server does it (whole-object
    /// replacement): what each store did, in order.
    #[derive(Default)]
    struct Script {
        stored: Option<ServiceFields>,
        log: Vec<(&'static str, &'static str)>,
    }

    /// A store over a [`Script`] that checks every read and write runs
    /// under the server's lock and yields after it (so that concurrent
    /// tasks would interleave there if nothing kept them apart).
    struct ScriptStore {
        who: &'static str,
        room: Arc<std::sync::Mutex<Script>>,
        lock: Arc<tokio::sync::Mutex<LastWrite>>,
        last: LastWrite,
        fields: Option<ServiceFields>,
    }

    impl ScriptStore {
        fn new(who: &'static str, room: &Arc<std::sync::Mutex<Script>>, shared: &Shared) -> Self {
            Self {
                who,
                room: room.clone(),
                lock: shared.lock.clone(),
                last: LastWrite::Nothing,
                fields: None,
            }
        }

        async fn step(&mut self, what: &'static str) -> Option<ServiceFields> {
            assert!(
                self.lock.try_lock().is_err(),
                "{} {what} outside the lock",
                self.who
            );
            let stored = {
                let mut room = self.room.lock().unwrap();
                room.log.push((self.who, what));
                room.stored.clone()
            };
            tokio::task::yield_now().await;
            stored
        }
    }

    impl FieldsStore for ScriptStore {
        type Error = Error;

        async fn read(&mut self) -> Result<Vec<ServiceFields>, Error> {
            self.fields = self.step("read").await;
            Ok(self.fields.clone().into_iter().collect())
        }

        async fn write(&mut self, values: &[(&'static str, Value)]) -> Result<(), Error> {
            self.step("write").await;
            let mut f = self
                .fields
                .take()
                .unwrap_or_else(|| ServiceFields::new("me"));
            for (k, v) in values {
                f.set(k, v.clone());
            }
            self.room.lock().unwrap().stored = Some(f.clone());
            self.last = LastWrite::Wrote {
                rid: "svc".into(),
                fields: f,
            };
            Ok(())
        }
    }

    impl Remembering for ScriptStore {
        fn remember(&mut self, last: LastWrite) {
            self.last = last;
        }

        fn last(&self) -> &LastWrite {
            &self.last
        }
    }

    impl core::Recovering for ScriptStore {
        async fn read_for_recovery(&mut self) -> Result<Option<Vec<ServiceFields>>, Error> {
            self.fields = self.step("recovery read").await;
            Ok(self.fields.clone().map(|f| vec![f]))
        }
    }

    /// The fields of a service room past the gate's bound: the marker, a
    /// live flag, 2,600 thread flags of DMs removed 40 days ago and a key
    /// of another version.
    fn crowded_fields() -> ServiceFields {
        let mut flags = removed_flags(2_600, 40 * DAY_MS).to_value_at(0);
        flags["rooms"] = serde_json::json!({ "A": { "c": "red", "t": 5, "d": "dev" } });
        let mut f = ServiceFields::new("me");
        f.set(FLAGS_KEY, flags);
        f.set("rustketProbe", serde_json::json!({ "keep": true }));
        f
    }

    fn script(fields: ServiceFields) -> Arc<std::sync::Mutex<Script>> {
        Arc::new(std::sync::Mutex::new(Script {
            stored: Some(fields),
            log: Vec::new(),
        }))
    }

    fn recovery_key(generation: u64, session: usize, uid: &str) -> RecoveryKey {
        RecoveryKey {
            generation,
            session,
            uid: uid.into(),
        }
    }

    fn outcome_of(plan: &RecoveryPlan, res: Result<core::Recovered, Error>) -> RecoveryOutcome {
        RecoveryOutcome {
            key: plan.key.clone(),
            rid: plan.rooms[0].clone(),
            res: res.map_err(Failure::from),
        }
    }

    /// While the server limits `/me` the service rooms known are those of a
    /// saved user: nothing is written until it is read.
    #[test]
    fn nothing_is_written_by_a_saved_users_binding() {
        use rocketchat::SessionEvent;
        use rustket_core::session::apply_event;
        use rustket_core::sync::{InitialData, Owed, Parts};
        let mut ws = bound_ws(false);
        let me = ws.me().cloned().unwrap();
        let mut s = toy_synced();
        let t0 = Instant::now();
        s.edit(&mut ws, &room("r1"), "dev", t0).unwrap();
        assert!(s.live(&ws));
        apply_event(&mut ws, &SessionEvent::ReadyWithoutUser);
        assert!(!s.live(&ws));
        ws.apply_initial(InitialData {
            owed: Owed {
                parts: Parts::ME,
                retry: Parts::ME,
                ..Owed::default()
            },
            ..InitialData::default()
        });
        set_svc(&mut ws, false);
        let recovers = |ws: &Workspace| {
            take_recovery(ws, &mut Shared::default(), &[&mut toy_synced()], 0, 1, t0).is_some()
        };
        assert!(!s.live(&ws) && !recovers(&ws));
        ws.apply_me_read(me, Instant::now());
        assert!(s.live(&ws) && recovers(&ws));
    }

    /// One recovery per session and room: it starts only while no push is
    /// in flight, none starts while it runs (`Shared::recovering`, which
    /// `ServerState::start_service_push` asks), and every step of it (read,
    /// check, compaction, write) runs under the server's lock, so a push
    /// started at the same time runs wholly before or after it. A
    /// transient failure is tried again a few times, after a delay.
    #[tokio::test]
    async fn recovery_runs_once_per_session_under_the_lock() {
        let mut ws = bound_ws(false);
        let mut s = toy_synced();
        let mut shared = Shared::default();
        let t0 = Instant::now();
        // A push in flight: not yet.
        s.edit(&mut ws, &room("r1"), "dev", t0).unwrap();
        let _parts = take_parts(&ws, &mut [&mut s], t0 + COALESCE).unwrap();
        assert!(take_recovery(&ws, &mut shared, &[&mut s], 0, 1, t0).is_none());
        s.pushed(
            s.epoch,
            Err(PushFailure::Store(Failure::from(
                Error::ServiceDataUnreadable,
            ))),
            t0,
        );
        let plan = take_recovery(&ws, &mut shared, &[&mut s], 0, 1, t0).unwrap();
        assert_eq!(plan.rooms, ["svc"]);
        assert_eq!(plan.uid, "me");
        assert!(shared.recovering(), "no push starts now");
        assert!(take_recovery(&ws, &mut shared, &[&mut s], 0, 1, t0).is_none());

        // The recovery and two pushes at once over one lock.
        let svc = script(crowded_fields());
        let keys = key_checks();
        let mut rec = ScriptStore::new("recovery", &svc, &shared);
        let mut p1 = ScriptStore::new("push 1", &svc, &shared);
        let mut p2 = ScriptStore::new("push 2", &svc, &shared);
        let lock = shared.lock.clone();
        let toy_part = |n: &str| -> Vec<Box<dyn Part>> {
            let mut t = Toy::default();
            t.apply_edit(&Toy::default(), &room(n), 10, "dev").unwrap();
            vec![Box::new(t)]
        };
        let (pa, pb) = (toy_part("p1"), toy_part("p2"));
        let (r1, done, r2) = tokio::join!(
            core::push_locked(&lock, &mut p1, &pa, PUSH_ATTEMPTS, now_ms()),
            core::recover_locked(&lock, &mut rec, "me", &keys, now_ms()),
            core::push_locked(&lock, &mut p2, &pb, PUSH_ATTEMPTS, now_ms()),
        );
        r1.unwrap();
        r2.unwrap();
        assert_eq!(done.unwrap(), core::Recovered::Wrote(vec![FLAGS_KEY]));
        let log = svc.lock().unwrap().log.clone();
        for who in ["recovery", "push 1", "push 2"] {
            let at: Vec<usize> = (0..log.len()).filter(|&i| log[i].0 == who).collect();
            assert!(
                at.windows(2).all(|w| w[1] == w[0] + 1),
                "{who} interleaved: {log:?}"
            );
        }
        let steps = |who| {
            log.iter()
                .filter(|(w, _)| *w == who)
                .map(|(_, s)| *s)
                .collect::<Vec<_>>()
        };
        assert_eq!(steps("recovery"), ["recovery read", "write"]);
        let stored = svc.lock().unwrap().stored.clone().unwrap();
        assert_eq!(
            stored.get("rustketProbe"),
            Some(&serde_json::json!({ "keep": true }))
        );
        let flags = FlagBlob::from_value_at(stored.get(FLAGS_KEY), now_ms());
        assert!(flags.threads.is_empty() && flags.rooms.contains_key("A"));

        // Done: not again in this session, also while the room still reads
        // as unreadable; pushes may start again.
        recovery_done(
            &mut shared,
            &outcome_of(&plan, Ok(core::Recovered::Wrote(vec![FLAGS_KEY]))),
            t0,
        );
        assert!(!shared.recovering());
        assert!(take_recovery(&ws, &mut shared, &[&mut s], 0, 1, t0).is_none());

        // A new session (a session restart, another account): once more.
        let plan = take_recovery(&ws, &mut shared, &[&mut s], 0, 2, t0).unwrap();
        // While it runs, a result of another session changes nothing:
        // another address, another generation at the same address, another
        // account (each differs from the running key in one part).
        for key in [
            recovery_key(0, 7, "me"),
            recovery_key(1, 2, "me"),
            recovery_key(0, 2, "you"),
        ] {
            for res in [
                Ok(core::Recovered::Unchanged),
                Err(Failure::from(Error::Timeout("read"))),
            ] {
                let stale = RecoveryOutcome {
                    key: key.clone(),
                    rid: "svc".into(),
                    res,
                };
                recovery_done(&mut shared, &stale, t0);
                let r = &shared.recovery;
                assert_eq!(r.running.as_deref(), Some("svc"), "{key:?}");
                assert!(r.done.is_empty(), "{key:?}");
                assert_eq!((r.failures, r.retry_at), (0, None), "{key:?}");
            }
        }
        // A transient failure: tried again after a delay, a few times,
        // then not in this session.
        let mut now = t0;
        for n in 1..RECOVERY_ATTEMPTS {
            recovery_done(
                &mut shared,
                &outcome_of(&plan, Err(Error::Timeout("read"))),
                now,
            );
            assert!(!shared.recovering());
            assert!(
                take_recovery(&ws, &mut shared, &[&mut s], 0, 2, now).is_none(),
                "{n}"
            );
            now += retry_delay(n);
            assert!(
                take_recovery(&ws, &mut shared, &[&mut s], 0, 2, now).is_some(),
                "{n}"
            );
        }
        recovery_done(
            &mut shared,
            &outcome_of(&plan, Err(Error::Timeout("read"))),
            now,
        );
        assert!(take_recovery(&ws, &mut shared, &[&mut s], 0, 2, now + MAX_PAUSE).is_none());
        // Anything else ends it at once.
        let plan = take_recovery(&ws, &mut shared, &[&mut s], 0, 3, now).unwrap();
        recovery_done(
            &mut shared,
            &outcome_of(&plan, Err(Error::ServiceDataUnreadable)),
            now,
        );
        assert!(take_recovery(&ws, &mut shared, &[&mut s], 0, 3, now + MAX_PAUSE).is_none());
    }

    /// A sign-out while a recovery runs (its result is then dropped as
    /// stale) ends the recovery with the session, also when the next
    /// session's handle gets the old one's address: nothing runs, pushes
    /// may start, the room may be recovered again, and a late result of the
    /// old session changes nothing.
    #[test]
    fn a_sign_out_ends_the_recovery_also_at_the_same_address() {
        let ws = bound_ws(false);
        let mut s = toy_synced();
        let mut shared = Shared::default();
        let t0 = Instant::now();
        let old = take_recovery(&ws, &mut shared, &[&mut s], 0, 1, t0).unwrap();
        assert!(shared.recovering());
        // `ServerState::reset`.
        shared.end_session();
        assert!(!shared.recovering(), "a push may start");
        // The next session, at the same address.
        let new = take_recovery(&ws, &mut shared, &[&mut s], 1, 1, t0).unwrap();
        assert!(shared.recovering());
        recovery_done(
            &mut shared,
            &outcome_of(&old, Ok(core::Recovered::Unchanged)),
            t0,
        );
        assert!(shared.recovering(), "the old session's result is ignored");
        recovery_done(
            &mut shared,
            &outcome_of(&new, Ok(core::Recovered::Unchanged)),
            t0,
        );
        assert!(!shared.recovering());
        assert!(take_recovery(&ws, &mut shared, &[&mut s], 1, 1, t0).is_none());
    }

    /// A new session at a new generation while a recovery runs, without
    /// `end_session` (the session ended and the user pressed Retry, which
    /// bumps the generation without `ServerState::reset`), also at the old
    /// address: the state is replaced, nothing of the old session stays, the
    /// room may be recovered at once, and the old result changes nothing.
    #[test]
    fn a_new_generation_replaces_a_running_recovery() {
        let ws = bound_ws(false);
        let mut s = toy_synced();
        let mut shared = Shared::default();
        let t0 = Instant::now();
        let first = take_recovery(&ws, &mut shared, &[&mut s], 0, 1, t0).unwrap();
        recovery_done(
            &mut shared,
            &outcome_of(&first, Err(Error::Timeout("read"))),
            t0,
        );
        let at = t0 + retry_delay(1);
        assert_eq!(recovery_wake_at(&mut shared, t0), Some(at));
        let old = take_recovery(&ws, &mut shared, &[&mut s], 0, 1, at).unwrap();
        assert_eq!(shared.recovery.failures, 1);
        // Retry: generation 1, the same address.
        let new = take_recovery(&ws, &mut shared, &[&mut s], 1, 1, at);
        assert!(new.is_some(), "the new session recovers the room at once");
        let r = &shared.recovery;
        assert_eq!(r.session, Some(recovery_key(1, 1, "me")));
        assert_eq!(r.running.as_deref(), Some("svc"));
        assert_eq!((r.failures, r.retry_at, r.timer), (0, None, None));
        assert!(r.done.is_empty());
        recovery_done(
            &mut shared,
            &outcome_of(&old, Ok(core::Recovered::Unchanged)),
            at,
        );
        assert!(shared.recovering(), "the old session's result is ignored");
        assert!(shared.recovery.done.is_empty());
        let new = new.unwrap();
        recovery_done(
            &mut shared,
            &outcome_of(&new, Err(Error::Timeout("read"))),
            at,
        );
        assert_eq!(shared.recovery.failures, 1, "counted from the new session");
    }

    /// What `ServerState::start_service_recovery` does at session 1 of
    /// generation 0, without a session: a recovery it starts (`Ok`), or
    /// the wake-up it sets (`Err`, `None` for none).
    fn start_or_wake(
        ws: &Workspace,
        shared: &mut Shared,
        s: &mut BlobSync<ToyKey>,
        now: Instant,
    ) -> Result<RecoveryPlan, Option<Instant>> {
        match take_recovery(ws, shared, &[&mut *s], 0, 1, now) {
            Some(plan) => Ok(plan),
            None => Err(recovery_wake_at(shared, now)),
        }
    }

    /// A recovery of `svc` that failed once for a moment: its retry time,
    /// and the wake-up set for it once.
    fn failed_once(
        ws: &Workspace,
        shared: &mut Shared,
        s: &mut BlobSync<ToyKey>,
        t0: Instant,
    ) -> Instant {
        let plan = start_or_wake(ws, shared, s, t0).unwrap();
        recovery_done(shared, &outcome_of(&plan, Err(Error::Timeout("read"))), t0);
        let at = t0 + retry_delay(1);
        assert_eq!(shared.recovery.retry_at, Some(at));
        assert_eq!(start_or_wake(ws, shared, s, t0).unwrap_err(), Some(at));
        assert_eq!(
            start_or_wake(ws, shared, s, t0).unwrap_err(),
            None,
            "one wake-up while it is set"
        );
        at
    }

    /// Before the retry time one wake-up is set; once it fired and the time
    /// has passed, an update that cannot start the retry (offline) sets
    /// none, and the first one that can starts it.
    #[test]
    fn a_passed_retry_time_sets_no_wake_up_while_offline() {
        let mut ws = bound_ws(false);
        let mut s = toy_synced();
        let mut shared = Shared::default();
        let t0 = Instant::now();
        let at = failed_once(&ws, &mut shared, &mut s, t0);
        recovery_woken(&mut shared, at);
        ws.apply_connection(ConnectionState::Disconnected);
        for n in 0..3u32 {
            let now = at + Duration::from_millis(u64::from(n));
            assert_eq!(
                start_or_wake(&ws, &mut shared, &mut s, now).unwrap_err(),
                None
            );
            assert_eq!(shared.recovery.timer, None, "{n}");
        }
        ws.apply_connection(ConnectionState::Connected);
        let plan = start_or_wake(&ws, &mut shared, &mut s, at + Duration::from_millis(3));
        assert!(plan.is_ok(), "the retry starts at once");
        assert!(shared.recovering());
        assert_eq!(shared.recovery.timer, None);
    }

    /// A room that reads again after a failed recovery needs no retry: no
    /// wake-up is set once the time has passed, at any update.
    #[test]
    fn a_room_that_reads_again_sets_no_wake_up() {
        let mut ws = bound_ws(false);
        let mut s = toy_synced();
        let mut shared = Shared::default();
        let t0 = Instant::now();
        let at = failed_once(&ws, &mut shared, &mut s, t0);
        set_svc(&mut ws, true);
        assert!(!ws.service_data_unreadable());
        recovery_woken(&mut shared, at);
        for n in 0..3u32 {
            let now = at + Duration::from_secs(u64::from(n));
            assert_eq!(
                start_or_wake(&ws, &mut shared, &mut s, now).unwrap_err(),
                None
            );
            assert_eq!(shared.recovery.timer, None, "{n}");
        }
        assert!(!shared.recovering());
    }

    /// A wake-up that comes before its time sets one for the rest of it.
    #[test]
    fn an_early_wake_up_waits_for_the_rest_once() {
        let ws = bound_ws(false);
        let mut s = toy_synced();
        let mut shared = Shared::default();
        let t0 = Instant::now();
        let at = failed_once(&ws, &mut shared, &mut s, t0);
        let early = at - Duration::from_millis(500);
        recovery_woken(&mut shared, at);
        assert_eq!(
            start_or_wake(&ws, &mut shared, &mut s, early).unwrap_err(),
            Some(at)
        );
        assert_eq!(
            start_or_wake(&ws, &mut shared, &mut s, early).unwrap_err(),
            None
        );
        // A wake-up of an older time leaves this one set.
        recovery_woken(&mut shared, t0);
        assert_eq!(shared.recovery.timer, Some(at));
        recovery_woken(&mut shared, at);
        assert!(start_or_wake(&ws, &mut shared, &mut s, at).is_ok());
    }

    /// Requests a [`mock_server`] received: method and path, and the body.
    type Seen = Arc<std::sync::Mutex<Vec<(String, Value)>>>;

    /// [`http_server`] where `groups.setCustomFields` gets [`group`], every
    /// other request `sub`.
    async fn mock_server(sub: Value) -> (RestClient, Seen) {
        let seen: Seen = Arc::default();
        let log = seen.clone();
        let rest = http_server(move |path, body| {
            log.lock().unwrap().push((path.to_owned(), body.clone()));
            let reply = if path.contains("setCustomFields") {
                group()
            } else {
                sub.clone()
            };
            (200, reply)
        })
        .await;
        (rest, seen)
    }

    /// The status of [`http_server`] for an answer that breaks off.
    const BROKEN: u16 = 0;

    /// A plain HTTP server on localhost, one connection per request, that
    /// answers a request (method and path, body) with a status and a body.
    async fn http_server(
        answer: impl FnMut(&str, &Value) -> (u16, Value) + Send + 'static,
    ) -> RestClient {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let answer = Arc::new(std::sync::Mutex::new(answer));
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let answer = answer.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 8192];
                    let head_end = loop {
                        let n = sock.read(&mut chunk).await.unwrap();
                        assert!(n > 0, "connection closed mid-request");
                        buf.extend_from_slice(&chunk[..n]);
                        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            break i + 4;
                        }
                    };
                    let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
                    let len = head
                        .lines()
                        .find_map(|l| {
                            let (k, v) = l.split_once(':')?;
                            k.eq_ignore_ascii_case("content-length")
                                .then(|| v.trim().parse::<usize>().ok())
                                .flatten()
                        })
                        .unwrap_or(0);
                    while buf.len() < head_end + len {
                        let n = sock.read(&mut chunk).await.unwrap();
                        assert!(n > 0, "connection closed mid-body");
                        buf.extend_from_slice(&chunk[..n]);
                    }
                    let line = head.lines().next().unwrap_or_default();
                    let path = line.split(' ').take(2).collect::<Vec<_>>().join(" ");
                    let body = serde_json::from_slice(&buf[head_end..head_end + len])
                        .unwrap_or(Value::Null);
                    let (status, reply) = {
                        let mut answer = answer.lock().unwrap();
                        (*answer)(&path, &body)
                    };
                    let mut reply = reply.to_string();
                    let (status, len) = match status {
                        BROKEN => (200, reply.len()),
                        _ => (status, 0),
                    };
                    if len > 0 {
                        reply.truncate(len / 2);
                    }
                    let out = format!(
                        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                        len.max(reply.len())
                    );
                    sock.write_all(out.as_bytes()).await.unwrap();
                });
            }
        });
        let tls = rocketchat::TlsConfig::new().build().unwrap();
        let url = rocketchat::ServerUrl::parse(&format!("http://127.0.0.1:{port}")).unwrap();
        let rest = RestClient::new(url, &tls).unwrap();
        rest.set_credentials(Some(rocketchat::Credentials::new("me", "token")));
        rest
    }

    /// The user's subscription to `svc`, as `subscriptions.getOne` answers
    /// it, with the crowded fields; `patch` changes its top-level keys.
    fn getone(patch: Value) -> Value {
        let mut sub = serde_json::json!({
            "_id": "s", "rid": "svc", "t": "p", "u": { "_id": "me", "username": "me" },
            "roles": ["owner"], "open": false,
            "customFields": crowded_fields().to_custom_fields(),
        });
        for (k, v) in patch.as_object().unwrap() {
            sub[k] = v.clone();
        }
        serde_json::json!({ "subscription": sub, "success": true })
    }

    /// The group as `groups.setCustomFields` answers it: small fields.
    fn group() -> Value {
        serde_json::json!({ "group": {
            "_id": "svc", "t": "p", "usersCount": 1, "u": { "_id": "me" },
            "customFields": ServiceFields::new("me").to_custom_fields(),
        }, "success": true })
    }

    /// The recovery reads and writes only the account's own bound room:
    /// a room the binding it was given does not name is never even read
    /// (nothing is bound or looked up for it), and a subscription that is
    /// another room's, another user's, not shaped like the user's own
    /// service room, or whose marker names someone else is never written.
    /// The account's own room is read once and written once, with the
    /// compacted fields. The workspace never plans one for a room it does
    /// not read as the account's own bound service room.
    #[tokio::test]
    async fn recovery_never_writes_an_unbound_or_foreign_room() {
        let keys = key_checks();
        let bound = bound_ws(false).me().map(ServiceBinding::of).unwrap();
        let run = |rest: RestClient, binding: ServiceBinding| async move {
            let lock = tokio::sync::Mutex::new(LastWrite::Nothing);
            let mut store =
                ServiceStore::new(rest, "me", &["svc".to_owned()]).with_binding(binding);
            core::recover_locked(&lock, &mut store, "me", &key_checks(), now_ms()).await
        };
        // Not bound: no request at all.
        let (rest, seen) = mock_server(getone(serde_json::json!({}))).await;
        let done = run(rest, ServiceBinding::default()).await.unwrap();
        assert_eq!(done, core::Recovered::Skipped);
        assert!(seen.lock().unwrap().is_empty());
        // Read, never written.
        let foreign = [
            getone(serde_json::json!({ "rid": "other" })),
            getone(serde_json::json!({ "u": { "_id": "someone" } })),
            getone(serde_json::json!({ "roles": [] })),
            getone(serde_json::json!({ "t": "c" })),
            getone(serde_json::json!({ "teamId": "T" })),
            getone(serde_json::json!({ "customFields": {
                "rustketService": { "v": 1, "owner": "someone" },
                "rustketFlags": removed_flags(2_600, 40 * DAY_MS).to_value_at(0),
            } })),
        ];
        for (n, answer) in foreign.into_iter().enumerate() {
            let (rest, seen) = mock_server(answer).await;
            let done = run(rest, bound.clone()).await.unwrap();
            assert_eq!(done, core::Recovered::Skipped, "{n}");
            let seen = seen.lock().unwrap();
            assert_eq!(seen.len(), 1, "{n}: {seen:?}");
            assert!(
                seen[0]
                    .0
                    .starts_with("GET /api/v1/subscriptions.getOne?roomId=svc"),
                "{n}"
            );
        }
        // The account's own: one read, one write of the compacted fields.
        let (rest, seen) = mock_server(getone(serde_json::json!({}))).await;
        let done = run(rest, bound.clone()).await.unwrap();
        assert_eq!(done, core::Recovered::Wrote(vec![FLAGS_KEY]));
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 2, "{seen:?}");
        assert_eq!(seen[1].0, "POST /api/v1/groups.setCustomFields");
        let sent = &seen[1].1;
        assert_eq!(sent["roomId"], "svc");
        let mut expected = crowded_fields();
        let values = core::compact(std::slice::from_ref(&expected), &keys, now_ms()).unwrap();
        for (k, v) in values {
            expected.set(k, v);
        }
        assert_eq!(sent["customFields"], expected.to_custom_fields());
        drop(seen);

        // The planner: only a room the workspace reads as the account's own
        // bound service room.
        let mut shared = Shared::default();
        let mut s = toy_synced();
        let t0 = Instant::now();
        let mut unbound = bound_ws(false);
        unbound.apply_me(User {
            id: "me".into(),
            username: Some("me".into()),
            ..Default::default()
        });
        assert!(!unbound.service_data_unreadable());
        assert!(take_recovery(&unbound, &mut shared, &[&mut s], 0, 1, t0).is_none());
        let mut foreign = bound_ws(true);
        let mut f = ServiceFields::new("me");
        f.set(FLAGS_KEY, serde_json::json!({}));
        {
            use rocketchat::models::{RoomType, UserRef};
            use rustket_core::workspace::Change;
            let mut room = Room {
                id: "svc".into(),
                t: RoomType::Private,
                u: Some(UserRef {
                    id: "someone".into(),
                    username: Some("someone".into()),
                    name: None,
                }),
                users_count: Some(1),
                ..Default::default()
            };
            room.bounded.custom_fields_dropped = true;
            foreign.apply_room(Change::Updated, room);
        }
        assert!(!foreign.service_data_unreadable());
        assert!(take_recovery(&foreign, &mut shared, &[&mut s], 0, 1, t0).is_none());
        // Not live: from the cache, or not connected.
        let mut offline = bound_ws(false);
        offline.apply_connection(ConnectionState::Disconnected);
        assert!(take_recovery(&offline, &mut shared, &[&mut s], 0, 1, t0).is_none());
        assert!(take_recovery(&bound_ws(false), &mut shared, &[&mut s], 0, 1, t0).is_some());
    }

    /// The whole sequence: an edit whose pushes give up because the room
    /// cannot be read, the recovery (no push starts while it runs), its
    /// write, the subscription and room events that make the workspace read
    /// the room again (as the dev server sends them after
    /// `groups.setCustomFields`), then the pending edit goes out with the
    /// next push, without a new edit. Before those events the workspace
    /// still reads the room as unreadable: nothing is derived from it
    /// (`later_orphans` stays empty).
    #[tokio::test]
    async fn recovery_then_the_overlay_goes_out() {
        let mut ws = bound_ws(false);
        let mut s = toy_synced();
        let mut shared = Shared::default();
        let t0 = Instant::now();
        s.edit(&mut ws, &room("r1"), "dev", t0).unwrap();
        let now = fail_until_given_up(&mut s, &mut ws, || Error::ServiceDataUnreadable, t0);
        s.follow(&mut ws, None, now);
        assert!(matches!(s.status(), Status::Failed(_)));

        let plan = take_recovery(&ws, &mut shared, &[&mut s], 0, 1, now).unwrap();
        assert!(shared.recovering());
        let svc = script(crowded_fields());
        let mut rec = ScriptStore::new("recovery", &svc, &shared);
        let lock = shared.lock.clone();
        let done = core::recover_locked(&lock, &mut rec, "me", &key_checks(), now_ms()).await;
        assert_eq!(
            done.as_ref().unwrap(),
            &core::Recovered::Wrote(vec![FLAGS_KEY])
        );
        recovery_done(&mut shared, &outcome_of(&plan, done), now);
        assert!(!shared.recovering(), "pushes may start again");
        assert!(matches!(*lock.lock().await, LastWrite::Wrote { .. }));

        // The write is stored; the events are not in yet.
        s.follow(&mut ws, None, now);
        assert!(ws.service_data_unreadable());
        assert!(ws.later_orphans().is_empty());
        assert!(matches!(s.status(), Status::Failed(_)));
        assert_eq!(s.plan(&ws, now + MAX_PAUSE), Next::Idle);

        // The subscription and room events with the fields as written.
        set_svc(&mut ws, true);
        s.follow(&mut ws, None, now);
        assert_eq!(s.status(), Status::Pending);
        let at = now + PUSH_SPACING;
        assert_eq!(s.plan(&ws, at), Next::Push);
        let parts = take_parts(&ws, &mut [&mut s], at).unwrap();
        let parts: Vec<Box<dyn Part>> = parts.into_iter().map(|p| p.part).collect();
        let mut push = ScriptStore::new("push", &svc, &shared);
        let copies = core::push_locked(&lock, &mut push, &parts, PUSH_ATTEMPTS, now_ms())
            .await
            .unwrap();
        let stored: Toy = core::stored(&copies, now_ms());
        assert!(
            stored.covers_at(s.overlay(), now_ms()),
            "the pending edit is stored"
        );
        let log = svc.lock().unwrap().log.clone();
        assert_eq!(
            log,
            [
                ("recovery", "recovery read"),
                ("recovery", "write"),
                ("push", "read"),
                ("push", "write"),
                ("push", "read")
            ]
        );
        let f = svc.lock().unwrap().stored.clone().unwrap();
        assert_eq!(
            f.get("rustketProbe"),
            Some(&serde_json::json!({ "keep": true }))
        );
        assert!(
            FlagBlob::from_value_at(f.get(FLAGS_KEY), now_ms())
                .rooms
                .contains_key("A")
        );
    }

    #[test]
    fn a_rate_limit_pauses_every_key_of_the_server() {
        let mut ws = ws();
        let mut flags = synced();
        let mut toy = toy_synced();
        let t0 = Instant::now();
        flags.edit(&mut ws, &room("r1"), "dev", t0).unwrap();
        let out = Syncing::start(&mut flags.sync);
        let limited = Error::RateLimited {
            retry_after: Some(Duration::from_secs(60)),
            message: None,
        };
        let o = Outcome {
            keys: vec![(out.key, out.epoch)],
            res: Err(Failure::from(limited)),
        };
        let end = t0 + Duration::from_secs(60);
        {
            let syncs: &mut [&mut dyn Syncing] = &mut [&mut flags.sync, &mut toy];
            pause_on_rate_limit(&o, syncs, t0);
        }
        let (epoch, res) = flags.finish(&o).unwrap();
        assert!(flags.sync.update(Msg::Pushed { epoch, res }, t0).is_empty());
        assert_eq!(flags.plan(&ws, t0), Next::Wait(end));
        // The other key, edited during the pause, waits for its end too,
        // and so do new edits of the limited one.
        toy.edit(&mut ws, &room("t1"), "dev", t0).unwrap();
        flags.edit(&mut ws, &room("r2"), "dev", t0).unwrap();
        for at in [t0 + COALESCE, end - Duration::from_secs(1)] {
            assert!(!toy.wants_push(&ws, at) && !flags.sync.wants_push(&ws, at));
        }
        assert_eq!(toy.next_wake(&ws, t0 + COALESCE), Some(end));
        assert_eq!(flags.sync.next_wake(&ws, t0 + COALESCE), Some(end));
        assert!(toy.wants_push(&ws, end) && flags.sync.wants_push(&ws, end));
        // Other failures are not a pause of the server.
        let mut other = toy_synced();
        let o = Outcome {
            keys: Vec::new(),
            res: Err(Failure::from(Error::Timeout("push"))),
        };
        pause_on_rate_limit(&o, &mut [&mut other], t0);
        assert_eq!(other.paused_until, None);
    }

    /// A local Rocket.Chat answering just enough for a session to start
    /// (as `tests/server_policy_flows.rs`): `/api/v1/me`, empty lists, and
    /// the DDP connect, login, subscriptions and method calls.
    pub(crate) async fn session_server() -> rocketchat::ServerUrl {
        session_server_with(None).await
    }

    /// ... whose realtime `logout` is never answered, and which counts those
    /// over REST in `logouts`.
    pub(crate) async fn session_server_with(
        logouts: Option<Arc<std::sync::atomic::AtomicUsize>>,
    ) -> rocketchat::ServerUrl {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(serve_session(stream, logouts.clone()));
            }
        });
        rocketchat::ServerUrl::parse(&format!("http://127.0.0.1:{port}")).unwrap()
    }

    async fn serve_session(
        mut stream: tokio::net::TcpStream,
        logouts: Option<Arc<std::sync::atomic::AtomicUsize>>,
    ) {
        use serde_json::json;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut head = [0u8; 16];
        let n = stream.peek(&mut head).await.unwrap_or(0);
        let api = [&b"GET /api/"[..], b"POST /api/"];
        if api.iter().any(|start| head[..n].starts_with(start)) {
            let mut req = Vec::new();
            let mut buf = [0u8; 4096];
            while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                match stream.read(&mut buf).await {
                    Ok(0) | Err(_) => return,
                    Ok(n) => req.extend_from_slice(&buf[..n]),
                }
            }
            if let (true, Some(n)) = (req.starts_with(b"POST /api/v1/logout"), &logouts) {
                n.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
            let body = if req.starts_with(b"GET /api/v1/me") {
                json!({"_id": "U1", "username": "u1", "success": true})
            } else {
                json!({"settings": [], "count": 0, "offset": 0, "total": 0, "success": true})
            }
            .to_string();
            let resp = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes()).await;
            let _ = stream.shutdown().await;
            return;
        }
        serve_calls(stream, logouts.is_some()).await;
    }

    /// The realtime side of [`session_server`], on a stream not read yet.
    pub(crate) async fn serve_ddp(stream: tokio::net::TcpStream) {
        serve_calls(stream, false).await;
    }

    async fn serve_calls(stream: tokio::net::TcpStream, slow_logout: bool) {
        use iced::futures::{SinkExt, StreamExt};
        use serde_json::json;
        use tokio_tungstenite::tungstenite::Message as Ws;
        let Ok(mut ws) = tokio_tungstenite::accept_async(stream).await else {
            return;
        };
        let text = |v: Value| Ws::text(v.to_string());
        if ws.send(text(json!({"server_id": "0"}))).await.is_err() {
            return;
        }
        while let Some(Ok(frame)) = ws.next().await {
            let Ws::Text(t) = frame else {
                if matches!(frame, Ws::Close(_)) {
                    break;
                }
                continue;
            };
            let v: Value = serde_json::from_str(&t).unwrap_or_default();
            let id = v["id"].clone();
            let reply = match v["msg"].as_str().unwrap_or_default() {
                "connect" => Some(json!({"msg": "connected", "session": "s1"})),
                "ping" => Some(json!({"msg": "pong", "id": id})),
                "method" if v["method"] == "login" => Some(
                    json!({"msg": "result", "id": id, "result": {"id": "U1", "token": "T-U1", "type": "resume"}}),
                ),
                "method" if slow_logout && v["method"] == "logout" => None,
                "method" => Some(json!({"msg": "result", "id": id, "result": null})),
                "sub" => Some(json!({"msg": "ready", "subs": [id]})),
                _ => None,
            };
            if let Some(r) = reply
                && ws.send(text(r)).await.is_err()
            {
                break;
            }
        }
    }

    /// A session of [`session_server`] (or of a server that hands its
    /// realtime connections to [`serve_ddp`]); its events are never read.
    pub(crate) async fn session_of(url: &rocketchat::ServerUrl) -> SessionHandle {
        let tls = rocketchat::TlsConfig::new().build().unwrap();
        let (session, events) = tokio::time::timeout(
            Duration::from_secs(10),
            rocketchat::Session::start(
                url.clone(),
                &tls,
                rocketchat::Credentials::new("U1", "T-U1"),
                rocketchat::SessionOptions::default(),
            ),
        )
        .await
        .expect("the session did not start")
        .unwrap();
        std::mem::forget(events);
        SessionHandle::new(Arc::new(session))
    }

    /// A server of [`session_server`], signed out.
    async fn server_state() -> (crate::workspace::ServerState, rocketchat::ServerUrl) {
        let url = session_server().await;
        let entry = rustket_core::config::ServerEntry {
            id: rustket_core::ServerId("s1".into()),
            url: url.to_string(),
            ..Default::default()
        };
        let s = crate::workspace::ServerState::from_entry(&entry, &Default::default()).unwrap();
        (s, url)
    }

    /// Signs `s` in with `h`: its service room bound and unreadable, one
    /// flag edit waiting to be pushed.
    fn signed_in(s: &mut crate::workspace::ServerState, h: SessionHandle, t0: Instant) {
        s.credentials = Some(rocketchat::Credentials::new("U1", "T-U1"));
        s.session = Some(h);
        s.workspace = bound_ws(false);
        s.flags
            .sync
            .follow_account(Some("me"), |_| FlagBlob::default());
        assert!(
            s.flags
                .sync
                .edit(&mut s.workspace, &room("r1"), "dev", t0)
                .unwrap()
        );
    }

    /// `ServerState::start_service_push` starts no push while a recovery
    /// runs, and does once it ended.
    #[tokio::test]
    async fn no_push_starts_while_the_recovery_runs() {
        let (mut s, url) = server_state().await;
        let t0 = Instant::now();
        let h = session_of(&url).await;
        let key = recovery_key(s.generation, Arc::as_ptr(&h.0) as usize, "me");
        signed_in(&mut s, h, t0);
        let at = t0 + COALESCE + Duration::from_secs(1);
        let _task = s.start_service_recovery(t0);
        assert!(s.service.recovering(), "the recovery started");
        assert!(s.start_service_push(at).is_none(), "no push meanwhile");
        let done = RecoveryOutcome {
            key,
            rid: "svc".into(),
            res: Ok(core::Recovered::Unchanged),
        };
        recovery_done(&mut s.service, &done, t0);
        assert!(!s.service.recovering());
        let _again = s.start_service_recovery(t0);
        assert!(!s.service.recovering(), "once per session");
        assert!(s.start_service_push(at).is_some(), "the push goes after it");
    }

    /// `ServerState::start_service_recovery` after a failed recovery: one
    /// wake-up before the retry time, none after it while the retry cannot
    /// start (offline), and the retry at the first update that can. The
    /// tasks it returns say the same: a recovery or a wake-up is one unit
    /// (`Task::perform`, kept by `map`), nothing is `Task::none()`'s zero.
    #[tokio::test]
    async fn the_server_sets_no_wake_up_for_a_passed_retry_time() {
        let (mut s, url) = server_state().await;
        let t0 = Instant::now();
        let h = session_of(&url).await;
        let key = recovery_key(s.generation, Arc::as_ptr(&h.0) as usize, "me");
        signed_in(&mut s, h, t0);
        let task = s.start_service_recovery(t0);
        assert!(s.service.recovering());
        assert_eq!(task.units(), 1, "the recovery");
        let failed = RecoveryOutcome {
            key,
            rid: "svc".into(),
            res: Err(Failure::from(Error::Timeout("read"))),
        };
        recovery_done(&mut s.service, &failed, t0);
        let at = t0 + retry_delay(1);
        s.workspace.apply_connection(ConnectionState::Disconnected);
        let wake = s.start_service_recovery(t0);
        assert_eq!(
            s.service.recovery.timer,
            Some(at),
            "a wake-up before the time"
        );
        assert_eq!(wake.units(), 1, "the wake-up's task");
        recovery_woken(&mut s.service, at);
        for n in 0..3u32 {
            let none = s.start_service_recovery(at + Duration::from_millis(u64::from(n)));
            assert_eq!(s.service.recovery.timer, None, "{n}");
            assert_eq!(none.units(), 0, "no task after the time: {n}");
            assert!(!s.service.recovering());
        }
        s.workspace.apply_connection(ConnectionState::Connected);
        let retry = s.start_service_recovery(at + Duration::from_millis(3));
        assert!(s.service.recovering(), "the retry starts at once");
        assert_eq!(retry.units(), 1, "the retry's task");
    }

    /// The task `start_service_recovery` returns runs `recovery_task`
    /// against the mock server: its outcome carries the state's key (a
    /// generation that is not 0, the handle's address, the account) and
    /// the planned room, so `recovery_done` ends the recovery.
    #[tokio::test]
    async fn the_recovery_task_answers_with_the_plans_key() {
        use iced::futures::StreamExt;
        let (mut s, url) = server_state().await;
        let t0 = Instant::now();
        // A sign-out came before (`ServerState::reset` raises it).
        s.generation += 1;
        let h = session_of(&url).await;
        let key = recovery_key(s.generation, Arc::as_ptr(&h.0) as usize, "me");
        signed_in(&mut s, h, t0);
        let task = s.start_service_recovery(t0);
        assert!(s.service.recovering());
        assert_eq!(s.service.recovery.session, Some(key.clone()));
        let mut stream = iced_runtime::task::into_stream(task).expect("the recovery's task");
        let msg = tokio::time::timeout(Duration::from_secs(30), async {
            while let Some(action) = stream.next().await {
                if let iced_runtime::Action::Output(m) = action {
                    return Some(m);
                }
            }
            None
        })
        .await
        .expect("the recovery did not end in time")
        .expect("the task ended without an outcome");
        let RecoveryMsg::Done(o) = msg else {
            panic!("not the recovery's outcome");
        };
        assert_eq!(o.key, key, "the state's key");
        assert_eq!(o.rid, "svc", "the planned room");
        // The mock answers `subscriptions.getOne` with an empty list's body,
        // no `subscription` key: a protocol error, not transient, so the
        // recovery gives the room up (no retry).
        assert!(
            matches!(&o.res, Err(f) if matches!(f.error(), Error::Protocol(_))),
            "{:?}",
            o.res
        );
        recovery_done(&mut s.service, &o, t0);
        assert!(!s.service.recovering());
        assert!(s.service.recovery.done.contains("svc"), "given up");
        assert_eq!(
            (s.service.recovery.failures, s.service.recovery.retry_at),
            (0, None)
        );
    }

    /// The session ends while a recovery runs and the user presses Retry
    /// (`App::update`, `RetryConnection` without a session: no `reset`, the
    /// generation goes up); the next session's handle gets the old address
    /// (here: the same handle comes back). `start_service_recovery` plans
    /// again under the new generation, and the old result changes nothing.
    #[tokio::test]
    async fn after_retry_the_next_session_recovers_again() {
        let (mut s, url) = server_state().await;
        let t0 = Instant::now();
        let h = session_of(&url).await;
        let old = recovery_key(s.generation, Arc::as_ptr(&h.0) as usize, "me");
        signed_in(&mut s, h.clone(), t0);
        let _task = s.start_service_recovery(t0);
        assert!(s.service.recovering());
        // `ServerEvent::Ended`.
        s.session = None;
        s.workspace.apply_connection(ConnectionState::Disconnected);
        // `RetryConnection`.
        s.sync_pins();
        s.start_error = None;
        s.generation += 1;
        // `ServerEvent::Ready`, and the session connects.
        s.session = Some(h);
        s.workspace.apply_connection(ConnectionState::Connected);
        let _task = s.start_service_recovery(t0);
        assert!(s.service.recovering());
        let new = recovery_key(s.generation, old.session, "me");
        assert_eq!(s.service.recovery.session, Some(new), "planned again");
        let late = RecoveryOutcome {
            key: old,
            rid: "svc".into(),
            res: Ok(core::Recovered::Unchanged),
        };
        recovery_done(&mut s.service, &late, t0);
        assert!(s.service.recovering(), "the old result is ignored");
        assert!(s.service.recovery.done.is_empty());
    }

    /// A sign-out while a recovery runs (its result comes back with the
    /// old generation and is dropped) leaves nothing running: the next
    /// session pushes, and may recover the room again.
    #[tokio::test]
    async fn a_sign_out_during_the_recovery_lets_the_next_session_push() {
        let (mut s, url) = server_state().await;
        let t0 = Instant::now();
        let at = t0 + COALESCE + Duration::from_secs(1);
        signed_in(&mut s, session_of(&url).await, t0);
        let _task = s.start_service_recovery(t0);
        assert!(s.service.recovering());
        s.reset();
        assert!(!s.service.recovering());
        signed_in(&mut s, session_of(&url).await, t0);
        let push = s.start_service_push(at);
        assert!(push.is_some(), "the next session pushes");
        // It meets the unreadable room and gives up.
        let unreadable = PushFailure::Store(Failure::from(Error::ServiceDataUnreadable));
        let epoch = s.flags.sync.epoch;
        s.flags.sync.pushed(epoch, Err(unreadable), at);
        let _task = s.start_service_recovery(at);
        assert!(s.service.recovering(), "and may recover the room");
    }
}
