//! Client configuration.

use std::fmt;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use futures::FutureExt;
use futures::future::BoxFuture;
use serde_json::Value;
use tokio_tungstenite::Connector;
use tokio_tungstenite::tungstenite::http::HeaderMap;
use url::Url;

use crate::client::DdpHandle;
use crate::error::HookError;
use crate::tunnel::ProxySource;

/// Async hook run after every successful DDP handshake, before subscriptions are
/// re-sent and queued calls proceed.
pub type OnConnected =
    Arc<dyn Fn(DdpHandle) -> BoxFuture<'static, Result<(), HookError>> + Send + Sync>;

/// Reads a text frame into its `Value` in place of `serde_json::from_str`
/// (see [`DdpConfig::frame_reader`]): `Ok(Some((value, weight)))` is the
/// frame's value and what it weighs ([`DdpConfig::broadcast_weight`]),
/// `Ok(None)` refuses the frame as too heavy (the reader kept nothing of it),
/// `Err` is a malformed frame.
pub type FrameReader = Arc<dyn Fn(&str) -> serde_json::Result<Option<(Value, u64)>> + Send + Sync>;

/// Methods whose params and results are redacted from logs by default.
pub const DEFAULT_REDACTED_METHODS: &[&str] = &[
    "login",
    "saveUserProfile",
    "registerUser",
    "setUserPassword",
    "resetPassword",
    "personalAccessTokens:generateToken",
    "personalAccessTokens:regenerateToken",
    "e2e.fetchMyKeys",
    "e2e.setUserPublicAndPrivateKeys",
    "2fa:enable",
    "2fa:validateTempToken",
    "2fa:regenerateCodes",
    "2fa:checkCodesRemaining",
];

/// Client-side heartbeat settings. `Duration::MAX` disables the respective timer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeartbeatConfig {
    /// Send a `ping` after this long without inbound traffic.
    pub interval: Duration,
    /// Consider the connection dead if nothing arrives this long after our `ping`.
    pub timeout: Duration,
}

impl Default for HeartbeatConfig {
    fn default() -> Self {
        Self {
            interval: Duration::from_secs(25),
            timeout: Duration::from_secs(15),
        }
    }
}

/// Reconnect backoff settings: `initial * factor^(attempt-1)`, capped at `max`,
/// multiplied by a random jitter factor in `[1 - jitter, 1]`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BackoffConfig {
    /// Delay before the first reconnect attempt.
    pub initial: Duration,
    /// Upper bound of the delay.
    pub max: Duration,
    /// Growth factor per attempt.
    pub factor: f64,
    /// Jitter fraction in `[0, 1]`.
    pub jitter: f64,
    /// A connection that stayed ready this long resets the attempt counter.
    pub stable_after: Duration,
    /// The same for a connection lost to an inbound message over
    /// [`DdpConfig::max_message_size`]; never below `stable_after`. The server
    /// re-sends a message on every change to it, so a short one would make
    /// such losses reconnect at once again and again.
    pub oversized_stable_after: Duration,
}

impl Default for BackoffConfig {
    fn default() -> Self {
        Self {
            initial: Duration::from_millis(500),
            max: Duration::from_secs(30),
            factor: 2.0,
            jitter: 0.5,
            stable_after: Duration::from_secs(30),
            oversized_stable_after: Duration::from_secs(600),
        }
    }
}

impl BackoffConfig {
    /// Delay before reconnect attempt `attempt` (1-based).
    pub fn delay(&self, attempt: u32) -> Duration {
        let exp = attempt.saturating_sub(1).min(64) as i32;
        let base = self.initial.as_secs_f64() * self.factor.max(1.0).powi(exp);
        let capped = base.min(self.max.as_secs_f64()).max(0.0);
        let jitter = self.jitter.clamp(0.0, 1.0);
        let scale = if jitter > 0.0 {
            rand::random_range((1.0 - jitter)..=1.0)
        } else {
            1.0
        };
        Duration::try_from_secs_f64(capped * scale).unwrap_or(self.max)
    }

    /// Whether a lost connection resets the attempt counter: `lived` is how
    /// long it was ready (`None` when it never was), `oversized` whether it was
    /// lost to an inbound message over the size limit.
    pub(crate) fn counts_as_stable(&self, lived: Option<Duration>, oversized: bool) -> bool {
        let threshold = if oversized {
            self.stable_after.max(self.oversized_stable_after)
        } else {
            self.stable_after
        };
        lived.is_some_and(|lived| lived >= threshold)
    }
}

/// Configuration of a [`DdpClient`](crate::DdpClient).
#[derive(Clone)]
pub struct DdpConfig {
    /// WebSocket endpoint, e.g. `wss://chat.example.com/websocket`.
    pub url: Url,
    /// TLS connector; `None` uses tokio-tungstenite defaults.
    pub connector: Option<Connector>,
    /// Asked at every attempt which way to go; `None` (the default) always
    /// goes direct. An `https://` proxy needs a [`Connector::Rustls`], whose
    /// configuration then checks the proxy's certificate too (without ALPN);
    /// with another connector it is [`Unusable`](crate::ProxyFailure::Unusable).
    pub proxy: Option<Arc<dyn ProxySource>>,
    /// Extra HTTP headers for the upgrade request (e.g. `User-Agent`).
    pub headers: HeaderMap,
    /// Client heartbeat.
    pub heartbeat: HeartbeatConfig,
    /// Reconnect backoff.
    pub backoff: BackoffConfig,
    /// Total timeout of one connection attempt: a proxy (15 s at most), TCP, TLS, WebSocket upgrade and
    /// DDP handshake together. `Duration::MAX` disables it.
    pub connect_timeout: Duration,
    /// Timeout of a single WebSocket write.
    pub write_timeout: Duration,
    /// Default timeout of [`DdpClient::call`](crate::DdpClient::call).
    pub call_timeout: Duration,
    /// Default timeout of [`DdpClient::subscribe`](crate::DdpClient::subscribe).
    pub subscribe_timeout: Duration,
    /// Maximum size of an inbound WebSocket message.
    pub max_message_size: usize,
    /// Capacity of the client-wide data message broadcast channel (clamped to
    /// `1..=65536`).
    pub broadcast_capacity: usize,
    /// Weight of the unread messages in that channel, as the
    /// [`frame_reader`](Self::frame_reader) weighs their frames (a frame's
    /// length without one). A message that would pass it is dropped and
    /// reported as [`RecvError::Lagged`](crate::RecvError::Lagged); alone a
    /// message always passes. `u64::MAX` (the default): no limit.
    pub broadcast_weight: u64,
    /// Default per-subscription queue length (see
    /// [`SubscribeOptions::buffer`](crate::SubscribeOptions::buffer)).
    pub subscription_buffer: usize,
    /// Methods whose params and results are never logged (default:
    /// [`DEFAULT_REDACTED_METHODS`]).
    pub redacted_methods: Vec<String>,
    /// Hook run after every successful handshake.
    pub on_connected: Option<OnConnected>,
    /// Reads each text frame; `None` (the default) is
    /// `serde_json::from_str::<Value>`. The reader must be pure, must not
    /// panic, and must log nothing of the frame (it may be a redacted
    /// result); the text of its `Err` is logged, so it must carry no content
    /// either. For a refused frame (`Ok(None)`) the driver reads only its
    /// top-level `msg` and `id`, each a string of at most 1 KiB, in a second
    /// pass that builds nothing else: a refused `result` ends its pending
    /// call at once with [`CallError::TooLarge`](crate::CallError::TooLarge);
    /// any other refused frame is dropped with one warn line (its length and
    /// `msg`), and the connection goes on. A panic of the reader is caught
    /// (an error line) and the frame is handled as refused.
    pub frame_reader: Option<FrameReader>,
}

impl DdpConfig {
    /// Configuration with defaults for the given endpoint.
    pub fn new(url: Url) -> Self {
        Self {
            url,
            connector: None,
            proxy: None,
            headers: HeaderMap::new(),
            heartbeat: HeartbeatConfig::default(),
            backoff: BackoffConfig::default(),
            connect_timeout: Duration::from_secs(20),
            write_timeout: Duration::from_secs(60),
            call_timeout: Duration::from_secs(60),
            subscribe_timeout: Duration::from_secs(60),
            max_message_size: 128 << 20,
            broadcast_capacity: 4096,
            broadcast_weight: u64::MAX,
            subscription_buffer: 4096,
            redacted_methods: DEFAULT_REDACTED_METHODS
                .iter()
                .map(|m| (*m).to_owned())
                .collect(),
            on_connected: None,
            frame_reader: None,
        }
    }

    /// Set the TLS connector.
    pub fn connector(mut self, connector: Connector) -> Self {
        self.connector = Some(connector);
        self
    }

    /// Set who decides about proxies.
    pub fn proxy(mut self, source: Arc<dyn ProxySource>) -> Self {
        self.proxy = Some(source);
        self
    }

    /// Set the heartbeat settings.
    pub fn heartbeat(mut self, heartbeat: HeartbeatConfig) -> Self {
        self.heartbeat = heartbeat;
        self
    }

    /// Set the backoff settings.
    pub fn backoff(mut self, backoff: BackoffConfig) -> Self {
        self.backoff = backoff;
        self
    }

    /// Set the `on_connected` hook from an async closure.
    pub fn on_connected<F, Fut>(mut self, hook: F) -> Self
    where
        F: Fn(DdpHandle) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<(), HookError>> + Send + 'static,
    {
        self.on_connected = Some(Arc::new(move |handle| hook(handle).boxed()));
        self
    }
}

impl fmt::Debug for DdpConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DdpConfig")
            .field("url", &self.url.as_str())
            .field("connector", &self.connector.as_ref().map(|_| ".."))
            .field("proxy", &self.proxy.is_some())
            .field("headers", &self.headers.keys().collect::<Vec<_>>())
            .field("heartbeat", &self.heartbeat)
            .field("backoff", &self.backoff)
            .field("connect_timeout", &self.connect_timeout)
            .field("write_timeout", &self.write_timeout)
            .field("subscription_buffer", &self.subscription_buffer)
            .field("call_timeout", &self.call_timeout)
            .field("subscribe_timeout", &self.subscribe_timeout)
            .field("max_message_size", &self.max_message_size)
            .field("broadcast_capacity", &self.broadcast_capacity)
            .field("broadcast_weight", &self.broadcast_weight)
            .field("redacted_methods", &self.redacted_methods)
            .field("on_connected", &self.on_connected.is_some())
            .field("frame_reader", &self.frame_reader.is_some())
            .finish()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn backoff_grows_and_caps() {
        let b = BackoffConfig {
            jitter: 0.0,
            ..BackoffConfig::default()
        };
        assert_eq!(b.delay(1), Duration::from_millis(500));
        assert_eq!(b.delay(2), Duration::from_secs(1));
        assert_eq!(b.delay(4), Duration::from_secs(4));
        assert_eq!(b.delay(20), Duration::from_secs(30));
        assert_eq!(b.delay(u32::MAX), Duration::from_secs(30));
        let j = BackoffConfig::default();
        for attempt in 1..10 {
            let d = j.delay(attempt);
            let full = b.delay(attempt);
            assert!(d <= full && d >= full / 2, "{d:?} vs {full:?}");
        }
    }

    #[test]
    fn oversized_loss_needs_the_longer_threshold() {
        let b = BackoffConfig::default();
        let secs = |s| Some(Duration::from_secs(s));
        // Never ready: never stable.
        assert!(!b.counts_as_stable(None, false));
        assert!(!b.counts_as_stable(None, true));
        // An ordinary loss: 30 s.
        assert!(!b.counts_as_stable(secs(29), false));
        assert!(b.counts_as_stable(secs(30), false));
        assert!(b.counts_as_stable(secs(31), false));
        // An oversized message: 10 min.
        assert!(!b.counts_as_stable(secs(31), true));
        assert!(!b.counts_as_stable(Some(Duration::from_millis(599_999)), true));
        assert!(b.counts_as_stable(secs(600), true));
        assert!(b.counts_as_stable(secs(3600), true));

        // Never below `stable_after`.
        let short = BackoffConfig {
            oversized_stable_after: Duration::from_secs(5),
            ..BackoffConfig::default()
        };
        assert!(!short.counts_as_stable(secs(10), true));
        assert!(short.counts_as_stable(secs(30), true));
        // Both zero: every ready connection is stable.
        let zero = BackoffConfig {
            stable_after: Duration::ZERO,
            oversized_stable_after: Duration::ZERO,
            ..BackoffConfig::default()
        };
        assert!(zero.counts_as_stable(Some(Duration::ZERO), true));
        assert!(!zero.counts_as_stable(None, true));
        // `Duration::MAX`: an oversized loss is never stable.
        let never = BackoffConfig {
            oversized_stable_after: Duration::MAX,
            ..BackoffConfig::default()
        };
        assert!(!never.counts_as_stable(secs(u64::MAX / 2), true));
        assert!(never.counts_as_stable(secs(30), false));
    }
}
