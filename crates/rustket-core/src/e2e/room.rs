//! Per-room E2E state (`docs/e2e.md` §7.2): the last known room/subscription
//! fields, the current room key and old keys. Network steps live in the manager;
//! this module is pure data and decisions.

use std::ops::Deref;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use rocketchat::RcDate;
use rocketchat::e2e::{RoomKey, WrappedKey};
use rocketchat::models::{OldRoomKey, Room, RoomType, Subscription};

/// Room crypto state (web `E2ERoomState`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum RoomE2eState {
    #[default]
    NotStarted,
    Establishing,
    CreatingKeys,
    /// Another member must provide the key (or a room key reset is needed).
    WaitingKeys,
    KeysReceived,
    /// The current room key is loaded: messages can be encrypted.
    Ready,
    /// Not an encrypted room (or a type that cannot be encrypted).
    Disabled,
    Error(String),
}

/// What the manager knows about a room from the server.
#[derive(Debug, Clone, Default)]
pub(crate) struct RoomInfo {
    pub have_room: bool,
    pub have_sub: bool,
    pub t: Option<RoomType>,
    pub room_encrypted: bool,
    pub sub_encrypted: bool,
    pub e2e_key_id: Option<String>,
    /// The room's `e2eKeyId` was over its bound (`e2e_key_id: None`): no key can
    /// be compared with it, so the room waits; nothing is created, accepted,
    /// rejected or encrypted for it.
    pub kid_over: bool,
    pub waiting: Option<Vec<String>>,
    pub sub_e2e_key: Option<String>,
    pub sub_suggested: Option<String>,
    pub old_room_keys: Option<Vec<OldRoomKey>>,
    pub suggested_old: Option<Vec<OldRoomKey>>,
}

impl RoomInfo {
    pub fn encrypted(&self) -> bool {
        if self.have_room {
            self.room_encrypted
        } else {
            self.sub_encrypted
        }
    }

    pub fn encryptable_type(&self) -> bool {
        matches!(self.t, Some(RoomType::Private | RoomType::Direct))
    }
}

/// How far ahead of this device's clock the date of an old key may lie.
const CLOCK_SKEW_MS: i64 = 24 * 60 * 60 * 1000;

/// Whether `kid` names no particular key: old clients took the first
/// characters of the encoded key text as its id, which are the same for
/// every key.
pub(crate) fn shared_kid(kid: &str) -> bool {
    kid.starts_with("eyJ")
}

/// A room key and whether it is known to be the room's: it has opened a
/// message somebody else wrote, or was made here. Clones share the answer.
#[derive(Debug, Clone)]
pub(crate) struct HeldKey {
    key: RoomKey,
    proven: Arc<AtomicBool>,
}

impl Deref for HeldKey {
    type Target = RoomKey;

    fn deref(&self) -> &RoomKey {
        &self.key
    }
}

impl HeldKey {
    /// A key somebody handed over.
    pub fn new(key: RoomKey) -> Self {
        Self {
            key,
            proven: Arc::default(),
        }
    }

    /// A key made here.
    pub fn made_here(key: RoomKey) -> Self {
        let held = Self::new(key);
        held.prove();
        held
    }

    pub fn prove(&self) {
        self.proven.store(true, Ordering::Relaxed);
    }

    pub fn is_proven(&self) -> bool {
        self.proven.load(Ordering::Relaxed)
    }

    pub fn key(&self) -> &RoomKey {
        &self.key
    }

    /// The same key under the same id.
    pub fn is(&self, key: &RoomKey) -> bool {
        self.kid == key.kid && self.same_key(key)
    }

    pub fn with_kid(mut self, kid: String) -> Self {
        self.key.kid = kid;
        self
    }
}

/// Whether `key` gives way to `ours`: another key under the same id, while
/// ours is known to be the room's. An id that names no particular key says
/// nothing.
pub(crate) fn refuses(ours: &HeldKey, key: &RoomKey) -> bool {
    ours.kid == key.kid && !shared_kid(&key.kid) && !ours.same_key(key) && ours.is_proven()
}

/// The key to use for `current`: itself, unless it is not known to be the
/// room's and one of `replaced` under its id is.
pub(crate) fn proven_over<'a>(
    current: &'a HeldKey,
    mut replaced: impl Iterator<Item = &'a HeldKey>,
) -> &'a HeldKey {
    if current.is_proven() {
        return current;
    }
    replaced.find(|k| refuses(k, current)).unwrap_or(current)
}

/// An old room key (from `oldRoomKeys` or kept locally after a reset).
#[derive(Debug, Clone)]
pub(crate) struct OldKey {
    pub ts: Option<RcDate>,
    /// `None` when it could not be unwrapped (user key reset since).
    pub key: Option<HeldKey>,
}

/// The id and the wrapped key of each old entry looked at.
pub(crate) type OldFingerprint = Vec<(String, String)>;

/// Whether an entry of `oldRoomKeys` can be what it says: its key is
/// wrapped under the id it names (or under none), and it is not from the
/// future.
pub(crate) fn plausible_old_key(o: &OldRoomKey, now: RcDate) -> bool {
    let fits = shared_kid(&o.e2e_key_id)
        || prefix_kid(&o.e2e_key).is_none_or(|p| p.is_empty() || p == o.e2e_key_id);
    let latest = now.timestamp_millis().saturating_add(CLOCK_SKEW_MS);
    fits && o.ts.is_none_or(|ts| ts.timestamp_millis() <= latest)
}

/// The plausible entries of `list` ([`plausible_old_key`]) and their
/// fingerprint.
fn plausible_entries(
    list: Option<&Vec<OldRoomKey>>,
    now: RcDate,
) -> (Vec<OldRoomKey>, OldFingerprint) {
    let entries: Vec<OldRoomKey> = list
        .into_iter()
        .flatten()
        .filter(|o| plausible_old_key(o, now))
        .cloned()
        .collect();
    let fp = entries
        .iter()
        .map(|o| (o.e2e_key_id.clone(), o.e2e_key.clone()))
        .collect();
    (entries, fp)
}

/// The kid prefix of a wrapped key (`""` when it has none), `None` if malformed.
pub(crate) fn prefix_kid(wrapped: &str) -> Option<String> {
    WrappedKey::parse(wrapped).ok().map(|w| w.kid)
}

/// Mutable per-room state, guarded by one async mutex per room.
#[derive(Debug, Default)]
pub(crate) struct RoomCrypto {
    /// Identity of this cell in the manager's room map: work done on a cell that
    /// was dropped (logout, room removed) must not be published.
    pub cell_id: u64,
    pub info: RoomInfo,
    pub state: RoomE2eState,
    pub current: Option<HeldKey>,
    /// The wrapped string `current` came from.
    pub current_source: Option<String>,
    /// The key (and its source) that was current when another `E2EKey`
    /// arrived, until that one was looked at.
    pub replaced: Option<(HeldKey, Option<String>)>,
    /// `E2EKey` refused because it is another key under the id of `current`.
    pub refused_e2e_key: Option<String>,
    /// The refused `E2EKey` over which `current` was stored again: once for
    /// each, two devices never overwrite each other in turns.
    pub restored_over: Option<String>,
    /// Old keys from `oldRoomKeys` (re-derived when the list changes).
    pub server_old: Vec<OldKey>,
    pub server_old_fingerprint: OldFingerprint,
    /// Old keys that came with an offer of the key held already, tried after
    /// all others. The server has no copy of them, and they are not handed on.
    pub offered_old: Vec<OldKey>,
    /// The offered entries looked at last, also when none of them opened.
    pub offered_old_fingerprint: OldFingerprint,
    /// Keys replaced locally (room key reset seen or initiated).
    pub local_old: Vec<OldKey>,
    /// `E2EKey` that was current before a detected reset: never reuse it.
    pub stale_e2e_key: Option<String>,
    /// `E2EKey` that failed to unwrap: don't retry until it changes.
    pub failed_e2e_key: Option<String>,
    /// Suggested key already rejected: don't loop on it.
    pub rejected_suggested: Option<String>,
    /// Suggested key that is the current one: unwrapped once.
    pub equal_suggested: Option<String>,
    /// Own `E2EKey` whose kid prefix differs from the room's `e2eKeyId` (a reset
    /// whose subscription update arrived before the room update): kept as an old
    /// key until the room kid matches.
    pub deferred_e2e_key: Option<String>,
    /// A key this client created and claimed the kid for, but could not store in
    /// its own subscription yet (`e2e.updateGroupKey` failed): retried before the
    /// room may encrypt. `(key, wrapped for me)`.
    pub pending_created: Option<(RoomKey, String)>,
}

/// What an update changed that needs action.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct UpdateEffects {
    /// The room key was reset by someone: drop the current key.
    pub reset: bool,
}

impl RoomCrypto {
    pub fn apply_room(&mut self, room: &Room) -> UpdateEffects {
        let mut fx = UpdateEffects::default();
        let new_kid = room.e2e_key_id.clone().filter(|k| !k.is_empty());
        let prev_kid = self.info.e2e_key_id.clone();
        if let (Some(new), Some(prev)) = (&new_kid, &prev_kid)
            && new != prev
            && self.current.as_ref().is_none_or(|c| &c.kid != new)
        {
            fx.reset = true;
        }
        let kid_over = room.bounded.e2e_key_id_over;
        // An unreadable kid that replaces a known key counts as a reset.
        if kid_over && (prev_kid.is_some() || self.current.is_some()) {
            fx.reset = true;
        }
        // Back from an unreadable kid to a readable one: an own key of that
        // kid is not stale (the reset could not name the kid when it ran).
        if self.info.kid_over
            && !kid_over
            && let Some(new) = &new_kid
            && self
                .stale_e2e_key
                .as_deref()
                .and_then(prefix_kid)
                .as_deref()
                == Some(new.as_str())
        {
            self.stale_e2e_key = None;
        }
        self.info.have_room = true;
        self.info.t = Some(room.t);
        self.info.room_encrypted = room.encrypted == Some(true);
        self.info.kid_over = kid_over;
        if kid_over {
            self.info.e2e_key_id = None;
        } else if new_kid.is_some() || !fx.reset {
            self.info.e2e_key_id = new_kid.clone().or(prev_kid);
        }
        self.info.waiting = room
            .users_waiting_for_e2e_keys
            .as_ref()
            .map(|w| w.iter().map(|u| u.user_id.clone()).collect());
        if fx.reset {
            self.on_reset(new_kid.as_deref().unwrap_or_default());
        }
        fx
    }

    pub fn apply_subscription(&mut self, sub: &Subscription) {
        self.info.have_sub = true;
        if self.info.t.is_none() {
            self.info.t = Some(sub.t);
        }
        let key = sub.e2e_key.clone().filter(|k| !k.is_empty());
        if key.is_some() && key != self.current_source && key != self.refused_e2e_key {
            // A different own key (accepted elsewhere, or after a reset): the
            // previous one stays usable for older messages.
            let source = self.current_source.take();
            if let Some(cur) = self.current.take() {
                self.push_local_old(cur.clone());
                self.replaced = Some((cur, source));
            }
            self.refused_e2e_key = None;
        }
        if key != self.info.sub_e2e_key {
            self.failed_e2e_key = None;
        }
        self.info.sub_e2e_key = key;
        let suggested = sub.e2e_suggested_key.clone().filter(|k| !k.is_empty());
        if suggested != self.rejected_suggested {
            self.rejected_suggested = None;
        }
        // Projected documents leave the offered old keys out: they stay with
        // the offer they came with, never with another one.
        if sub.suggested_old_room_keys.is_some() || suggested != self.info.sub_suggested {
            self.info.suggested_old = sub.suggested_old_room_keys.clone();
        }
        self.info.sub_suggested = suggested;
        self.info.old_room_keys = sub.old_room_keys.clone();
    }

    /// Someone reset the room key to `new_kid`: keep the current key as an old
    /// key, wait for the new one, and never reuse an `E2EKey` string of an older
    /// kid. An `E2EKey` already carrying `new_kid` (the subscription update of a
    /// reset by my other device arrived first) stays usable.
    pub fn on_reset(&mut self, new_kid: &str) {
        if let Some(cur) = self.current.take() {
            self.push_local_old(cur);
        }
        self.replaced = None;
        self.refused_e2e_key = None;
        if self
            .info
            .sub_suggested
            .as_deref()
            .and_then(prefix_kid)
            .as_deref()
            != Some(new_kid)
        {
            self.info.suggested_old = None;
        }
        let source = self.current_source.take();
        self.stale_e2e_key = self
            .info
            .sub_e2e_key
            .clone()
            .or(source)
            .filter(|w| prefix_kid(w).as_deref() != Some(new_kid));
        self.state = RoomE2eState::WaitingKeys;
    }

    /// `key` as it is held already (with what is known about it), else as a
    /// new one.
    pub fn held(&self, key: RoomKey) -> HeldKey {
        let old = self
            .local_old
            .iter()
            .chain(&self.server_old)
            .chain(&self.offered_old);
        self.current
            .iter()
            .chain(self.replaced.iter().map(|(k, _)| k))
            .chain(old.filter_map(|o| o.key.as_ref()))
            .find(|k| k.is(&key))
            .cloned()
            .unwrap_or_else(|| HeldKey::new(key))
    }

    /// The server holds the string `current` came from.
    pub fn own_key_stored(&self) -> bool {
        self.info.sub_e2e_key.is_some() && self.info.sub_e2e_key == self.current_source
    }

    /// Whether an offered key gives way to the current one: always while the
    /// server holds ours (accepting would overwrite the only stored copy),
    /// else when ours is proven.
    pub fn refuses_offer(&self, key: &RoomKey) -> bool {
        self.current
            .as_ref()
            .is_some_and(|c| !c.is(key) && (self.own_key_stored() || refuses(c, key)))
    }

    /// The plausible old keys of the offer and their fingerprint, while neither
    /// the server nor an earlier offer gave any; `None` also when these were
    /// looked at already.
    pub fn new_offered_old(&self, now: RcDate) -> Option<(Vec<OldRoomKey>, OldFingerprint)> {
        if self.info.old_room_keys.is_some() || !self.offered_old.is_empty() {
            return None;
        }
        let (entries, fp) = plausible_entries(self.info.suggested_old.as_ref(), now);
        (!entries.is_empty() && fp != self.offered_old_fingerprint).then_some((entries, fp))
    }

    pub fn push_local_old(&mut self, key: HeldKey) {
        self.local_old
            .retain(|o| o.key.as_ref().is_none_or(|k| !k.is(&key)));
        self.local_old.insert(
            0,
            OldKey {
                ts: Some(RcDate::now()),
                key: Some(key),
            },
        );
        self.local_old.truncate(10);
    }

    /// The plausible entries of `oldRoomKeys` ([`plausible_old_key`]) and their
    /// fingerprint; `None` when they are those of `server_old`. An entry left
    /// out for its date is seen again once the clock allows it.
    pub fn changed_old_entries(&self, now: RcDate) -> Option<(Vec<OldRoomKey>, OldFingerprint)> {
        let (entries, fp) = plausible_entries(self.info.old_room_keys.as_ref(), now);
        (fp != self.server_old_fingerprint).then_some((entries, fp))
    }

    /// Whether `kid` is the id of the room's key now. A key reset always gives
    /// a new one, so an old key somebody handed over cannot have it, unless
    /// the id names no particular key.
    fn is_room_kid(&self, kid: &str) -> bool {
        !shared_kid(kid)
            && (self.info.e2e_key_id.as_deref() == Some(kid)
                || self.current.as_ref().is_some_and(|c| c.kid == kid))
    }

    /// All usable old keys, those that were current here first, each once.
    /// Several may have one id: a message is tried with each of them. Under
    /// the id of the room's key only those that were current here count.
    pub fn old_keys(&self) -> Vec<(&HeldKey, Option<RcDate>)> {
        let mut out: Vec<(&HeldKey, Option<RcDate>)> = Vec::new();
        let given = self.server_old.iter().chain(&self.offered_old);
        let given = given.filter(|o| o.key.as_ref().is_some_and(|k| !self.is_room_kid(&k.kid)));
        for o in self.local_old.iter().chain(given) {
            let Some(key) = &o.key else { continue };
            if self.current.as_ref().is_some_and(|c| c.is(key)) {
                continue;
            }
            match out.iter_mut().find(|(k, _)| k.is(key)) {
                // The server's date of a key replaced here.
                Some((_, ts)) => *ts = o.ts.or(*ts),
                None => out.push((key, o.ts)),
            }
        }
        out
    }

    /// The old keys handed on to a member: one for each id, a proven one
    /// first, none under the current key's id; all of an id that names no
    /// particular key.
    pub fn old_keys_to_share(&self) -> Vec<(RoomKey, Option<RcDate>)> {
        let mut out: Vec<(&HeldKey, Option<RcDate>)> = Vec::new();
        for (key, ts) in self.old_keys() {
            let only_offered = !self
                .local_old
                .iter()
                .chain(&self.server_old)
                .any(|o| o.key.as_ref().is_some_and(|k| k.is(key)));
            if only_offered {
                continue;
            }
            if shared_kid(&key.kid) {
                out.push((key, ts));
            } else if self.current.as_ref().is_some_and(|c| c.kid == key.kid) {
                continue;
            } else if let Some(other) = out.iter_mut().find(|(k, _)| k.kid == key.kid) {
                if !other.0.is_proven() && key.is_proven() {
                    *other = (key, ts);
                }
            } else {
                out.push((key, ts));
            }
        }
        out.into_iter()
            .map(|(k, ts)| (k.key().clone(), ts))
            .collect()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use rocketchat::models::WaitingUser;

    fn room(kid: Option<&str>) -> Room {
        Room {
            id: "r".into(),
            t: RoomType::Private,
            encrypted: Some(true),
            e2e_key_id: kid.map(Into::into),
            users_waiting_for_e2e_keys: Some(vec![WaitingUser {
                user_id: "u2".into(),
                ts: None,
            }]),
            ..Default::default()
        }
    }

    #[test]
    fn reset_detection() {
        let mut rc = RoomCrypto::default();
        assert_eq!(rc.apply_room(&room(Some("k1"))), UpdateEffects::default());
        assert_eq!(rc.info.waiting.as_deref(), Some(&["u2".to_owned()][..]));
        rc.current = Some(HeldKey::new(RoomKey::generate().with_kid("k1")));
        rc.current_source = Some("k1wrapped".into());
        assert!(!rc.apply_room(&room(Some("k1"))).reset);
        assert!(rc.apply_room(&room(Some("k2"))).reset);
        assert!(rc.current.is_none());
        assert_eq!(rc.stale_e2e_key.as_deref(), Some("k1wrapped"));
        assert_eq!(rc.state, RoomE2eState::WaitingKeys);
        assert_eq!(rc.old_keys().len(), 1);
        assert_eq!(rc.info.e2e_key_id.as_deref(), Some("k2"));
        // First sight of a kid is not a reset.
        let mut fresh = RoomCrypto::default();
        assert!(!fresh.apply_room(&room(None)).reset);
        assert!(!fresh.apply_room(&room(Some("k"))).reset);
    }

    #[test]
    fn subscription_key_change_drops_current() {
        let mut rc = RoomCrypto {
            current: Some(HeldKey::new(RoomKey::generate())),
            current_source: Some("a".into()),
            ..Default::default()
        };
        let mut sub = Subscription {
            rid: "r".into(),
            t: RoomType::Direct,
            e2e_key: Some("a".into()),
            ..Default::default()
        };
        rc.apply_subscription(&sub);
        assert!(rc.current.is_some());
        sub.e2e_key = Some("b".into());
        rc.apply_subscription(&sub);
        assert!(rc.current.is_none());
        assert_eq!(rc.info.t, Some(RoomType::Direct));
    }

    /// An entry left out because its date lies ahead counts once the clock
    /// is right, without a change of the list.
    #[test]
    fn an_old_key_from_the_future_counts_later() {
        let at = |ms| RcDate::from_millis(ms).unwrap();
        let entry = |id: &str, ts| OldRoomKey {
            e2e_key_id: id.into(),
            ts: Some(at(ts)),
            e2e_key: RoomKey::generate().kid,
        };
        let mut rc = RoomCrypto::default();
        let today = 10 * CLOCK_SKEW_MS;
        rc.info.old_room_keys = Some(vec![entry("eyJa", 0), entry("eyJb", today)]);
        let (entries, fp) = rc.changed_old_entries(at(CLOCK_SKEW_MS)).unwrap();
        assert_eq!(entries.len(), 1);
        rc.server_old_fingerprint = fp;
        assert!(rc.changed_old_entries(at(CLOCK_SKEW_MS)).is_none());
        let (entries, fp) = rc.changed_old_entries(at(today)).unwrap();
        assert_eq!(entries.len(), 2);
        rc.server_old_fingerprint = fp;
        assert!(rc.changed_old_entries(at(today)).is_none());
    }

    /// Offered old keys stay with their offer: a projected document of the
    /// same offer keeps them, another offer and a reset do not.
    #[test]
    fn offered_old_keys_belong_to_one_offer() {
        let mut rc = RoomCrypto::default();
        let offer = |key: &str, old: bool| Subscription {
            rid: "r".into(),
            t: RoomType::Private,
            e2e_suggested_key: Some(key.into()),
            suggested_old_room_keys: old.then(|| vec![OldRoomKey::default()]),
            ..Default::default()
        };
        rc.apply_subscription(&offer("a", true));
        rc.apply_subscription(&offer("a", false));
        assert!(rc.info.suggested_old.is_some());
        rc.apply_subscription(&offer("b", false));
        assert!(rc.info.suggested_old.is_none());
        rc.apply_subscription(&offer("c", true));
        rc.on_reset("k2");
        assert!(rc.info.suggested_old.is_none());
    }
}
