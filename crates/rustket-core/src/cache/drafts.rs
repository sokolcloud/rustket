//! Composer drafts in the offline cache: which texts are kept, and when they
//! are written. A host switches this on by calling
//! [`AccountCache::restore_drafts`] and [`AccountCache::collect_drafts`]
//! (the desktop does).
//!
//! - Kept: the drafts of rooms whose plaintext may stand on the disk
//!   ([`room_plaintext_on_disk`], asked at every write), of at most
//!   [`MAX_DRAFT_CHARS`], [`MAX_DRAFTS_BYTES`] in all (the shortest first),
//!   each whole or not at all. A draft seen in an encrypted room stays off
//!   the disk until it is sent or cleared, whatever the room is later. One
//!   that is on the disk stays there while its room only may have been
//!   encrypted.
//! - Written as a set, also while offline, in the batch of the outbox row the
//!   draft became: after a crash the text is one of the two, never both.

use std::collections::HashSet;

use rocketchat::bound::MAX_ID;

use super::Batch;
use super::account::{AccountCache, live};
use crate::e2e::memory::Why;
use crate::workspace::DraftKey;
use crate::{Dirty, Workspace};

/// Longest draft kept, in characters.
pub const MAX_DRAFT_CHARS: usize = 32_000;
/// All drafts of an account, in bytes with their ids.
pub const MAX_DRAFTS_BYTES: usize = 1 << 20;

/// A stored draft of a room (`tmid: None`) or a thread.
#[derive(Clone, PartialEq, Eq)]
pub struct CachedDraft {
    pub rid: String,
    pub tmid: Option<String>,
    pub text: String,
}

/// Without the text and the ids.
impl std::fmt::Debug for CachedDraft {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CachedDraft").finish_non_exhaustive()
    }
}

/// Whether plaintext of room `rid` may be written to disk: its room and
/// subscription are known, it is not encrypted and was never seen so, as far
/// as that can be told (also where the person agreed to write readable text).
/// `None`: its room object is not known.
pub fn room_plaintext_on_disk(ws: &Workspace, rid: &str) -> Option<bool> {
    let memory = ws.encryption_memory();
    // It was never seen encrypted, and the person said that it is plain.
    let plain = !memory.rooms().contains(rid) && memory.answered(rid, Why::RoomOff);
    if ws.asks_before_readable() && memory.asks(rid) && !plain {
        return Some(false);
    }
    plain_room(ws, rid)
}

/// The same by what the room is now.
pub fn plain_room(ws: &Workspace, rid: &str) -> Option<bool> {
    match ws.room(rid) {
        Some(_) if encrypted(ws, rid) => Some(false),
        Some(e) if e.room.is_some() => Some(e.sub.is_some()),
        _ => None,
    }
}

/// The room is encrypted or holds a room key.
fn encrypted(ws: &Workspace, rid: &str) -> bool {
    ws.room(rid)
        .is_some_and(|e| e.is_encrypted() || e.sub.as_ref().is_some_and(|s| s.e2e_key.is_some()))
}

/// Whether `text` is over [`MAX_DRAFT_CHARS`].
pub fn too_long(text: &str) -> bool {
    text.len() > MAX_DRAFT_CHARS
        && (text.len() > 4 * MAX_DRAFT_CHARS || text.chars().count() > MAX_DRAFT_CHARS)
}

/// Whether a draft is small enough to be stored, and read back.
pub(super) fn fits(rid: &str, tmid: Option<&str>, text: &str) -> bool {
    let id = |id: &str| !id.is_empty() && id.len() <= MAX_ID;
    id(rid) && tmid.is_none_or(id) && !too_long(text)
}

/// What a draft counts towards [`MAX_DRAFTS_BYTES`].
pub(super) fn weight(rid: &str, tmid: Option<&str>, text: &str) -> usize {
    rid.len() + tmid.map_or(0, str::len) + text.len()
}

/// The draft rules' state ([`AccountCache`]).
#[derive(Debug, Default)]
pub(super) struct DraftsState {
    /// The stored drafts were given back: only then is the set written.
    ready: bool,
    /// Keys read from disk (kept there while their room is not known yet).
    from_disk: HashSet<DraftKey>,
    /// Drafts seen while their room was encrypted.
    sealed: HashSet<DraftKey>,
    /// Revisions of the drafts and the rooms, and whether the workspace was
    /// live, when the set was last looked at.
    seen: Option<(u64, u64, bool)>,
    /// Revision of the drafts last written.
    written: Option<u64>,
    /// The keys on disk, sorted.
    stored: Vec<DraftKey>,
}

impl DraftsState {
    /// The next look writes the set, as if nothing was written.
    pub(super) fn rewrite(&mut self) {
        self.seen = None;
        self.written = None;
    }

    fn kept<'a>(&self, ws: &'a Workspace) -> Vec<(&'a DraftKey, &'a String)> {
        if !self.ready {
            return Vec::new();
        }
        let live = live(ws);
        let seen = ws.encryption_memory().rooms();
        let room = |k: &DraftKey| {
            // It is not lost by a sign, or because the memory cannot tell.
            if self.stored.binary_search(k).is_ok() && !seen.contains(&k.0) {
                plain_room(ws, &k.0)
            } else {
                room_plaintext_on_disk(ws, &k.0)
            }
        };
        let mut kept: Vec<_> = ws
            .drafts()
            .iter()
            .filter(|(k, text)| {
                !self.sealed.contains(k)
                    && room(k).unwrap_or_else(|| !live && self.from_disk.contains(k))
                    && fits(&k.0, k.1.as_deref(), text)
            })
            .collect();
        kept.sort_by(|a, b| (a.1.len(), a.0).cmp(&(b.1.len(), b.0)));
        let mut left = MAX_DRAFTS_BYTES;
        kept.retain(|(k, text)| {
            let w = weight(&k.0, k.1.as_deref(), text);
            let fits = w <= left;
            if fits {
                left -= w;
            }
            fits
        });
        kept
    }
}

impl AccountCache {
    /// Gives the stored drafts back, each only where the workspace has none.
    /// Call it after the open was installed; from then on
    /// [`Self::collect_drafts`] writes.
    pub fn restore_drafts(&mut self, ws: &mut Workspace, drafts: Vec<CachedDraft>) {
        let d = &mut self.drafts;
        for CachedDraft { rid, tmid, text } in drafts {
            if ws.draft(&rid, tmid.as_deref()).is_none() {
                ws.set_draft(&rid, tmid.as_deref(), &text);
            }
            d.from_disk.insert((rid, tmid));
        }
        d.stored = d.from_disk.iter().cloned().collect();
        d.stored.sort();
        d.ready = true;
        d.rewrite();
    }

    /// The drafts kept on disk ([`Self::collect_drafts`] writes them).
    pub fn kept_drafts(&self, ws: &Workspace) -> HashSet<DraftKey> {
        if !self.is_open() {
            return HashSet::new();
        }
        let kept = self.drafts.kept(ws);
        kept.into_iter().map(|(k, _)| k.clone()).collect()
    }

    /// Puts the drafts to keep into `batch` when they, or what may be kept of
    /// them, changed. Call it for the batch that carries the outbox.
    pub fn collect_drafts(&mut self, ws: &Workspace, batch: &mut Batch) {
        if !self.is_open() || !self.drafts.ready {
            return;
        }
        let revision = ws.revision(Dirty::DRAFTS);
        let seen = (revision, ws.revision(Dirty::ROOMS), live(ws));
        let d = &mut self.drafts;
        if d.seen == Some(seen) {
            return;
        }
        d.seen = Some(seen);
        d.sealed.retain(|k| ws.drafts().contains_key(k));
        for k in ws.drafts().keys().filter(|k| encrypted(ws, &k.0)) {
            if !d.sealed.contains(k) {
                d.sealed.insert(k.clone());
            }
        }
        let kept = d.kept(ws);
        let mut keys: Vec<DraftKey> = kept.iter().map(|(k, _)| (*k).clone()).collect();
        keys.sort();
        if d.written == Some(revision) && d.stored == keys {
            return;
        }
        // Still there, but no longer to be on the disk.
        batch.scrub |= d
            .stored
            .iter()
            .any(|k| keys.binary_search(k).is_err() && ws.drafts().contains_key(k));
        batch.drafts = Some(
            kept.into_iter()
                .map(|((rid, tmid), text)| CachedDraft {
                    rid: rid.clone(),
                    tmid: tmid.clone(),
                    text: text.clone(),
                })
                .collect(),
        );
        d.written = Some(revision);
        d.stored = keys;
    }
}
