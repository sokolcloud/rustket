//! One push request from start to answer: path, bounds, body, decision, sending.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::Semaphore;
use tokio::time::Instant;

use crate::body::{is_incoming_call, parse_fcm_options, parse_routing, replace_lone_surrogates};
use crate::breaker::Breaker;
use crate::cache::{Known, TokenCache, TokenHash};
use crate::clock::Clock;
use crate::config::Config;
use crate::decision::{
    FailKind, Fixed, ProbeVerdict, RelayBasis, Reply, Route, SendOutcome, Service, Unavailable,
    UpstreamAnswer, probe_verdict, relay_reply, route, send_reply,
};
use crate::fcm::{Firebase, build_data};
use crate::http::{Body, BodyError, Head};
use crate::limits::{
    CLASSIFICATION_REPORT_SECS, Limits, MAX_BODY_BYTES, UNKNOWN_ADDRESS_REPORT_SECS,
    UPSTREAM_STATUS_REPORT_SECS,
};
use crate::net::{ClientBuildError, client};
use crate::oauth::{AccessTokens, Signer};
use crate::totals::{Fate, Throttle, Totals};
use crate::upstream::Upstream;

#[derive(Debug, thiserror::Error)]
pub enum StartError {
    #[error(transparent)]
    Client(#[from] ClientBuildError),
}

enum Target {
    Health,
    Push(Service),
    Unknown,
}

/// What is noted of a request on its way, most of it for the log. No token, only its
/// hash's first 8 hex digits.
struct Trace {
    route: &'static str,
    short_hash: String,
    fate: Fate,
    /// An incoming call: the server does not try it again, so it passes a breaker.
    call: bool,
}

/// The answer of `--probe` about one token.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProbeReport {
    Ours,
    /// With the `FcmError` code.
    NotOurs(&'static str),
    /// With the kind of failure.
    Unknown(&'static str),
}

/// Tokens classified by probes since the start, reported at `info` at most hourly.
struct Counts {
    ours: AtomicU64,
    not_ours: AtomicU64,
    /// Monotonic time of the last report (the start at first).
    reported: AtomicU64,
}

pub struct Gateway {
    config: Config,
    limits: Limits,
    upstream: Upstream,
    upstream_breaker: Breaker,
    firebase: Option<Firebase>,
    cache: TokenCache,
    clock: Arc<dyn Clock>,
    in_work: Arc<Semaphore>,
    counts: Counts,
    totals: Totals,
    /// Per upstream status worth an operator's eye (4xx, 5xx).
    upstream_reports: Mutex<HashMap<u16, Throttle>>,
    unknown_addresses: Mutex<Throttle>,
}

impl Gateway {
    pub fn new(
        mut config: Config,
        limits: Limits,
        clock: Arc<dyn Clock>,
    ) -> Result<Self, StartError> {
        let upstream = Upstream::new(client(limits.connect_timeout)?, config.upstream.clone());
        let firebase = match config.fcm.take() {
            None => None,
            Some(f) => {
                let google = client(limits.connect_timeout)?;
                let breaker = Arc::new(Breaker::new("Google", clock.clone()));
                let tokens = Arc::new(AccessTokens::new(
                    Signer::new(&f.account),
                    f.token_url.clone(),
                    google.clone(),
                    clock.clone(),
                    limits.refresh_bound(),
                    breaker.clone(),
                ));
                let fb = Firebase::new(
                    google,
                    &f.api_base,
                    &f.account.project_id,
                    tokens,
                    breaker,
                    limits.retry_wait,
                    f.content,
                );
                tracing::info!(project_id = %f.account.project_id, "Firebase configured");
                config.fcm = Some(f);
                Some(fb)
            }
        };
        if firebase.is_none() {
            tracing::info!("Firebase not configured: relay only");
        }
        tracing::info!(upstream_host = %upstream.host(), "upstream");
        Ok(Self {
            in_work: Arc::new(Semaphore::new(limits.max_in_work)),
            counts: Counts {
                ours: AtomicU64::new(0),
                not_ours: AtomicU64::new(0),
                reported: AtomicU64::new(clock.mono()),
            },
            totals: Totals::new(clock.mono()),
            upstream_reports: Mutex::new(HashMap::new()),
            unknown_addresses: Mutex::new(Throttle::default()),
            upstream_breaker: Breaker::new("Rocket.Chat's gateway", clock.clone()),
            config,
            limits,
            upstream,
            firebase,
            cache: TokenCache::new(clock.clone()),
            clock,
        })
    }

    pub fn limits(&self) -> &Limits {
        &self.limits
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    pub fn cache(&self) -> &TokenCache {
        &self.cache
    }

    pub fn clock(&self) -> &Arc<dyn Clock> {
        &self.clock
    }

    /// Fetches the access token at start, so that the first push does not wait for it
    /// and a revoked key, a wrong clock or a closed way out shows at once.
    pub async fn warm_up(&self) {
        let Some(fb) = &self.firebase else { return };
        let deadline = Instant::now() + self.limits.request_deadline;
        if fb
            .fetch_access_token(deadline, self.limits.outbound_margin)
            .await
        {
            tracing::info!("access token fetched: Google accepts the key");
        }
        // A failure has its line already, with its kind.
    }

    fn target(&self, path: &str) -> Target {
        if path == "/healthz" {
            return Target::Health;
        }
        let Some(rest) = path.strip_prefix("/k/") else {
            return Target::Unknown;
        };
        let Some((secret, tail)) = rest.split_once('/') else {
            return Target::Unknown;
        };
        let service = match tail {
            "push/gcm/send" => Service::Gcm,
            "push/apn/send" => Service::Apn,
            _ => return Target::Unknown,
        };
        if self.config.secret_matches(secret.as_bytes()) {
            Target::Push(service)
        } else {
            Target::Unknown
        }
    }

    /// Answers one request; a push is answered by `deadline` (503 then).
    pub async fn handle<S>(
        &self,
        peer: IpAddr,
        head: &Head,
        body: &mut Body<'_, S>,
        deadline: Instant,
    ) -> Reply
    where
        S: AsyncRead + AsyncWrite + Unpin,
    {
        match self.target(&head.path) {
            Target::Unknown => {
                self.note_unknown_address(peer);
                Reply::fixed_status(Fixed::NotFound)
            }
            Target::Health if head.method == "GET" => Reply::ok_text("ok"),
            Target::Health => Reply::fixed_status(Fixed::MethodNotAllowed),
            Target::Push(_) if head.method != "POST" => {
                Reply::fixed_status(Fixed::MethodNotAllowed)
            }
            Target::Push(service) => {
                let started = Instant::now();
                let Ok(_permit) = self.in_work.clone().try_acquire_owned() else {
                    tracing::warn!(service = service.as_str(), "too many requests in work");
                    self.totals.note(Fate::Overdue, self.clock.mono());
                    return Reply::unavailable(Unavailable::Busy);
                };
                let mut trace = Trace {
                    route: "none",
                    short_hash: String::new(),
                    fate: Fate::Refused,
                    call: false,
                };
                let work = self.push(service, head, body, deadline, &mut trace);
                let reply = match tokio::time::timeout_at(deadline, work).await {
                    Ok(r) => r,
                    Err(_) => {
                        tracing::warn!(
                            service = service.as_str(),
                            token = %trace.short_hash,
                            "request reached its deadline"
                        );
                        trace.fate = Fate::Overdue;
                        Reply::unavailable(Unavailable::Deadline)
                    }
                };
                self.totals.note(trace.fate, self.clock.mono());
                tracing::debug!(
                    service = service.as_str(),
                    route = trace.route,
                    token = %trace.short_hash,
                    status = reply.status(),
                    ms = started.elapsed().as_millis() as u64,
                    "push"
                );
                reply
            }
        }
    }

    async fn push<S>(
        &self,
        service: Service,
        head: &Head,
        body: &mut Body<'_, S>,
        deadline: Instant,
        trace: &mut Trace,
    ) -> Reply
    where
        S: AsyncRead + AsyncWrite + Unpin,
    {
        let bytes = match body
            .read(MAX_BODY_BYTES, self.limits.body_read_timeout)
            .await
        {
            Ok(b) => b,
            Err(BodyError::TooLarge) => return Reply::fixed_status(Fixed::PayloadTooLarge),
            Err(BodyError::LengthRequired) => return Reply::fixed_status(Fixed::LengthRequired),
            Err(BodyError::Timeout) => return Reply::fixed_status(Fixed::RequestTimeout),
            Err(BodyError::Closed) => return Reply::fixed_status(Fixed::BadRequest),
        };
        let Some(routing) = parse_routing(&bytes, self.config.workspaces.is_some()) else {
            return Reply::fixed_status(Fixed::Unprocessable);
        };
        let token = routing.token;
        let hash: TokenHash = Sha256::digest(token.as_bytes()).into();
        trace.short_hash = short_hash(&hash);
        trace.call = is_incoming_call(&bytes);
        if let Some(allowed) = &self.config.workspaces {
            let ok = routing
                .unique_id
                .as_ref()
                .is_some_and(|id| allowed.iter().any(|a| a == id));
            if !ok {
                trace.route = "refused";
                return Reply::fixed_status(Fixed::Unauthorized);
            }
        }
        let auth = head.authorization.as_deref();
        let Some(fb) = &self.firebase else {
            trace.route = "relay";
            return self
                .relay(
                    service,
                    bytes,
                    auth,
                    RelayBasis::Foreign,
                    None,
                    deadline,
                    trace,
                )
                .await;
        };
        if route(service, &token) == Route::Relay {
            trace.route = "relay";
            return self
                .relay(
                    service,
                    bytes,
                    auth,
                    RelayBasis::Foreign,
                    None,
                    deadline,
                    trace,
                )
                .await;
        }
        match self.cache.get(&hash) {
            Some(Known::NotOurs) => {
                trace.route = "relay";
                self.relay(
                    service,
                    bytes,
                    auth,
                    RelayBasis::Foreign,
                    Some(&hash),
                    deadline,
                    trace,
                )
                .await
            }
            Some(Known::Ours) => {
                trace.route = "fcm";
                self.send(fb, &token, &bytes, &hash, deadline, trace).await
            }
            None => {
                trace.route = "probe";
                match self.classify(fb, &token, trace.call, deadline).await {
                    ProbeVerdict::Ours => {
                        self.cache.set(hash, Known::Ours);
                        self.count(Known::Ours);
                        trace.route = "probe+fcm";
                        self.send(fb, &token, &bytes, &hash, deadline, trace).await
                    }
                    ProbeVerdict::NotOurs => {
                        self.cache.set(hash, Known::NotOurs);
                        self.count(Known::NotOurs);
                        trace.route = "probe+relay";
                        self.relay(
                            service,
                            bytes,
                            auth,
                            RelayBasis::Foreign,
                            Some(&hash),
                            deadline,
                            trace,
                        )
                        .await
                    }
                    ProbeVerdict::Unknown(kind) => {
                        // While Google is not asked, the breaker's line says so.
                        if kind != FailKind::Paused {
                            tracing::warn!(
                                token = %trace.short_hash,
                                kind = kind.as_str(),
                                "probe failed; relaying without a 406"
                            );
                        }
                        trace.route = "probe+relay-unsure";
                        self.relay(
                            service,
                            bytes,
                            auth,
                            RelayBasis::Unsure,
                            None,
                            deadline,
                            trace,
                        )
                        .await
                    }
                }
            }
        }
    }

    /// The probe of a token not in the cache, within its share of the deadline. A probe
    /// that runs out of it is dropped with this future (its HTTP call cancelled), so it
    /// never writes a late classification.
    async fn classify(
        &self,
        fb: &Firebase,
        token: &str,
        urgent: bool,
        deadline: Instant,
    ) -> ProbeVerdict {
        let reserve_start = deadline
            .checked_sub(self.limits.relay_reserve)
            .unwrap_or_else(Instant::now);
        let until = (Instant::now() + self.limits.classify_budget).min(reserve_start);
        let probe = fb.probe(token, urgent, until, self.limits.outbound_margin);
        match tokio::time::timeout_at(until, probe).await {
            Ok(outcome) => probe_verdict(outcome),
            Err(_) => ProbeVerdict::Unknown(FailKind::Timeout),
        }
    }

    /// A `warn` for an upstream 4xx (401: the workspace's credential refused, every
    /// relayed push fails) or 5xx, at most once a minute per status, with the number of
    /// the same status since the last line. The status only: nothing of the request. A
    /// 406 and a 422 are about one token or message.
    fn note_upstream_status(&self, status: u16) {
        let what = match status {
            401 => {
                "upstream refused the workspace's credential (401): is the workspace registered with Rocket.Chat Cloud?"
            }
            406 | 422 => return,
            400..=499 => "upstream refused the request",
            500..=599 => "upstream answered a server error",
            _ => return,
        };
        let now = self.clock.mono();
        let skipped = {
            let mut map = self
                .upstream_reports
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            map.entry(status)
                .or_default()
                .note(now, UPSTREAM_STATUS_REPORT_SECS)
        };
        if let Some(skipped) = skipped {
            tracing::warn!(status, skipped, "{what}");
        }
    }

    /// A `warn` at most once a minute for requests answered 404: the peer only, never
    /// the path, which may hold the secret.
    fn note_unknown_address(&self, peer: IpAddr) {
        let skipped = self
            .unknown_addresses
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .note(self.clock.mono(), UNKNOWN_ADDRESS_REPORT_SECS);
        if let Some(skipped) = skipped {
            tracing::warn!(
                peer = %peer.to_canonical(),
                skipped,
                "a request to an unknown address (404): wrong path secret or a trailing slash in Push_gateway?"
            );
        }
    }

    fn count(&self, known: Known) {
        let c = &self.counts;
        match known {
            Known::Ours => c.ours.fetch_add(1, Ordering::Relaxed),
            Known::NotOurs => c.not_ours.fetch_add(1, Ordering::Relaxed),
        };
        let now = self.clock.mono();
        let last = c.reported.load(Ordering::Relaxed);
        if now >= last.saturating_add(CLASSIFICATION_REPORT_SECS)
            && c.reported
                .compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok()
        {
            tracing::info!(
                ours = c.ours.load(Ordering::Relaxed),
                not_ours = c.not_ours.load(Ordering::Relaxed),
                "tokens classified since start"
            );
        }
    }

    /// Relays; `recheck` names a gcm token relayed as not ours, whose 406, 401 or 422 is
    /// held back if a concurrent probe has meanwhile found it ours.
    #[allow(clippy::too_many_arguments)]
    async fn relay(
        &self,
        service: Service,
        bytes: Vec<u8>,
        auth: Option<&[u8]>,
        mut basis: RelayBasis,
        recheck: Option<&TokenHash>,
        deadline: Instant,
        trace: &mut Trace,
    ) -> Reply {
        let answer = match self.upstream_breaker.enter(trace.call) {
            None => UpstreamAnswer::Paused,
            Some(pass) => {
                let answer = self
                    .upstream
                    .relay(service, bytes, auth, deadline, self.limits.outbound_margin)
                    .await;
                match answer {
                    UpstreamAnswer::Answered { .. } => pass.answered(),
                    _ => pass.failed(),
                }
                answer
            }
        };
        trace.fate = match answer {
            UpstreamAnswer::Failed => {
                tracing::warn!(
                    service = service.as_str(),
                    token = %trace.short_hash,
                    "upstream unreachable"
                );
                Fate::UpstreamSilent
            }
            UpstreamAnswer::TimedOut => {
                tracing::warn!(
                    service = service.as_str(),
                    token = %trace.short_hash,
                    "upstream did not answer in time"
                );
                Fate::UpstreamSilent
            }
            UpstreamAnswer::Paused => Fate::UpstreamSilent,
            UpstreamAnswer::Answered { status, .. } => {
                self.note_upstream_status(status);
                if recheck.is_some_and(|h| self.cache.get(h) == Some(Known::Ours)) {
                    basis = RelayBasis::Unsure;
                }
                match status {
                    200..=299 => Fate::Relayed,
                    406 if basis == RelayBasis::Foreign => Fate::TokenGone,
                    _ => Fate::UpstreamRefused,
                }
            }
        };
        relay_reply(answer, basis)
    }

    async fn send(
        &self,
        fb: &Firebase,
        token: &str,
        bytes: &[u8],
        hash: &TokenHash,
        deadline: Instant,
        trace: &mut Trace,
    ) -> Reply {
        // Our own path decodes the strings of `options`: from a copy without lone
        // surrogates, which serde_json refuses.
        let fixed = replace_lone_surrogates(bytes);
        let Some(options) = parse_fcm_options(&fixed) else {
            return Reply::fixed_status(Fixed::Unprocessable);
        };
        let Ok(data) = build_data(&options, fb.content) else {
            tracing::warn!(token = %trace.short_hash, "message too large even in its short form");
            return Reply::fixed_status(Fixed::Unprocessable);
        };
        drop(options);
        drop(fixed);
        let outcome = fb
            .send(
                token,
                &data,
                trace.call,
                deadline,
                self.limits.outbound_margin,
            )
            .await;
        trace.fate = match outcome {
            SendOutcome::Sent => Fate::Sent,
            SendOutcome::Unregistered => Fate::TokenGone,
            _ => Fate::FirebaseFailed,
        };
        match outcome {
            // While Google is not asked, the breaker's line says so.
            SendOutcome::Sent | SendOutcome::Failed(FailKind::Paused) => {}
            SendOutcome::Unregistered | SendOutcome::SenderIdMismatch => {
                self.cache.remove(hash);
                tracing::warn!(token = %trace.short_hash, outcome = ?outcome, "Firebase refused the token");
            }
            SendOutcome::InvalidArgument => {
                tracing::warn!(token = %trace.short_hash, "Firebase refused the message");
            }
            SendOutcome::Failed(kind) => {
                tracing::warn!(token = %trace.short_hash, kind = kind.as_str(), "Firebase send failed");
            }
        }
        send_reply(outcome)
    }

    /// `--probe`: what Firebase says about one token, with the same `validate_only`
    /// call as a request's probe. Nothing is cached or relayed.
    pub async fn probe_token(&self, token: &str) -> ProbeReport {
        let Some(fb) = &self.firebase else {
            return ProbeReport::Unknown("firebase-not-configured");
        };
        let deadline = Instant::now() + self.limits.request_deadline;
        let outcome = fb
            .probe(token, true, deadline, self.limits.outbound_margin)
            .await;
        match probe_verdict(outcome) {
            ProbeVerdict::Ours => ProbeReport::Ours,
            ProbeVerdict::NotOurs => {
                ProbeReport::NotOurs(outcome.not_ours_code().unwrap_or("UNKNOWN"))
            }
            ProbeVerdict::Unknown(kind) => ProbeReport::Unknown(kind.as_str()),
        }
    }
}

/// The first 8 hex digits of a token's SHA-256, for logs.
pub fn short_hash(hash: &TokenHash) -> String {
    hash[..4].iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_hash_is_eight_hex_digits() {
        let h: TokenHash = Sha256::digest(b"x").into();
        let s = short_hash(&h);
        assert_eq!(s.len(), 8);
        assert!(s.bytes().all(|b| b.is_ascii_hexdigit()));
    }
}
