//! The texts an account's manager opened, kept beyond the manager
//! ([`super::Shown::keeping_texts`]): a phone makes a new manager with every
//! return to the app, and until its keys are there a copy of a message that
//! was open would close. The same envelope of the same message always gives
//! the same text, so a copy is opened from here only when room, id and
//! envelope are the ones the manager opened. In memory only, bounded, and
//! never in a `Debug` output.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::sync::Arc;

use rocketchat::e2e::EncryptedContent;
use rocketchat::models::Message;

use crate::e2e::DecryptedContent;
use crate::e2e::cache::{digest, entry_bytes};

/// Most texts kept.
pub(super) const MAX_TEXTS: usize = 2_000;
/// What they may hold ([`entry_bytes`]); one that is larger alone is not kept.
pub(super) const MAX_BYTES: u64 = 8 * 1024 * 1024;

/// The envelope of `m`: an `e2e` message's own, a pin message's in its first
/// attachment.
fn envelope(m: &Message) -> Option<String> {
    let content = if m.t.as_deref() == Some("message_pinned_e2e") {
        let first = m.attachments.as_ref()?.first()?;
        EncryptedContent::from_value(first.content.as_ref()?)
    } else {
        m.encrypted_content()?
    };
    digest(&content.ok()?)
}

struct Entry {
    envelope: String,
    content: Arc<DecryptedContent>,
    bytes: u64,
    /// Its place in `order`.
    at: u64,
}

/// One text per message `(rid, _id)`, the newest.
#[derive(Default)]
pub(super) struct Kept {
    entries: HashMap<(String, String), Entry>,
    /// The entries' keys, the oldest first.
    order: BTreeMap<u64, (String, String)>,
    next: u64,
    /// Running total of the entries' bytes.
    bytes: u64,
}

/// Numbers only: the entries are texts.
impl fmt::Debug for Kept {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Kept")
            .field("entries", &self.entries.len())
            .field("bytes", &self.bytes)
            .finish()
    }
}

impl Kept {
    /// Keeps `content`, which a manager opened from `m`, in place of what was
    /// kept of the message; the oldest go beyond the bounds. The content that
    /// the manager's cache gives again is of the same envelope: it stays.
    pub fn keep(&mut self, m: &Message, content: &Arc<DecryptedContent>) {
        let key = (m.rid.clone(), m.id.clone());
        if self
            .entries
            .get(&key)
            .is_some_and(|e| Arc::ptr_eq(&e.content, content))
        {
            return;
        }
        self.forget(m);
        let bytes = entry_bytes(content);
        if bytes > MAX_BYTES {
            return;
        }
        let Some(envelope) = envelope(m) else {
            return;
        };
        while self.entries.len() >= MAX_TEXTS || self.bytes + bytes > MAX_BYTES {
            let Some((_, oldest)) = self.order.pop_first() else {
                break;
            };
            if let Some(e) = self.entries.remove(&oldest) {
                self.bytes -= e.bytes;
            }
        }
        let at = self.next;
        self.next += 1;
        self.bytes += bytes;
        self.order.insert(at, key.clone());
        let content = Arc::clone(content);
        let entry = Entry {
            envelope,
            content,
            bytes,
            at,
        };
        self.entries.insert(key, entry);
    }

    /// What a manager opened from the envelope of `m`.
    pub fn find(&self, m: &Message) -> Option<Arc<DecryptedContent>> {
        let e = self.entries.get(&(m.rid.clone(), m.id.clone()))?;
        (envelope(m)? == e.envelope).then(|| Arc::clone(&e.content))
    }

    /// Drops what is kept of message `m`, whatever its envelope.
    pub fn forget(&mut self, m: &Message) {
        if let Some(e) = self.entries.remove(&(m.rid.clone(), m.id.clone())) {
            self.order.remove(&e.at);
            self.bytes -= e.bytes;
        }
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    #[cfg(test)]
    pub fn size(&self) -> (usize, usize, u64) {
        let bytes = self.entries.values().map(|e| entry_bytes(&e.content)).sum();
        assert_eq!(self.bytes, bytes, "the running total");
        (self.entries.len(), self.order.len(), bytes)
    }
}
