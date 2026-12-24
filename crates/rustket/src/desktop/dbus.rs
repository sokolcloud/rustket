//! The shared session-bus connection and small method-call helpers (every
//! call is bounded by a timeout).

use std::time::Duration;

use tokio::sync::Mutex;
use tokio::time::Instant;

pub const CALL_TIMEOUT: Duration = Duration::from_secs(2);
/// The least time between two attempts to connect (short in tests, which
/// have a real bus: `test_bus`).
pub const RETRY: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 30 });

/// A connection that can end.
trait Connection: Clone {
    fn is_closed(&self) -> bool;
}

impl Connection for zbus::Connection {
    fn is_closed(&self) -> bool {
        zbus::Connection::is_closed(self)
    }
}

/// One shared connection. A failure is not kept: the next one who asks at
/// least [`RETRY`] after the last attempt connects again, also after a
/// connection that ended.
struct Shared<C>(Mutex<State<C>>);

struct State<C> {
    conn: Option<C>,
    tried: Option<Instant>,
    /// The failure stands in the log (once in a run).
    told: bool,
}

impl<C: Connection> Shared<C> {
    const fn new() -> Self {
        Self(Mutex::const_new(State {
            conn: None,
            tried: None,
            told: false,
        }))
    }

    /// The connection; `None` while there is none and it is too early for
    /// another attempt.
    async fn get(&self, connect: impl AsyncFnOnce() -> Result<C, String>) -> Option<C> {
        let mut state = self.0.lock().await;
        if let Some(conn) = state.conn.as_ref().filter(|c| !c.is_closed()) {
            return Some(conn.clone());
        }
        state.conn = None;
        if state.tried.is_some_and(|at| at.elapsed() < RETRY) {
            return None;
        }
        // Set before the attempt: one that is dropped halfway counts too.
        state.tried = Some(Instant::now());
        match connect().await {
            Ok(conn) => state.conn = Some(conn),
            Err(error) => {
                if !std::mem::replace(&mut state.told, true) {
                    tracing::warn!(
                        %error,
                        "no session bus: no notifications and no tray icon until there is one"
                    );
                }
            }
        }
        state.conn.clone()
    }

    /// Waits for the connection.
    async fn wait(&self, connect: impl AsyncFn() -> Result<C, String>) -> C {
        loop {
            if let Some(conn) = self.get(&connect).await {
                return conn;
            }
            let tried = self.0.lock().await.tried;
            tokio::time::sleep_until(tried.unwrap_or_else(Instant::now) + RETRY).await;
        }
    }
}

static BUS: Shared<zbus::Connection> = Shared::new();

async fn connect() -> Result<zbus::Connection, String> {
    match tokio::time::timeout(CALL_TIMEOUT, zbus::Connection::session()).await {
        Ok(Ok(c)) => Ok(c),
        Ok(Err(e)) => Err(e.to_string()),
        Err(_) => Err("the connection timed out".to_owned()),
    }
}

/// The session bus; `None` when there is none now.
pub async fn session_bus() -> Option<zbus::Connection> {
    BUS.get(connect).await
}

/// The session bus as soon as there is one.
pub async fn wait_for_session_bus() -> zbus::Connection {
    BUS.wait(connect).await
}

/// Calls `dest path iface.method(body)` and returns the reply message.
pub async fn call<B>(
    dest: &str,
    path: &str,
    iface: &str,
    method: &str,
    body: &B,
) -> Option<zbus::Message>
where
    B: serde::Serialize + zbus::zvariant::DynamicType,
{
    let bus = session_bus().await?;
    match tokio::time::timeout(
        CALL_TIMEOUT,
        bus.call_method(Some(dest), path, Some(iface), method, body),
    )
    .await
    {
        Ok(Ok(m)) => Some(m),
        Ok(Err(e)) => {
            tracing::debug!(%dest, %method, error = %e, "D-Bus call failed");
            None
        }
        Err(_) => {
            tracing::debug!(%dest, %method, "D-Bus call timed out");
            None
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

    use super::*;

    /// A connection with its number.
    #[derive(Clone)]
    struct Fake(u32, Arc<AtomicBool>);

    impl Connection for Fake {
        fn is_closed(&self) -> bool {
            self.1.load(Ordering::Relaxed)
        }
    }

    /// Fails while `down`, and counts the attempts.
    #[derive(Default)]
    struct Bus {
        down: AtomicBool,
        attempts: AtomicU32,
    }

    impl Bus {
        async fn connect(&self) -> Result<Fake, String> {
            let n = self.attempts.fetch_add(1, Ordering::Relaxed) + 1;
            if self.down.load(Ordering::Relaxed) {
                return Err("down".into());
            }
            Ok(Fake(n, Arc::default()))
        }

        fn attempts(&self) -> u32 {
            self.attempts.load(Ordering::Relaxed)
        }
    }

    /// A failure is tried again, at most every [`RETRY`].
    #[tokio::test(start_paused = true)]
    async fn a_failed_connection_is_tried_again() {
        let shared = Shared::new();
        let bus = Bus::default();
        bus.down.store(true, Ordering::Relaxed);
        for _ in 0..50 {
            assert!(shared.get(async || bus.connect().await).await.is_none());
        }
        assert_eq!(bus.attempts(), 1, "no attempt per question");
        bus.down.store(false, Ordering::Relaxed);
        tokio::time::advance(RETRY / 2).await;
        assert!(shared.get(async || bus.connect().await).await.is_none());
        tokio::time::advance(RETRY / 2).await;
        for _ in 0..3 {
            let c = shared.get(async || bus.connect().await).await.unwrap();
            assert_eq!(c.0, 2, "one connection for all");
        }
    }

    /// A connection that ended is replaced at once, but one that ends again
    /// and again does not make a busy loop.
    #[tokio::test(start_paused = true)]
    async fn an_ended_connection_is_replaced() {
        let shared = Shared::new();
        let bus = Bus::default();
        let first = shared.get(async || bus.connect().await).await.unwrap();
        tokio::time::advance(RETRY * 10).await;
        first.1.store(true, Ordering::Relaxed);
        let second = shared.get(async || bus.connect().await).await.unwrap();
        assert_eq!(second.0, 2);
        second.1.store(true, Ordering::Relaxed);
        assert!(shared.get(async || bus.connect().await).await.is_none());
        assert_eq!(bus.attempts(), 2);
    }

    /// Who waits for the bus gets it when it is there, with one attempt
    /// every [`RETRY`].
    #[tokio::test(start_paused = true)]
    async fn waiting_ends_with_the_connection() {
        let shared = Shared::new();
        let bus = Bus::default();
        bus.down.store(true, Ordering::Relaxed);
        let start = Instant::now();
        let wait = tokio::time::timeout(RETRY * 10, shared.wait(async || bus.connect().await));
        let (conn, ()) = tokio::join!(wait, async {
            tokio::time::sleep(RETRY * 3 + RETRY / 2).await;
            assert_eq!(bus.attempts(), 4);
            bus.down.store(false, Ordering::Relaxed);
        });
        assert_eq!(conn.unwrap().0, 5);
        assert_eq!(start.elapsed().as_secs(), (RETRY * 4).as_secs());
    }
}
