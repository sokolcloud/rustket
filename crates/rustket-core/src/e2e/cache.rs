//! Decrypted message contents keyed by `(room id, message id)`, each with the
//! `_updatedAt` it was decrypted at: an edit changes `_updatedAt`, so it misses
//! the cache and its decryption replaces the older version. Only successful
//! decryptions are cached; messages that could not be decrypted yet are
//! remembered per room so a key arrival can name them.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

use super::DecryptedContent;

/// Default number of cached entries.
pub const DEFAULT_CAPACITY: usize = 5000;
/// What the cached entries may hold ([`entry_bytes`]); the oldest go first,
/// the newest always stays.
pub const MAX_BYTES: u64 = 64 * 1024 * 1024;
/// Pending ids remembered per room.
const MAX_PENDING_PER_ROOM: usize = 1000;

type Key = (String, String);

/// A decrypted content and the `_updatedAt` it was decrypted at.
#[derive(Debug)]
struct Entry {
    updated_at: Option<i64>,
    value: Arc<DecryptedContent>,
    bytes: u64,
}

/// What an entry holds: the content's struct, the plaintext's gate weight
/// (at least one value) and the key id.
fn entry_bytes(c: &DecryptedContent) -> u64 {
    std::mem::size_of::<DecryptedContent>() as u64
        + u64::from(c.message.weight).max(rocketchat::bound::VALUE_COST as u64)
        + c.kid.as_ref().map_or(0, |k| k.len() as u64)
}

#[derive(Debug)]
pub struct DecryptCache {
    capacity: usize,
    entries: HashMap<Key, Entry>,
    /// Insertion order, one key per entry.
    order: VecDeque<Key>,
    /// Running total of the entries' [`entry_bytes`].
    bytes: u64,
    pending: HashMap<String, HashSet<String>>,
}

impl Default for DecryptCache {
    fn default() -> Self {
        Self::new(DEFAULT_CAPACITY)
    }
}

impl DecryptCache {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            entries: HashMap::new(),
            order: VecDeque::new(),
            bytes: 0,
            pending: HashMap::new(),
        }
    }

    pub fn get(
        &self,
        rid: &str,
        id: &str,
        updated_at: Option<i64>,
    ) -> Option<Arc<DecryptedContent>> {
        self.entries
            .get(&(rid.to_owned(), id.to_owned()))
            .filter(|e| e.updated_at == updated_at)
            .map(|e| e.value.clone())
    }

    pub fn insert(
        &mut self,
        rid: &str,
        id: &str,
        updated_at: Option<i64>,
        value: Arc<DecryptedContent>,
    ) {
        if let Some(p) = self.pending.get_mut(rid) {
            p.remove(id);
        }
        let key = (rid.to_owned(), id.to_owned());
        let bytes = entry_bytes(&value);
        self.bytes += bytes;
        let entry = Entry {
            updated_at,
            value,
            bytes,
        };
        if let Some(old) = self.entries.insert(key.clone(), entry) {
            // Another version of the message: replaced, and now the newest.
            self.bytes -= old.bytes;
            if let Some(i) = self.order.iter().position(|k| *k == key) {
                self.order.remove(i);
            }
        }
        self.order.push_back(key);
        while self.entries.len() > self.capacity
            || (self.bytes > MAX_BYTES && self.entries.len() > 1)
        {
            match self.order.pop_front() {
                Some(old) => {
                    if let Some(e) = self.entries.remove(&old) {
                        self.bytes -= e.bytes;
                    }
                }
                None => break,
            }
        }
    }

    pub fn mark_pending(&mut self, rid: &str, id: &str) {
        let set = self.pending.entry(rid.to_owned()).or_default();
        if set.len() < MAX_PENDING_PER_ROOM {
            set.insert(id.to_owned());
        }
    }

    /// Takes the ids that were pending in `rid`.
    pub fn take_pending(&mut self, rid: &str) -> Vec<String> {
        let mut v: Vec<String> = self
            .pending
            .remove(rid)
            .unwrap_or_default()
            .into_iter()
            .collect();
        v.sort();
        v
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
        self.bytes = 0;
        self.pending.clear();
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn content(text: &str) -> Arc<DecryptedContent> {
        Arc::new(DecryptedContent {
            message: rocketchat::e2e::DecryptedMessage {
                msg: Some(text.into()),
                ..Default::default()
            },
            kid: None,
            plaintext_edit: false,
        })
    }

    fn weighed(text: &str, weight: u32) -> Arc<DecryptedContent> {
        let mut c = (*content(text)).clone();
        c.message.weight = weight;
        c.kid = Some("kid".into());
        Arc::new(c)
    }

    fn recount(c: &DecryptCache) -> u64 {
        c.entries.values().map(|e| entry_bytes(&e.value)).sum()
    }

    /// One entry per message: an edit's decryption replaces the older
    /// version (whose lookup misses), and becomes the newest.
    #[test]
    fn an_edit_replaces_the_older_version() {
        let mut c = DecryptCache::new(10);
        c.insert("r", "a", Some(1), content("a1"));
        c.insert("r", "b", None, content("b"));
        c.insert("r", "a", Some(2), content("a2"));
        assert_eq!(c.len(), 2);
        assert_eq!(c.order.len(), 2);
        assert!(c.get("r", "a", Some(1)).is_none());
        assert_eq!(c.get("r", "a", Some(2)).unwrap().message.text(), "a2");
        assert_eq!(c.order.back(), Some(&("r".to_owned(), "a".to_owned())));
        assert_eq!(c.bytes, recount(&c));
    }

    /// Past [`MAX_BYTES`] the oldest entries go (far under the count); an
    /// entry over the budget alone stays; the total follows every change.
    #[test]
    fn entries_past_the_byte_budget_go_oldest_first() {
        const MIB: u32 = 1024 * 1024;
        let mut c = DecryptCache::default();
        for n in 0..10 {
            c.insert("r", &format!("m{n}"), None, weighed("x", 8 * MIB));
            assert_eq!(c.bytes, recount(&c));
        }
        assert!(c.bytes <= MAX_BYTES);
        assert_eq!(c.len(), 7);
        assert!(c.get("r", "m2", None).is_none() && c.get("r", "m3", None).is_some());
        c.insert("r", "m5", Some(1), weighed("y", MIB));
        assert_eq!(c.bytes, recount(&c));
        c.insert("r", "big", None, weighed("z", 80 * MIB));
        assert_eq!(c.len(), 1);
        assert!(c.get("r", "big", None).is_some());
        assert_eq!(c.bytes, recount(&c));
        c.clear();
        assert_eq!(c.bytes, 0);
    }

    #[test]
    fn keyed_by_id_and_updated_at_with_eviction() {
        let mut c = DecryptCache::new(2);
        c.mark_pending("r", "a");
        c.insert("r", "a", Some(1), content("a1"));
        assert!(c.take_pending("r").is_empty());
        assert_eq!(c.get("r", "a", Some(1)).unwrap().message.text(), "a1");
        assert!(c.get("r", "a", Some(2)).is_none());
        c.insert("r", "b", None, content("b"));
        c.insert("r", "c", None, content("c"));
        assert_eq!(c.len(), 2);
        assert!(c.get("r", "a", Some(1)).is_none());
        c.mark_pending("r", "x");
        c.mark_pending("r", "y");
        assert_eq!(c.take_pending("r"), ["x", "y"]);
        c.clear();
        assert!(c.is_empty());
    }
}
