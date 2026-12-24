//! The client-wide feed of data messages: a broadcast ring bounded by the
//! number of its messages ([`DdpConfig::broadcast_capacity`]) and by what
//! they weigh ([`DdpConfig::broadcast_weight`]). A message past the weight is
//! dropped, and a gap marker in the ring says how many.
//!
//! [`DdpConfig::broadcast_capacity`]: crate::DdpConfig::broadcast_capacity
//! [`DdpConfig::broadcast_weight`]: crate::DdpConfig::broadcast_weight

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use tokio::sync::broadcast;

use crate::client::RecvError;
use crate::message::DataMessage;

/// An entry of the ring.
#[derive(Clone)]
pub(crate) enum Entry {
    /// The charge is given back once every reader has received the message:
    /// the one a reader is working on is held beside the limit.
    Data(Arc<DataMessage>, #[allow(dead_code)] Arc<Charge>),
    Gap(Arc<Gap>),
}

/// The weight an unread message holds in the ring.
pub(crate) struct Charge {
    queued: Arc<AtomicU64>,
    weight: u64,
}

impl Drop for Charge {
    fn drop(&mut self) {
        self.queued.fetch_sub(self.weight, Ordering::AcqRel);
    }
}

/// Messages dropped for their weight: a count that grows until the marker
/// is read.
pub(crate) struct Gap(AtomicU64);

/// Set in a [`Gap`] once a receiver read it.
const GAP_READ: u64 = 1 << 63;

impl Gap {
    /// Counts one more dropped message; `false` once the marker was read.
    fn add(&self) -> bool {
        let mut n = self.0.load(Ordering::Acquire);
        while n & GAP_READ == 0 {
            match self
                .0
                .compare_exchange_weak(n, n + 1, Ordering::AcqRel, Ordering::Acquire)
            {
                Ok(_) => return true,
                Err(now) => n = now,
            }
        }
        false
    }

    fn read(&self) -> u64 {
        self.0.fetch_or(GAP_READ, Ordering::AcqRel) & !GAP_READ
    }
}

/// The driver's end of the feed (the only sender).
pub(crate) struct FeedSender {
    tx: broadcast::Sender<Entry>,
    queued: Arc<AtomicU64>,
    limit: u64,
    /// The last marker sent.
    gap: Option<Arc<Gap>>,
}

impl FeedSender {
    pub(crate) fn new(tx: broadcast::Sender<Entry>, limit: u64) -> Self {
        Self {
            tx,
            queued: Arc::new(AtomicU64::new(0)),
            limit,
            gap: None,
        }
    }

    /// Queues `message` unless the unread ones and it weigh more than the
    /// limit; alone it always passes.
    pub(crate) fn send(&mut self, message: Arc<DataMessage>, weight: u64) {
        // Only this end adds, so the sum can only have fallen since.
        let queued = self.queued.load(Ordering::Acquire);
        if queued > 0 && queued.saturating_add(weight) > self.limit {
            self.skip();
            return;
        }
        self.queued.fetch_add(weight, Ordering::AcqRel);
        let charge = Arc::new(Charge {
            queued: Arc::clone(&self.queued),
            weight,
        });
        // Without a receiver the entry comes back and is dropped.
        let _ = self.tx.send(Entry::Data(message, charge));
    }

    /// Counts a dropped message in the marker that is still unread, or queues
    /// a new one. A marker only this end holds was read by all, or pushed out
    /// of a full ring (its receivers are told of that by the ring).
    fn skip(&mut self) {
        if let Some(gap) = &self.gap
            && Arc::strong_count(gap) > 1
            && gap.add()
        {
            return;
        }
        let gap = Arc::new(Gap(AtomicU64::new(1)));
        self.gap = Some(Arc::clone(&gap));
        let _ = self.tx.send(Entry::Gap(gap));
    }
}

/// Receiver of every data message of a client
/// ([`DdpClient::data_messages`](crate::DdpClient::data_messages)).
pub struct DataMessages(broadcast::Receiver<Entry>);

impl std::fmt::Debug for DataMessages {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DataMessages").finish_non_exhaustive()
    }
}

impl DataMessages {
    pub(crate) fn new(rx: broadcast::Receiver<Entry>) -> Self {
        Self(rx)
    }

    /// Next data message. [`RecvError::Lagged`] reports messages dropped
    /// because too many, or too heavy ones, were unread; it comes before the
    /// messages received after it was read. Cancel safe.
    pub async fn recv(&mut self) -> Result<Arc<DataMessage>, RecvError> {
        match self.0.recv().await {
            Ok(Entry::Data(message, _)) => Ok(message),
            Ok(Entry::Gap(gap)) => Err(RecvError::Lagged(gap.read())),
            Err(broadcast::error::RecvError::Lagged(n)) => Err(RecvError::Lagged(n)),
            Err(broadcast::error::RecvError::Closed) => Err(RecvError::Closed),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::message::DataKind;
    use futures::FutureExt;

    fn message(id: &str) -> Arc<DataMessage> {
        Arc::new(DataMessage {
            kind: DataKind::Changed,
            collection: "c".into(),
            id: id.into(),
            fields: None,
            cleared: Vec::new(),
            before: None,
        })
    }

    fn feed(capacity: usize, limit: u64) -> (FeedSender, DataMessages) {
        let (tx, rx) = broadcast::channel(capacity);
        (FeedSender::new(tx, limit), DataMessages::new(rx))
    }

    /// What is queued now: ids, and `-n` for a gap of n.
    fn queued(rx: &mut DataMessages) -> Vec<String> {
        std::iter::from_fn(|| match rx.recv().now_or_never()? {
            Ok(m) => Some(m.id.clone()),
            Err(RecvError::Lagged(n)) => Some(format!("-{n}")),
            Err(RecvError::Closed) => None,
        })
        .collect()
    }

    /// Past the weight messages are dropped and counted in one marker, an
    /// entry that fits is still queued, and reading gives the weight back.
    #[test]
    fn a_full_weight_drops_and_counts() {
        let (mut tx, mut rx) = feed(64, 100);
        for (id, weight) in [("a", 60), ("b", 50), ("c", 40), ("d", 1), ("e", 1)] {
            tx.send(message(id), weight);
        }
        assert_eq!(tx.queued.load(Ordering::SeqCst), 100);
        assert_eq!(queued(&mut rx), ["a", "-3", "c"]);
        assert_eq!(tx.queued.load(Ordering::SeqCst), 0);
        // The marker was read: a later drop makes another.
        for (id, weight) in [("f", 100), ("g", 1)] {
            tx.send(message(id), weight);
        }
        assert_eq!(queued(&mut rx), ["f", "-1"]);
    }

    /// One message heavier than the limit passes when nothing is unread.
    #[test]
    fn a_heavy_message_passes_alone() {
        let (mut tx, mut rx) = feed(64, 100);
        tx.send(message("a"), 500);
        tx.send(message("b"), 1);
        assert_eq!(queued(&mut rx), ["a", "-1"]);
        tx.send(message("c"), 500);
        assert_eq!(queued(&mut rx), ["c"]);
    }

    /// A marker pushed out of a full ring takes no more drops: the next one
    /// is told anew.
    #[test]
    fn a_marker_pushed_out_is_replaced() {
        let (mut tx, mut rx) = feed(2, 100);
        tx.send(message("a"), 100);
        tx.send(message("x"), 1);
        assert_eq!(rx.recv().now_or_never().unwrap().unwrap().id, "a");
        // The ring of two loses the marker to these.
        for id in ["b", "c"] {
            tx.send(message(id), 1);
        }
        assert_eq!(queued(&mut rx), ["-1", "b", "c"]);
        tx.send(message("d"), 100);
        tx.send(message("y"), 1);
        assert_eq!(queued(&mut rx), ["d", "-1"]);
    }

    /// Every receiver is told of a gap, and the weight falls when the last
    /// one has read; with none left nothing is held.
    #[test]
    fn several_receivers_and_none() {
        let (mut tx, mut one) = feed(64, 100);
        let mut two = DataMessages::new(tx.tx.subscribe());
        tx.send(message("a"), 100);
        tx.send(message("b"), 1);
        assert_eq!(queued(&mut one), ["a", "-1"]);
        assert_eq!(tx.queued.load(Ordering::SeqCst), 100);
        tx.send(message("c"), 1);
        assert_eq!(queued(&mut two), ["a", "-1", "-1"]);
        assert_eq!(queued(&mut one), ["-1"]);
        assert_eq!(tx.queued.load(Ordering::SeqCst), 0);
        tx.send(message("d"), 50);
        drop((one, two));
        assert_eq!(tx.queued.load(Ordering::SeqCst), 0);
        tx.send(message("e"), 500);
        assert_eq!(tx.queued.load(Ordering::SeqCst), 0);
    }
}
