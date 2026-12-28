//! Starts one session, retrying transient failures, and forwards its events.
//! The desktop polls [`run_watched`] inside its session subscription; other
//! front ends [`spawn`] [`run`] on their own runtime.
//!
//! # A machine that sleeps or roams
//!
//! The heartbeat finds a dead connection only after 40 s, on a clock that
//! stands still while a laptop sleeps, and until then it is shown as up. So
//! [`run_watched`] asks a [`Watcher`] every 5 s whether the machine slept or
//! left for another network, or the settings of the proxy lead another way.
//! On any of them:
//!
//! - a session that runs reconnects at once ([`Session::reconnect_now`]): the
//!   REST client gets new connections, a wait for the next try ends, and the
//!   back-off starts from its beginning;
//! - a start in progress, or waiting for its next try, starts anew, its
//!   attempts counted from 0.
//!
//! This happens at most once in 10 s; a signal inside that time is acted on
//! at its end. The mobile apps are told by their system and use [`run`].

use std::future::Future;
use std::sync::{Arc, Weak};

use rocketchat::session::ConnectionState as RcConn;
use rocketchat::session::SessionOptions;
use rocketchat::{RestClient, ServerUrl, Session, SessionEvent, spread};
use tokio::sync::mpsc;

use super::watch::{Senses, Signal, Watched, Watcher};
use super::{SessionHandle, SessionSpec, tls_for};
use crate::sync::driver::retry_delay;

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
    run_with(spec, out, None).await;
}

/// [`run`] that reconnects by itself when `senses` tell that the machine
/// slept or changed its network (see the module).
pub async fn run_watched(spec: SessionSpec, out: mpsc::Sender<RunnerEvent>, senses: Senses) {
    run_with(spec, out, Some(Watcher::new(senses))).await;
}

async fn run_with(spec: SessionSpec, out: mpsc::Sender<RunnerEvent>, mut watcher: Option<Watcher>) {
    let tls = match tls_for(&spec.pins) {
        Ok(t) => t,
        Err(e) => {
            let _ = out.send(RunnerEvent::StartFailed(Arc::new(e))).await;
            return;
        }
    };
    let tls = &tls;
    // The live connection goes the way of the server's address.
    let route = || tls.way_of(spec.url.url());
    let roll = spread::roll;
    let started = start_with_retry(&spec.url, &out, &mut watcher, &route, roll, |first| {
        let spec = &spec;
        async move {
            let rest = RestClient::with_config(spec.url.clone(), tls, spec.config.rest)?;
            rest.set_credentials(Some(spec.credentials.clone()));
            let options = SessionOptions {
                // Beside a connect that keeps failing it would ask for nothing.
                early_me: first && spec.config.options.early_me,
                ..spec.config.options.clone()
            };
            Session::start_with_rest(rest, tls, options).await
        }
    })
    .await;
    let Some((session, mut events)) = started else {
        return;
    };
    let session = Arc::new(session);
    // Weak: the session closes when the consumer drops its last handle.
    let watched = Arc::downgrade(&session);
    if out
        .send(RunnerEvent::Ready(SessionHandle::new(session)))
        .await
        .is_err()
    {
        return;
    }
    let forward = async {
        while let Some(ev) = events.recv().await {
            if out.send(RunnerEvent::Event(Box::new(ev))).await.is_err() {
                return;
            }
        }
        let _ = out.send(RunnerEvent::Ended).await;
    };
    // Beside the forwarding, which may wait for its consumer.
    tokio::select! {
        () = forward => {}
        () = reconnect_on_signal(&watched, &mut watcher, &route) => {}
    }
}

/// Reconnects `session` at every signal; never returns.
async fn reconnect_on_signal(
    session: &Weak<Session>,
    watcher: &mut Option<Watcher>,
    route: &impl Fn() -> u64,
) {
    loop {
        let signal = next_signal(watcher, || {
            let session = session.upgrade();
            Watched {
                link: session.as_ref().and_then(|s| s.link()),
                connected: session.is_some_and(|s| s.connection_state().is_connected()),
                route: route(),
            }
        })
        .await;
        if let Some(session) = session.upgrade() {
            tracing::info!(server = %session.server().as_str(), ?signal, "reconnecting");
            session.reconnect_now();
        }
    }
}

/// The watcher's next signal; without one it never comes.
async fn next_signal(watcher: &mut Option<Watcher>, now: impl Fn() -> Watched) -> Signal {
    match watcher {
        Some(w) => w.signal(now).await,
        None => std::future::pending().await,
    }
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
/// `StartFailed`) or `out` is closed. A signal of `watcher` drops the start
/// in progress, or ends the wait for the next one, and starts anew. `start` is
/// told whether it is the first try, also after a signal; `roll` spreads the
/// waits ([`spread`]).
async fn start_with_retry<T, F, Fut>(
    url: &ServerUrl,
    out: &mpsc::Sender<RunnerEvent>,
    watcher: &mut Option<Watcher>,
    route: &impl Fn() -> u64,
    roll: impl Fn() -> f64,
    mut start: F,
) -> Option<T>
where
    F: FnMut(bool) -> Fut,
    Fut: Future<Output = rocketchat::Result<T>>,
{
    let offline = || Watched {
        route: route(),
        ..Watched::default()
    };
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
        // The signal first, here and below: after a sleep the other branch's
        // time limit is over too, and where only a late tick tells the sleep
        // (Windows) a dropped tick would lose it.
        let result = tokio::select! {
            biased;
            signal = next_signal(watcher, offline) => {
                tracing::info!(server = %url.as_str(), ?signal, "starting the session anew");
                attempt = 0;
                continue;
            }
            result = start(attempt == 0) => result,
        };
        match result {
            Ok(started) => return Some(started),
            Err(e) if is_retryable(&e) => {
                attempt += 1;
                let delay = retry_delay(attempt, &e, roll());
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
                tokio::select! {
                    biased;
                    signal = next_signal(watcher, offline) => {
                        tracing::info!(server = %url.as_str(), ?signal, "not waiting for the next try");
                        attempt = 0;
                    }
                    () = tokio::time::sleep(delay) => {}
                }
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

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::sync::driver::backoff;
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;
    use tokio::time::Instant;

    /// [`super::start_with_retry`] without the spread.
    async fn start_with_retry<T, F, Fut>(
        url: &ServerUrl,
        out: &mpsc::Sender<RunnerEvent>,
        watcher: &mut Option<Watcher>,
        route: &impl Fn() -> u64,
        mut start: F,
    ) -> Option<T>
    where
        F: FnMut() -> Fut,
        Fut: Future<Output = rocketchat::Result<T>>,
    {
        super::start_with_retry(url, out, watcher, route, || 0.0, |_| start()).await
    }

    /// The waits are spread, and only the first try is told so: at the
    /// beginning and after a signal.
    #[tokio::test(start_paused = true)]
    async fn later_tries_are_spread_and_not_the_first() {
        let machine = crate::session::watch::tests::Machine::at("192.168.1.7");
        let mut watcher = Some(Watcher::new(machine.senses()));
        let (tx, _rx) = mpsc::channel(64);
        let (t0, url) = (Instant::now(), url());
        let mut tries = Vec::new();
        let start = super::start_with_retry(
            &url,
            &tx,
            &mut watcher,
            &|| 0,
            || 1.0,
            |first| {
                tries.push((first, t0.elapsed().as_secs()));
                std::future::ready(if tries.len() < 5 {
                    Err(rocketchat::Error::Timeout("connect"))
                } else {
                    Ok(())
                })
            },
        );
        let wake = async {
            tokio::time::sleep(Duration::from_secs(21)).await;
            machine.sleeps(3600);
        };
        let (started, ()) = tokio::join!(start, wake);
        assert_eq!(started, Some(()));
        // 2 + 1, 4 + 2 and 8 + 3 s; the tick at 25 s ends a wait of 16 + 3 s.
        assert_eq!(
            tries,
            [(true, 0), (false, 3), (false, 9), (false, 20), (true, 25)]
        );
    }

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
            (E::Proxy(rocketchat::proxy::ProxyFailure::NoBasic), true),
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
        let runner = async move { start_with_retry(&url, &tx, &mut None, &|| 0, start).await };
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

    /// A start refused for asking too often is tried again when the server
    /// allows it, no sooner; a far reset is a wrong clock's.
    #[tokio::test(start_paused = true)]
    async fn a_rate_limited_start_waits_what_the_server_said() {
        for (told, want) in [(Some(40), 40), (Some(1), 2), (Some(9_000), 120), (None, 2)] {
            let limited = rocketchat::Error::RateLimited {
                message: None,
                retry_after: told.map(Duration::from_secs),
            };
            let (result, seen) = drive(scripted(vec![Err(limited)])).await;
            assert_eq!(result, Some(()));
            assert_eq!(seen.last(), Some(&("connecting".to_owned(), want)));
        }
    }

    /// A start that fails until `ready` seconds have passed, watched on
    /// `machine`: the second it succeeded at and the labels of its events.
    async fn watched_start(
        machine: &crate::session::watch::tests::Machine,
        ready: u64,
    ) -> (u64, Vec<String>) {
        let t0 = Instant::now();
        let (tx, mut rx) = mpsc::channel(EVENT_BUFFER);
        let mut watcher = Some(Watcher::new(machine.senses()));
        let runner = async move {
            start_with_retry(&url(), &tx, &mut watcher, &|| 0, || {
                std::future::ready(if t0.elapsed().as_secs() < ready {
                    Err(rocketchat::Error::Timeout("connect"))
                } else {
                    Ok(())
                })
            })
            .await
        };
        let collect = async {
            let mut seen = Vec::new();
            while let Some(ev) = rx.recv().await {
                seen.push(label(&ev));
            }
            seen
        };
        let (_, seen) = tokio::join!(runner, collect);
        (t0.elapsed().as_secs(), seen)
    }

    /// Tries at 0, 2, 6, 14, 30 and 62 s, then every 60 s. A wake or a
    /// network that is back ends the wait at the next ticks, and the tries
    /// are counted from the beginning.
    #[tokio::test(start_paused = true)]
    async fn a_signal_ends_the_wait_for_the_next_start() {
        use crate::session::watch::tests::Machine;
        let machine = Machine::at("192.168.1.7");
        assert_eq!(watched_start(&machine, 63).await.0, 122, "no signal");

        let wakes = machine.clone();
        let wake = async move {
            tokio::time::sleep(Duration::from_secs(64)).await;
            wakes.sleeps(3600);
        };
        let ((at, seen), ()) = tokio::join!(watched_start(&machine, 66), wake);
        // The tick at 65 s; still failing then: the first wait again.
        assert_eq!(at, 67);
        assert_eq!(seen[seen.len() - 2], "reconnecting 1 2s", "{seen:?}");

        let machine = Machine::default();
        let online = machine.clone();
        let back = async move {
            tokio::time::sleep(Duration::from_secs(64)).await;
            online.moves(Some("192.168.1.7"));
        };
        let ((at, _), ()) = tokio::join!(watched_start(&machine, 64), back);
        assert!((69..=75).contains(&at), "{at}");
    }

    /// The proxy is set or put right while the start waits a minute for its
    /// next try, or hangs at the old one.
    #[tokio::test(start_paused = true)]
    async fn another_proxy_ends_the_wait_for_the_next_start() {
        let machine = crate::session::watch::tests::Machine::at("192.168.1.7");
        // Tries at 0, 2, 6, 14, 30 and 62 s; the last one hangs until 82 s.
        for (changed, ends) in [(35, 35), (64, 65)] {
            let t0 = Instant::now();
            let way = || {
                if t0.elapsed().as_secs() < changed {
                    1
                } else {
                    2
                }
            };
            let (tx, rx) = mpsc::channel(64);
            let mut watcher = Some(Watcher::new(machine.senses()));
            let url = url();
            let started = start_with_retry(&url, &tx, &mut watcher, &way, || async {
                if way() == 2 {
                    return Ok(());
                }
                if t0.elapsed().as_secs() >= 62 {
                    tokio::time::sleep(Duration::from_secs(20)).await;
                }
                Err(rocketchat::Error::Timeout("connect"))
            });
            assert_eq!(started.await, Some(()));
            assert_eq!(t0.elapsed().as_secs(), ends);
            drop(rx);
        }
    }

    /// A start under way hangs on a socket of before the sleep.
    #[tokio::test(start_paused = true)]
    async fn a_signal_drops_a_start_in_progress() {
        let machine = crate::session::watch::tests::Machine::at("192.168.1.7");
        let (tx, mut rx) = mpsc::channel(EVENT_BUFFER);
        let mut watcher = Some(Watcher::new(machine.senses()));
        let mut calls = 0;
        let url = url();
        let start = start_with_retry(&url, &tx, &mut watcher, &|| 0, || {
            calls += 1;
            let first = calls == 1;
            async move {
                if first {
                    std::future::pending::<()>().await;
                }
                Ok(())
            }
        });
        let wake = async {
            tokio::time::sleep(Duration::from_secs(1)).await;
            machine.sleeps(60);
        };
        let t0 = Instant::now();
        let start = tokio::time::timeout(Duration::from_secs(60), start);
        let (started, ()) = tokio::join!(start, wake);
        assert_eq!(started.expect("the first start hangs"), Some(()));
        assert_eq!(t0.elapsed().as_secs(), 5);
        assert_eq!(calls, 2);
        for _ in 0..2 {
            assert_eq!(label(&rx.recv().await.unwrap()), "connecting");
        }
    }

    /// Only a late tick tells the sleep, and the wait or the start beside it
    /// is over at the same moment: the tries are counted anew all the same.
    #[tokio::test(start_paused = true)]
    async fn a_sleep_without_clocks_is_not_lost() {
        use crate::session::watch::tests::Machine;
        // A start that fails after `takes` seconds; asleep from 64 s on.
        for takes in [0, 20] {
            for _ in 0..20 {
                let machine = Machine::at("192.168.1.7");
                let mut watcher = Some(Watcher::new(machine.senses_without_clocks()));
                let (tx, mut rx) = mpsc::channel(EVENT_BUFFER);
                let url = url();
                let start = start_with_retry(&url, &tx, &mut watcher, &|| 0, || async move {
                    tokio::time::sleep(Duration::from_secs(takes)).await;
                    Err::<(), _>(rocketchat::Error::Timeout("connect"))
                });
                let consumer = async {
                    let t0 = Instant::now();
                    tokio::time::sleep(Duration::from_secs(64)).await;
                    while rx.try_recv().is_ok() {}
                    tokio::time::advance(Duration::from_secs(3600)).await;
                    loop {
                        let seen = label(&rx.recv().await.unwrap());
                        if seen.starts_with("reconnecting") {
                            return (seen, t0.elapsed().as_secs());
                        }
                    }
                };
                tokio::select! {
                    _ = start => panic!("it ended"),
                    (seen, at) = consumer => {
                        assert_eq!(seen, "reconnecting 1 2s", "takes {takes}");
                        assert!(at <= 3664 + takes, "{at}");
                    }
                }
            }
        }
    }

    /// Awake in another network the start takes longer than two ticks: it is
    /// not dropped for the address it already uses.
    #[tokio::test(start_paused = true)]
    async fn a_start_over_the_new_network_is_not_dropped() {
        let machine = crate::session::watch::tests::Machine::at("192.168.1.7");
        let (tx, _rx) = mpsc::channel(EVENT_BUFFER);
        let mut watcher = Some(Watcher::new(machine.senses()));
        let mut calls = 0;
        let url = url();
        let start = start_with_retry(&url, &tx, &mut watcher, &|| 0, || {
            calls += 1;
            async {
                tokio::time::sleep(Duration::from_secs(12)).await;
                Ok(())
            }
        });
        let wake = async {
            tokio::time::sleep(Duration::from_secs(1)).await;
            machine.sleeps(60);
            machine.moves(Some("172.20.10.2"));
        };
        let t0 = Instant::now();
        let (started, ()) = tokio::join!(start, wake);
        assert_eq!(started, Some(()));
        assert_eq!((t0.elapsed().as_secs(), calls), (17, 2));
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
                start_with_retry(&url, &tx, &mut None, &|| 0, start),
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
            start_with_retry(&url(), &tx, &mut None, &|| 0, start).await;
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
            config: Default::default(),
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
