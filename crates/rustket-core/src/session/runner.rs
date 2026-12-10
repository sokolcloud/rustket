//! Starts one session, retrying transient failures, and forwards its events.
//! The desktop polls [`run`] inside its session subscription; other front ends
//! [`spawn`] it on their own runtime.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use rocketchat::session::ConnectionState as RcConn;
use rocketchat::{ServerUrl, Session, SessionEvent, SessionOptions};
use tokio::sync::mpsc;

use super::{SessionHandle, SessionSpec, tls_for};

/// The runner's own channel to its consumer. Events wait here by count only,
/// after the session's weight gauge gave their weight back (they were taken
/// from its queue), so the buffer is small: a consumer that falls behind
/// stops the runner, and the back-pressure reaches the gauged queue.
pub const EVENT_BUFFER: usize = 16;

/// What a session runner publishes.
#[derive(Debug, Clone)]
pub enum RunnerEvent {
    /// The session is connected and logged in; keep the handle.
    Ready(SessionHandle),
    Event(Box<SessionEvent>),
    /// The first connection failed (rejected token, certificate, …). Transient
    /// network failures are retried by the runner and reported as
    /// `Event(Connection(Reconnecting))`.
    StartFailed(Arc<rocketchat::Error>),
    /// The event stream ended (session closed).
    Ended,
}

/// Starts the session (retrying transient failures), then forwards its events.
/// Returns when the session's events end, the start failed for good, or `out`
/// is closed. Dropping the future cancels it at any await point (a start in
/// progress, a backoff sleep). It never calls `tokio::spawn` and keeps no
/// handle after `Ready`.
pub async fn run(spec: SessionSpec, out: mpsc::Sender<RunnerEvent>) {
    let tls = match tls_for(&spec.pins) {
        Ok(t) => t,
        Err(e) => {
            let _ = out.send(RunnerEvent::StartFailed(Arc::new(e))).await;
            return;
        }
    };
    let tls = &tls;
    let started = start_with_retry(&spec.url, &out, || {
        Session::start(
            spec.url.clone(),
            tls,
            spec.credentials.clone(),
            SessionOptions::default(),
        )
    })
    .await;
    let Some((session, mut events)) = started else {
        return;
    };
    let handle = SessionHandle::new(Arc::new(session));
    if out.send(RunnerEvent::Ready(handle)).await.is_err() {
        return;
    }
    while let Some(ev) = events.recv().await {
        if out.send(RunnerEvent::Event(Box::new(ev))).await.is_err() {
            return;
        }
    }
    let _ = out.send(RunnerEvent::Ended).await;
}

/// Stops the runner when dropped, also after `Ready`: event forwarding then
/// ends (the session's event pump stops when its receiver goes), while the
/// session itself lives on in the handles the consumer holds. Keep it for as
/// long as the session's events are wanted.
#[must_use = "dropping the handle stops the runner"]
#[derive(Debug)]
pub struct RunnerHandle(tokio::task::JoinHandle<()>);

impl Drop for RunnerHandle {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Runs [`run`] as a task of `rt`; its events arrive on the receiver.
pub fn spawn(
    rt: &tokio::runtime::Handle,
    spec: SessionSpec,
) -> (RunnerHandle, mpsc::Receiver<RunnerEvent>) {
    let (tx, rx) = mpsc::channel(EVENT_BUFFER);
    (RunnerHandle(rt.spawn(run(spec, tx))), rx)
}

/// Calls `start` until it succeeds or fails for good, reporting every attempt
/// and every retry on `out`. `None`: the start failed for good (reported as
/// `StartFailed`) or `out` is closed.
async fn start_with_retry<T, F, Fut>(
    url: &ServerUrl,
    out: &mpsc::Sender<RunnerEvent>,
    mut start: F,
) -> Option<T>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = rocketchat::Result<T>>,
{
    let mut attempt: u32 = 0;
    loop {
        if out
            .send(RunnerEvent::Event(Box::new(SessionEvent::Connection(
                RcConn::Connecting,
            ))))
            .await
            .is_err()
        {
            return None;
        }
        match start().await {
            Ok(started) => return Some(started),
            Err(e) if is_retryable(&e) => {
                attempt += 1;
                let delay = backoff(attempt);
                // The error may quote the server (close reason, login error).
                let reason = rocketchat::session::log_safe(&e);
                tracing::info!(server = %url.as_str(), attempt, error = %reason, "session start failed; retrying");
                if out
                    .send(RunnerEvent::Event(Box::new(SessionEvent::Connection(
                        RcConn::Reconnecting {
                            attempt,
                            retry_in: delay,
                            reason,
                            failure: Some(rocketchat::ConnectFailure::of(&e)),
                        },
                    ))))
                    .await
                    .is_err()
                {
                    return None;
                }
                tokio::time::sleep(delay).await;
            }
            Err(e) => {
                let _ = out.send(RunnerEvent::StartFailed(Arc::new(e))).await;
                return None;
            }
        }
    }
}

fn is_retryable(e: &rocketchat::Error) -> bool {
    use rocketchat::Error as E;
    !matches!(
        e,
        E::Unauthorized { .. } | E::Certificate { .. } | E::Tls(_) | E::Url(_)
    )
}

fn backoff(attempt: u32) -> Duration {
    let secs = 2u64.saturating_pow(attempt.min(6)).min(60);
    Duration::from_secs(secs)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::time::Instant;

    #[test]
    fn retry_policy() {
        use rocketchat::Error as E;
        let unauthorized = E::Unauthorized {
            message: None,
            code: None,
        };
        let cert = E::Certificate {
            host: Some("h".into()),
            reason: "x".into(),
        };
        for (e, want) in [
            (unauthorized, false),
            (cert, false),
            (E::Tls("x".into()), false),
            (E::Url("x".into()), false),
            (E::Timeout("connect"), true),
            (E::Protocol("closed".into()), true),
            (
                E::Status {
                    status: 502,
                    body: String::new(),
                },
                true,
            ),
        ] {
            assert_eq!(is_retryable(&e), want, "{e:?}");
        }
        assert_eq!(backoff(1), Duration::from_secs(2));
        assert_eq!(backoff(3), Duration::from_secs(8));
        assert!(backoff(5) > backoff(4));
        assert_eq!(backoff(10), Duration::from_secs(60));
        assert_eq!(backoff(u32::MAX), Duration::from_secs(60));
    }

    fn url() -> ServerUrl {
        ServerUrl::parse("http://127.0.0.1:9").unwrap()
    }

    /// A start closure answering with `script`, one result per call.
    fn scripted(
        script: Vec<rocketchat::Result<()>>,
    ) -> impl FnMut() -> std::future::Ready<rocketchat::Result<()>> {
        let mut script = VecDeque::from(script);
        move || std::future::ready(script.pop_front().unwrap_or(Ok(())))
    }

    /// A short, comparable form of a runner event.
    fn label(ev: &RunnerEvent) -> String {
        match ev {
            RunnerEvent::Event(e) => match &**e {
                SessionEvent::Connection(RcConn::Connecting) => "connecting".into(),
                SessionEvent::Connection(RcConn::Reconnecting {
                    attempt, retry_in, ..
                }) => format!("reconnecting {attempt} {}s", retry_in.as_secs()),
                other => format!("{other:?}"),
            },
            RunnerEvent::StartFailed(e) => format!("failed {e}"),
            RunnerEvent::Ready(_) => "ready".into(),
            RunnerEvent::Ended => "ended".into(),
        }
    }

    /// Runs `start_with_retry` to its end; returns its result and every event
    /// with the (paused) time it arrived at, in seconds from the start.
    async fn drive<F, Fut>(start: F) -> (Option<()>, Vec<(String, u64)>)
    where
        F: FnMut() -> Fut,
        Fut: Future<Output = rocketchat::Result<()>>,
    {
        let t0 = Instant::now();
        let (tx, mut rx) = mpsc::channel(EVENT_BUFFER);
        let url = url();
        let runner = async move { start_with_retry(&url, &tx, start).await };
        let collect = async {
            let mut seen = Vec::new();
            while let Some(ev) = rx.recv().await {
                seen.push((label(&ev), (Instant::now() - t0).as_secs()));
            }
            seen
        };
        tokio::join!(runner, collect)
    }

    #[tokio::test(start_paused = true)]
    async fn start_retries_transient_errors_with_backoff() {
        use rocketchat::Error as E;
        let unauthorized = E::Unauthorized {
            message: None,
            code: None,
        };
        let (result, seen) = drive(scripted(vec![
            Err(E::Timeout("connect")),
            Err(E::Protocol("closed".into())),
            Err(unauthorized),
        ]))
        .await;
        assert_eq!(result, None);
        let failed = label(&RunnerEvent::StartFailed(Arc::new(E::Unauthorized {
            message: None,
            code: None,
        })));
        assert_eq!(
            seen,
            [
                ("connecting".to_owned(), 0),
                ("reconnecting 1 2s".to_owned(), 0),
                ("connecting".to_owned(), 2),
                ("reconnecting 2 4s".to_owned(), 2),
                ("connecting".to_owned(), 6),
                (failed, 6),
            ]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn start_retries_until_it_succeeds() {
        use rocketchat::Error as E;
        let script = (0..8)
            .map(|_| Err(E::Timeout("connect")))
            .chain([Ok(())])
            .collect();
        let (result, seen) = drive(scripted(script)).await;
        assert_eq!(result, Some(()));
        let retries: Vec<_> = seen
            .iter()
            .filter(|(l, _)| l.starts_with("reconnecting"))
            .map(|(l, _)| l.as_str())
            .collect();
        assert_eq!(
            retries,
            [
                "reconnecting 1 2s",
                "reconnecting 2 4s",
                "reconnecting 3 8s",
                "reconnecting 4 16s",
                "reconnecting 5 32s",
                "reconnecting 6 60s",
                "reconnecting 7 60s",
                "reconnecting 8 60s",
            ]
        );
        assert_eq!(
            seen.last(),
            Some(&("connecting".to_owned(), 2 + 4 + 8 + 16 + 32 + 60 * 3))
        );
        assert_eq!(seen.len(), 17);
    }

    #[tokio::test(start_paused = true)]
    async fn non_retryable_errors_fail_at_once() {
        use rocketchat::Error as E;
        let errors = || {
            [
                E::Certificate {
                    host: Some("h".into()),
                    reason: "x".into(),
                },
                E::Tls("x".into()),
                E::Url("x".into()),
            ]
        };
        for (e, shown) in errors().into_iter().zip(errors()) {
            let (result, seen) = drive(scripted(vec![Err(e)])).await;
            assert_eq!(result, None);
            let failed = label(&RunnerEvent::StartFailed(Arc::new(shown)));
            assert_eq!(seen, [("connecting".to_owned(), 0), (failed, 0)]);
        }
    }

    /// A start closure that counts its calls and always times out.
    fn failing(
        calls: &Arc<AtomicUsize>,
    ) -> impl FnMut() -> std::future::Ready<rocketchat::Result<()>> + use<> {
        let calls = calls.clone();
        move || {
            calls.fetch_add(1, Ordering::SeqCst);
            std::future::ready(Err(rocketchat::Error::Timeout("connect")))
        }
    }

    #[tokio::test(start_paused = true)]
    async fn closed_receiver_stops_retrying() {
        let calls = Arc::new(AtomicUsize::new(0));
        let (tx, mut rx) = mpsc::channel(EVENT_BUFFER);
        let url = url();
        let start = failing(&calls);
        let runner = async move {
            tokio::time::timeout(
                Duration::from_secs(3600),
                start_with_retry(&url, &tx, start),
            )
            .await
        };
        let consumer = async move {
            assert_eq!(label(&rx.recv().await.unwrap()), "connecting");
            assert_eq!(label(&rx.recv().await.unwrap()), "reconnecting 1 2s");
            drop(rx);
        };
        let (result, ()) = tokio::join!(runner, consumer);
        // Ended at the next attempt, long before the hour.
        assert_eq!(result.ok(), Some(None));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn dropping_the_handle_cancels_the_backoff() {
        let calls = Arc::new(AtomicUsize::new(0));
        let (tx, mut rx) = mpsc::channel(EVENT_BUFFER);
        let start = failing(&calls);
        let handle = RunnerHandle(tokio::runtime::Handle::current().spawn(async move {
            start_with_retry(&url(), &tx, start).await;
        }));
        assert_eq!(label(&rx.recv().await.unwrap()), "connecting");
        assert_eq!(label(&rx.recv().await.unwrap()), "reconnecting 1 2s");
        drop(handle);
        assert!(rx.recv().await.is_none());
        tokio::time::sleep(Duration::from_secs(3600)).await;
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    /// A server that answers every request with `404 Not Found`: a proxy
    /// that passes only REST, not the WebSocket.
    async fn rest_only_server() -> u16 {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let _ = s.read(&mut buf).await;
                    let _ = s
                        .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                        .await;
                });
            }
        });
        port
    }

    /// The workspace state after the first failed start of a session to
    /// `port` (with a token that must not show up anywhere).
    async fn first_retry(port: u16) -> crate::workspace::ConnectionState {
        use crate::session::dispatch::apply_event;
        let spec = SessionSpec {
            server_id: crate::ServerId::new_random(),
            url: ServerUrl::parse(&format!("http://127.0.0.1:{port}")).unwrap(),
            credentials: rocketchat::Credentials::new("U1", "SECRET-TOKEN"),
            pins: Vec::new(),
            generation: 1,
        };
        let (_runner, mut rx) = spawn(&tokio::runtime::Handle::current(), spec);
        let mut ws = crate::workspace::Workspace::new();
        let wait = async {
            while let Some(ev) = rx.recv().await {
                if let RunnerEvent::Event(ev) = ev {
                    let retry =
                        matches!(*ev, SessionEvent::Connection(RcConn::Reconnecting { .. }));
                    apply_event(&mut ws, &ev);
                    if retry {
                        return;
                    }
                }
            }
            panic!("the runner ended");
        };
        tokio::time::timeout(Duration::from_secs(30), wait)
            .await
            .unwrap();
        ws.connection().clone()
    }

    /// The reconnecting state says why the start failed: a WebSocket
    /// handshake answered with an HTTP status, a refused connection; with
    /// nothing secret in it. A connected session drops the reason.
    #[tokio::test]
    async fn reconnecting_state_carries_the_reason() {
        use crate::workspace::ConnectionState as S;
        use rocketchat::ConnectFailureKind as K;
        let port = rest_only_server().await;
        let state = first_retry(port).await;
        let S::Reconnecting {
            attempt: 1,
            reason: Some(reason),
        } = &state
        else {
            panic!("{state:?}");
        };
        assert_eq!(reason.kind, K::HttpStatus(404));
        assert_eq!(reason.text, "WebSocket handshake answered with HTTP 404");

        let closed = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let state = first_retry(closed).await;
        let S::Reconnecting {
            attempt: 1,
            reason: Some(reason),
        } = &state
        else {
            panic!("{state:?}");
        };
        assert_eq!(reason.kind, K::Network);
        let shown = format!("{state:?}");
        assert!(!shown.contains("SECRET"), "{shown}");
        assert!(!shown.contains("127.0.0.1"), "{shown}");

        let mut ws = crate::workspace::Workspace::new();
        ws.apply_connection(state);
        crate::session::dispatch::apply_event(
            &mut ws,
            &SessionEvent::Connection(RcConn::Connected),
        );
        assert_eq!(*ws.connection(), S::Connected);
    }
}
