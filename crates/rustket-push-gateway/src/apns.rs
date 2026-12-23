//! Sending to Apple (APNs over HTTP/2 with a signed token), one [`Apple`] for each of its
//! two environments: the JWT, the connection and its gate, the pause after a refused key,
//! and the device tokens Apple does not know.

use std::num::NonZeroUsize;
use std::pin::pin;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use aws_lc_rs::rand::{SecureRandom, SystemRandom};
use aws_lc_rs::signature::EcdsaKeyPair;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use lru::LruCache;
use reqwest::header::HeaderValue;
use serde_json::json;
use tokio::sync::Notify;
use tokio::time::Instant;

use crate::breaker::Breaker;
use crate::cache::TokenHash;
use crate::clock::Clock;
use crate::config::{ApnsConfig, ApnsKey};
use crate::decision::{ApnsEnv, AppleOutcome, AppleReason, apple_outcome};
use crate::limits::{
    APPLE_BODY_TIME, APPLE_JWT_MAX_SECS, APPLE_JWT_MIN_SECS, APPLE_JWT_RENEW_SECS,
    APPLE_REFUSED_PAUSE_SECS, APPLE_REPORT_SECS, CLOCK_JUMP_PAUSE_SECS, CLOCK_JUMP_SECS, Limits,
    MAX_APPLE_BODY, MAX_DEVICE_TOKEN, RETRY_MIN_LEFT, RETRY_MIN_LEFT_UNCONNECTED, WRONG_TOKEN_SECS,
    WRONG_TOKENS,
};
use crate::net::{ClientBuildError, Heard, budget, http2_client, read_capped, spread};
use crate::totals::Throttle;

use self::message::Push;

pub mod message;

/// The payload of [`Apple::check`].
const CHECK_PAYLOAD: &[u8] = br#"{"aps":{"alert":"test"}}"#;

/// Signs Apple's provider tokens.
struct Signer {
    team_id: String,
    key_id: String,
    key: Arc<EcdsaKeyPair>,
}

impl Signer {
    fn sign(&self, now: u64) -> Option<String> {
        let header = json!({"alg": "ES256", "kid": self.key_id});
        let claims = json!({"iss": self.team_id, "iat": now});
        let mut jwt = URL_SAFE_NO_PAD.encode(header.to_string());
        jwt.push('.');
        jwt.push_str(&URL_SAFE_NO_PAD.encode(claims.to_string()));
        let sig = self.key.sign(&SystemRandom::new(), jwt.as_bytes()).ok()?;
        jwt.push('.');
        jwt.push_str(&URL_SAFE_NO_PAD.encode(sig.as_ref()));
        Some(jwt)
    }
}

/// A signed token, with both clocks at its making.
struct Jwt {
    /// `bearer <jwt>`, marked as sensitive.
    header: HeaderValue,
    serial: u64,
    wall: u64,
    mono: u64,
}

impl Jwt {
    fn steady_age(&self, mono: u64) -> u64 {
        mono.saturating_sub(self.mono)
    }

    fn age(&self, wall: u64, mono: u64) -> u64 {
        self.steady_age(mono).max(wall.saturating_sub(self.wall))
    }

    /// Whether the two clocks have moved apart since: the wall clock was set, or the
    /// machine was paused (the steady clock stands still then).
    fn clock_jumped(&self, wall: u64, mono: u64) -> bool {
        let by_wall = i128::from(wall) - i128::from(self.wall);
        let drift = by_wall - i128::from(self.steady_age(mono));
        drift.unsigned_abs() > u128::from(CLOCK_JUMP_SECS)
    }
}

/// What all requests to one environment share.
///
/// The gate: Apple allows a new connection one request until it has seen a valid JWT, so
/// one goes ahead and the others wait until it was answered. A failure of the connection
/// closes the gate again.
struct Link {
    http: reqwest::Client,
    /// Counts the clients.
    client: u64,
    /// Counts the closings of the gate. What a request reports counts only for the epoch
    /// it was sent in.
    epoch: u64,
    open: bool,
    /// One request is ahead at the closed gate.
    led: bool,
    jwt: Option<Jwt>,
    jwts: u64,
    /// When a jump of the clock last made everything anew.
    jumped: Option<u64>,
    /// Apple refused the key or the topic: not asked before this time.
    paused_until: Option<u64>,
}

impl Link {
    fn close(&mut self) {
        self.open = false;
        self.led = false;
        self.epoch += 1;
    }
}

/// The right to make one request, and what it needs for it.
struct Ticket<'a> {
    apple: &'a Apple,
    http: reqwest::Client,
    auth: HeaderValue,
    client: u64,
    epoch: u64,
    jwt: u64,
    /// The JWT may be replaced on this connection.
    replaceable: bool,
    leads: bool,
}

impl Drop for Ticket<'_> {
    /// Also when the request is given up: the next one goes ahead.
    fn drop(&mut self) {
        if !self.leads {
            return;
        }
        let mut link = self.apple.lock();
        if link.epoch == self.epoch {
            link.led = false;
        }
        drop(link);
        self.apple.changed.notify_waiters();
    }
}

enum NoTicket {
    Paused,
    Signing,
    Timeout,
}

/// Why a second try can help.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Again {
    AtOnce,
    AfterAWait,
}

/// One attempt: Apple's status (0 without an answer) and reason, and what follows.
struct Attempt {
    outcome: AppleOutcome,
    status: u16,
    reason: AppleReason,
    heard: Heard,
    again: Option<Again>,
}

impl Attempt {
    fn unheard(outcome: AppleOutcome, heard: Heard) -> Self {
        Self {
            outcome,
            status: 0,
            reason: AppleReason::None,
            heard,
            again: None,
        }
    }
}

#[derive(Default)]
struct Reports {
    refused: Throttle,
    forbidden: Throttle,
    wrong_token: Throttle,
}

/// What [`Apple::check`] found out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckReport {
    /// Apple takes the key for this app.
    Taken,
    /// With Apple's reason and what it means.
    Refused(&'static str, &'static str),
    /// With the kind of failure.
    Unknown(&'static str),
}

/// One environment of Apple.
pub struct Apple {
    env: ApnsEnv,
    peer: &'static str,
    base: String,
    topic: String,
    signer: Signer,
    clock: Arc<dyn Clock>,
    connect_timeout: Duration,
    margin: Duration,
    retry_wait: (Duration, Duration),
    try_time: Duration,
    link: Mutex<Link>,
    /// The gate, the pause or the JWT has changed.
    changed: Notify,
    breaker: Breaker,
    /// Device tokens Apple does not know here, with the end of the memory. Looked up
    /// without touching the order: the oldest leaves first.
    wrong: Mutex<LruCache<TokenHash, u64>>,
    reports: Mutex<Reports>,
}

impl Apple {
    pub fn new(
        env: ApnsEnv,
        config: &ApnsConfig,
        key: &ApnsKey,
        limits: &Limits,
        clock: Arc<dyn Clock>,
    ) -> Result<Self, ClientBuildError> {
        let peer = match env {
            ApnsEnv::Production => "Apple (production)",
            ApnsEnv::Sandbox => "Apple (sandbox)",
        };
        Ok(Self {
            env,
            peer,
            base: key.api_base.clone(),
            topic: config.topic.clone(),
            signer: Signer {
                team_id: config.team_id.clone(),
                key_id: key.key_id.clone(),
                key: key.key.clone(),
            },
            connect_timeout: limits.connect_timeout,
            margin: limits.outbound_margin,
            retry_wait: limits.retry_wait,
            try_time: limits.apple_try,
            link: Mutex::new(Link {
                http: http2_client(limits.connect_timeout)?,
                client: 0,
                epoch: 0,
                open: false,
                led: false,
                jwt: None,
                jwts: 0,
                jumped: None,
                paused_until: None,
            }),
            changed: Notify::new(),
            breaker: Breaker::new(peer, clock.clone()),
            wrong: Mutex::new(LruCache::new(
                NonZeroUsize::new(WRONG_TOKENS).unwrap_or(NonZeroUsize::MIN),
            )),
            reports: Mutex::new(Reports::default()),
            clock,
        })
    }

    /// Whether this can be a device token: it becomes a part of the address.
    pub fn is_device_token(token: &str) -> bool {
        (1..=MAX_DEVICE_TOKEN).contains(&token.len())
            && token.bytes().all(|b| b.is_ascii_hexdigit())
    }

    /// Sends one push, with one second try at most. `urgent`: asked even while the
    /// breaker is open. `short_hash` names the token in the log.
    pub async fn send(
        &self,
        token: &str,
        hash: &TokenHash,
        short_hash: &str,
        push: &Push,
        urgent: bool,
        deadline: Instant,
    ) -> AppleOutcome {
        if !Self::is_device_token(token) {
            tracing::warn!(token = %short_hash, "not a device token of Apple's; not sent");
            return AppleOutcome::BadRequest;
        }
        if self.is_wrong(hash) {
            return AppleOutcome::WrongToken;
        }
        let last = self.post(token, push, urgent, deadline).await;
        if last.outcome == AppleOutcome::WrongToken {
            let until = self.clock.mono().saturating_add(WRONG_TOKEN_SECS);
            let mut wrong = self.wrong.lock().unwrap_or_else(|p| p.into_inner());
            wrong.put(*hash, until);
        }
        self.report(&last, short_hash);
        last.outcome
    }

    /// Asks Apple about the key with an invented device token. Nothing is logged.
    pub async fn check(&self, deadline: Instant) -> CheckReport {
        let mut invented = [0u8; 32];
        if SystemRandom::new().fill(&mut invented).is_err() {
            return CheckReport::Unknown("no randomness");
        }
        let token: String = invented.iter().map(|b| format!("{b:02x}")).collect();
        let push = Push {
            payload: CHECK_PAYLOAD.to_vec(),
            collapse_id: "check".to_string(),
            // Not kept by Apple.
            expiration: 0,
        };
        let last = self.post(&token, &push, true, deadline).await;
        match last.outcome {
            AppleOutcome::Sent | AppleOutcome::Gone | AppleOutcome::WrongToken => {
                CheckReport::Taken
            }
            AppleOutcome::Refused => {
                CheckReport::Refused(last.reason.as_str(), refusal_meaning(last.reason))
            }
            AppleOutcome::BadRequest if last.status == 403 => {
                CheckReport::Refused(last.reason.as_str(), refusal_meaning(last.reason))
            }
            AppleOutcome::Network => CheckReport::Unknown("no connection"),
            AppleOutcome::Timeout => CheckReport::Unknown("no answer in time"),
            AppleOutcome::Busy => CheckReport::Unknown("Apple is busy"),
            AppleOutcome::BadRequest | AppleOutcome::Unclear | AppleOutcome::Paused => {
                CheckReport::Unknown("an answer without a meaning for this")
            }
        }
    }

    async fn post(&self, token: &str, push: &Push, urgent: bool, deadline: Instant) -> Attempt {
        let Some(pass) = self.breaker.enter(urgent) else {
            return Attempt::unheard(AppleOutcome::Paused, Heard::NotAsked);
        };
        let mut last = self.attempt(token, push, true, deadline).await;
        let min_left = if last.heard == Heard::Unconnected {
            RETRY_MIN_LEFT_UNCONNECTED
        } else {
            RETRY_MIN_LEFT
        };
        if let Some(how) = last.again
            && deadline.saturating_duration_since(Instant::now()) >= min_left
        {
            if how == Again::AfterAWait {
                tokio::time::sleep(spread(self.retry_wait)).await;
            }
            let heard = last.heard;
            last = self.attempt(token, push, false, deadline).await;
            last.heard = last.heard.max(heard);
        }
        match last.heard {
            Heard::Answer => pass.answered(),
            Heard::Unconnected | Heard::Silence => pass.failed(),
            Heard::NotAsked => drop(pass),
        }
        last
    }

    async fn attempt(&self, token: &str, push: &Push, first: bool, deadline: Instant) -> Attempt {
        let until = deadline
            .checked_sub(self.margin)
            .unwrap_or_else(Instant::now);
        let ticket = match self.ticket(until).await {
            Ok(t) => t,
            Err(NoTicket::Paused) => {
                return Attempt::unheard(AppleOutcome::Paused, Heard::NotAsked);
            }
            Err(NoTicket::Signing) => {
                tracing::error!(environment = self.env.as_str(), "cannot sign for Apple");
                return Attempt::unheard(AppleOutcome::Unclear, Heard::NotAsked);
            }
            // Those ahead got no answer for as long.
            Err(NoTicket::Timeout) => {
                return Attempt::unheard(AppleOutcome::Timeout, Heard::Silence);
            }
        };
        let Some(left) = budget(deadline, self.margin) else {
            return Attempt::unheard(AppleOutcome::Timeout, Heard::NotAsked);
        };
        // The first leaves time for a second; the one ahead does not hold the others up.
        let time = if first || ticket.leads {
            left.min(self.try_time)
        } else {
            left
        };
        // The address holds the token, and an error of reqwest's the address: none is
        // ever printed.
        let sent = ticket
            .http
            .post(format!("{}/3/device/{token}", self.base))
            .timeout(time)
            .header("authorization", ticket.auth.clone())
            .header("apns-topic", &self.topic)
            .header("apns-push-type", "alert")
            .header("apns-priority", "10")
            .header("apns-expiration", push.expiration)
            .header("apns-collapse-id", &push.collapse_id)
            .body(push.payload.clone())
            .send()
            .await;
        let mut resp = match sent {
            Ok(r) => r,
            Err(e) => return self.no_answer(&ticket, time, &e),
        };
        let status = resp.status().as_u16();
        let reason = if status == 200 {
            AppleReason::None
        } else {
            // The others at the gate wait for this too.
            let read = read_capped(&mut resp, MAX_APPLE_BODY);
            match tokio::time::timeout(APPLE_BODY_TIME, read).await {
                Ok(Ok((body, false))) => AppleReason::of(&body),
                // The status stands, the reason is unknown.
                Ok(Ok((_, true)) | Err(_)) | Err(_) => AppleReason::None,
            }
        };
        let (outcome, again) = self.heard(&ticket, status, reason);
        Attempt {
            outcome,
            status,
            reason,
            heard: Heard::Answer,
            again,
        }
    }

    /// Waits at the gate; within `until`.
    async fn ticket(&self, until: Instant) -> Result<Ticket<'_>, NoTicket> {
        loop {
            let mut changed = pin!(self.changed.notified());
            // Before the look at the gate, so that no change is missed.
            changed.as_mut().enable();
            if let Some(t) = self.try_ticket()? {
                return Ok(t);
            }
            if tokio::time::timeout_at(until, changed).await.is_err() {
                return Err(NoTicket::Timeout);
            }
        }
    }

    fn try_ticket(&self) -> Result<Option<Ticket<'_>>, NoTicket> {
        let (wall, mono) = (self.clock.now(), self.clock.mono());
        let mut guard = self.lock();
        let link = &mut *guard;
        if link
            .jwt
            .as_ref()
            .is_some_and(|j| j.clock_jumped(wall, mono))
            && link
                .jumped
                .is_none_or(|t| mono >= t.saturating_add(CLOCK_JUMP_PAUSE_SECS))
        {
            tracing::info!(
                environment = self.env.as_str(),
                "the clock was set or the machine was paused; signing anew for Apple"
            );
            link.jumped = Some(mono);
            link.jwt = None;
            // Whatever Apple refused may have been the old time.
            link.paused_until = None;
            self.renew_client(link);
        }
        if link.paused_until.is_some_and(|t| mono < t) {
            return Err(NoTicket::Paused);
        }
        if link.jwt.as_ref().is_some_and(|j| {
            j.age(wall, mono) >= APPLE_JWT_RENEW_SECS && j.steady_age(mono) >= APPLE_JWT_MIN_SECS
        }) {
            link.jwt = None;
        }
        if link.jwt.is_none() {
            let signed = self.signer.sign(wall).ok_or(NoTicket::Signing)?;
            let mut header =
                HeaderValue::try_from(format!("bearer {signed}")).map_err(|_| NoTicket::Signing)?;
            header.set_sensitive(true);
            link.jwts += 1;
            link.jwt = Some(Jwt {
                header,
                serial: link.jwts,
                wall,
                mono,
            });
        }
        let Some(jwt) = &link.jwt else {
            return Err(NoTicket::Signing);
        };
        if jwt.age(wall, mono) >= APPLE_JWT_MAX_SECS {
            // Only between two jumps of the clock.
            return Err(NoTicket::Paused);
        }
        if !link.open && link.led {
            return Ok(None);
        }
        let leads = !link.open;
        link.led = leads;
        Ok(Some(Ticket {
            apple: self,
            http: link.http.clone(),
            auth: jwt.header.clone(),
            client: link.client,
            epoch: link.epoch,
            jwt: jwt.serial,
            replaceable: jwt.steady_age(mono) >= APPLE_JWT_MIN_SECS,
            leads,
        }))
    }

    /// A new client, and with it a new connection. Requests in work end on the old one.
    fn renew_client(&self, link: &mut Link) {
        // It was built once with the same settings; should it fail now, the old one stays.
        if let Ok(http) = http2_client(self.connect_timeout) {
            link.http = http;
        }
        link.client += 1;
        link.close();
        self.changed.notify_waiters();
    }

    /// What an answer means, and what it changes for the other requests.
    fn heard(
        &self,
        ticket: &Ticket<'_>,
        status: u16,
        reason: AppleReason,
    ) -> (AppleOutcome, Option<Again>) {
        let mono = self.clock.mono();
        let outcome = apple_outcome(status, reason);
        let mut link = self.lock();
        let same_client = link.client == ticket.client;
        let same_epoch = link.epoch == ticket.epoch;
        let same_jwt = link.jwt.as_ref().is_some_and(|j| j.serial == ticket.jwt);
        let again = if status == 403 && reason == AppleReason::Known("ExpiredProviderToken") {
            if !same_jwt {
                // Another request has seen to it.
                Some(Again::AtOnce)
            } else if ticket.replaceable {
                link.jwt = None;
                Some(Again::AtOnce)
            } else {
                None
            }
        } else if status == 400 && reason == AppleReason::Known("IdleTimeout") {
            if same_client {
                self.renew_client(&mut link);
            }
            Some(Again::AtOnce)
        } else {
            None
        };
        if outcome == AppleOutcome::Refused && again.is_none() && same_jwt {
            link.paused_until = Some(mono.saturating_add(APPLE_REFUSED_PAUSE_SECS));
            // Apple settles at a connection's first push which apps it takes on it: what is
            // set right in the account counts only on a new one.
            if same_epoch {
                self.renew_client(&mut link);
            }
        } else if status != 403 && link.epoch == ticket.epoch {
            link.open = true;
            link.led = false;
        }
        drop(link);
        self.changed.notify_waiters();
        (outcome, again)
    }

    /// `time` is what the attempt had.
    fn no_answer(&self, ticket: &Ticket<'_>, time: Duration, e: &reqwest::Error) -> Attempt {
        let mut link = self.lock();
        // A connect timeout counts as a failed connection, which is tried again.
        if e.is_timeout() && !e.is_connect() {
            // A router on the way may have forgotten the connection, or the client may have
            // lost the request with a connection that was closing. The first of those that
            // hang together leaves this client. A shorter time proves nothing: pushes at
            // the end of their deadlines would each leave a client nobody had tried.
            if link.client == ticket.client && time >= self.try_time {
                self.renew_client(&mut link);
            }
            // The push may have arrived. The second has the same `apns-collapse-id`, and
            // the server would repeat it too, but never a call in time.
            return Attempt {
                again: Some(Again::AtOnce),
                ..Attempt::unheard(AppleOutcome::Timeout, Heard::Silence)
            };
        }
        let same_epoch = link.epoch == ticket.epoch;
        let heard = if e.is_connect() {
            if same_epoch {
                link.close();
                self.changed.notify_waiters();
            }
            Heard::Unconnected
        } else {
            // The client may have opened another connection by itself, with several
            // requests that passed the open gate: the one ahead gets a connection of its
            // own, where nobody is in its way.
            if same_epoch {
                self.renew_client(&mut link);
            }
            Heard::Silence
        };
        Attempt {
            again: Some(Again::AfterAWait),
            ..Attempt::unheard(AppleOutcome::Network, heard)
        }
    }

    fn is_wrong(&self, hash: &TokenHash) -> bool {
        let now = self.clock.mono();
        let mut wrong = self.wrong.lock().unwrap_or_else(|p| p.into_inner());
        match wrong.peek(hash) {
            Some(until) if now < *until => true,
            Some(_) => {
                wrong.pop(hash);
                false
            }
            None => false,
        }
    }

    fn lock(&self) -> MutexGuard<'_, Link> {
        // Nothing in the critical sections leaves the link half changed.
        self.link.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn throttled(&self, of: impl Fn(&mut Reports) -> &mut Throttle) -> Option<u64> {
        let now = self.clock.mono();
        let mut reports = self.reports.lock().unwrap_or_else(|p| p.into_inner());
        of(&mut reports).note(now, APPLE_REPORT_SECS)
    }

    fn report(&self, last: &Attempt, short_hash: &str) {
        let environment = self.env.as_str();
        let (status, reason) = (last.status, last.reason.as_str());
        match last.outcome {
            // While Apple is not asked, the breaker's line or the refusal's says so.
            AppleOutcome::Sent | AppleOutcome::Paused => {}
            AppleOutcome::Gone => {
                tracing::warn!(environment, token = %short_hash, reason, "Apple says this token is no longer valid; the server deletes it");
            }
            AppleOutcome::WrongToken => {
                if let Some(skipped) = self.throttled(|r| &mut r.wrong_token) {
                    tracing::warn!(
                        token = %short_hash,
                        reason,
                        skipped,
                        "Apple does not know this token in the environment {environment}. Many of these: the key tables or the app's build are mixed up. No token was deleted."
                    );
                }
            }
            AppleOutcome::Refused => {
                if let Some(skipped) = self.throttled(|r| &mut r.refused) {
                    tracing::error!(
                        environment,
                        status,
                        reason,
                        skipped,
                        pause_secs = APPLE_REFUSED_PAUSE_SECS,
                        "Apple refuses every push: {}",
                        refusal_meaning(last.reason)
                    );
                }
            }
            AppleOutcome::BadRequest if status == 403 => {
                if let Some(skipped) = self.throttled(|r| &mut r.forbidden) {
                    tracing::error!(
                        environment,
                        status,
                        reason,
                        skipped,
                        "Apple forbids the push"
                    );
                }
            }
            AppleOutcome::BadRequest => {
                tracing::warn!(environment, token = %short_hash, status, reason, "Apple refused the push");
            }
            AppleOutcome::Busy | AppleOutcome::Unclear => {
                tracing::warn!(environment, token = %short_hash, status, reason, "Apple did not take the push");
            }
            AppleOutcome::Network => {
                tracing::warn!(environment, token = %short_hash, peer = self.peer, "cannot reach Apple, or the connection broke");
            }
            AppleOutcome::Timeout => {
                tracing::warn!(environment, token = %short_hash, peer = self.peer, "Apple did not answer in time");
            }
        }
    }
}

/// What the operator can do about a refusal that is not about one push.
fn refusal_meaning(reason: AppleReason) -> &'static str {
    match reason.as_str() {
        "InvalidProviderToken" => {
            "key_file, key_id and team_id do not belong together, or the key was revoked"
        }
        "ExpiredProviderToken" => "check this machine's clock",
        "TopicDisallowed" | "BadTopic" => {
            "it takes the key, but not for this app: is Push switched on for the App ID, is the key made for it?"
        }
        "BadEnvironmentKeyIdInToken" => "the key is not made for this environment",
        "TooManyProviderTokenUpdates" => {
            "too many signed tokens in a short time; this passes by itself"
        }
        _ => "see Apple's page on the responses of APNs for this reason",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::ManualClock;
    use aws_lc_rs::signature::ECDSA_P256_SHA256_FIXED_SIGNING;

    fn apple(api_base: String, limits: &Limits) -> Apple {
        let pkcs8 =
            EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &SystemRandom::new())
                .expect("generate");
        let pair = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8.as_ref())
            .expect("parse");
        let key = ApnsKey {
            key_id: "K".into(),
            key: Arc::new(pair),
            api_base,
        };
        let config = ApnsConfig {
            topic: "t".into(),
            team_id: "T".into(),
            content: crate::config::Content::Full,
            production: None,
            sandbox: None,
        };
        let clock = Arc::new(ManualClock::new(1_800_000_000));
        Apple::new(ApnsEnv::Production, &config, &key, limits, clock).expect("client")
    }

    /// Pushes at the end of their deadlines, one after another, do not each leave a client
    /// that had no time to answer.
    #[tokio::test]
    async fn only_a_whole_try_without_an_answer_leaves_the_client() {
        // takes connections and never says a word
        let silent = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let limits = Limits {
            outbound_margin: Duration::ZERO,
            apple_try: Duration::from_millis(400),
            ..Limits::default()
        };
        let addr = silent.local_addr().expect("addr");
        let apple = apple(format!("http://{addr}"), &limits);
        let push = Push {
            payload: CHECK_PAYLOAD.to_vec(),
            collapse_id: "c".into(),
            expiration: 0,
        };
        let hangs = async |time| {
            let deadline = Instant::now() + time;
            let last = apple.attempt("ab", &push, true, deadline).await;
            assert_eq!(last.outcome, AppleOutcome::Timeout);
            apple.lock().client
        };
        for _ in 0..3 {
            assert_eq!(hangs(Duration::from_millis(100)).await, 0);
        }
        let whole = Duration::from_secs(60);
        assert_eq!(hangs(whole).await, 1);
        assert_eq!(hangs(whole).await, 2);
    }

    /// A library that prints or compresses headers leaves this one out.
    #[test]
    fn the_jwt_is_marked_as_sensitive() {
        let apple = apple("http://127.0.0.1:9".into(), &Limits::default());
        let Ok(Some(ticket)) = apple.try_ticket() else {
            panic!("the first goes ahead");
        };
        assert!(ticket.auth.is_sensitive());
        assert_eq!(format!("{:?}", ticket.auth), "Sensitive");
    }
}
