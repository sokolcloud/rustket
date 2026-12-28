//! Realtime session: one logged-in account on one server (REST + DDP).
//!
//! [`Session::start`] connects the DDP socket (sharing the REST client's TLS
//! context), logs in with the resume token after every (re)connect, subscribes the
//! global user streams and turns their data messages into typed
//! [`SessionEvent`]s on a single bounded [`SessionEvents`] stream.
//!
//! - All stream subscriptions are keep-alive handles; one task decodes the
//!   client-wide data feed, so events keep the server's order (a `Message` is
//!   never overtaken by its `MessageDeleted`).
//! - Every subscription is supervised: one the server stops (`nosub`, e.g. rate
//!   limiting) is retried with backoff, reported through
//!   [`SessionEvent::Degraded`], and followed by a `Resync` once it is back.
//! - Dropping (or closing) the [`Session`] closes the socket and ends every task;
//!   the terminal event (`Connection(Closed)` or `LoggedOut`) is the last one.
//! - `userData` events are never trusted (other members of a shared room can
//!   forge them): they only trigger a rate-limited `/me` refresh, delivered as
//!   [`SessionEvent::MeChanged`].
//!
//! **Logging**: meteor-ddp redacts credentials in its own logs, but tungstenite
//! logs raw WebSocket frames (including the resume token) at TRACE. Never enable
//! `tungstenite=trace`; append [`LOG_FILTER_PINS`] to any user-supplied filter
//! (or use [`RECOMMENDED_LOG_FILTER`]).

mod events;
mod omnichannel;
mod pump;
mod settings_reads;
mod supervisor;

use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use futures::Stream;
use meteor_ddp::http::{HeaderValue, header};
use meteor_ddp::{CallError, ConnectError, Connector, DdpClient, DdpConfig, DdpHandle, HookError};
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot, watch};

pub use crate::models::md::MAX_MD_DEPTH;
#[cfg(test)]
pub(crate) use events::decode_weighed;
pub use events::{
    BulkDelete, ChangeKind, ConnectionState, CustomSound, DesktopNotification, MAX_BULK_ENTRIES,
    MAX_EVENT_NAME, NotificationAction, NotificationMessage, NotificationPayload, ReplaceBy,
    ResyncReason, RoleAssignment, SessionEvent, TimeRange, decode_event, decode_stream,
    status_from_code, streams,
};
pub use meteor_ddp::{BackoffConfig, DataKind, DataMessage, HeartbeatConfig, Link, log_safe};
pub use omnichannel::{
    OmnichannelEvent, StreamWatch, canned_responses_subscription, decode_omnichannel,
    inquiry_queue_subscriptions, room_data_subscription,
};

use self::pump::Ctl;
use self::supervisor::{Registry, RetryPolicy, RoomNeed, StreamSpec, StreamStatus};
use crate::error::{Error, MethodError, Result};
use crate::models::{User, UserStatus};
use crate::rest::{Credentials, RestClient};
use crate::server_url::ServerUrl;
use crate::spread;
use crate::tls::TlsContext;

/// Log filter directives that keep transport libraries from logging raw frames
/// and headers (tungstenite prints the DDP resume token at TRACE). Append them to
/// whatever filter the user configures: in `tracing_subscriber::EnvFilter` the
/// more specific target wins, so `trace,<pins>` still caps these crates.
pub const LOG_FILTER_PINS: &str = "tungstenite=info,tokio_tungstenite=info,hyper=info,hyper_util=info,h2=info,reqwest=info,rustls=info";

/// A safe default `EnvFilter` for the app: `info` plus [`LOG_FILTER_PINS`].
pub const RECOMMENDED_LOG_FILTER: &str = "info,tungstenite=info,tokio_tungstenite=info,hyper=info,hyper_util=info,h2=info,reqwest=info,rustls=info";

/// `stream-notify-user` events subscribed for `{uid}/<event>` (Rocket.Chat 8.9).
pub const NOTIFY_USER_EVENTS: &[&str] = &[
    "message",
    "notification",
    "rooms-changed",
    "subscriptions-changed",
    "uiInteraction",
    "e2ekeyRequest",
    "userData",
    "video-conference",
    "force_logout",
    "calendar",
    "banners",
    "webdav",
    "departmentAgentData",
];

/// `stream-notify-logged` events. `private-settings-changed` is refused with
/// `not-allowed` unless the user may view privileged settings.
pub const NOTIFY_LOGGED_EVENTS: &[&str] = &[
    "user-status",
    "Users:NameChanged",
    "Users:Deleted",
    "updateAvatar",
    "updateEmojiCustom",
    "deleteEmojiCustom",
    "roles-change",
    "permissions-changed",
    "private-settings-changed",
    "updateCustomUserStatus",
    "deleteCustomUserStatus",
    "banner-changed",
    "new-banner",
    "omnichannel.priority-changed",
];

/// `stream-notify-all` events.
pub const NOTIFY_ALL_EVENTS: &[&str] = &[
    "public-settings-changed",
    "updateCustomSound",
    "deleteCustomSound",
];

/// Global streams without which the session is not usable: a failure at start
/// fails [`Session::start`]. Other streams are optional (a `not-allowed` refusal
/// is accepted silently); every stream is retried when the server stops it.
/// Entries are `(stream, event)` with `{uid}` standing for the user id.
pub const REQUIRED_STREAMS: &[(&str, &str)] = &[
    (streams::ROOM_MESSAGES, streams::MY_MESSAGES),
    (streams::NOTIFY_USER, "{uid}/message"),
    (streams::NOTIFY_USER, "{uid}/notification"),
    (streams::NOTIFY_USER, "{uid}/rooms-changed"),
    (streams::NOTIFY_USER, "{uid}/subscriptions-changed"),
    (streams::NOTIFY_USER, "{uid}/force_logout"),
    (streams::NOTIFY_LOGGED, "user-status"),
];

/// `stream-notify-room` events subscribed by [`Session::watch_room`] for
/// `{rid}/<event>`; `messagesRead` only while read receipts are on and
/// `e2e.keyRequest` only while encryption is: the server's rate limiter lets
/// a connection subscribe 40 per 40 s. It sends no read mark with receipts
/// off; a key request it may send whatever `E2E_Enable` says, and who needs
/// the key repeats it.
pub const NOTIFY_ROOM_EVENTS: &[&str] = &[
    "deleteMessage",
    "deleteMessageBulk",
    "user-activity",
    "messagesRead",
    "videoconf",
    "messagesImported",
    // Decoded by `crate::e2e::RoomE2eKeyRequest::from_event` (arrives as `Unknown`).
    "e2e.keyRequest",
];

/// Activity name of "typing" in [`Session::set_user_activity`].
/// At most one `/me` refresh per this interval after `userData` hints.
pub const ME_REFRESH_INTERVAL: Duration = Duration::from_secs(2);
/// Retries of a failed `/me` re-read (the change it should pick up, such as
/// `statusLivechat`, sends no second `userData`).
pub const ME_REFRESH_RETRIES: u32 = 6;

/// Wait before retry `failure` (1-based) of a failed `/me` re-read: the
/// server's rate-limit reset when known, else 2 s doubling; at most 60 s,
/// and then the spread of `roll` ([`spread`]). `None` once the retries are
/// used up. Rocket.Chat's own 401 does not come here (`Core::hint_me_changed`).
fn me_retry_delay(e: &crate::Error, failure: u32, roll: f64) -> Option<Duration> {
    if failure > ME_REFRESH_RETRIES {
        return None;
    }
    let backoff = ME_REFRESH_INTERVAL.saturating_mul(1 << (failure - 1).min(5));
    let most = Duration::from_secs(60);
    Some(match e {
        crate::Error::RateLimited {
            retry_after: Some(after),
            ..
        } => spread::after_limit((*after).max(ME_REFRESH_INTERVAL).min(most), roll),
        _ => spread::widen(backoff.min(most), roll),
    })
}
/// Hints arriving within this delay share one `/me` refresh.
const ME_REFRESH_DEBOUNCE: Duration = Duration::from_millis(250);

pub const ACTIVITY_TYPING: &str = "user-typing";
pub const ACTIVITY_RECORDING: &str = "user-recording";
pub const ACTIVITY_UPLOADING: &str = "user-uploading";

/// Subscription params of a Rocket.Chat stream, as the web client sends them
/// (`[eventName, {useCollection: false, args: []}]`). Every subscription goes
/// through this helper so identical logical subscriptions are byte-identical and
/// share one server-side subscription.
pub fn stream_params(event_name: &str) -> Vec<Value> {
    vec![
        Value::String(event_name.to_owned()),
        json!({"useCollection": false, "args": []}),
    ]
}

/// Every global `(stream, event)` the session subscribes for user `uid`.
pub fn global_subscriptions(uid: &str) -> Vec<(&'static str, String)> {
    let mut out = vec![(streams::ROOM_MESSAGES, streams::MY_MESSAGES.to_owned())];
    out.extend(
        NOTIFY_USER_EVENTS
            .iter()
            .map(|e| (streams::NOTIFY_USER, format!("{uid}/{e}"))),
    );
    out.extend(
        NOTIFY_LOGGED_EVENTS
            .iter()
            .map(|e| (streams::NOTIFY_LOGGED, (*e).to_owned())),
    );
    out.extend(
        NOTIFY_ALL_EVENTS
            .iter()
            .map(|e| (streams::NOTIFY_ALL, (*e).to_owned())),
    );
    out.push((streams::ROLES, "roles".to_owned()));
    out.push((streams::APPS, "apps".to_owned()));
    out
}

/// Every `(stream, event)` [`Session::watch_room`] subscribes for `rid` on a
/// server with read receipts and encryption on ([`NOTIFY_ROOM_EVENTS`]).
pub fn room_subscriptions(rid: &str, legacy_typing: bool) -> Vec<(&'static str, String)> {
    let mut out: Vec<_> = NOTIFY_ROOM_EVENTS
        .iter()
        .map(|e| (streams::NOTIFY_ROOM, format!("{rid}/{e}")))
        .collect();
    if legacy_typing {
        out.push((streams::NOTIFY_ROOM, format!("{rid}/typing")));
    }
    out
}

fn room_need(event: &str) -> Option<RoomNeed> {
    match event {
        "messagesRead" => Some(RoomNeed::ReadReceipts),
        crate::e2e::ROOM_KEY_REQUEST_EVENT => Some(RoomNeed::Encryption),
        _ => None,
    }
}

/// Public settings that decide which streams a room asks for.
const READ_RECEIPTS_SETTING: &str = "Message_Read_Receipt_Enabled";
const ENCRYPTION_SETTING: &str = "E2E_Enable";

/// What the server has turned on of what rooms have streams for; on while
/// not known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RoomNeeds {
    read_receipts: bool,
    encryption: bool,
}

fn is_required(uid: &str, stream: &str, event: &str) -> bool {
    REQUIRED_STREAMS
        .iter()
        .any(|(s, e)| *s == stream && e.replace("{uid}", uid) == event)
}

/// Tuning of a [`Session`].
#[derive(Debug, Clone)]
pub struct SessionOptions {
    /// Capacity of the [`SessionEvents`] channel. When it is full, stream events
    /// are dropped and a [`SessionEvent::Resync`] is queued instead.
    pub event_capacity: usize,
    /// Weight of the stream events queued in the [`SessionEvents`] channel
    /// (what their records cost to keep, or about 1 KiB for an event without
    /// one). Past it stream events are dropped as when the channel is full;
    /// one event is let through alone however heavy.
    pub event_weight_capacity: u64,
    /// Capacity of the DDP data message feed (clamped by meteor-ddp to 65536).
    pub feed_capacity: usize,
    pub heartbeat: HeartbeatConfig,
    pub backoff: BackoffConfig,
    pub connect_timeout: Duration,
    pub call_timeout: Duration,
    pub subscribe_timeout: Duration,
    /// After a reconnect, how long to wait for the renewed subscriptions before
    /// emitting [`ResyncReason::Reconnected`] anyway (with `complete: false`;
    /// another follows once they are ready).
    pub resync_wait: Duration,
    /// First retry delay of a stream the server stopped (doubles per attempt,
    /// jittered, never before the server's `timeToReset`).
    pub stream_retry_min: Duration,
    /// Upper bound of the stream retry delay.
    pub stream_retry_max: Duration,
    /// At most one [`ResyncReason::TokenRefused`] per this interval: a server
    /// that refuses `/me` alone costs no resync per `userData` hint.
    pub token_refused_interval: Duration,
    /// Largest accepted DDP frame. Rocket.Chat stream payloads are small.
    pub max_message_size: usize,
    /// Raw weight (`bound::value_weight`, and `bound::MAP_NODE_COST` for every
    /// object with an entry) up to which a DDP frame is built
    /// into its `Value`; a heavier one is dropped as it is read, nothing of it
    /// kept: no event, and a method call whose result it is fails with
    /// [`Error::Refused`]. A room's `lastMessage`, a message's `md` and
    /// every array or object under a key inside `attachments` are weighed
    /// apart: past what is left minus a reserve of this weight / 32 each is
    /// read as none and the rest is kept (`rest::record`). On the phones it is
    /// [`PHONE_ELEMENT_CAP`](crate::bound::PHONE_ELEMENT_CAP). The unread frames of
    /// the DDP feed together weigh at most as much; past it they are dropped
    /// and a [`ResyncReason::Lagged`] follows.
    pub max_frame_weight: u64,
    /// Ask `/me` beside the start's connect and login. Off for a start that
    /// follows a failed one: it is then asked only after the login.
    pub early_me: bool,
    /// Also subscribe the legacy `{rid}/typing` room event. 8.9 accepts the
    /// subscription, but no current client publishes to it (and a publish with the
    /// legacy shape is not relayed), so it is off by default.
    pub legacy_typing: bool,
}

impl Default for SessionOptions {
    fn default() -> Self {
        Self {
            event_capacity: 10_000,
            event_weight_capacity: 256 << 20,
            feed_capacity: 16_384,
            heartbeat: HeartbeatConfig::default(),
            backoff: BackoffConfig::default(),
            connect_timeout: Duration::from_secs(20),
            call_timeout: Duration::from_secs(60),
            subscribe_timeout: Duration::from_secs(30),
            resync_wait: Duration::from_secs(15),
            stream_retry_min: Duration::from_secs(2),
            stream_retry_max: Duration::from_secs(300),
            token_refused_interval: Duration::from_secs(60),
            max_message_size: 16 << 20,
            max_frame_weight: crate::bound::ELEMENT_HARD_CAP as u64,
            early_me: true,
            legacy_typing: false,
        }
    }
}

impl SessionOptions {
    fn retry(&self) -> RetryPolicy {
        RetryPolicy {
            min: self.stream_retry_min,
            max: self.stream_retry_max.max(self.stream_retry_min),
        }
    }
}

/// The consumer side of a session's events. Ends after the terminal event
/// (session closed, dropped or logged out). Every read gives the event's
/// weight back to the pump's gauge.
#[derive(Debug)]
pub struct SessionEvents {
    rx: mpsc::Receiver<pump::Queued>,
    gauge: Arc<pump::Gauge>,
}

impl SessionEvents {
    /// Next event; `None` once the session has stopped and all events were read.
    pub async fn recv(&mut self) -> Option<SessionEvent> {
        let q = self.rx.recv().await?;
        Some(self.taken(q))
    }

    /// Next event if one is queued.
    pub fn try_recv(&mut self) -> Option<SessionEvent> {
        let q = self.rx.try_recv().ok()?;
        Some(self.taken(q))
    }

    fn taken(&self, q: pump::Queued) -> SessionEvent {
        self.gauge.sub(q.weight);
        self.gauge.read(&q.event);
        q.event
    }
}

impl Stream for SessionEvents {
    type Item = SessionEvent;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.rx.poll_recv(cx).map(|q| q.map(|q| self.taken(q)))
    }
}

/// The events still queued give their weight back.
impl Drop for SessionEvents {
    fn drop(&mut self) {
        self.rx.close();
        while let Ok(q) = self.rx.try_recv() {
            self.gauge.sub(q.weight);
        }
    }
}

/// State shared by the session, its tasks and the DDP `on_connected` hook. It must
/// never own the `DdpClient` (the driver owns the hook, so that would keep the
/// connection alive forever).
struct Core {
    credentials: Credentials,
    rest: RestClient,
    me: RwLock<Option<User>>,
    /// When the `/me` was asked whose answer is the newest told so far.
    me_asked: Mutex<Option<Instant>>,
    /// The answer to a `/me` asked beside the connect, until the first login
    /// takes it.
    early_me: Mutex<Option<oneshot::Receiver<Result<User>>>>,
    /// When the `/me` that the start left out is due ([`Core::ask_owed_me`]).
    me_due: Mutex<Option<Instant>>,
    /// Public setting `UI_Use_Real_Name`: user activity is published under the
    /// real name instead of the username.
    use_real_name: AtomicBool,
    /// Which streams rooms need; the supervisors of the open rooms follow it.
    needs: watch::Sender<RoomNeeds>,
    ctl: mpsc::UnboundedSender<Ctl>,
    shutdown: watch::Sender<bool>,
    /// The first login (including `me`) finished.
    first_done: AtomicBool,
    /// Why the server rejected the token, once it did.
    logged_out: Mutex<Option<String>>,
    registry: Arc<Registry>,
    me_refresh: Mutex<MeRefresh>,
    /// [`Self::read_settings`] after a lag ([`Self::settings_missed`]).
    settings_reads: settings_reads::SettingsReads,
    /// Wakes a backing-off `/me` refresh when a new `userData` hint arrives.
    me_wake: Arc<tokio::sync::Notify>,
    /// [`SessionOptions::token_refused_interval`].
    token_refused_interval: Duration,
}

/// State of the `/me` refreshes triggered by `userData` hints.
#[derive(Debug, Default)]
struct MeRefresh {
    /// A refresh is waiting to run (later hints join it).
    scheduled: bool,
    /// When the last refresh started.
    last: Option<Instant>,
    /// A failed refresh is backing off and a new hint may wake it early.
    wakeable: bool,
    /// When the last [`ResyncReason::TokenRefused`] was sent.
    refused: Option<Instant>,
}

impl Core {
    fn emit(&self, event: SessionEvent) {
        if !self.is_terminated() {
            let _ = self.ctl.send(Ctl::Event(event));
        }
    }

    fn is_terminated(&self) -> bool {
        *self.shutdown.borrow()
    }

    /// Stops all tasks; `last` becomes the final event of the stream. Idempotent.
    fn terminate(&self, last: Option<SessionEvent>) {
        let first = self.shutdown.send_if_modified(|stopped| {
            let first = !*stopped;
            *stopped = true;
            first
        });
        if first {
            self.rest.end_waits();
            let _ = self.ctl.send(Ctl::Terminate(last));
        }
    }

    /// Reads the settings the session goes by; `false` if the read failed.
    async fn read_settings(&self) -> bool {
        let ids = [
            "UI_Use_Real_Name",
            READ_RECEIPTS_SETTING,
            ENCRYPTION_SETTING,
        ];
        match self.rest.settings_public_by_ids(&ids).await {
            Ok(settings) => {
                let on = settings
                    .iter()
                    .find(|s| s.id == "UI_Use_Real_Name")
                    .and_then(|s| s.as_bool())
                    .unwrap_or(false);
                self.use_real_name.store(on, Ordering::Release);
                for s in &settings {
                    self.note_need(s);
                }
                true
            }
            Err(e) => {
                tracing::debug!(error = %e, "could not read the session's settings");
                false
            }
        }
    }

    /// Dropped events may have held a change of the settings: they are read
    /// again after a moment, once for the lags until then.
    fn settings_missed(self: &Arc<Self>) {
        if !self.settings_reads.missed() {
            return;
        }
        let core = self.clone();
        let mut shutdown = self.shutdown.subscribe();
        tokio::spawn(async move {
            let read = || {
                let core = core.clone();
                async move { core.read_settings().await }
            };
            tokio::select! {
                _ = shutdown.wait_for(|s| *s) => {}
                () = core.settings_reads.run(read) => {}
            }
        });
    }

    /// Follows the settings that decide which streams rooms need. Turned on,
    /// the open rooms ask for theirs; turned off, what they have stays until
    /// they are closed.
    fn note_need(&self, s: &crate::models::Setting) {
        let Some(on) = s.as_bool() else {
            return;
        };
        self.needs.send_if_modified(|n| {
            let need = match s.id.as_str() {
                READ_RECEIPTS_SETTING => &mut n.read_receipts,
                ENCRYPTION_SETTING => &mut n.encryption,
                _ => return false,
            };
            std::mem::replace(need, on) != on
        });
    }

    /// [`Self::read_settings`] until it works, a few times (after a
    /// reconnect: changes made meanwhile were not streamed).
    async fn reread_settings(self: Arc<Self>) {
        let mut shutdown = self.shutdown.subscribe();
        for attempt in 0..5u32 {
            if self.is_terminated() || self.read_settings().await {
                return;
            }
            let delay = spread::widen(Duration::from_secs(2u64 << attempt), spread::roll());
            tokio::select! {
                _ = shutdown.wait_for(|s| *s) => return,
                () = tokio::time::sleep(delay) => {}
            }
        }
        tracing::warn!("could not read the session's settings again");
    }

    /// The user at the first login. A `/me` asked beside the connect
    /// (`early_me`) is looked at only here, after the login: before, a refusal
    /// says nothing. One that failed in passing is asked again once.
    async fn first_me(&self) -> Result<User> {
        let early = self
            .early_me
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let Some(early) = early else {
            return self.rest.me().await;
        };
        // Without an answer the start is gone, and its request with it.
        let answer = early
            .await
            .map_err(|_| Error::Protocol("the start was given up".into()))?;
        match answer {
            Err(e) if e.is_passing() && !matches!(e, Error::RateLimited { .. }) => {
                self.rest.me().await
            }
            Ok(mut me) if me.status == Some(UserStatus::Offline) => {
                // Asked before this login, which brings the user to the
                // status they chose.
                me.status = me.status_default;
                Ok(me)
            }
            answer => answer,
        }
    }

    /// The user of the start's `/me`, or none when it was refused for asking
    /// too often: the login was accepted, and [`Self::ask_owed_me`] asks again.
    fn me_or_owed(&self, answer: Result<User>) -> Result<Option<User>> {
        match answer {
            Err(e @ Error::RateLimited { .. }) => {
                let wait = me_retry_delay(&e, 1, spread::roll()).unwrap_or(ME_REFRESH_INTERVAL);
                tracing::info!(?wait, "/me is rate limited; starting without the user");
                *self.me_due.lock().unwrap_or_else(PoisonError::into_inner) =
                    Some(Instant::now() + wait);
                Ok(None)
            }
            answer => answer.map(Some),
        }
    }

    /// Asks the `/me` that the start left out, at its time, as after a hint.
    /// The hints until then wait for it.
    fn ask_owed_me(self: &Arc<Self>) {
        let due = self
            .me_due
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let Some(due) = due else {
            return;
        };
        let scheduled = |core: &Self, on| {
            let mut r = core.me_refresh.lock();
            r.as_mut().unwrap_or_else(|e| e.get_mut()).scheduled = on;
        };
        scheduled(self, true);
        let core = Arc::downgrade(self);
        let mut shutdown = self.shutdown.subscribe();
        tokio::spawn(async move {
            tokio::select! {
                _ = shutdown.wait_for(|s| *s) => return,
                () = tokio::time::sleep(due.saturating_duration_since(Instant::now())) => {}
            }
            if let Some(core) = core.upgrade() {
                scheduled(&core, false);
                core.hint_me_changed();
            }
        });
    }

    fn logged_out(&self) -> Option<String> {
        self.logged_out
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn update_me(&self, f: impl FnOnce(&mut User)) {
        if let Some(me) = self
            .me
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .as_mut()
        {
            f(me);
        }
    }

    /// Reads `/me` again and tells the user, as after a `userData` hint.
    pub(super) fn reread_me(self: &Arc<Self>) {
        self.hint_me_changed();
    }

    /// A `userData` event arrived: re-read `/me` (debounced, at most once per
    /// [`ME_REFRESH_INTERVAL`]) and send [`SessionEvent::MeChanged`], also when
    /// the user is as cached: who listens may hold another, and tells by the
    /// moment `/me` was asked which one is newer. An answer that a later
    /// request overtook is dropped. Rocket.Chat's own 401 asks for a
    /// resync ([`ResyncReason::TokenRefused`]); within
    /// `token_refused_interval` of the last one `/me` is asked again at its
    /// end, or at the next hint. Any other 401 (a proxy's) says nothing of
    /// the token and is retried like any failure. The event's own fields are
    /// never used.
    fn hint_me_changed(self: &Arc<Self>) {
        let delay = {
            let mut r = self
                .me_refresh
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if r.scheduled {
                // A refresh backing off after a failure runs again now (after
                // the usual spacing) instead of after up to a minute.
                if r.wakeable {
                    self.me_wake.notify_one();
                }
                return;
            }
            r.scheduled = true;
            let wait = r.last.map_or(Duration::ZERO, |t| {
                ME_REFRESH_INTERVAL.saturating_sub(t.elapsed())
            });
            wait.max(ME_REFRESH_DEBOUNCE)
        };
        let core = Arc::downgrade(self);
        let wake = Arc::clone(&self.me_wake);
        let mut shutdown = self.shutdown.subscribe();
        tokio::spawn(async move {
            let mut delay = delay;
            let mut failures = 0u32;
            let mut wakeable = false;
            loop {
                let woken = tokio::select! {
                    _ = shutdown.wait_for(|s| *s) => return,
                    () = tokio::time::sleep(delay) => false,
                    () = wake.notified(), if wakeable => true,
                };
                if woken {
                    // Same spacing as a fresh hint.
                    let Some(last) = core.upgrade().map(|c| {
                        c.me_refresh
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .last
                    }) else {
                        return;
                    };
                    let spacing = last
                        .map_or(Duration::ZERO, |t| {
                            ME_REFRESH_INTERVAL.saturating_sub(t.elapsed())
                        })
                        .max(ME_REFRESH_DEBOUNCE);
                    tokio::select! {
                        _ = shutdown.wait_for(|s| *s) => return,
                        () = tokio::time::sleep(spacing) => {}
                    }
                }
                let Some(core) = core.upgrade() else {
                    return;
                };
                {
                    let mut r = core
                        .me_refresh
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner);
                    r.scheduled = false;
                    r.wakeable = false;
                    r.last = Some(Instant::now());
                }
                let asked = Instant::now();
                let answer = tokio::select! {
                    _ = shutdown.wait_for(|s| *s) => return,
                    answer = core.rest.me() => answer,
                };
                match answer {
                    Ok(me) => {
                        {
                            let mut last =
                                core.me_asked.lock().unwrap_or_else(PoisonError::into_inner);
                            if last.is_some_and(|last| last > asked) {
                                return;
                            }
                            *last = Some(asked);
                        }
                        *core.me.write().unwrap_or_else(PoisonError::into_inner) = Some(me.clone());
                        core.emit(SessionEvent::MeChanged(Box::new(me), asked));
                        return;
                    }
                    Err(e) => {
                        tracing::debug!(error = %e, "refreshing the user after userData failed");
                        let wait = if e.is_not_logged_in() {
                            let mut r = core
                                .me_refresh
                                .lock()
                                .unwrap_or_else(PoisonError::into_inner);
                            let left = r.refused.map_or(Duration::ZERO, |t| {
                                core.token_refused_interval.saturating_sub(t.elapsed())
                            });
                            if left.is_zero() {
                                r.refused = Some(Instant::now());
                                drop(r);
                                core.emit(SessionEvent::Resync {
                                    reason: ResyncReason::TokenRefused,
                                    complete: true,
                                });
                                return;
                            }
                            left
                        } else {
                            failures += 1;
                            let Some(wait) = me_retry_delay(&e, failures, spread::roll()) else {
                                return;
                            };
                            wait
                        };
                        // A newer `userData` already scheduled a re-read.
                        let mut r = core
                            .me_refresh
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner);
                        if r.scheduled {
                            return;
                        }
                        r.scheduled = true;
                        // A known rate-limit reset is waited out in full.
                        wakeable = !matches!(
                            e,
                            crate::Error::RateLimited {
                                retry_after: Some(_),
                                ..
                            }
                        );
                        r.wakeable = wakeable;
                        delay = wait;
                    }
                }
            }
        });
    }

    /// Keeps the cached user and settings current; returns whether `event` is
    /// delivered (`userData` is not: see [`SessionEvent::UserData`]).
    fn observe(self: &Arc<Self>, event: &SessionEvent) -> bool {
        let uid = self.credentials.user_id.as_str();
        match event {
            SessionEvent::UserData(_) => {
                self.hint_me_changed();
                return false;
            }
            SessionEvent::UserNameChanged {
                uid: changed,
                username,
                name,
                username_over,
                name_cut,
            } if changed == uid => {
                self.update_me(|me| {
                    apply_rename(
                        me,
                        username.as_deref(),
                        *username_over,
                        name.as_deref(),
                        *name_cut,
                    );
                });
                self.reread_me();
            }
            // The server says no more of it (no `userData`), and a sync under
            // way may bring the roles of before.
            SessionEvent::RolesChanged(r)
                if r.user.as_ref().is_some_and(|u| u.id == uid)
                    && r.scope.as_deref().is_none_or(|s| s == "Users") =>
            {
                self.reread_me();
            }
            SessionEvent::SettingChanged { setting, .. } if setting.id == "UI_Use_Real_Name" => {
                if let Some(v) = setting.as_bool() {
                    self.use_real_name.store(v, Ordering::Release);
                }
            }
            SessionEvent::SettingChanged { setting, .. } => self.note_need(setting),
            SessionEvent::Resync {
                reason: ResyncReason::Lagged { .. },
                ..
            } => self.settings_missed(),
            _ => {}
        }
        true
    }

    async fn on_connected(&self, ddp: DdpHandle) -> std::result::Result<(), HookError> {
        let first = !self.first_done.load(Ordering::Acquire);
        let result = ddp
            .call(
                "login",
                vec![json!({ "resume": self.credentials.auth_token })],
            )
            .await;
        let fatal = |e: HookError| {
            if e.is_fatal() && !first {
                // `HookError` messages are escaped and capped by its constructors.
                tracing::warn!(reason = %e, "resume login rejected; session logged out");
                *self
                    .logged_out
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = Some(e.to_string());
                self.terminate(Some(SessionEvent::LoggedOut {
                    reason: e.to_string(),
                }));
            }
            e
        };
        let result = result.map_err(HookError::from);
        if let Err(e) = &result
            && e.server_error()
                .is_some_and(|e| e.is(crate::connect_failure::SIGN_INS_REFUSED))
        {
            tracing::warn!(
                "the server refuses every sign-in over the live connection: it cannot tell the \
                 caller's address (its HTTP_FORWARDED_COUNT does not match its proxies)"
            );
        }
        let result = result.map_err(fatal)?;
        let id = result.get("id").and_then(Value::as_str);
        if id != Some(self.credentials.user_id.as_str()) {
            return Err(fatal(HookError::fatal(
                "resume login returned a different user",
            )));
        }
        if first {
            // Only the server's own word ends the session: the 401 of a
            // proxy or a captive portal says nothing of the token.
            let me = self.me_or_owed(self.first_me().await).map_err(|e| {
                if e.is_not_logged_in() {
                    HookError::fatal(format!("me: {e}"))
                } else {
                    HookError::retry(format!("me: {e}"))
                }
            })?;
            *self.me.write().unwrap_or_else(PoisonError::into_inner) = me;
            self.first_done.store(true, Ordering::Release);
        }
        tracing::debug!("DDP resume login done");
        Ok(())
    }
}

/// The status of one connection of the user, as the official clients set it
/// (idle, background). The server reads only the connections' statuses for
/// it (`statusConnection`, which also picks the push delay: 120 s while
/// online, none while away or offline); a status the user chose stays shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionPresence {
    Away,
    Online,
}

impl ConnectionPresence {
    /// The DDP method that sets it.
    pub fn method(self) -> &'static str {
        match self {
            Self::Away => "UserPresence:away",
            Self::Online => "UserPresence:online",
        }
    }
}

/// A logged-in account on one server. Dropping it closes the connection.
pub struct Session {
    core: Arc<Core>,
    ddp: DdpClient,
    options: SessionOptions,
}

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session")
            .field("server", self.core.rest.server())
            .field("user_id", &self.core.credentials.user_id)
            .field("state", &self.connection_state())
            .finish_non_exhaustive()
    }
}

/// Error of a stream that is down.
fn stream_error(status: Option<StreamStatus>) -> Error {
    match status {
        Some(StreamStatus::Down(Some(e))) => Error::from_method_error(meteor_to_method_error(&e)),
        _ => Error::Timeout("stream subscription"),
    }
}

impl Session {
    /// Connects and logs in with `credentials`. Fails if the first connection or
    /// login fails ([`Error::Unauthorized`] for a rejected token) or a required
    /// stream (see [`REQUIRED_STREAMS`]) cannot be subscribed.
    pub async fn start(
        server: ServerUrl,
        tls: &TlsContext,
        credentials: Credentials,
        options: SessionOptions,
    ) -> Result<(Session, SessionEvents)> {
        let rest = RestClient::new(server, tls)?;
        rest.set_credentials(Some(credentials));
        Self::start_with_rest(rest, tls, options).await
    }

    /// Like [`start`](Self::start) with an existing REST client that already has
    /// credentials. `tls` must be the context the client was built with.
    pub async fn start_with_rest(
        rest: RestClient,
        tls: &TlsContext,
        options: SessionOptions,
    ) -> Result<(Session, SessionEvents)> {
        let credentials = rest.credentials().ok_or(Error::Unauthorized {
            message: Some("no credentials".into()),
            code: None,
        })?;
        let url = url::Url::parse(&rest.server().websocket())
            .map_err(|e| Error::Url(format!("websocket url: {e}")))?;
        let (tx, rx) = mpsc::channel(options.event_capacity.max(16));
        let gauge = Arc::new(pump::Gauge::new(options.event_weight_capacity));
        let (ctl_tx, ctl_rx) = mpsc::unbounded_channel();
        // Where a proxy wants a sign-in, only once the connection has passed
        // it: two at once would send it a refused one twice.
        let early = options.early_me && !tls.ways().rules.entry(rest.server().url()).signs_in();
        let (me_tx, me_rx) = oneshot::channel();
        let early_me = {
            let rest = rest.clone();
            async move {
                if early {
                    let _ = me_tx.send(rest.me().await);
                }
                std::future::pending::<std::convert::Infallible>().await
            }
        };
        let core = Arc::new(Core {
            credentials,
            rest,
            me: RwLock::new(None),
            me_asked: Mutex::new(None),
            early_me: Mutex::new(early.then_some(me_rx)),
            me_due: Mutex::new(None),
            use_real_name: AtomicBool::new(false),
            needs: watch::channel(RoomNeeds {
                read_receipts: true,
                encryption: true,
            })
            .0,
            ctl: ctl_tx,
            shutdown: watch::channel(false).0,
            first_done: AtomicBool::new(false),
            logged_out: Mutex::new(None),
            registry: Arc::new(Registry::new()),
            me_refresh: Mutex::new(MeRefresh::default()),
            settings_reads: settings_reads::SettingsReads::default(),
            me_wake: Arc::new(tokio::sync::Notify::new()),
            token_refused_interval: options.token_refused_interval,
        });

        let mut config = DdpConfig::new(url)
            .connector(Connector::Rustls(tls.client_config()))
            .proxy(Arc::new(tls.clone()))
            .heartbeat(options.heartbeat)
            .backoff(options.backoff);
        config.headers.insert(
            header::USER_AGENT,
            HeaderValue::from_static(crate::USER_AGENT),
        );
        config.connect_timeout = options.connect_timeout;
        config.call_timeout = options.call_timeout;
        config.subscribe_timeout = options.subscribe_timeout;
        config.broadcast_capacity = options.feed_capacity;
        config.max_message_size = options.max_message_size;
        let cap = options.max_frame_weight;
        config.broadcast_weight = cap;
        config.frame_reader = Some(Arc::new(move |text: &str| {
            crate::rest::value_within(text, cap).map(|(v, weight)| v.map(|v| (v, weight)))
        }));
        let hook_core = Arc::downgrade(&core);
        let config = config.on_connected(move |handle| {
            let core = hook_core.upgrade();
            async move {
                match core {
                    Some(core) => core.on_connected(handle).await,
                    None => Err(HookError::fatal("session dropped")),
                }
            }
        });

        // Both here, in no task: a start that is dropped asks nothing more.
        let ddp = tokio::select! {
            biased;
            ddp = DdpClient::connect(config) => ddp.map_err(map_connect_error)?,
            never = early_me => match never {},
        };
        let initial_state = ddp.state();
        // Taken before any stream is subscribed so no event is missed.
        let feed = ddp.data_messages();
        let session = Session { core, ddp, options };

        let uid = session.core.credentials.user_id.clone();
        let specs: Vec<(StreamSpec, bool)> = global_subscriptions(&uid)
            .into_iter()
            .map(|(stream, event)| {
                let required = is_required(&uid, stream, &event);
                let spec = StreamSpec {
                    stream,
                    event,
                    optional: !required,
                    needs: None,
                };
                (spec, required)
            })
            .collect();
        let ids: Vec<u64> = specs
            .iter()
            .map(|(spec, _)| session.spawn_supervisor(spec.clone(), None))
            .collect();
        let (settled, settings) =
            tokio::join!(session.wait_settled(&ids), session.core.read_settings());
        settled?;
        for ((spec, required), id) in specs.iter().zip(&ids) {
            let status = session.core.registry.status(*id);
            if !*required {
                continue;
            }
            match status {
                Some(StreamStatus::Ready) => {}
                Some(StreamStatus::Down(_)) => {
                    tracing::warn!(stream = %spec.name(), "required stream unavailable");
                    return Err(stream_error(status));
                }
                _ => {
                    return Err(Error::Io(std::io::Error::new(
                        std::io::ErrorKind::ConnectionAborted,
                        "connection lost while subscribing",
                    )));
                }
            }
        }
        if !settings {
            // Retry in the background; set_user_activity uses the username meanwhile.
            tokio::spawn(Arc::clone(&session.core).reread_settings());
        }

        let core = &session.core;
        core.emit(SessionEvent::Connection(ConnectionState::Connected));
        core.emit(match session.me() {
            Some(me) => SessionEvent::Ready { me: Box::new(me) },
            None => SessionEvent::ReadyWithoutUser,
        });
        core.ask_owed_me();
        let observer = Arc::downgrade(core);
        tokio::spawn(pump::run(
            tx,
            gauge.clone(),
            ctl_rx,
            Some(feed),
            move |event| observer.upgrade().is_none_or(|core| core.observe(event)),
        ));
        tokio::spawn(supervisor::monitor(
            Arc::downgrade(core),
            session.ddp.watch_state(),
            initial_state,
            session.options.resync_wait,
        ));
        Ok((session, SessionEvents { rx, gauge }))
    }

    fn spawn_supervisor(&self, spec: StreamSpec, extra: Option<watch::Receiver<()>>) -> u64 {
        // Room streams stay invisible to Degraded/Resync until watch_room succeeds.
        let id = self.core.registry.add(spec.name(), extra.is_some());
        tokio::spawn(supervisor::supervise(
            self.ddp.clone(),
            spec,
            id,
            Arc::clone(&self.core.registry),
            self.options.retry(),
            self.core.shutdown.subscribe(),
            extra,
        ));
        id
    }

    /// Waits until every stream in `ids` had its first answer.
    async fn wait_settled(&self, ids: &[u64]) -> Result<()> {
        let mut changes = self.core.registry.watch();
        let mut shutdown = self.core.shutdown.subscribe();
        let limit = self.options.subscribe_timeout + Duration::from_secs(5);
        let wait = async {
            loop {
                if self.core.is_terminated() {
                    return Err(match self.core.logged_out() {
                        Some(reason) => Error::Unauthorized {
                            message: Some(reason),
                            code: None,
                        },
                        None => Error::Protocol("session stopped".into()),
                    });
                }
                if self.core.registry.settled(ids) {
                    return Ok(());
                }
                tokio::select! {
                    changed = changes.changed() => if changed.is_err() {
                        return Err(Error::Protocol("session stopped".into()));
                    },
                    _ = shutdown.wait_for(|s| *s) => {}
                }
            }
        };
        tokio::time::timeout(limit, wait)
            .await
            .map_err(|_| Error::Timeout("stream subscriptions"))?
    }

    pub fn rest(&self) -> &RestClient {
        &self.core.rest
    }

    pub fn server(&self) -> &ServerUrl {
        self.core.rest.server()
    }

    pub fn user_id(&self) -> &str {
        &self.core.credentials.user_id
    }

    /// `livechat/agent.status` answered `status`: the cached user takes it.
    pub fn note_agent_status(&self, status: crate::models::AgentStatus) {
        self.core.update_me(|me| me.status_livechat = Some(status));
    }

    /// The current user: fetched at the first login (none until a repeated
    /// `/me` when that one was refused for asking too often:
    /// [`SessionEvent::ReadyWithoutUser`]), then kept current from
    /// `/me` re-reads (after `userData` hints, reconnects, and changes of the
    /// user's own roles or name) and `Users:NameChanged` (username and name).
    pub fn me(&self) -> Option<User> {
        self.core
            .me
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Streams currently down (retried in the background), as in
    /// [`SessionEvent::Degraded`].
    pub fn degraded_streams(&self) -> Vec<String> {
        self.core.registry.down(None)
    }

    /// Calls a DDP method on the session's connection.
    pub async fn call(&self, method: &str, params: Vec<Value>) -> Result<Value> {
        self.ddp.call(method, params).await.map_err(map_call_error)
    }

    /// Sets this connection's own status ([`ConnectionPresence`]).
    pub async fn set_connection_presence(&self, presence: ConnectionPresence) -> Result<()> {
        self.call(presence.method(), Vec::new()).await.map(drop)
    }

    /// DDP `readMessages`: marks room `rid` read like `subscriptions.read`
    /// (`read_threads`: its unread threads too), but rate limited per
    /// connection and method (10 / 10 s by default) instead of per IP and
    /// route (REST: 10 / 60 s).
    pub async fn read_messages(&self, rid: &str, read_threads: bool) -> Result<()> {
        self.call(
            "readMessages",
            vec![Value::from(rid), Value::from(read_threads)],
        )
        .await
        .map(|_| ())
    }

    /// DDP `readThreads`: marks thread `tmid` read (REST `chat.readThread`).
    pub async fn read_thread_method(&self, tmid: &str) -> Result<()> {
        self.call("readThreads", vec![Value::from(tmid)])
            .await
            .map(|_| ())
    }

    pub fn connection_state(&self) -> ConnectionState {
        if self.core.is_terminated() {
            return ConnectionState::Closed;
        }
        ConnectionState::from(&self.ddp.state())
    }

    /// Raw DDP connection state changes (ends with `Closed` when the session closes).
    pub fn watch_connection(&self) -> watch::Receiver<meteor_ddp::ConnectionState> {
        self.ddp.watch_state()
    }

    /// The server's id of the live DDP connection (the `session` of the
    /// `connected` frame; `force_logout` and `Sessions` records use it).
    pub fn ddp_session_id(&self) -> Option<String> {
        match self.ddp.state() {
            meteor_ddp::ConnectionState::Connected { session } => Some(session),
            _ => None,
        }
    }

    /// The addresses of the last realtime connection (they stay after its loss).
    pub fn link(&self) -> Option<Link> {
        self.ddp.link()
    }

    /// Drops the current connection (or skips the backoff delay) and reconnects.
    /// Whoever asks doubts the network path, so the REST client gets new
    /// connections too ([`RestClient::renew`]).
    pub fn reconnect_now(&self) {
        if !self.core.is_terminated() {
            self.core.rest.renew();
            self.ddp.reconnect_now();
        }
    }

    /// Subscribes the per-room events (deletes, typing, read receipts, video
    /// conferences, imports) of `rid`; they arrive on the session's event stream
    /// until the returned guard is dropped. New and edited messages need no watch:
    /// they come through `__my_messages__` for every accessible room (with
    /// `room_participant: false` for public channels the user has not joined).
    ///
    /// Read marks and key requests are asked only while the server has read
    /// receipts and encryption on ([`NOTIFY_ROOM_EVENTS`]); the watch follows
    /// the settings.
    ///
    /// Fails if none of the room streams could be subscribed. If only some
    /// failed, or all of them only for the server's rate limit
    /// (`too-many-requests`), the watch is returned, [`RoomWatch::missing`]
    /// lists them, and they are retried in the background (also reported
    /// through `Degraded`, with a `Resync` once they are back).
    /// Watching a room twice is fine: the server-side subscriptions are shared
    /// and each event is delivered once.
    pub async fn watch_room(&self, rid: &str) -> Result<RoomWatch> {
        if rid.is_empty() || rid.contains('/') {
            return Err(Error::Protocol(format!("invalid room id {rid:?}")));
        }
        let (stop, stop_rx) = watch::channel(());
        let ids: Vec<u64> = room_subscriptions(rid, self.options.legacy_typing)
            .into_iter()
            .map(|(stream, event)| {
                let spec = StreamSpec {
                    stream,
                    needs: event
                        .rsplit_once('/')
                        .and_then(|(_, e)| room_need(e))
                        .map(|need| (need, self.core.needs.subscribe())),
                    event,
                    optional: false,
                };
                self.spawn_supervisor(spec, Some(stop_rx.clone()))
            })
            .collect();
        let watch = RoomWatch {
            rid: rid.to_owned(),
            ids,
            registry: Arc::clone(&self.core.registry),
            _stop: stop,
        };
        // Offline (or going offline meanwhile): the streams subscribe once the
        // connection is back; until then they are listed by `missing()`.
        let mut conn = self.ddp.watch_state();
        let offline = async {
            let _ = conn.wait_for(|s| !s.is_connected()).await;
        };
        tokio::select! {
            r = self.wait_settled(&watch.ids) => r?,
            () = offline => {
                self.core.registry.commit(&watch.ids);
                return Ok(watch);
            }
        }
        if let Some(failure) = self.core.registry.watch_failure(&watch.ids) {
            return Err(stream_error(Some(failure)));
        }
        let down = self.core.registry.down(Some(&watch.ids));
        if !down.is_empty() {
            tracing::warn!(rid, missing = ?down, "some room streams unavailable; retrying");
        }
        self.core.registry.commit(&watch.ids);
        Ok(watch)
    }

    /// Broadcasts the user's activity in a room (or thread `tmid`), as the web
    /// client does: `["user-typing"]` while typing, an empty list to stop. The web
    /// client repeats an ongoing activity every 5 s; receivers expire it after 15 s.
    ///
    /// The server relays the publish only if the sender identity matches the user
    /// (the real name when `UI_Use_Real_Name` is on, else the username); the
    /// session tracks both. A mismatch is dropped silently by the server: the
    /// call still returns `Ok`.
    pub async fn set_user_activity(
        &self,
        rid: &str,
        tmid: Option<&str>,
        activities: &[&str],
    ) -> Result<()> {
        let me = self.me();
        let real_name = self.core.use_real_name.load(Ordering::Acquire);
        let identity = match me.as_ref().map(|me| activity_identity(me, real_name)) {
            Some(Identity::Send(identity)) => identity,
            Some(Identity::Cut) => {
                tracing::debug!("user activity not sent: the own identity was cut");
                return Ok(());
            }
            Some(Identity::Missing) | None => {
                return Err(Error::Protocol("user has no username".into()));
            }
        };
        let extras = match tmid {
            Some(tmid) => json!({ "tmid": tmid }),
            None => json!({}),
        };
        self.call(
            "stream-notify-room",
            vec![
                json!(format!("{rid}/user-activity")),
                json!(identity),
                json!(activities),
                extras,
            ],
        )
        .await
        .map(drop)
    }

    /// Publishes a direct-call signal to `target_uid`
    /// (`stream-notify-user ["{target}/video-conference", {action, params:{callId, uid: me, rid}}]`).
    /// The server relays it only when both users can access `rid` and the call
    /// is live (docs/teams-videoconf.md §7.5); a refused relay is not an error.
    pub async fn notify_video_conference(
        &self,
        target_uid: &str,
        action: crate::models::VideoConfAction,
        call_id: &str,
        rid: &str,
    ) -> Result<()> {
        if target_uid.is_empty() || target_uid.contains('/') {
            return Err(Error::Protocol(format!("invalid user id {target_uid:?}")));
        }
        let signal = crate::models::VideoConfSignal {
            action,
            call_id: call_id.to_owned(),
            uid: self.user_id().to_owned(),
            rid: rid.to_owned(),
        };
        self.call(
            "stream-notify-user",
            vec![
                json!(format!("{target_uid}/video-conference")),
                signal.to_value(),
            ],
        )
        .await
        .map(drop)
    }

    /// Closes the connection, then invalidates the token on the server. The event
    /// stream ends either way.
    pub async fn logout(&self) -> Result<()> {
        self.close().await;
        self.core.rest.logout().await
    }

    /// Closes the connection and ends the event stream (`Connection(Closed)` is
    /// the last event).
    pub async fn close(&self) {
        self.core
            .terminate(Some(SessionEvent::Connection(ConnectionState::Closed)));
        self.ddp.close().await;
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.core
            .terminate(Some(SessionEvent::Connection(ConnectionState::Closed)));
    }
}

/// Keeps the per-room subscriptions of [`Session::watch_room`] alive; dropping it
/// unsubscribes.
#[derive(Debug)]
pub struct RoomWatch {
    rid: String,
    ids: Vec<u64>,
    registry: Arc<Registry>,
    _stop: watch::Sender<()>,
}

impl std::fmt::Debug for Registry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Registry").finish_non_exhaustive()
    }
}

impl RoomWatch {
    pub fn rid(&self) -> &str {
        &self.rid
    }

    /// Room streams that are not currently subscribed: refused or stopped by the
    /// server (retried), or waiting for the connection.
    pub fn missing(&self) -> Vec<String> {
        self.registry.not_ready(&self.ids)
    }
}

impl Drop for RoomWatch {
    fn drop(&mut self) {
        self.registry.remove(&self.ids);
    }
}

fn map_connect_error(e: ConnectError) -> Error {
    match e {
        ConnectError::Hook(h) if h.is_fatal() => Error::Unauthorized {
            code: h.server_error().map(|e| e.code()),
            message: Some(h.message().to_owned()),
        },
        ConnectError::Hook(h) => match h.server_error() {
            Some(e) => Error::from_method_error(meteor_to_method_error(e)),
            None => Error::Protocol(format!("login failed: {h}")),
        },
        ConnectError::InvalidUrl(u) => Error::Url(u),
        ConnectError::Io(e) => Error::Io(e),
        ConnectError::Proxy(failure) => Error::Proxy(failure),
        ConnectError::WebSocket(e) => map_ws_error(*e),
        ConnectError::Timeout => Error::Timeout("DDP connect"),
        ConnectError::Lost(reason) => Error::Io(std::io::Error::new(
            std::io::ErrorKind::ConnectionAborted,
            reason,
        )),
        ConnectError::Handshake(v) => Error::Protocol(format!(
            "server rejected the DDP handshake (suggested version {v:?})"
        )),
        ConnectError::Closed => Error::Protocol("session closed while connecting".into()),
    }
}

fn map_ws_error(e: tokio_tungstenite::tungstenite::Error) -> Error {
    use tokio_tungstenite::tungstenite::Error as W;
    use tokio_tungstenite::tungstenite::error::{ProtocolError, TlsError};
    match e {
        W::Io(e) => Error::Io(e),
        W::Tls(TlsError::Rustls(e)) => match *e {
            rustls::Error::InvalidCertificate(c) => Error::Certificate {
                host: None,
                reason: format!("{c:?}"),
            },
            other => Error::Tls(other.to_string().into()),
        },
        W::Tls(t) => Error::Tls(t.to_string().into()),
        W::Http(response) => Error::Status {
            status: response.status().as_u16(),
            body: String::new(),
        },
        // The peer closed the connection before or during the handshake: a
        // network failure, not an answer.
        e @ (W::ConnectionClosed
        | W::AlreadyClosed
        | W::Protocol(
            ProtocolError::HandshakeIncomplete | ProtocolError::ResetWithoutClosingHandshake,
        )) => Error::Io(std::io::Error::new(
            std::io::ErrorKind::ConnectionAborted,
            format!("websocket: {e}"),
        )),
        other => Error::Protocol(format!("websocket: {other}")),
    }
}

fn meteor_to_method_error(e: &meteor_ddp::MeteorError) -> MethodError {
    MethodError {
        error: Some(e.error.clone()),
        reason: e.reason.clone(),
        message: e.message.clone(),
        error_type: e.error_type.clone(),
        details: e.details.clone(),
    }
}

fn map_call_error(e: CallError) -> Error {
    match e {
        CallError::Server(e) => Error::from_method_error(meteor_to_method_error(&e)),
        CallError::Disconnected => Error::Io(std::io::Error::new(
            std::io::ErrorKind::ConnectionAborted,
            "connection lost before the method result arrived",
        )),
        CallError::Timeout => Error::Timeout("DDP method call"),
        CallError::Closed => Error::Protocol("session closed".into()),
        CallError::TooLarge => Error::Refused,
    }
}

/// `Users:NameChanged` of the own user, applied to the cached `me` as the
/// gate would on a `/me` reload: an over-long username clears the username
/// (never keeps the old one, which another user may take), a cut name sets
/// `name_cut`, and a value that fits clears its mark again.
fn apply_rename(
    me: &mut User,
    username: Option<&str>,
    username_over: bool,
    name: Option<&str>,
    name_cut: bool,
) {
    if username_over {
        me.username = None;
        me.bounded.username_over = true;
    } else if let Some(u) = username {
        me.username = Some(u.to_owned());
        me.bounded.username_over = false;
    }
    if let Some(n) = name {
        me.name = Some(n.to_owned());
        me.bounded.name_cut = name_cut;
    }
}

/// What [`Session::set_user_activity`] sends as the own identity.
#[derive(Debug, PartialEq, Eq)]
enum Identity {
    Send(String),
    /// The identity the server compares with was cut: nothing is sent (the
    /// server would drop it).
    Cut,
    Missing,
}

/// The real name when `UI_Use_Real_Name` is on (the username when there is
/// none), else the username; [`Identity::Cut`] when the one it would send
/// was cut by the gate (`name_cut` with real names, a username over its
/// bound, which reads as none).
fn activity_identity(me: &User, real_name: bool) -> Identity {
    if real_name && me.bounded.name_cut {
        return Identity::Cut;
    }
    let name = me.name.as_ref().filter(|_| real_name);
    match name.or(me.username.as_ref()) {
        Some(identity) => Identity::Send(identity.clone()),
        None if me.bounded.username_over => Identity::Cut,
        None => Identity::Missing,
    }
}

#[cfg(test)]
mod identity_tests {
    use super::*;
    use crate::bound::Marks as _;

    fn me() -> User {
        User {
            id: "u1".into(),
            username: Some("alice".into()),
            name: Some("Alice".into()),
            ..Default::default()
        }
    }

    /// A rename applies what the gate would make of it on a `/me` reload: an
    /// over-long username clears the username, a cut name sets its mark,
    /// and a rename that fits clears the marks again.
    #[test]
    fn observe_applies_cut_rename() {
        let mut m = me();
        apply_rename(&mut m, None, true, Some("Al…"), true);
        assert_eq!(m.username, None);
        assert!(m.bounded.username_over);
        assert_eq!(m.name.as_deref(), Some("Al…"));
        assert!(m.bounded.name_cut);
        apply_rename(&mut m, Some("bob"), false, Some("Bob"), false);
        assert_eq!(m.username.as_deref(), Some("bob"));
        assert_eq!(m.name.as_deref(), Some("Bob"));
        assert!(m.bounded.is_empty());
        // Absent fields keep what was there.
        apply_rename(&mut m, None, false, None, false);
        assert_eq!(
            (m.username.as_deref(), m.name.as_deref()),
            (Some("bob"), Some("Bob"))
        );
    }

    #[test]
    fn set_user_activity_cut_identity_sends_nothing() {
        let mut m = me();
        assert_eq!(activity_identity(&m, true), Identity::Send("Alice".into()));
        assert_eq!(activity_identity(&m, false), Identity::Send("alice".into()));
        m.bounded.name_cut = true;
        assert_eq!(activity_identity(&m, true), Identity::Cut);
        assert_eq!(activity_identity(&m, false), Identity::Send("alice".into()));
        let mut m = me();
        m.username = None;
        m.bounded.username_over = true;
        assert_eq!(activity_identity(&m, false), Identity::Cut);
        m.name = None;
        assert_eq!(activity_identity(&m, true), Identity::Cut);
        m.bounded.username_over = false;
        assert_eq!(activity_identity(&m, false), Identity::Missing);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod end_tests {
    use super::*;

    fn core(early_me: Option<oneshot::Receiver<Result<User>>>) -> Core {
        let tls = crate::tls::TlsConfig::new().build().unwrap();
        let server = ServerUrl::parse("https://chat.example.com").unwrap();
        let rest = RestClient::new(server, &tls).unwrap();
        let credentials = Credentials::new("u", "t");
        rest.set_credentials(Some(credentials.clone()));
        Core {
            credentials,
            rest,
            me: RwLock::new(None),
            me_asked: Mutex::new(None),
            early_me: Mutex::new(early_me),
            me_due: Mutex::new(None),
            use_real_name: AtomicBool::new(false),
            needs: watch::channel(RoomNeeds {
                read_receipts: true,
                encryption: true,
            })
            .0,
            ctl: mpsc::unbounded_channel().0,
            shutdown: watch::channel(false).0,
            first_done: AtomicBool::new(false),
            logged_out: Mutex::new(None),
            registry: Arc::new(Registry::new()),
            me_refresh: Mutex::new(MeRefresh::default()),
            settings_reads: settings_reads::SettingsReads::default(),
            me_wake: Arc::new(tokio::sync::Notify::new()),
            token_refused_interval: Duration::ZERO,
        }
    }

    /// The login of a start that was given up asks nothing.
    #[tokio::test]
    async fn a_login_after_the_start_is_gone_asks_nothing() {
        let (tx, rx) = oneshot::channel();
        drop(tx);
        let e = core(Some(rx)).first_me().await.unwrap_err();
        assert!(matches!(e, Error::Protocol(_)), "{e}");
    }

    /// The end of a session ends the waits of its client's downloads.
    #[test]
    fn the_end_of_a_session_ends_the_waits_for_an_answer() {
        let core = core(None);
        let rest = core.rest.clone();
        assert!(rest.expects_answers());
        core.terminate(None);
        assert!(!rest.expects_answers());
    }
}

#[cfg(test)]
mod me_retry_tests {
    use super::*;

    #[test]
    fn me_re_read_retries_back_off() {
        let net = crate::Error::Timeout("me");
        assert_eq!(me_retry_delay(&net, 1, 0.0), Some(Duration::from_secs(2)));
        assert_eq!(me_retry_delay(&net, 3, 0.0), Some(Duration::from_secs(8)));
        assert_eq!(
            me_retry_delay(&net, ME_REFRESH_RETRIES, 0.0),
            Some(Duration::from_secs(60))
        );
        assert_eq!(me_retry_delay(&net, ME_REFRESH_RETRIES + 1, 0.0), None);
        let limited = crate::Error::RateLimited {
            retry_after: Some(Duration::from_secs(40)),
            message: None,
        };
        let secs = |s| Some(Duration::from_secs(s));
        assert_eq!(me_retry_delay(&limited, 1, 0.0), secs(40));
        // The spread comes on top, also of the longest wait.
        assert_eq!(me_retry_delay(&limited, 1, 1.0), secs(43));
        assert_eq!(me_retry_delay(&net, 1, 1.0), secs(3));
        assert_eq!(me_retry_delay(&net, ME_REFRESH_RETRIES, 1.0), secs(63));
        // A gateway's 401 is a failure like the others.
        let page = crate::Error::Unauthorized {
            message: None,
            code: None,
        };
        assert_eq!(me_retry_delay(&page, 1, 0.0), secs(2));
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod ws_error_tests {
    use super::*;
    use tokio_tungstenite::tungstenite::Error as W;
    use tokio_tungstenite::tungstenite::error::ProtocolError;

    /// A connection closed during the handshake is a network failure; the
    /// handshake answered with a status keeps it.
    #[test]
    fn closed_handshake_is_a_network_failure() {
        for e in [
            W::ConnectionClosed,
            W::AlreadyClosed,
            W::Protocol(ProtocolError::HandshakeIncomplete),
            W::Protocol(ProtocolError::ResetWithoutClosingHandshake),
        ] {
            let mapped = map_ws_error(e);
            assert!(
                matches!(&mapped, Error::Io(io) if io.kind() == std::io::ErrorKind::ConnectionAborted),
                "{mapped:?}"
            );
            assert_eq!(
                crate::ConnectFailure::of(&mapped).kind,
                crate::ConnectFailureKind::Network
            );
        }
        let response = tokio_tungstenite::tungstenite::http::Response::builder()
            .status(404)
            .body(None)
            .unwrap();
        assert!(matches!(
            map_ws_error(W::Http(Box::new(response))),
            Error::Status { status: 404, .. }
        ));
        assert!(matches!(
            map_ws_error(W::Protocol(ProtocolError::WrongHttpMethod)),
            Error::Protocol(_)
        ));
    }
}
