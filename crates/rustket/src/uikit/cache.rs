//! Decoded message blocks per message content: `Message::uikit_blocks` runs
//! the size guard and a full decode, so it must not run on every frame.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;

use rocketchat::models::Message;
use rocketchat::uikit::LayoutBlock;
use serde_json::Value;

/// Entries kept; the oldest go first.
const CAPACITY: usize = 512;
/// What the entries may hold ([`Entry::bytes`]); the oldest go first, the
/// newest always stays. Several maximal block messages on screen at once
/// replace each other and are decoded again on each view pass.
const MAX_BYTES: u64 = 16 * 1024 * 1024;

/// The raw `blocks` an entry was decoded from, and the result.
struct Entry {
    raw: Value,
    decoded: Option<Rc<Vec<LayoutBlock>>>,
    /// Twice the raw value's gate weight: the raw clone and, at most as
    /// much, the decoded blocks.
    bytes: u64,
}

type Key = (String, String);

/// By room and message id, in insertion order, with the running total of
/// the entries' bytes.
#[derive(Default)]
struct Cache {
    entries: HashMap<Key, Entry>,
    order: VecDeque<Key>,
    bytes: u64,
}

impl Cache {
    fn get(&self, key: &Key) -> Option<&Entry> {
        self.entries.get(key)
    }

    fn insert(&mut self, key: Key, raw: Value, decoded: Option<Rc<Vec<LayoutBlock>>>) {
        let bytes = 2 * rocketchat::bound::value_weight(&raw);
        self.bytes += bytes;
        let e = Entry {
            raw,
            decoded,
            bytes,
        };
        if let Some(old) = self.entries.insert(key.clone(), e) {
            self.bytes -= old.bytes;
            if let Some(i) = self.order.iter().position(|k| *k == key) {
                self.order.remove(i);
            }
        }
        self.order.push_back(key);
        while self.entries.len() > CAPACITY || (self.bytes > MAX_BYTES && self.entries.len() > 1) {
            let Some(old) = self.order.pop_front() else {
                break;
            };
            if let Some(e) = self.entries.remove(&old) {
                self.bytes -= e.bytes;
            }
        }
    }
}

thread_local! {
    /// By room and message id. The cache is shared by all servers, and ids
    /// and timestamps are chosen by whoever delivers a message, so a hit
    /// counts only when the stored raw blocks equal the message's.
    static CACHE: RefCell<Cache> = RefCell::new(Cache::default());
}

/// The decoded blocks of `m`; `None` when it has none (or only blocks the
/// size guard dropped), so its body is shown (§3.1, §11.1).
pub fn blocks(m: &Message) -> Option<Rc<Vec<LayoutBlock>>> {
    let raw = m.blocks.as_ref()?;
    if raw.as_array().is_none_or(Vec::is_empty) {
        return None;
    }
    let key = (m.rid.clone(), m.id.clone());
    CACHE.with(|c| {
        if let Some(e) = c.borrow().get(&key)
            && e.raw == *raw
        {
            return e.decoded.clone();
        }
        let decoded = m.has_blocks().then(|| Rc::new(m.uikit_blocks()));
        c.borrow_mut().insert(key, raw.clone(), decoded.clone());
        decoded
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rocketchat::RcDate;
    use serde_json::json;

    #[test]
    fn empty_blocks_show_the_body() {
        let mut m = Message {
            id: "c1".into(),
            ..Default::default()
        };
        assert!(blocks(&m).is_none());
        m.blocks = Some(json!([]));
        assert!(blocks(&m).is_none());
        m.blocks = Some(json!([{"type": "divider"}]));
        assert_eq!(blocks(&m).map(|b| b.len()), Some(1));
        // A new version with the same id is decoded again.
        m.blocks = Some(json!([{"type": "divider"}, {"type": "divider"}]));
        assert_eq!(blocks(&m).map(|b| b.len()), Some(2));
    }

    fn button(app: &str, action: &str) -> Value {
        json!([{"type": "actions", "blockId": "b", "appId": app, "elements": [
            {"type": "button", "appId": app, "actionId": action,
             "text": {"type": "plain_text", "text": action}, "value": "v"}
        ]}])
    }

    fn message(rid: &str, raw: Value) -> Message {
        let ts: Option<RcDate> =
            serde_json::from_value(json!({"$date": 1_794_088_390_781_i64})).ok();
        assert!(ts.is_some());
        Message {
            id: "same-id".into(),
            rid: rid.into(),
            ts,
            updated_at: ts,
            blocks: Some(raw),
            ..Default::default()
        }
    }

    /// A message of another server with the same id, room id, timestamps and
    /// block count must not supply the blocks of this one.
    #[test]
    fn same_id_and_timestamps_with_other_blocks_are_decoded_apart() {
        let forged = message("room", button("victim-app", "delete-everything"));
        let real = message("room", button("victim-app", "show-report"));
        let forged_blocks = blocks(&forged);
        assert_eq!(forged_blocks.as_deref(), Some(&forged.uikit_blocks()));
        let real_blocks = blocks(&real);
        assert_eq!(real_blocks.as_deref(), Some(&real.uikit_blocks()));
        assert_ne!(real_blocks, forged_blocks);
        // And back: the entry follows the content, not the id.
        assert_eq!(blocks(&forged).as_deref(), Some(&forged.uikit_blocks()));
        // Same content is served from the cache.
        let again = blocks(&forged);
        assert!(
            again
                .zip(blocks(&forged))
                .is_some_and(|(a, b)| Rc::ptr_eq(&a, &b))
        );
    }

    /// `n` divider blocks: a raw value of about `n` × 768 bytes of weight.
    fn dividers(n: usize) -> Value {
        Value::Array(vec![json!({"type": "divider"}); n])
    }

    fn cached(rid: &str, id: &str) -> bool {
        CACHE.with(|c| c.borrow().get(&(rid.to_owned(), id.to_owned())).is_some())
    }

    fn check() {
        CACHE.with(|c| {
            let c = c.borrow();
            let sum: u64 = c.entries.values().map(|e| e.bytes).sum();
            assert_eq!(c.bytes, sum);
            assert_eq!(c.order.len(), c.entries.len());
        });
    }

    /// Past [`MAX_BYTES`] the oldest entries go, one by one (the cache no
    /// longer starts over), far under the count.
    #[test]
    fn entries_past_the_byte_budget_go_oldest_first() {
        let raw = dividers(4000);
        let each = 2 * rocketchat::bound::value_weight(&raw);
        let fit = (MAX_BYTES / each) as usize;
        assert!(fit > 2 && fit < CAPACITY, "{each}");
        for n in 0..=fit {
            let mut m = message("r", raw.clone());
            m.id = format!("m{n}");
            assert!(blocks(&m).is_some());
            check();
        }
        assert!(!cached("r", "m0"), "the oldest went");
        assert!(cached("r", "m1") && cached("r", &format!("m{fit}")));
        CACHE.with(|c| assert!(c.borrow().bytes <= MAX_BYTES));
        // New content under a known id replaces it and is the newest.
        let mut m = message("r", dividers(3));
        m.id = "m1".into();
        assert!(blocks(&m).is_some());
        check();
        let mut n = message("r", dividers(8000));
        n.id = "next".into();
        blocks(&n);
        assert!(cached("r", "m1") && !cached("r", "m2"));
    }

    /// One entry over the budget is still cached (alone): here blocks the
    /// size guard drops (a decoded list within its limits stays under the
    /// budget), whose answer is cached too.
    #[test]
    fn a_heavy_entry_is_still_cached_alone() {
        let light = message("r", button("app", "one"));
        assert!(blocks(&light).is_some());
        let mut heavy = message("r", dividers(40_000));
        heavy.id = "heavy".into();
        let raw = heavy.blocks.clone().unwrap_or_default();
        assert!(2 * rocketchat::bound::value_weight(&raw) > MAX_BYTES);
        assert!(blocks(&heavy).is_none());
        assert!(cached("r", "heavy") && !cached("r", "same-id"));
        check();
    }

    #[test]
    fn rooms_do_not_share_entries() {
        let a = message("room-a", button("app", "one"));
        let b = message("room-b", button("app", "two"));
        let (da, db) = (blocks(&a), blocks(&b));
        assert_eq!(da.as_deref(), Some(&a.uikit_blocks()));
        assert_eq!(db.as_deref(), Some(&b.uikit_blocks()));
        // Both stay cached.
        assert!(da.zip(blocks(&a)).is_some_and(|(x, y)| Rc::ptr_eq(&x, &y)));
        assert!(db.zip(blocks(&b)).is_some_and(|(x, y)| Rc::ptr_eq(&x, &y)));
    }
}
