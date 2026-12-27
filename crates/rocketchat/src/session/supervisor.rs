//! Supervised stream subscriptions and the connection/health monitor.
//!
//! meteor-ddp renews subscriptions after reconnects, but a subscription the
//! server stops (`nosub`, e.g. `too-many-requests` from Rocket.Chat's DDP rate
//! limiter) is gone for good. Every stream therefore has a supervisor task that
//! mirrors its state into a [`Registry`] and subscribes again with per-stream
//! backoff (honouring `details.timeToReset`). The monitor task turns registry and
//! connection changes into `Connection`, `Degraded` and `Resync` events.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::Duration;

use meteor_ddp::{
    DdpClient, MeteorError, SubscribeError, SubscribeOptions, Subscription, SubscriptionState,
    log_safe,
};
use serde_json::Value;
use tokio::sync::watch;
use tokio::time::Instant;

use super::events::{ConnectionState, ResyncReason, SessionEvent};
use super::stream_params;
use super::{Core, RoomNeeds};

/// State of one supervised stream.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum StreamStatus {
    /// First subscribe attempt in flight.
    Starting,
    /// Waiting for `ready` (after a reconnect or a retry).
    Pending,
    Ready,
    /// Stopped or refused by the server (or timed out); retried.
    Down(Option<MeteorError>),
    /// An optional stream the server does not allow for this user; not retried.
    Refused,
    /// Not asked: its server setting is off ([`StreamSpec::needs`]).
    Off,
}

impl StreamStatus {
    /// Subscribed, or nothing to subscribe.
    fn is_settled(&self) -> bool {
        matches!(self, Self::Ready | Self::Refused | Self::Off)
    }

    /// Refused only for now: the server's rate limiter lets it in later.
    pub(super) fn is_limited(&self) -> bool {
        matches!(self, Self::Down(Some(e)) if is_too_many(e))
    }
}

struct Entry {
    name: String,
    status: StreamStatus,
    /// Counted in `down(None)`, `all_ready` and restorations. Room streams become
    /// visible only once `watch_room` succeeded.
    visible: bool,
    /// Asked on demand (a room's streams), not a stream of the whole account.
    watched: bool,
}

#[derive(Default)]
struct Entries {
    next: u64,
    /// Visible streams that were down and are back.
    restored: u64,
    /// Visible streams removed while down (the room was closed): one that a
    /// later watch of the room gets counts as restored. Emptied by a `Resync`.
    left_down: HashSet<String>,
    map: HashMap<u64, Entry>,
}

/// Status of every supervised stream, with change notification.
pub(super) struct Registry {
    entries: Mutex<Entries>,
    changed: watch::Sender<u64>,
}

impl Registry {
    pub(super) fn new() -> Self {
        Self {
            entries: Mutex::new(Entries::default()),
            changed: watch::channel(0).0,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Entries> {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn notify(&self) {
        self.changed.send_modify(|g| *g = g.wrapping_add(1));
    }

    /// `watched`: asked on demand, invisible until [`Self::commit`].
    pub(super) fn add(&self, name: String, watched: bool) -> u64 {
        let id = {
            let mut guard = self.lock();
            guard.next += 1;
            let id = guard.next;
            guard.map.insert(
                id,
                Entry {
                    name,
                    status: StreamStatus::Starting,
                    visible: !watched,
                    watched,
                },
            );
            id
        };
        self.notify();
        id
    }

    /// Makes entries visible (see [`Entry::visible`]).
    pub(super) fn commit(&self, ids: &[u64]) {
        {
            let mut guard = self.lock();
            let Entries {
                map,
                left_down,
                restored,
                ..
            } = &mut *guard;
            for id in ids {
                if let Some(e) = map.get_mut(id) {
                    e.visible = true;
                    if e.status == StreamStatus::Ready && left_down.remove(&e.name) {
                        *restored += 1;
                    }
                }
            }
        }
        self.notify();
    }

    pub(super) fn set(&self, id: u64, status: StreamStatus) {
        let changed = {
            let mut guard = self.lock();
            let Entries { map, restored, .. } = &mut *guard;
            match map.get_mut(&id) {
                Some(entry) if entry.status != status => {
                    let was_down = matches!(entry.status, StreamStatus::Down(_));
                    let back = match status {
                        _ if !entry.visible => false,
                        StreamStatus::Ready => was_down,
                        // Nothing more is missed.
                        StreamStatus::Off => was_down,
                        _ => false,
                    };
                    if back {
                        *restored += 1;
                    }
                    entry.status = status;
                    true
                }
                _ => false,
            }
        };
        if changed {
            self.notify();
        }
    }

    pub(super) fn remove(&self, ids: &[u64]) {
        {
            let mut guard = self.lock();
            for id in ids {
                let Some(e) = guard.map.remove(id) else {
                    continue;
                };
                if !e.visible || !matches!(e.status, StreamStatus::Down(_)) {
                    continue;
                }
                // Another watch of the room has the stream: it is back.
                let had =
                    |o: &Entry| o.visible && o.name == e.name && o.status == StreamStatus::Ready;
                if guard.map.values().any(had) {
                    guard.restored += 1;
                } else {
                    guard.left_down.insert(e.name);
                }
            }
        }
        self.notify();
    }

    pub(super) fn status(&self, id: u64) -> Option<StreamStatus> {
        self.lock().map.get(&id).map(|e| e.status.clone())
    }

    /// Number of visible streams that came back so far.
    pub(super) fn restored(&self) -> u64 {
        self.lock().restored
    }

    /// A `Resync` is sent: it covers what closed watches missed.
    fn forget_left(&self) {
        self.lock().left_down.clear();
    }

    fn names(&self, ids: Option<&[u64]>, pred: impl Fn(&StreamStatus) -> bool) -> Vec<String> {
        let guard = self.lock();
        let mut names: Vec<String> = guard
            .map
            .iter()
            .filter(|(id, e)| match ids {
                Some(ids) => ids.contains(id),
                None => e.visible,
            })
            .filter(|(_, e)| pred(&e.status))
            .map(|(_, e)| e.name.clone())
            .collect();
        names.sort();
        names.dedup();
        names
    }

    /// Sorted, deduplicated names of streams that are down (all visible streams,
    /// or the given ones).
    pub(super) fn down(&self, ids: Option<&[u64]>) -> Vec<String> {
        self.names(ids, |s| matches!(s, StreamStatus::Down(_)))
    }

    /// Names of the given streams that are not subscribed and ready.
    pub(super) fn not_ready(&self, ids: &[u64]) -> Vec<String> {
        self.names(Some(ids), |s| !s.is_settled())
    }

    /// Why a watch of `ids` failed: every stream asked was refused, and not
    /// only for now ([`StreamStatus::is_limited`]).
    pub(super) fn watch_failure(&self, ids: &[u64]) -> Option<StreamStatus> {
        let guard = self.lock();
        let mut asked = ids
            .iter()
            .filter_map(|id| guard.map.get(id))
            .map(|e| &e.status)
            .filter(|s| **s != StreamStatus::Off)
            .peekable();
        asked.peek()?;
        let mut failure = None;
        for s in asked {
            if !matches!(s, StreamStatus::Down(_)) {
                return None;
            }
            if failure.is_none() && !s.is_limited() {
                failure = Some(s.clone());
            }
        }
        failure
    }

    /// Whether every visible stream is ready (or permanently refused, or not
    /// needed).
    fn all_ready(&self) -> bool {
        self.lock()
            .map
            .values()
            .filter(|e| e.visible)
            .all(|e| e.status.is_settled())
    }

    /// [`Self::all_ready`] but for watched streams that wait for the rate
    /// limiter: the rest of the account does not wait for those.
    fn ready_but_limited(&self) -> bool {
        self.lock()
            .map
            .values()
            .filter(|e| e.visible)
            .all(|e| e.status.is_settled() || (e.watched && e.status.is_limited()))
    }

    /// Whether none of `ids` is still on its first attempt.
    pub(super) fn settled(&self, ids: &[u64]) -> bool {
        let guard = self.lock();
        ids.iter().all(|id| {
            guard
                .map
                .get(id)
                .is_none_or(|e| e.status != StreamStatus::Starting)
        })
    }

    pub(super) fn watch(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }
}

/// One stream to supervise.
#[derive(Debug, Clone)]
pub(super) struct StreamSpec {
    pub stream: &'static str,
    pub event: String,
    /// A `not-allowed` refusal makes it [`StreamStatus::Refused`] instead of down.
    pub optional: bool,
    /// Asked only while the server's setting is on (it is followed here);
    /// `None`: always.
    pub needs: Option<(RoomNeed, watch::Receiver<RoomNeeds>)>,
}

/// The setting without which a room's stream brings nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RoomNeed {
    ReadReceipts,
    Encryption,
}

impl RoomNeed {
    fn is_met(self, n: RoomNeeds) -> bool {
        match self {
            Self::ReadReceipts => n.read_receipts,
            Self::Encryption => n.encryption,
        }
    }

    /// The status a stream begins with once its setting is turned on. A read
    /// mark made before the stream is up is missed: it counts as down, so
    /// that a `Resync` follows. A key request is repeated by who needs it.
    fn turned_on(self) -> StreamStatus {
        match self {
            Self::ReadReceipts => StreamStatus::Down(None),
            Self::Encryption => StreamStatus::Pending,
        }
    }
}

impl StreamSpec {
    pub(super) fn name(&self) -> String {
        format!("{}:{}", self.stream, self.event)
    }
}

/// The longest `timeToReset` that is waited for. Rocket.Chat's windows are
/// 40 s by default; an administrator can set longer ones.
const MAX_LIMIT_WAIT: Duration = Duration::from_secs(300);

/// How long a `Resync` for a room stream that came back waits for the others
/// the limiter let in with it (their retries are spread over 2 s).
const RESTORED_WAIT: Duration = Duration::from_secs(3);

/// Retry delays of a stopped stream.
#[derive(Debug, Clone, Copy)]
pub(super) struct RetryPolicy {
    pub min: Duration,
    pub max: Duration,
}

impl RetryPolicy {
    /// `min * 2^attempt` capped at `max`, jittered to 50-100 %, but never before
    /// the server's `details.timeToReset` (at most [`MAX_LIMIT_WAIT`]) plus up
    /// to 2 s of jitter.
    fn delay(&self, attempt: u32, error: Option<&MeteorError>) -> Duration {
        let base = self
            .min
            .saturating_mul(1u32 << attempt.min(16))
            .min(self.max);
        let mut delay = base.mul_f64(rand::random_range(0.5..=1.0));
        let reset = error
            .and_then(|e| e.details.as_ref())
            .and_then(|d| d.get("timeToReset"))
            .and_then(Value::as_u64);
        if let Some(ms) = reset {
            let reset = Duration::from_millis(ms).min(MAX_LIMIT_WAIT);
            delay = delay.max(reset + Duration::from_millis(rand::random_range(0..=2000)));
        }
        delay
    }
}

/// Resolves when the session terminates or `extra` (a room watch) is dropped.
async fn cancelled(stop: &mut watch::Receiver<bool>, extra: &mut Option<watch::Receiver<()>>) {
    let room = async {
        match extra {
            Some(rx) => {
                // Only ends when the sender (the RoomWatch) is dropped.
                while rx.changed().await.is_ok() {}
            }
            None => std::future::pending().await,
        }
    };
    tokio::select! {
        _ = stop.wait_for(|s| *s) => {}
        () = room => {}
    }
}

async fn keep_alive(ddp: &DdpClient, spec: &StreamSpec) -> Result<Subscription, SubscribeError> {
    let options = SubscribeOptions {
        buffer: Some(0),
        ..SubscribeOptions::default()
    };
    ddp.subscribe_with(spec.stream, stream_params(&spec.event), options)
        .await
}

/// Waits for a live connection; returns its DDP session id (`None`: closed).
async fn wait_connected(conn: &mut watch::Receiver<meteor_ddp::ConnectionState>) -> Option<String> {
    let state = conn
        .wait_for(|s| {
            matches!(
                s,
                meteor_ddp::ConnectionState::Connected { .. } | meteor_ddp::ConnectionState::Closed
            )
        })
        .await
        .ok()?
        .clone();
    match state {
        meteor_ddp::ConnectionState::Connected { session } => Some(session),
        _ => None,
    }
}

fn same_connection(ddp: &DdpClient, session: &str) -> bool {
    matches!(ddp.state(), meteor_ddp::ConnectionState::Connected { session: s } if s == session)
}

fn is_too_many(e: &MeteorError) -> bool {
    e.is("too-many-requests") || e.is("error-too-many-requests")
}

fn is_not_allowed(e: &MeteorError) -> bool {
    e.is("not-allowed") || e.is("error-not-allowed")
}

/// Waits until the setting `need` is on; `false`: the session is gone.
async fn wait_needed(needs: &mut watch::Receiver<RoomNeeds>, need: RoomNeed) -> bool {
    needs.wait_for(|n| need.is_met(*n)).await.is_ok()
}

/// The connection that refused is gone: the limiter counts per connection.
async fn wait_other_connection(
    conn: &mut watch::Receiver<meteor_ddp::ConnectionState>,
    session: &str,
) {
    let other = |s: &meteor_ddp::ConnectionState| matches!(s, meteor_ddp::ConnectionState::Connected { session: s } if s != session);
    if conn.wait_for(other).await.is_err() {
        std::future::pending::<()>().await;
    }
}

/// Keeps `spec` subscribed until cancelled (one whose setting is off from
/// when it is turned on, and then also after it is turned off). The
/// `DdpClient` clone is released on cancellation, so the connection still
/// closes when the session is dropped.
pub(super) async fn supervise(
    ddp: DdpClient,
    mut spec: StreamSpec,
    id: u64,
    registry: Arc<Registry>,
    retry: RetryPolicy,
    mut stop: watch::Receiver<bool>,
    mut extra: Option<watch::Receiver<()>>,
) {
    let name = spec.name();
    let mut attempt: u32 = 0;
    let mut conn = ddp.watch_state();
    loop {
        if let Some((need, server)) = &mut spec.needs
            && !need.is_met(*server.borrow())
        {
            registry.set(id, StreamStatus::Off);
            tokio::select! {
                () = cancelled(&mut stop, &mut extra) => return,
                on = wait_needed(server, *need) => if !on { return },
            }
            registry.set(id, need.turned_on());
        }
        // Only subscribe on a live connection: a subscribe timeout that ran while
        // offline drops the handle, and meteor-ddp would not renew it.
        let session = tokio::select! {
            () = cancelled(&mut stop, &mut extra) => return,
            s = wait_connected(&mut conn) => match s {
                Some(s) => s,
                None => return,
            },
        };
        let result = tokio::select! {
            () = cancelled(&mut stop, &mut extra) => return,
            r = keep_alive(&ddp, &spec) => r,
        };
        let error = match result {
            Ok(sub) => {
                if attempt > 0 {
                    tracing::info!(stream = %name, "stream subscription restored");
                }
                let mut state = sub.watch_state();
                let stopped = loop {
                    let current = state.borrow_and_update().clone();
                    match current {
                        SubscriptionState::Pending => registry.set(id, StreamStatus::Pending),
                        SubscriptionState::Ready => {
                            attempt = 0;
                            registry.set(id, StreamStatus::Ready);
                        }
                        SubscriptionState::Stopped(e) => break e,
                        SubscriptionState::Closed => return,
                    }
                    tokio::select! {
                        () = cancelled(&mut stop, &mut extra) => return,
                        changed = state.changed() => if changed.is_err() { return },
                    }
                };
                tracing::warn!(
                    stream = %name,
                    error = %log_safe(stopped.as_ref().map(MeteorError::code).unwrap_or_default()),
                    "server stopped a stream subscription; retrying"
                );
                stopped
            }
            Err(SubscribeError::Server(e)) => {
                let e = e.map(|e| *e);
                if spec.optional && e.as_ref().is_some_and(is_not_allowed) {
                    tracing::info!(stream = %name, "optional stream not allowed for this user");
                    registry.set(id, StreamStatus::Refused);
                    cancelled(&mut stop, &mut extra).await;
                    return;
                }
                tracing::warn!(
                    stream = %name,
                    error = %log_safe(e.as_ref().map(MeteorError::code).unwrap_or_default()),
                    "stream subscription refused; retrying"
                );
                e
            }
            Err(SubscribeError::Closed) => return,
            Err(SubscribeError::Timeout | SubscribeError::Disconnected)
                if !same_connection(&ddp, &session) =>
            {
                // The connection dropped meanwhile: not the stream's fault. Keep
                // the status, wait for the next connection and retry at once.
                continue;
            }
            Err(e) => {
                tracing::warn!(stream = %name, error = %e, "stream subscription failed; retrying");
                None
            }
        };
        registry.set(id, StreamStatus::Down(error.clone()));
        let delay = retry.delay(attempt, error.as_ref());
        attempt = attempt.saturating_add(1);
        tokio::select! {
            () = cancelled(&mut stop, &mut extra) => return,
            () = tokio::time::sleep(delay) => {}
            () = wait_other_connection(&mut conn, &session),
                if error.as_ref().is_some_and(is_too_many) =>
            {
                attempt = 0;
                // As the streams the client renews: the reconnect's `Resync`
                // waits for it.
                registry.set(id, StreamStatus::Pending);
            }
        }
    }
}

/// Forwards connection changes, `Degraded` and `Resync` events.
pub(super) async fn monitor(
    core: Weak<Core>,
    mut state: watch::Receiver<meteor_ddp::ConnectionState>,
    initial: meteor_ddp::ConnectionState,
    resync_wait: Duration,
) {
    let (mut shutdown, mut reg, mut last_restored) = match core.upgrade() {
        Some(core) => (
            core.shutdown.subscribe(),
            core.registry.watch(),
            core.registry.restored(),
        ),
        None => return,
    };
    let mut last_raw = initial;
    let mut last_down: Vec<String> = Vec::new();
    let mut need_resync: Option<ResyncReason> = None;
    let mut deadline: Option<Instant> = None;
    state.mark_changed();
    reg.mark_changed();
    loop {
        let mut timed_out = false;
        tokio::select! {
            biased;
            _ = shutdown.wait_for(|s| *s) => return,
            changed = state.changed() => if changed.is_err() { return },
            changed = reg.changed() => if changed.is_err() { return },
            () = sleep_until(deadline) => {
                deadline = None;
                timed_out = true;
            }
        }
        let Some(core) = core.upgrade() else { return };
        if core.is_terminated() {
            return;
        }
        let raw = state.borrow_and_update().clone();
        reg.borrow_and_update();
        if raw != last_raw {
            let mapped = ConnectionState::from(&raw);
            let was = ConnectionState::from(&last_raw);
            if was.is_connected() {
                // What ended this connection (a reset, silence) mostly ended
                // the REST client's too: the first request after it would
                // fail, or hang until its own limit.
                core.rest.renew();
            } else if mapped.is_connected() {
                core.rest.renew_place();
            }
            if was.is_connected() && mapped.is_connected() {
                // A whole disconnect/reconnect cycle happened between two wake-ups.
                core.emit(SessionEvent::Connection(ConnectionState::Connecting));
            }
            if mapped != was || mapped.is_connected() {
                core.emit(SessionEvent::Connection(mapped.clone()));
            }
            last_raw = raw;
            match mapped {
                ConnectionState::Closed => {
                    core.terminate(Some(SessionEvent::Connection(ConnectionState::Closed)));
                    return;
                }
                ConnectionState::Connected => {
                    need_resync = Some(ResyncReason::Reconnected);
                    deadline = Some(Instant::now() + resync_wait);
                    // Changes made while offline were not streamed. The user
                    // is read again once the streams tell the later ones.
                    tokio::spawn(Arc::clone(&core).reread_settings());
                }
                _ => deadline = None,
            }
        }
        let connected = last_raw.is_connected();

        let down = core.registry.down(None);
        if down != last_down {
            core.emit(SessionEvent::Degraded {
                streams: down.clone(),
            });
            last_down = down;
        }
        // Only a real Down -> Ready transition means events were missed.
        let restored = core.registry.restored();
        if restored != last_restored {
            last_restored = restored;
            need_resync.get_or_insert(ResyncReason::StreamsRestored);
            if connected && deadline.is_none() {
                let wait = if core.registry.ready_but_limited() {
                    resync_wait.min(RESTORED_WAIT)
                } else {
                    resync_wait
                };
                deadline = Some(Instant::now() + wait);
            }
        }

        if connected && let Some(reason) = need_resync.clone() {
            // Room streams that wait for the limiter are named by `Degraded`
            // and get a `Resync` of their own.
            let whole = core.registry.all_ready()
                || (deadline.is_none() || reason == ResyncReason::Reconnected)
                    && core.registry.ready_but_limited();
            if (whole || timed_out) && reason == ResyncReason::Reconnected {
                core.reread_me();
            }
            if whole {
                core.registry.forget_left();
                core.emit(SessionEvent::Resync {
                    reason,
                    complete: true,
                });
                need_resync = None;
                deadline = None;
            } else if timed_out {
                tracing::warn!("subscriptions not renewed in time; resyncing now and again later");
                core.emit(SessionEvent::Resync {
                    reason,
                    complete: false,
                });
                deadline = None;
            }
        }
    }
}

async fn sleep_until(deadline: Option<Instant>) {
    match deadline {
        Some(d) => tokio::time::sleep_until(d).await,
        None => std::future::pending().await,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The server's `timeToReset` is waited for within a bound; one that is
    /// no time falls back to the usual delays.
    #[test]
    fn the_wait_for_the_limiter_is_bounded() {
        let retry = RetryPolicy {
            min: Duration::from_secs(2),
            max: Duration::from_secs(300),
        };
        let delay = |reset: Value| {
            let e: MeteorError = serde_json::from_value(
                json!({"error": "too-many-requests", "details": {"timeToReset": reset}}),
            )
            .unwrap();
            assert!(is_too_many(&e));
            retry.delay(0, Some(&e))
        };
        let d = delay(json!(40_000));
        assert!((40..=42).contains(&d.as_secs()), "{d:?}");
        for days in [json!(86_400_000), json!(u64::MAX)] {
            let d = delay(days);
            assert!((300..=302).contains(&d.as_secs()), "{d:?}");
        }
        for none in [json!(-5), json!(1e300), json!("soon"), Value::Null] {
            assert!(delay(none) <= Duration::from_secs(2));
        }
    }
}
