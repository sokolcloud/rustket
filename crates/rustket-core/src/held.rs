//! Long-lived message collections bounded by what their copies hold
//! ([`Message::held_bytes`], the gate's weight of each copy): a map keeps
//! its running total in [`HeldMap`], reachable only through the methods
//! that change the map.

use std::collections::HashMap;

use rocketchat::models::Message;

/// Messages by id with the running total of their
/// [`Message::held_bytes`]; every change goes through these methods.
#[derive(Debug, Clone, Default)]
pub(crate) struct HeldMap {
    map: HashMap<String, Message>,
    bytes: u64,
}

impl HeldMap {
    pub(crate) fn get(&self, id: &str) -> Option<&Message> {
        self.map.get(id)
    }

    pub(crate) fn contains_key(&self, id: &str) -> bool {
        self.map.contains_key(id)
    }

    pub(crate) fn len(&self) -> usize {
        self.map.len()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    pub(crate) fn values(&self) -> impl Iterator<Item = &Message> + '_ {
        self.map.values()
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = (&String, &Message)> + '_ {
        self.map.iter()
    }

    pub(crate) fn bytes(&self) -> u64 {
        self.bytes
    }

    pub(crate) fn insert(&mut self, m: Message) {
        self.bytes += m.held_bytes();
        if let Some(old) = self.map.insert(m.id.clone(), m) {
            self.bytes -= old.held_bytes();
        }
    }

    pub(crate) fn remove(&mut self, id: &str) -> Option<Message> {
        let m = self.map.remove(id)?;
        self.bytes -= m.held_bytes();
        Some(m)
    }

    pub(crate) fn retain(&mut self, mut keep: impl FnMut(&str, &Message) -> bool) {
        let bytes = &mut self.bytes;
        self.map.retain(|t, m| {
            let k = keep(t, m);
            if !k {
                *bytes -= m.held_bytes();
            }
            k
        });
    }

    pub(crate) fn clear(&mut self) {
        self.map.clear();
        self.bytes = 0;
    }

    /// Changes the parents `pick` selects in place, charged again.
    pub(crate) fn update(
        &mut self,
        mut pick: impl FnMut(&str, &Message) -> bool,
        f: &mut dyn FnMut(&mut Message) -> bool,
    ) -> bool {
        let mut changed = false;
        for (t, m) in &mut self.map {
            if pick(t, m) {
                let before = m.held_bytes();
                changed |= f(m);
                self.bytes = self.bytes - before + m.held_bytes();
            }
        }
        changed
    }

    /// Changes the message `id` in place, charged again; `false` when there
    /// is none.
    pub(crate) fn update_one(&mut self, id: &str, f: impl FnOnce(&mut Message) -> bool) -> bool {
        let Some(m) = self.map.get_mut(id) else {
            return false;
        };
        let before = m.held_bytes();
        let changed = f(m);
        self.bytes = self.bytes - before + m.held_bytes();
        changed
    }

    #[cfg(test)]
    pub(crate) fn recount(&self) -> u64 {
        self.map.values().map(Message::held_bytes).sum()
    }
}

/// Messages in an order the owner keeps, with the running total of their
/// [`Message::held_bytes`]; every change goes through these methods.
#[derive(Debug, Clone, Default)]
pub(crate) struct HeldVec {
    items: Vec<Message>,
    bytes: u64,
}

impl HeldVec {
    pub(crate) fn as_slice(&self) -> &[Message] {
        &self.items
    }

    pub(crate) fn len(&self) -> usize {
        self.items.len()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub(crate) fn bytes(&self) -> u64 {
        self.bytes
    }

    pub(crate) fn insert(&mut self, at: usize, m: Message) {
        self.bytes += m.held_bytes();
        self.items.insert(at, m);
    }

    /// Replaces the message at `at`.
    pub(crate) fn set(&mut self, at: usize, m: Message) {
        self.bytes += m.held_bytes();
        let old = std::mem::replace(&mut self.items[at], m);
        self.bytes -= old.held_bytes();
    }

    pub(crate) fn remove(&mut self, at: usize) -> Message {
        let m = self.items.remove(at);
        self.bytes -= m.held_bytes();
        m
    }

    /// Drops the first `n` messages.
    pub(crate) fn drain_front(&mut self, n: usize) {
        for m in self.items.drain(..n) {
            self.bytes -= m.held_bytes();
        }
    }

    pub(crate) fn truncate(&mut self, len: usize) {
        if len < self.items.len() {
            for m in self.items.drain(len..) {
                self.bytes -= m.held_bytes();
            }
        }
    }

    pub(crate) fn retain(&mut self, mut keep: impl FnMut(&Message) -> bool) {
        let bytes = &mut self.bytes;
        self.items.retain(|m| {
            let k = keep(m);
            if !k {
                *bytes -= m.held_bytes();
            }
            k
        });
    }

    /// Changes every message in place, charged again.
    pub(crate) fn update(&mut self, f: &mut dyn FnMut(&mut Message) -> bool) -> bool {
        let mut changed = false;
        for m in &mut self.items {
            let before = m.held_bytes();
            changed |= f(m);
            self.bytes = self.bytes - before + m.held_bytes();
        }
        changed
    }

    #[cfg(test)]
    pub(crate) fn recount(&self) -> u64 {
        self.items.iter().map(Message::held_bytes).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::msg;

    /// `update_one` changes only the message it names, charges it again
    /// (the total equals a recount after the message grew and shrank) and
    /// answers `false` for an id it does not hold.
    #[test]
    fn update_one_charges_the_one_message_again() {
        let mut map = HeldMap::default();
        for id in ["a", "b"] {
            let mut m = msg(id, "r", 1, "u");
            m.weight = 5000;
            map.insert(m);
        }
        assert!(map.update_one("a", |m| {
            m.weight = 90_000;
            true
        }));
        assert_eq!(map.bytes(), map.recount());
        assert_eq!(map.get("b").map(|m| m.weight), Some(5000));
        assert!(!map.update_one("a", |m| {
            m.weight = 7000;
            false
        }));
        assert_eq!(map.bytes(), map.recount());
        assert!(!map.update_one("x", |_| true), "no such message");
        assert_eq!(map.bytes(), map.recount());
    }
}
