//! Bridge between a running `rocketchat::Session` and iced: one
//! [`Subscription`] per logged-in server, driving
//! `rustket_core::session::runner`, plus the re-exported event dispatcher
//! (`rustket_core::session::dispatch`) that maps every [`SessionEvent`] onto a
//! `Workspace::apply_*` call.

use iced::Subscription;
use iced::futures::{Stream, StreamExt, stream};
use rocketchat::SessionEvent;
use rustket_core::ServerId;
use rustket_core::session::runner::{self, RunnerEvent};
use rustket_core::session::watch::Senses;
pub use rustket_core::session::{
    Followup, SessionHandle, SessionSpec, apply_event, apply_event_for, map_connection, tls_for,
};

use crate::error::Failure;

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

/// Output of a session subscription: server, the [`SessionSpec::generation`]
/// it was started for (late events of an older session are dropped by the app)
/// and the event.
pub type Tagged = (ServerId, u64, ServerEvent);

/// The subscription for one logged-in server.
pub fn subscription(spec: SessionSpec) -> Subscription<Tagged> {
    Subscription::run_with(spec, run)
}

/// The runner polled inside the stream, the way `iced::stream::channel` polls
/// its future: dropping the subscription drops it at once.
fn run(spec: &SessionSpec) -> impl Stream<Item = Tagged> + use<> {
    let (id, generation) = (spec.server_id.clone(), spec.generation);
    let spec = spec.clone();
    bridge(move |tx| runner::run_watched(spec, tx, Senses::system()))
        .map(move |e| (id.clone(), generation, ServerEvent::from(e)))
}

/// The events `make`'s future sends, ending once it has returned and every
/// sent event is out. The future is polled by the stream itself.
fn bridge<Fut>(
    make: impl FnOnce(tokio::sync::mpsc::Sender<RunnerEvent>) -> Fut,
) -> impl Stream<Item = RunnerEvent>
where
    Fut: Future<Output = ()>,
{
    let (tx, rx) = tokio::sync::mpsc::channel(runner::EVENT_BUFFER);
    let events = stream::unfold(rx, |mut rx| async move { rx.recv().await.map(|e| (e, rx)) });
    let driver = stream::once(make(tx)).filter_map(|()| async { None::<RunnerEvent> });
    stream::select(events, driver)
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

    #[tokio::test]
    async fn bridge_yields_every_event_then_ends() {
        let mut s = Box::pin(bridge(|tx| async move {
            for _ in 0..1000 {
                tx.send(RunnerEvent::Ended).await.unwrap();
            }
        }));
        for i in 0..1000 {
            assert!(
                matches!(next(&mut s).await, Some(RunnerEvent::Ended)),
                "item {i}"
            );
        }
        assert!(next(&mut s).await.is_none());
    }

    #[tokio::test]
    async fn bridge_keeps_the_last_event_after_a_pause() {
        let mut s = Box::pin(bridge(|tx| async move {
            tx.send(RunnerEvent::Ended).await.unwrap();
            tokio::time::sleep(Duration::from_millis(10)).await;
            tx.send(RunnerEvent::Ended).await.unwrap();
        }));
        assert!(matches!(next(&mut s).await, Some(RunnerEvent::Ended)));
        assert!(matches!(next(&mut s).await, Some(RunnerEvent::Ended)));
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
        let mut s = Box::pin(bridge(move |tx| async move {
            let _guard = guard;
            tx.send(RunnerEvent::Ended).await.unwrap();
            std::future::pending::<()>().await;
        }));
        assert!(matches!(next(&mut s).await, Some(RunnerEvent::Ended)));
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
            (ServerId(id), 7, ServerEvent::Event(e))
                if id == "s1" && matches!(*e, SessionEvent::Connection(RcConn::Connecting)) => {}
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
