//! The single producer of [`SessionEvents`](super::SessionEvents).
//!
//! One task owns the consumer channel. It decodes the DDP data feed in order and
//! merges in control events (connection state, `Resync`, `Degraded`, the terminal
//! event) sent through an unbounded control queue. Stream events never wait: when
//! the channel is full they are dropped and a `Resync{Overflow}` is queued.
//! Control events are never dropped and keep their relative order; while any of
//! them waits for room, stream events are dropped too (covered by the queued
//! resync). After the terminal event nothing else is sent and the stream ends.
//!
//! A [`Gauge`] counts the weight of the stream events in the channel: a
//! stream event's weight is added before it is sent and subtracted when it is
//! read (or sent back, or dropped with the consumer). Past the gauge's limit
//! a stream event takes the overflow path, as when the channel is full.
//! Control events weigh nothing and are never dropped by it.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use meteor_ddp::{DataMessage, DataMessages, RecvError};
use tokio::sync::mpsc;

#[cfg(test)]
use super::events::EVENT_BASE_WEIGHT;
use super::events::{ConnectionState, ResyncReason, SessionEvent, decode_weighed, streams};

/// An event in the consumer channel, with the weight the gauge holds for it
/// (0 for a control event).
#[derive(Debug)]
pub(super) struct Queued {
    pub(super) event: SessionEvent,
    pub(super) weight: u64,
}

/// The weight of the stream events queued for the consumer, against a limit,
/// and whether an overflow resync is in the channel unread.
#[derive(Debug)]
pub(super) struct Gauge {
    queued: AtomicU64,
    limit: u64,
    /// An overflow resync was sent and not yet read: it covers every event
    /// dropped until it is read, so no other is queued meanwhile (a channel
    /// with room would otherwise take one per dropped event).
    resync_unread: AtomicBool,
}

impl Gauge {
    pub(super) fn new(limit: u64) -> Self {
        Self {
            queued: AtomicU64::new(0),
            limit,
            resync_unread: AtomicBool::new(false),
        }
    }

    /// The consumer read `event`: an overflow resync clears the mark (set
    /// before the consumer acts on it, so a drop it does not cover queues
    /// another).
    pub(super) fn read(&self, event: &SessionEvent) {
        if matches!(
            event,
            SessionEvent::Resync {
                reason: ResyncReason::Overflow,
                ..
            }
        ) {
            self.resync_unread.store(false, Ordering::SeqCst);
        }
    }

    /// Adds `weight` unless the queued weight would pass the limit; an event
    /// is let through alone when nothing weighed is queued (one heavier than
    /// the limit is not dropped for ever). Called before the event is sent,
    /// so a reader never subtracts a weight not yet added.
    fn try_add(&self, weight: u64) -> bool {
        let before = self.queued.fetch_add(weight, Ordering::SeqCst);
        if before > 0 && before.saturating_add(weight) > self.limit {
            self.sub(weight);
            return false;
        }
        true
    }

    /// Subtracts the weight of an event that left the queue (read, sent
    /// back, or dropped with the consumer); only a weight that was added.
    pub(super) fn sub(&self, weight: u64) {
        if weight > 0 {
            self.queued.fetch_sub(weight, Ordering::SeqCst);
        }
    }

    /// The weight queued now.
    #[cfg(test)]
    pub(super) fn queued(&self) -> u64 {
        self.queued.load(Ordering::SeqCst)
    }
}

pub(super) enum Ctl {
    Event(SessionEvent),
    /// Stop after delivering everything queued plus this final event.
    Terminate(Option<SessionEvent>),
}

pub(super) fn is_session_stream(collection: &str) -> bool {
    matches!(
        collection,
        streams::ROOM_MESSAGES
            | streams::NOTIFY_USER
            | streams::APPS
            | streams::NOTIFY_LOGGED
            | streams::NOTIFY_ALL
            | streams::NOTIFY_ROOM
            | streams::ROLES
            | streams::INQUIRY_QUEUE
            | streams::CANNED_RESPONSES
            | streams::ROOM_DATA
    )
}

struct Out {
    tx: mpsc::Sender<Queued>,
    gauge: Arc<Gauge>,
    /// Control events (and the overflow resync) waiting for room, in order.
    pending: VecDeque<SessionEvent>,
    overflow_queued: bool,
}

impl Out {
    fn queue_overflow(&mut self) {
        if !self.overflow_queued && !self.gauge.resync_unread.load(Ordering::SeqCst) {
            tracing::warn!("session event channel full; dropping events and requesting a resync");
            self.overflow_queued = true;
            self.pending.push_back(SessionEvent::Resync {
                reason: ResyncReason::Overflow,
                complete: true,
            });
        }
    }

    /// Returns `false` when the consumer is gone.
    fn control(&mut self, event: SessionEvent) -> bool {
        if !self.pending.is_empty() {
            self.pending.push_back(event);
            return true;
        }
        match self.tx.try_send(Queued { event, weight: 0 }) {
            Ok(()) => true,
            Err(mpsc::error::TrySendError::Full(q)) => {
                self.pending.push_back(q.event);
                true
            }
            Err(mpsc::error::TrySendError::Closed(_)) => false,
        }
    }

    /// A stream event of `weight`: dropped for the overflow resync when the
    /// channel is full or the gauge is past its limit.
    fn data(&mut self, event: SessionEvent, weight: u64) -> bool {
        if !self.pending.is_empty() || !self.gauge.try_add(weight) {
            self.queue_overflow();
            return true;
        }
        match self.tx.try_send(Queued { event, weight }) {
            Ok(()) => true,
            Err(mpsc::error::TrySendError::Full(_)) => {
                self.gauge.sub(weight);
                self.queue_overflow();
                true
            }
            Err(mpsc::error::TrySendError::Closed(_)) => {
                self.gauge.sub(weight);
                false
            }
        }
    }
}

/// The DDP data feed (a plain channel in this module's tests).
pub(super) trait Feed: Send {
    /// Cancel safe.
    fn next(&mut self) -> impl Future<Output = Result<Arc<DataMessage>, RecvError>> + Send;
}

impl Feed for DataMessages {
    async fn next(&mut self) -> Result<Arc<DataMessage>, RecvError> {
        self.recv().await
    }
}

async fn next_feed(feed: &mut Option<impl Feed>) -> Result<Arc<DataMessage>, RecvError> {
    match feed {
        Some(feed) => feed.next().await,
        None => std::future::pending().await,
    }
}

/// Runs until the terminal event is delivered, the consumer is dropped, or every
/// control sender is gone. `observe` sees every decoded stream event first and
/// returns whether it is delivered; it sees the feed's `Lagged` resync too,
/// which always is. `gauge` is shared with the consumer.
pub(super) async fn run(
    tx: mpsc::Sender<Queued>,
    gauge: Arc<Gauge>,
    mut ctl: mpsc::UnboundedReceiver<Ctl>,
    mut feed: Option<impl Feed>,
    mut observe: impl FnMut(&SessionEvent) -> bool + Send,
) {
    let mut out = Out {
        tx,
        gauge,
        pending: VecDeque::new(),
        overflow_queued: false,
    };
    // A second handle for waiting on room, so `out` stays free to mutate.
    let sender = out.tx.clone();
    let mut terminating = false;
    loop {
        if terminating && out.pending.is_empty() {
            break;
        }
        let has_pending = !out.pending.is_empty();
        let alive = tokio::select! {
            biased;
            permit = sender.reserve(), if has_pending => match permit {
                Ok(permit) => {
                    if let Some(event) = out.pending.pop_front() {
                        if matches!(event, SessionEvent::Resync { reason: ResyncReason::Overflow, .. }) {
                            out.overflow_queued = false;
                            out.gauge.resync_unread.store(true, Ordering::SeqCst);
                        }
                        permit.send(Queued { event, weight: 0 });
                    }
                    true
                }
                Err(_) => false,
            },
            () = sender.closed(), if !has_pending => false,
            c = ctl.recv(), if !terminating => match c {
                Some(Ctl::Event(event)) => out.control(event),
                Some(Ctl::Terminate(last)) => {
                    terminating = true;
                    feed = None;
                    out.pending.extend(last);
                    true
                }
                None => {
                    terminating = true;
                    feed = None;
                    out.pending
                        .push_back(SessionEvent::Connection(ConnectionState::Closed));
                    true
                }
            },
            m = next_feed(&mut feed), if !terminating => match m {
                Ok(m) if is_session_stream(&m.collection) => match decode_weighed(&m) {
                    Some((event, weight)) if observe(&event) => out.data(event, weight),
                    // Not delivered, or refused by the gate: no event.
                    _ => true,
                },
                Ok(_) => true,
                Err(RecvError::Lagged(n)) => {
                    tracing::warn!(dropped = n, "DDP feed lagged; requesting a resync");
                    let event = SessionEvent::Resync {
                        reason: ResyncReason::Lagged {
                            stream: "ddp".into(),
                            dropped: n,
                        },
                        complete: true,
                    };
                    observe(&event);
                    out.control(event)
                }
                Err(RecvError::Closed) => {
                    feed = None;
                    true
                }
            },
        };
        if !alive {
            break;
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::super::SessionEvents;
    use super::*;
    use meteor_ddp::DataKind;
    use serde_json::{Value, json};
    use tokio::sync::broadcast;

    impl Feed for broadcast::Receiver<Arc<DataMessage>> {
        async fn next(&mut self) -> Result<Arc<DataMessage>, RecvError> {
            self.recv().await.map_err(|e| match e {
                broadcast::error::RecvError::Lagged(n) => RecvError::Lagged(n),
                broadcast::error::RecvError::Closed => RecvError::Closed,
            })
        }
    }

    fn data(collection: &str, event: &str, args: Value) -> Arc<DataMessage> {
        let mut fields = serde_json::Map::new();
        fields.insert("eventName".into(), json!(event));
        fields.insert("args".into(), args);
        Arc::new(DataMessage {
            kind: DataKind::Changed,
            collection: collection.into(),
            id: "id".into(),
            fields: Some(fields),
            cleared: Vec::new(),
            before: None,
        })
    }

    fn del(id: &str) -> Arc<DataMessage> {
        data(
            streams::NOTIFY_ROOM,
            "r/deleteMessage",
            json!([{ "_id": id }]),
        )
    }

    fn deleted(id: &str) -> SessionEvent {
        SessionEvent::MessageDeleted {
            rid: "r".into(),
            id: id.into(),
        }
    }

    fn conn(s: ConnectionState) -> SessionEvent {
        SessionEvent::Connection(s)
    }

    struct Harness {
        rx: SessionEvents,
        gauge: Arc<Gauge>,
        ctl: mpsc::UnboundedSender<Ctl>,
        feed: broadcast::Sender<Arc<DataMessage>>,
        task: tokio::task::JoinHandle<()>,
    }

    /// The consumer channel of `capacity` events and a gauge of `weight`.
    fn channel(capacity: usize, weight: u64) -> (mpsc::Sender<Queued>, Arc<Gauge>, SessionEvents) {
        let (tx, rx) = mpsc::channel(capacity);
        let gauge = Arc::new(Gauge::new(weight));
        let events = SessionEvents {
            rx,
            gauge: gauge.clone(),
        };
        (tx, gauge, events)
    }

    fn harness(capacity: usize, feed_capacity: usize) -> Harness {
        weighed_harness(capacity, feed_capacity, u64::MAX)
    }

    fn weighed_harness(capacity: usize, feed_capacity: usize, weight: u64) -> Harness {
        let (tx, gauge, rx) = channel(capacity, weight);
        let (ctl, ctl_rx) = mpsc::unbounded_channel();
        let (feed, feed_rx) = broadcast::channel(feed_capacity);
        let task = tokio::spawn(run(tx, gauge.clone(), ctl_rx, Some(feed_rx), |_| true));
        Harness {
            rx,
            gauge,
            ctl,
            feed,
            task,
        }
    }

    async fn settle() {
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
    }

    #[tokio::test]
    async fn overflow_drops_stream_events_and_queues_one_resync() {
        let mut h = harness(2, 64);
        for i in 0..10 {
            h.feed.send(del(&i.to_string())).unwrap();
        }
        settle().await;
        assert_eq!(h.rx.recv().await, Some(deleted("0")));
        assert_eq!(h.rx.recv().await, Some(deleted("1")));
        assert_eq!(
            h.rx.recv().await,
            Some(SessionEvent::Resync {
                reason: ResyncReason::Overflow,
                complete: true,
            })
        );
        h.feed.send(del("after")).unwrap();
        assert_eq!(h.rx.recv().await, Some(deleted("after")));
        settle().await;
        assert!(h.rx.try_recv().is_none());
    }

    #[tokio::test]
    async fn control_events_keep_their_order_when_full() {
        let mut h = harness(1, 64);
        h.feed.send(del("0")).unwrap();
        settle().await;
        let expected = vec![
            conn(ConnectionState::Connecting),
            conn(ConnectionState::Connected),
            SessionEvent::Resync {
                reason: ResyncReason::Reconnected,
                complete: true,
            },
            SessionEvent::Degraded { streams: vec![] },
        ];
        for e in &expected {
            h.ctl.send(Ctl::Event(e.clone())).unwrap();
            // Stream events arriving meanwhile are dropped behind the queue.
            h.feed.send(del("x")).unwrap();
        }
        settle().await;
        assert_eq!(h.rx.recv().await, Some(deleted("0")));
        drop(h.ctl);
        let mut got = Vec::new();
        while let Some(e) = h.rx.recv().await {
            got.push(e);
        }
        let controls: Vec<_> = got
            .iter()
            .filter(|e| {
                !matches!(
                    e,
                    SessionEvent::MessageDeleted { .. }
                        | SessionEvent::Resync {
                            reason: ResyncReason::Overflow,
                            complete: true,
                        }
                )
            })
            .cloned()
            .collect();
        let mut expected = expected;
        expected.push(conn(ConnectionState::Closed));
        assert_eq!(controls, expected);
        assert!(got.contains(&SessionEvent::Resync {
            reason: ResyncReason::Overflow,
            complete: true,
        }));
    }

    #[tokio::test]
    async fn terminal_event_is_last() {
        let mut h = harness(100, 64);
        for i in 0..5 {
            h.feed.send(del(&i.to_string())).unwrap();
        }
        h.ctl
            .send(Ctl::Terminate(Some(SessionEvent::LoggedOut {
                reason: "x".into(),
            })))
            .unwrap();
        for i in 5..10 {
            h.feed.send(del(&i.to_string())).unwrap();
        }
        h.ctl
            .send(Ctl::Event(conn(ConnectionState::Connected)))
            .ok();
        let mut got = Vec::new();
        while let Some(e) = h.rx.recv().await {
            got.push(e);
        }
        assert_eq!(
            got.last(),
            Some(&SessionEvent::LoggedOut { reason: "x".into() })
        );
        assert_eq!(got.len(), 1, "control is handled first: {got:?}");
        h.task.await.unwrap();
    }

    #[tokio::test]
    async fn terminal_event_waits_for_room_and_stays_last() {
        let mut h = harness(1, 64);
        h.feed.send(del("0")).unwrap();
        settle().await;
        h.ctl
            .send(Ctl::Event(conn(ConnectionState::Connecting)))
            .unwrap();
        h.ctl
            .send(Ctl::Terminate(Some(conn(ConnectionState::Closed))))
            .unwrap();
        h.feed.send(del("late")).unwrap();
        settle().await;
        let mut got = Vec::new();
        while let Some(e) = h.rx.recv().await {
            got.push(e);
        }
        assert_eq!(
            got,
            vec![
                deleted("0"),
                conn(ConnectionState::Connecting),
                conn(ConnectionState::Closed)
            ]
        );
    }

    #[tokio::test]
    async fn lag_filter_and_consumer_drop() {
        let (tx, gauge, rx) = channel(100, u64::MAX);
        let (_ctl, ctl_rx) = mpsc::unbounded_channel();
        let (feed, feed_rx) = broadcast::channel(4);
        for i in 0..6 {
            feed.send(del(&i.to_string())).unwrap();
        }
        let task = tokio::spawn(run(tx, gauge, ctl_rx, Some(feed_rx), |_| true));
        let mut rx = rx;
        assert_eq!(
            rx.recv().await,
            Some(SessionEvent::Resync {
                reason: ResyncReason::Lagged {
                    stream: "ddp".into(),
                    dropped: 2
                },
                complete: true,
            })
        );
        for i in 2..6 {
            assert_eq!(rx.recv().await, Some(deleted(&i.to_string())));
        }
        feed.send(data("users", "", json!([]))).unwrap();
        feed.send(del("x")).unwrap();
        assert_eq!(rx.recv().await, Some(deleted("x")));
        drop(rx);
        tokio::time::timeout(std::time::Duration::from_secs(5), task)
            .await
            .expect("pump did not stop after the consumer was dropped")
            .unwrap();
    }

    /// A `stream-room-messages` frame of a message whose `msg` is `len` bytes.
    fn heavy(id: &str, len: usize) -> Arc<DataMessage> {
        data(
            streams::ROOM_MESSAGES,
            "r",
            json!([{ "_id": id, "rid": "r", "msg": "x".repeat(len) }]),
        )
    }

    fn message_id(e: Option<SessionEvent>) -> String {
        match e {
            Some(SessionEvent::Message { message, .. }) => message.id,
            other => panic!("{other:?}"),
        }
    }

    const OVERFLOW: SessionEvent = SessionEvent::Resync {
        reason: ResyncReason::Overflow,
        complete: true,
    };

    /// The next event, waited for at most 10 s.
    async fn next(rx: &mut SessionEvents) -> Option<SessionEvent> {
        tokio::time::timeout(std::time::Duration::from_secs(10), rx.recv())
            .await
            .expect("no event within 10 s")
    }

    /// Waits until the gauge holds `weight`.
    async fn gauge_at(g: &Gauge, weight: u64) {
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while g.queued() != weight {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the gauge did not reach its weight");
    }

    /// With room for 100 events and 1 MiB of weight, three unread messages
    /// of 600 KiB: the first arrives, then the overflow resync, and the
    /// others are gone; once all is read the gauge is empty.
    #[tokio::test]
    async fn heavy_events_past_the_weight_gauge_take_the_overflow_path() {
        let mut h = weighed_harness(100, 64, 1 << 20);
        for id in ["a", "b", "c"] {
            h.feed.send(heavy(id, 600 << 10)).unwrap();
        }
        settle().await;
        assert_eq!(message_id(next(&mut h.rx).await), "a");
        assert_eq!(next(&mut h.rx).await, Some(OVERFLOW));
        settle().await;
        assert!(h.rx.try_recv().is_none());
        gauge_at(&h.gauge, 0).await;
    }

    /// One overflow resync covers the drops until it is read; a drop after
    /// it was read queues another.
    #[tokio::test]
    async fn a_read_resync_lets_the_next_drop_queue_another() {
        let mut h = weighed_harness(100, 64, 1 << 20);
        for round in [["a", "b", "c"], ["d", "e", "f"]] {
            for id in round {
                h.feed.send(heavy(id, 600 << 10)).unwrap();
            }
            settle().await;
            assert_eq!(message_id(next(&mut h.rx).await), round[0]);
            assert_eq!(next(&mut h.rx).await, Some(OVERFLOW));
            assert!(h.rx.try_recv().is_none());
        }
    }

    /// A stream event sent back by a full channel gives its weight back: one
    /// slot, a heavy message in it, then a light event that does not fit.
    #[tokio::test]
    async fn a_full_channel_gives_the_weight_back() {
        let mut h = weighed_harness(1, 64, 1 << 20);
        h.feed.send(heavy("a", 600 << 10)).unwrap();
        h.feed.send(del("x")).unwrap();
        settle().await;
        assert_eq!(message_id(next(&mut h.rx).await), "a");
        assert_eq!(next(&mut h.rx).await, Some(OVERFLOW));
        gauge_at(&h.gauge, 0).await;
    }

    /// Reading an event gives its weight back: one heavy message at a time
    /// passes a gauge that holds one, every time it was read before the next
    /// is sent (the reader on another task).
    #[tokio::test]
    async fn the_gauge_falls_as_events_are_read() {
        let h = weighed_harness(100, 64, 1 << 20);
        let (tx, mut read) = mpsc::unbounded_channel();
        let mut rx = h.rx;
        let reader = tokio::spawn(async move {
            while let Some(e) = rx.recv().await {
                if tx.send(e).is_err() {
                    break;
                }
            }
        });
        for i in 0..5 {
            let id = format!("m{i}");
            h.feed.send(heavy(&id, 600 << 10)).unwrap();
            assert_eq!(message_id(read.recv().await), id);
            gauge_at(&h.gauge, 0).await;
        }
        drop(h.ctl);
        assert_eq!(
            read.recv().await,
            Some(SessionEvent::Connection(ConnectionState::Closed))
        );
        reader.await.unwrap();
    }

    /// The two other read paths give the weight back too: two heavy
    /// messages are queued and charged, one is read by `try_recv` and one as
    /// a `Stream`, and then the gauge holds nothing.
    #[tokio::test]
    async fn every_read_path_gives_the_weight_back() {
        use futures::StreamExt;
        let mut h = weighed_harness(100, 64, 4 << 20);
        h.feed.send(heavy("a", 600 << 10)).unwrap();
        h.feed.send(heavy("b", 600 << 10)).unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while h.gauge.queued() < 2 * (600 << 10) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("both messages were not charged");
        let first = tokio::time::timeout(std::time::Duration::from_secs(10), async {
            loop {
                if let Some(e) = h.rx.try_recv() {
                    break e;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("no event within 10 s");
        assert_eq!(message_id(Some(first)), "a");
        let second = tokio::time::timeout(std::time::Duration::from_secs(10), h.rx.next())
            .await
            .expect("no event within 10 s");
        assert_eq!(message_id(second), "b");
        gauge_at(&h.gauge, 0).await;
    }

    /// Control events are never dropped by the gauge: past its limit (a
    /// heavy message queued, the limit 1 byte) every control event arrives
    /// in order, while the stream events behind them are dropped.
    #[tokio::test]
    async fn control_events_are_never_dropped_by_the_gauge() {
        let mut h = weighed_harness(100, 64, 1);
        h.feed.send(heavy("a", 600 << 10)).unwrap();
        settle().await;
        let controls = [
            conn(ConnectionState::Connecting),
            conn(ConnectionState::Connected),
            SessionEvent::Degraded { streams: vec![] },
        ];
        for c in &controls {
            h.ctl.send(Ctl::Event(c.clone())).unwrap();
            h.feed.send(heavy("b", 600 << 10)).unwrap();
        }
        settle().await;
        drop(h.ctl);
        let mut got = Vec::new();
        while let Some(e) = next(&mut h.rx).await {
            got.push(e);
        }
        assert_eq!(message_id(Some(got.remove(0))), "a");
        let mut expected = controls.to_vec();
        expected.push(conn(ConnectionState::Closed));
        let seen: Vec<_> = got.iter().filter(|e| **e != OVERFLOW).cloned().collect();
        assert_eq!(seen, expected);
        assert!(got.contains(&OVERFLOW));
    }

    /// Events still queued when the consumer is dropped give their weight
    /// back.
    #[tokio::test]
    async fn a_dropped_consumer_gives_the_weight_back() {
        let h = weighed_harness(100, 64, 4 << 20);
        h.feed.send(heavy("a", 600 << 10)).unwrap();
        h.feed.send(heavy("b", 600 << 10)).unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while h.gauge.queued() < 2 * (600 << 10) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the two messages were not queued");
        drop(h.rx);
        h.task.await.unwrap();
        assert_eq!(h.gauge.queued(), 0);
    }

    /// A message frame is charged its gate weight (the message's `weight`),
    /// an event without a record [`EVENT_BASE_WEIGHT`], an undecoded one
    /// that plus the weight of the arguments it keeps.
    #[test]
    fn decode_weighed_reports_the_gate_weight() {
        let frame = heavy("a", 10_000);
        let (event, weight) = decode_weighed(&frame).unwrap();
        let SessionEvent::Message { message, .. } = event else {
            panic!("{event:?}");
        };
        assert!(message.weight > 10_000);
        assert_eq!(weight, u64::from(message.weight));
        assert_eq!(decode_weighed(&del("x")).unwrap().1, EVENT_BASE_WEIGHT);
        let args = json!([{ "k": "v".repeat(5_000) }]);
        let unknown = data(streams::NOTIFY_ALL, "no-such-event", args.clone());
        let (event, weight) = decode_weighed(&unknown).unwrap();
        assert!(matches!(event, SessionEvent::Unknown { .. }), "{event:?}");
        assert_eq!(weight, EVENT_BASE_WEIGHT + crate::bound::held_weight(&args));
    }

    /// A notification is charged what it holds after its bounds: the
    /// base, every string as kept (a 10 KB text counts 4 KiB, 100 actions
    /// count 8) and the weight of its `content`.
    #[test]
    fn a_notification_is_charged_what_it_holds() {
        let actions: Vec<Value> = (0..100)
            .map(|i| json!({"action": format!("a{i}"), "title": "t".repeat(1000)}))
            .collect();
        let content = json!({"algorithm": "x", "ciphertext": "c".repeat(30_000)});
        let n = json!({
            "title": "T".repeat(1000), "text": "x".repeat(10_000), "icon": "i".repeat(9_000),
            "actions": actions,
            "payload": {"_id": "m1", "rid": "r1", "tmid": "t1", "name": "n".repeat(1000),
                "sender": {"_id": "u2", "username": "bob", "name": "B".repeat(1000)},
                "conferenceId": "c1", "audioNotificationValue": "chime",
                "message": {"msg": "y".repeat(10_000), "t": "e2e", "content": content}},
        });
        let frame = data(streams::NOTIFY_USER, "u1/notification", json!([n]));
        let (event, weight) = decode_weighed(&frame).unwrap();
        let SessionEvent::Notification(d) = event else {
            panic!("{event:?}");
        };
        let p = &d.payload;
        let actions = d.actions.as_ref().unwrap();
        assert_eq!(actions.len(), 8);
        let sender = p.sender.as_ref().unwrap();
        let strings = d.title.len()
            + d.text.len()
            + actions
                .iter()
                .map(|a| a.action.len() + a.title.len())
                .sum::<usize>()
            + p.id.len()
            + p.rid.len()
            + 2
            + sender.id.len()
            + 3
            + sender.name.as_ref().unwrap().len()
            + p.name.as_ref().unwrap().len()
            + 2
            + p.message.msg.len()
            + 3
            + 5;
        assert_eq!(d.text.len(), 4096);
        assert_eq!(d.icon, None);
        assert_eq!(
            weight,
            EVENT_BASE_WEIGHT + strings as u64 + crate::bound::held_weight(&content)
        );
    }

    /// An event whose name is over its bound is charged nothing and queues
    /// nothing (no event, no resync): the next event is the only one in the
    /// queue and the gauge holds its weight alone.
    #[tokio::test]
    async fn an_event_dropped_for_its_name_queues_nothing() {
        let mut h = weighed_harness(10, 64, u64::MAX);
        let over = "x".repeat(super::super::events::MAX_EVENT_NAME + 1);
        h.feed
            .send(data(
                streams::NOTIFY_ALL,
                &over,
                json!([{"k": "v".repeat(1000)}]),
            ))
            .unwrap();
        h.feed.send(del("after")).unwrap();
        gauge_at(&h.gauge, EVENT_BASE_WEIGHT).await;
        assert_eq!(next(&mut h.rx).await, Some(deleted("after")));
        gauge_at(&h.gauge, 0).await;
        settle().await;
        assert!(h.rx.try_recv().is_none());
        h.task.abort();
    }

    #[tokio::test]
    async fn observer_sees_decoded_events() {
        let (tx, gauge, mut rx) = channel(10, u64::MAX);
        let (ctl, ctl_rx) = mpsc::unbounded_channel();
        let (feed, feed_rx) = broadcast::channel(4);
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen2 = seen.clone();
        tokio::spawn(run(tx, gauge, ctl_rx, Some(feed_rx), move |e| {
            seen2.lock().unwrap().push(e.clone());
            // The observer may withhold an event.
            *e != deleted("2")
        }));
        feed.send(del("2")).unwrap();
        feed.send(del("1")).unwrap();
        assert_eq!(rx.recv().await, Some(deleted("1")));
        assert_eq!(*seen.lock().unwrap(), vec![deleted("2"), deleted("1")]);
        drop(ctl);
        assert_eq!(rx.recv().await, Some(conn(ConnectionState::Closed)));
        assert_eq!(rx.recv().await, None);
    }
}
