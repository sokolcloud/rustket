//! Bridge between a running `rocketchat::Session` and iced: one
//! [`Subscription`] per logged-in server, driving
//! `rustket_core::session::runner`, plus the re-exported event dispatcher
//! (`rustket_core::session::dispatch`) that maps every [`SessionEvent`] onto a
//! `Workspace::apply_*` call.

use std::sync::Arc;
use std::time::Duration;

use iced::Subscription;
use iced::futures::{Stream, StreamExt, stream};
use rocketchat::SessionEvent;
use rustket_core::ServerId;
use rustket_core::session::runner::{self, RunnerEvent};
use rustket_core::session::watch::Senses;
pub use rustket_core::session::{
    Followup, SessionHandle, SessionSpec, apply_event, apply_event_for, map_connection, tls_for,
};

use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;

use crate::error::Failure;

/// The most events of one [`Lot`].
pub const LOT_MAX: usize = 64;

/// How long people's statuses wait for more of them.
const STATUS_WAIT: Duration = Duration::from_millis(500);

/// What the session subscription of one server publishes.
#[derive(Debug, Clone)]
pub enum ServerEvent {
    /// The session is connected and logged in; keep the handle.
    Ready(SessionHandle),
    Event(Box<SessionEvent>),
    /// The first connection failed (rejected token, certificate, …). Transient
    /// network failures are retried inside the subscription and reported as
    /// `Event(Connection(Reconnecting))`.
    StartFailed(Failure),
    /// The event stream ended (session closed).
    Ended,
}

impl From<RunnerEvent> for ServerEvent {
    fn from(e: RunnerEvent) -> Self {
        match e {
            RunnerEvent::Ready(handle) => ServerEvent::Ready(handle),
            RunnerEvent::Event(ev) => ServerEvent::Event(ev),
            RunnerEvent::StartFailed(e) => ServerEvent::StartFailed(Failure(e)),
            RunnerEvent::Ended => ServerEvent::Ended,
        }
    }
}

/// Events of one session in their order, applied together: at least one, at
/// most [`LOT_MAX`].
#[derive(Debug, Clone)]
pub struct Lot {
    pub events: Vec<ServerEvent>,
    /// Kept until the events are applied.
    pub token: Option<LotToken>,
}

/// The stream hands over its next lot once every copy of the last one's token
/// is dropped, whether its events were applied or not.
#[derive(Debug, Clone)]
pub struct LotToken {
    _applied: Arc<oneshot::Sender<()>>,
}

impl LotToken {
    /// `applied`'s other end hears of the drop.
    pub(crate) fn new(applied: oneshot::Sender<()>) -> Self {
        Self {
            _applied: Arc::new(applied),
        }
    }
}

impl From<ServerEvent> for Lot {
    fn from(e: ServerEvent) -> Self {
        vec![e].into()
    }
}

impl From<Vec<ServerEvent>> for Lot {
    fn from(events: Vec<ServerEvent>) -> Self {
        Self {
            events,
            token: None,
        }
    }
}

/// Output of a session subscription: server, the [`SessionSpec::generation`]
/// it was started for (late events of an older session are dropped by the app)
/// and the events.
pub type Tagged = (ServerId, u64, Lot);

/// The subscription for one logged-in server.
pub fn subscription(spec: SessionSpec) -> Subscription<Tagged> {
    Subscription::run_with(spec, run)
}

/// The runner polled inside the stream, the way `iced::stream::channel` polls
/// its future: dropping the subscription drops it at once.
fn run(spec: &SessionSpec) -> impl Stream<Item = Tagged> + use<> {
    let (id, generation) = (spec.server_id.clone(), spec.generation);
    let me = spec.credentials.user_id.clone();
    let spec = spec.clone();
    bridge(me, move |tx| {
        runner::run_watched(spec, tx, Senses::system())
    })
    .map(move |lot| (id.clone(), generation, lot))
}

/// The events `make`'s future sends, in lots, ending once it has returned and
/// every sent event is out. The future is polled by the stream itself. `me`:
/// the account's user id.
fn bridge<Fut>(
    me: String,
    make: impl FnOnce(mpsc::Sender<RunnerEvent>) -> Fut,
) -> impl Stream<Item = Lot>
where
    Fut: Future<Output = ()>,
{
    let (tx, rx) = mpsc::channel(runner::EVENT_BUFFER);
    let lots = Lots {
        rx,
        me,
        waiting: Vec::new(),
        ended: false,
        until: None,
        applied: None,
    };
    let lots = stream::unfold(lots, Lots::next);
    let driver = stream::once(make(tx)).filter_map(|()| async { None::<Lot> });
    stream::select(lots, driver)
}

/// Forms the lots of one session's events.
struct Lots {
    rx: mpsc::Receiver<RunnerEvent>,
    me: String,
    /// The next lot, at most [`LOT_MAX`] events. The channel is read while the
    /// app applies the last one, and holds the runner back once this is full.
    waiting: Vec<RunnerEvent>,
    /// No more events come.
    ended: bool,
    /// While only people's statuses wait: until when.
    until: Option<Instant>,
    /// Ends once the app dropped the last lot's token.
    applied: Option<oneshot::Receiver<()>>,
}

impl Lots {
    async fn next(mut self) -> Option<(Lot, Self)> {
        loop {
            while self.has_place() {
                match self.rx.try_recv() {
                    Ok(e) => self.take(e),
                    Err(mpsc::error::TryRecvError::Empty) => break,
                    Err(mpsc::error::TryRecvError::Disconnected) => self.ended = true,
                }
            }
            if self.waiting.is_empty() && self.ended {
                return None;
            }
            if self.applied.is_none() && self.is_due() {
                return Some((self.hand_over(), self));
            }
            let has_place = self.has_place();
            let (applied, until) = (&mut self.applied, self.until);
            let busy = applied.is_some();
            tokio::select! {
                e = self.rx.recv(), if has_place => match e {
                    Some(e) => self.take(e),
                    None => self.ended = true,
                },
                () = async {
                    if let Some(a) = applied {
                        let _ = a.await;
                    }
                }, if busy => self.applied = None,
                () = tokio::time::sleep_until(until.unwrap_or_else(Instant::now)),
                    if !busy && until.is_some() => {}
            }
        }
    }

    fn has_place(&self) -> bool {
        !self.ended && self.waiting.len() < LOT_MAX
    }

    fn take(&mut self, e: RunnerEvent) {
        if !self.is_status_of_another(&e) {
            self.until = None;
        } else if self.waiting.is_empty() {
            self.until = Some(Instant::now() + STATUS_WAIT);
        }
        self.waiting.push(e);
    }

    /// The own status is shown at once, like everything else.
    fn is_status_of_another(&self, e: &RunnerEvent) -> bool {
        let RunnerEvent::Event(e) = e else {
            return false;
        };
        matches!(&**e, SessionEvent::UserStatus { uid, .. } if *uid != self.me)
    }

    /// Whether what waits goes out as soon as the app can take it.
    fn is_due(&self) -> bool {
        !self.waiting.is_empty()
            && (!self.has_place() || self.until.is_none_or(|t| t <= Instant::now()))
    }

    fn hand_over(&mut self) -> Lot {
        let (token, applied) = oneshot::channel();
        self.applied = Some(applied);
        self.until = None;
        let events = std::mem::take(&mut self.waiting);
        Lot {
            events: events.into_iter().map(ServerEvent::from).collect(),
            token: Some(LotToken::new(token)),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    use rocketchat::session::ConnectionState as RcConn;
    use rocketchat::{Credentials, ServerUrl};

    use super::*;

    async fn next<S: Stream + Unpin>(s: &mut S) -> Option<S::Item> {
        tokio::time::timeout(Duration::from_secs(10), s.next())
            .await
            .expect("no stream item within 10 s")
    }

    /// The kinds of a lot's events: `s` for a status, with its number.
    fn names(lot: &Lot) -> Vec<String> {
        let name = |e: &ServerEvent| match e {
            ServerEvent::Event(e) => match &**e {
                SessionEvent::UserStatus { uid, .. } => uid.clone(),
                SessionEvent::MessagesImported { rid } => rid.clone(),
                e => format!("{e:?}"),
            },
            e => format!("{e:?}"),
        };
        lot.events.iter().map(name).collect()
    }

    fn plain(i: usize) -> RunnerEvent {
        let rid = i.to_string();
        RunnerEvent::Event(Box::new(SessionEvent::MessagesImported { rid }))
    }

    fn status(uid: &str) -> RunnerEvent {
        RunnerEvent::Event(Box::new(SessionEvent::UserStatus {
            uid: uid.into(),
            username: uid.into(),
            status: rocketchat::models::UserStatus::Away,
            status_text: None,
            status_text_cut: false,
            status_expires_at: None,
        }))
    }

    type Tx = mpsc::Sender<RunnerEvent>;

    /// A bridge whose session is the returned sender.
    fn open() -> (Tx, std::pin::Pin<Box<dyn Stream<Item = Lot>>>) {
        let (tx, mut rx) = mpsc::channel(1);
        let s = bridge("me".into(), move |out| async move {
            while let Some(e) = rx.recv().await {
                out.send(e).await.unwrap();
            }
        });
        (tx, Box::pin(s))
    }

    /// Nothing comes while everything that can run has run. (The clock is
    /// paused: the time given passes only once all else is idle.)
    async fn nothing_for<S: Stream + Unpin>(s: &mut S, ms: u64) {
        let more = tokio::time::timeout(Duration::from_millis(ms), s.next()).await;
        assert!(more.is_err(), "something came");
    }

    /// Lets the stream take what the session sends while the app is busy.
    async fn feed<S: Stream + Unpin>(tx: &Tx, s: &mut S, events: Vec<RunnerEvent>) {
        tokio::select! {
            () = async { for e in events { tx.send(e).await.unwrap() } } => {}
            _ = s.next() => panic!("a lot before the last was applied"),
        }
        nothing_for(s, 1).await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_single_event_goes_at_once() {
        let (tx, mut s) = open();
        for i in 0..3 {
            let t = Instant::now();
            tx.send(plain(i)).await.unwrap();
            let lot = next(&mut s).await.unwrap();
            assert_eq!(names(&lot), [i.to_string()]);
            assert_eq!(t.elapsed(), Duration::ZERO);
        }
    }

    /// While the app applies a lot, the next one grows to 64 events; the
    /// session waits with the rest.
    #[tokio::test(start_paused = true)]
    async fn a_slow_app_gets_larger_lots_in_order() {
        const ALL: usize = 1000;
        let sent = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = sent.clone();
        let mut s = Box::pin(bridge("me".into(), move |tx| async move {
            for i in 0..ALL {
                tx.send(plain(i)).await.unwrap();
                count.fetch_add(1, Ordering::SeqCst);
            }
        }));
        let (mut got, mut sizes) = (Vec::new(), Vec::new());
        while let Some(lot) = next(&mut s).await {
            got.extend(names(&lot));
            sizes.push(lot.events.len());
            if got.len() + LOT_MAX + runner::EVENT_BUFFER <= ALL {
                nothing_for(&mut s, 5000).await;
                let waiting = sent.load(Ordering::SeqCst) - got.len();
                assert_eq!(waiting, LOT_MAX + runner::EVENT_BUFFER);
            }
        }
        let all: Vec<_> = (0..ALL).map(|i| i.to_string()).collect();
        assert_eq!(got, all);
        let full = sizes.iter().filter(|n| **n == LOT_MAX).count();
        assert_eq!(full, (ALL - runner::EVENT_BUFFER) / LOT_MAX, "{sizes:?}");
        assert!(sizes.iter().all(|n| *n <= LOT_MAX), "{sizes:?}");
    }

    /// Dropped with its events or by the last of its copies.
    #[tokio::test(start_paused = true)]
    async fn a_lot_dropped_unapplied_frees_the_next() {
        let (tx, mut s) = open();
        tx.send(plain(0)).await.unwrap();
        let lot = next(&mut s).await.unwrap();
        let copy = lot.clone();
        feed(&tx, &mut s, vec![plain(1), plain(2)]).await;
        drop(lot);
        nothing_for(&mut s, 5000).await;
        drop(copy);
        assert_eq!(names(&next(&mut s).await.unwrap()), ["1", "2"]);
    }

    #[tokio::test(start_paused = true)]
    async fn the_end_comes_after_the_waiting_lot() {
        let (tx, mut s) = open();
        tx.send(plain(0)).await.unwrap();
        let lot = next(&mut s).await.unwrap();
        feed(
            &tx,
            &mut s,
            vec![plain(1), status("bob"), RunnerEvent::Ended],
        )
        .await;
        drop(tx);
        nothing_for(&mut s, 5000).await;
        drop(lot);
        let last = next(&mut s).await.unwrap();
        assert_eq!(names(&last), ["1", "bob", "Ended"]);
        drop(last);
        assert!(next(&mut s).await.is_none());
    }

    /// People's statuses wait half a second from the first of them; the own
    /// one, any other event, a full lot and the end do not let them.
    #[tokio::test(start_paused = true)]
    async fn statuses_wait_for_more_of_them() {
        let (tx, mut s) = open();
        let t = Instant::now();
        feed(&tx, &mut s, vec![status("a")]).await;
        nothing_for(&mut s, 300).await;
        feed(&tx, &mut s, vec![status("b")]).await;
        assert_eq!(names(&next(&mut s).await.unwrap()), ["a", "b"]);
        let waited = t.elapsed();
        assert!(waited >= STATUS_WAIT && waited < STATUS_WAIT + Duration::from_millis(5));

        feed(&tx, &mut s, vec![status("a"), status("b")]).await;
        let t = Instant::now();
        tx.send(plain(1)).await.unwrap();
        assert_eq!(names(&next(&mut s).await.unwrap()), ["a", "b", "1"]);
        feed(&tx, &mut s, vec![status("a")]).await;
        tx.send(status("me")).await.unwrap();
        assert_eq!(names(&next(&mut s).await.unwrap()), ["a", "me"]);
        assert!(t.elapsed() < Duration::from_millis(10));

        // Waiting since the app was busy.
        tx.send(plain(2)).await.unwrap();
        let busy = next(&mut s).await.unwrap();
        feed(&tx, &mut s, vec![status("a")]).await;
        nothing_for(&mut s, 5000).await;
        let t = Instant::now();
        drop(busy);
        assert_eq!(names(&next(&mut s).await.unwrap()), ["a"]);
        assert_eq!(t.elapsed(), Duration::ZERO);

        let t = Instant::now();
        let many = async {
            for _ in 0..LOT_MAX {
                tx.send(status("a")).await.unwrap();
            }
        };
        let (lot, ()) = tokio::join!(next(&mut s), many);
        assert_eq!(lot.unwrap().events.len(), LOT_MAX);
        assert_eq!(t.elapsed(), Duration::ZERO);

        feed(&tx, &mut s, vec![status("z")]).await;
        drop(tx);
        let t = Instant::now();
        assert_eq!(names(&next(&mut s).await.unwrap()), ["z"]);
        assert_eq!(t.elapsed(), Duration::ZERO);
        assert!(next(&mut s).await.is_none());
    }

    #[tokio::test]
    async fn dropping_the_bridge_drops_its_future_at_once() {
        struct Guard(Arc<AtomicBool>);
        impl Drop for Guard {
            fn drop(&mut self) {
                self.0.store(true, Ordering::SeqCst);
            }
        }
        let dropped = Arc::new(AtomicBool::new(false));
        let guard = Guard(dropped.clone());
        let mut s = Box::pin(bridge("me".into(), move |tx| async move {
            let _guard = guard;
            tx.send(RunnerEvent::Ended).await.unwrap();
            std::future::pending::<()>().await;
        }));
        assert_eq!(names(&next(&mut s).await.unwrap()), ["Ended"]);
        assert!(!dropped.load(Ordering::SeqCst));
        drop(s);
        assert!(dropped.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn run_tags_events_and_cancels_on_drop() {
        use tokio::io::AsyncReadExt;
        // Accepts connections and never answers: the start waits for the
        // WebSocket handshake (20 s connect timeout).
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let spec = SessionSpec {
            server_id: ServerId("s1".into()),
            url: ServerUrl::parse(&format!("http://127.0.0.1:{port}")).unwrap(),
            credentials: Credentials::new("U1", "T-U1"),
            pins: vec![],
            generation: 7,
            config: Default::default(),
        };
        let mut s = Box::pin(run(&spec));
        match next(&mut s).await.unwrap() {
            (ServerId(id), 7, lot)
                if id == "s1"
                    && matches!(&lot.events[..], [ServerEvent::Event(e)]
                        if matches!(**e, SessionEvent::Connection(RcConn::Connecting))) => {}
            other => panic!("expected a tagged Connecting, got {other:?}"),
        }
        // The runner only makes progress while the stream is polled.
        let (mut stream, _) = tokio::time::timeout(Duration::from_secs(10), async {
            tokio::select! {
                accepted = listener.accept() => accepted.unwrap(),
                item = s.next() => panic!("unexpected item {item:?}"),
            }
        })
        .await
        .expect("the runner did not connect");
        drop(s);
        // The connection in progress is dropped with the stream.
        let mut buf = [0u8; 1024];
        let eof = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                match stream.read(&mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
            }
        })
        .await;
        assert!(eof.is_ok(), "the connection stayed open");
    }
}
