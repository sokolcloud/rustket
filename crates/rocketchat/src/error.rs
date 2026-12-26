//! Error type and mapping of Rocket.Chat's error envelopes.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::date::RcDate;
use crate::proxy::ProxyFailure;

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Second factor requested by the server.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TwoFactorMethod {
    Totp,
    Email,
    Password,
    #[serde(other)]
    Unknown,
}

impl TwoFactorMethod {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Totp => "totp",
            Self::Email => "email",
            Self::Password => "password",
            Self::Unknown => "unknown",
        }
    }

    fn parse(s: &str) -> Self {
        match s {
            "totp" => Self::Totp,
            "email" => Self::Email,
            "password" => Self::Password,
            _ => Self::Unknown,
        }
    }
}

/// `details` of a `totp-required` / `totp-invalid` error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TwoFactorChallenge {
    pub method: TwoFactorMethod,
    pub available_methods: Vec<TwoFactorMethod>,
    pub email_or_username: Option<String>,
    /// Whether the server just generated (and e-mailed) a new code. `false` with
    /// `code_expires` set means a previously sent code is still valid.
    pub code_generated: Option<bool>,
    pub code_expires: Option<RcDate>,
}

impl TwoFactorChallenge {
    pub fn from_details(details: Option<&Value>) -> Self {
        let get = |k: &str| details.and_then(|d| d.get(k));
        let method = get("method")
            .and_then(Value::as_str)
            .map_or(TwoFactorMethod::Unknown, TwoFactorMethod::parse);
        let available_methods = get("availableMethods")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(TwoFactorMethod::parse)
                    .collect()
            })
            .unwrap_or_default();
        Self {
            method,
            available_methods,
            email_or_username: get("emailOrUsername")
                .and_then(Value::as_str)
                .map(str::to_owned),
            code_generated: get("codeGenerated").and_then(Value::as_bool),
            code_expires: get("codeExpires").and_then(|v| serde_json::from_value(v.clone()).ok()),
        }
    }
}

/// Error object of a DDP method result (also returned by `method.call`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MethodError {
    /// Meteor error code: a string like `error-not-allowed` or a number like 404.
    pub error: Option<Value>,
    pub reason: Option<String>,
    pub message: Option<String>,
    #[serde(rename = "errorType")]
    pub error_type: Option<String>,
    pub details: Option<Value>,
}

impl MethodError {
    pub fn code(&self) -> Option<String> {
        match &self.error {
            Some(Value::String(s)) => Some(s.clone()),
            Some(Value::Number(n)) => Some(n.to_string()),
            _ => None,
        }
    }
}

impl std::fmt::Display for MethodError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let text = self
            .reason
            .as_deref()
            .or(self.message.as_deref())
            .unwrap_or("method error");
        match self.code() {
            Some(c) => write!(f, "{text} [{c}]"),
            None => f.write_str(text),
        }
    }
}

/// `details` of a `user-last-owner` error: room names.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LastOwnerRooms {
    /// Rooms where another member becomes owner.
    pub should_change_owner: Vec<String>,
    /// Rooms that are removed (the user is their only member).
    pub should_be_removed: Vec<String>,
}

/// What failed in TLS ([`Error::Tls`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TlsFailure {
    text: String,
    connecting: bool,
}

impl TlsFailure {
    /// It ended a REST request's connection while that was made: the request
    /// itself was never written. `false` when that is not known.
    pub fn is_connect(&self) -> bool {
        self.connecting
    }
}

impl<T: Into<String>> From<T> for TlsFailure {
    fn from(text: T) -> Self {
        Self {
            text: text.into(),
            connecting: false,
        }
    }
}

impl std::fmt::Display for TlsFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("HTTP request failed: {0}")]
    Http(#[source] reqwest::Error),
    #[error("unexpected HTTP status {status}: {body}")]
    Status { status: u16, body: String },
    #[error("server error ({status}): {}", api_text(.error, .message, .error_type))]
    Api {
        status: u16,
        error: Option<String>,
        error_type: Option<String>,
        message: Option<String>,
        details: Option<Value>,
    },
    #[error("two-factor authentication required ({})", .0.method.as_str())]
    TwoFactorRequired(TwoFactorChallenge),
    #[error("invalid two-factor code ({})", .0.method.as_str())]
    TwoFactorInvalid(TwoFactorChallenge),
    #[error("unauthorized{}", .message.as_deref().map(|m| format!(": {m}")).unwrap_or_default())]
    Unauthorized {
        message: Option<String>,
        /// Original error code (`errorType`/`error`), e.g. `error-login-blocked-for-user`.
        code: Option<String>,
    },
    /// A redirect was not followed: to another origin (refused so credentials never
    /// leave the server), or a same-origin loop / too many hops / a redirect that
    /// would need to replay a streamed body.
    #[error("{} to {location}", if *.cross_origin { "refused cross-origin redirect" } else { "redirect not followed (loop, too many hops or non-replayable body)" })]
    Redirect {
        location: String,
        cross_origin: bool,
    },
    /// No progress (upload stalled) or no response within the configured time.
    #[error("timed out: {0}")]
    Timeout(&'static str),
    #[error("rate limited, retry after {retry_after:?}")]
    RateLimited {
        retry_after: Option<Duration>,
        message: Option<String>,
    },
    #[error("method error: {0}")]
    Method(Box<MethodError>),
    /// Displayed without payload text ([`crate::SafeJsonError`]); its
    /// `Debug` and `source()` are serde's own text, so log it with `%`.
    #[error("invalid JSON: {}", crate::SafeJsonError(.0))]
    Json(#[from] serde_json::Error),
    #[error("invalid URL: {0}")]
    Url(String),
    /// A download is refused because its host is more local than the server, as
    /// far as the network of the moment tells. Never names the host.
    #[error("destination not allowed")]
    Destination,
    #[error("TLS error: {0}")]
    Tls(TlsFailure),
    /// The server certificate was rejected. The presented chain is available from
    /// [`crate::TlsContext::take_rejected_chain`] for `host`.
    #[error("certificate not trusted{}: {reason}", .host.as_deref().map(|h| format!(" for {h}")).unwrap_or_default())]
    Certificate {
        host: Option<String>,
        reason: String,
    },
    /// The proxy ended the connection: nothing reached the server. Told from the errors of the
    /// server before anything else is, only where the address goes through a proxy.
    #[error("{0}")]
    Proxy(ProxyFailure),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("unexpected response: {0}")]
    Protocol(String),
    /// The record asked for is past the client's bounds (`rest::record`).
    /// Carries nothing the server sent.
    #[error("the server sent a record that is too large to load")]
    Refused,
    /// The service room's `customFields` are past the client's bounds (the
    /// gate dropped them): its marker and data cannot be read. Not "the
    /// marker is gone". Carries nothing the server sent.
    #[error("the service room's data is too large to load")]
    ServiceDataUnreadable,
    /// A response body past its size bound. Carries nothing the server sent.
    #[error("the server's response is too large to load")]
    BodyTooLarge,
}

fn api_text(
    error: &Option<String>,
    message: &Option<String>,
    error_type: &Option<String>,
) -> String {
    let text = message
        .as_deref()
        .or(error.as_deref())
        .unwrap_or("unknown error");
    match error_type {
        Some(t) if !text.contains(t.as_str()) => format!("{text} [{t}]"),
        _ => text.to_owned(),
    }
}

impl From<reqwest::Error> for Error {
    fn from(e: reqwest::Error) -> Self {
        if let Some(tls) = find_rustls_error(&e) {
            return match tls {
                rustls::Error::InvalidCertificate(c) => Error::Certificate {
                    host: e.url().and_then(|u| u.host_str()).map(str::to_owned),
                    reason: format!("{c:?}"),
                },
                other => Error::Tls(TlsFailure {
                    text: other.to_string(),
                    connecting: e.is_connect(),
                }),
            };
        }
        Error::Http(e)
    }
}

fn find_rustls_error<'a>(e: &'a (dyn std::error::Error + 'static)) -> Option<&'a rustls::Error> {
    if let Some(r) = e.downcast_ref::<rustls::Error>() {
        return Some(r);
    }
    // io::Error::source() skips the wrapped error itself, so descend into it.
    if let Some(io) = e.downcast_ref::<std::io::Error>()
        && let Some(inner) = io.get_ref()
        && let Some(r) = find_rustls_error(inner)
    {
        return Some(r);
    }
    e.source().and_then(find_rustls_error)
}

impl Error {
    /// The Rocket.Chat error code (`error` or `errorType`), if any.
    pub fn api_error_code(&self) -> Option<&str> {
        match self {
            Error::Api {
                error_type: Some(t),
                ..
            } => Some(t),
            Error::Api { error: Some(e), .. } => Some(e),
            _ => None,
        }
    }

    /// A room with that name already exists (`channels.create` /
    /// `groups.create`), possibly archived.
    pub fn is_duplicate_room_name(&self) -> bool {
        matches!(
            self.api_error_code(),
            Some("error-duplicate-channel-name" | "error-archived-duplicate-name")
        )
    }

    /// Unknown REST endpoint (an older server): HTTP 404.
    pub fn is_endpoint_not_found(&self) -> bool {
        matches!(
            self,
            Error::Status { status: 404, .. } | Error::Api { status: 404, .. }
        )
    }

    /// `user-last-owner` of `users.deleteOwnAccount`: the user is the last
    /// owner of rooms and the call did not say to go on. Also an answer
    /// whose room list is longer than the client reads of an error (the
    /// body is cut and no longer parses): told by its first bytes, as the
    /// server writes them.
    pub fn is_last_owner(&self) -> bool {
        const HEAD: &str = r#"{"success":false,"error":"[user-last-owner]""#;
        match self {
            Error::Api { error_type, .. } => error_type.as_deref() == Some("user-last-owner"),
            Error::Method(m) => m.code().as_deref() == Some("user-last-owner"),
            Error::Status { status: 400, body } => body.starts_with(HEAD),
            _ => false,
        }
    }

    /// The rooms (names) of [`Self::is_last_owner`] that would change owner
    /// or be removed; both lists empty when the server's list was too long
    /// to read.
    pub fn last_owner_rooms(&self) -> Option<LastOwnerRooms> {
        if !self.is_last_owner() {
            return None;
        }
        let details = match self {
            Error::Api { details, .. } => details.as_ref(),
            Error::Method(m) => m.details.as_ref(),
            _ => None,
        };
        Some(details.map_or_else(LastOwnerRooms::default, |d| {
            serde_json::from_value(d.clone()).unwrap_or_default()
        }))
    }

    pub fn is_unauthorized(&self) -> bool {
        matches!(self, Error::Unauthorized { .. })
    }

    /// Rocket.Chat's own answer to a request without a valid session
    /// ("You must be logged in…"): never a proxy's 401 page or a missing
    /// permission, which [`Self::is_unauthorized`] takes in too.
    pub fn is_not_logged_in(&self) -> bool {
        let says = |s: &Option<String>| s.as_deref().is_some_and(|s| s.starts_with(NOT_LOGGED_IN));
        matches!(self, Error::Unauthorized { message, code } if says(message) || says(code))
    }

    /// A DDP method the server does not have (Meteor error `404`, "Method
    /// '…' not found").
    pub fn is_method_not_found(&self) -> bool {
        matches!(self, Error::Method(m) if m.code().as_deref() == Some("404"))
    }

    pub fn is_certificate_error(&self) -> bool {
        matches!(self, Error::Certificate { .. })
    }

    /// Network-level failure worth retrying (timeout, connection refused, a
    /// destination that another network may allow, …).
    pub fn is_transient(&self) -> bool {
        match self {
            Error::Http(e) => {
                find_rustls_error(e).is_none()
                    && (e.is_timeout() || e.is_connect() || e.is_request())
            }
            Error::RateLimited { .. }
            | Error::Timeout(_)
            | Error::Destination
            | Error::Proxy(_) => true,
            Error::Status { status, .. } | Error::Api { status, .. } => *status >= 500,
            _ => false,
        }
    }

    /// A failure in passing of a request that may be sent again:
    /// [`Self::is_transient`], or the connection broke while the answer was
    /// read.
    pub fn is_passing(&self) -> bool {
        self.is_transient() || matches!(self, Error::Http(e) if e.is_body() || e.is_decode())
    }

    /// Whether a write that ended in this error may have reached the server
    /// and been carried out: whatever is neither the server's own answer nor a
    /// request that never left. A connection that timed out or failed in TLS
    /// while it was made sent nothing.
    /// In doubt `true`; no wildcard, so that a new error is judged here.
    pub fn may_have_arrived(&self) -> bool {
        match self {
            Error::Http(e) => !e.is_connect(),
            Error::Tls(t) => !t.is_connect(),
            Error::Api { status, .. } => *status >= 500,
            Error::Unauthorized { .. }
            | Error::RateLimited { .. }
            | Error::TwoFactorRequired(_)
            | Error::TwoFactorInvalid(_)
            | Error::Method(_)
            | Error::Url(_)
            | Error::Destination
            | Error::Proxy(_)
            | Error::Certificate { .. } => false,
            // A proxy's page, a redirect not followed, an answer that broke
            // off or could not be read; `Refused` is the client's own bound on
            // an answer, no refusal of the server.
            Error::Status { .. }
            | Error::Redirect { .. }
            | Error::Timeout(_)
            | Error::Json(_)
            | Error::Io(_)
            | Error::Protocol(_)
            | Error::Refused
            | Error::ServiceDataUnreadable
            | Error::BodyTooLarge => true,
        }
    }

    /// Maps a DDP/`method.call` error, recognising 2FA and auth failures.
    pub fn from_method_error(e: MethodError) -> Self {
        let e = e.bounded();
        match e.code().as_deref() {
            Some("totp-required") => {
                Error::TwoFactorRequired(TwoFactorChallenge::from_details(e.details.as_ref()))
            }
            Some("totp-invalid") => {
                Error::TwoFactorInvalid(TwoFactorChallenge::from_details(e.details.as_ref()))
            }
            Some("too-many-requests" | "error-too-many-requests") => Error::RateLimited {
                retry_after: e
                    .details
                    .as_ref()
                    .and_then(|d| d.get("timeToReset"))
                    .and_then(Value::as_u64)
                    .map(Duration::from_millis),
                message: e.reason.clone().or(e.message.clone()),
            },
            _ => Error::Method(Box::new(e)),
        }
    }

    /// Maps an HTTP error response (or a 200 response with `success: false`).
    ///
    /// Handles `{"success":false,"error":..,"errorType":..,"details":..}`,
    /// `{"status":"error","message":..}` and `{"status":"error","error":..,"message":..}`.
    /// `ratelimit_reset_ms` is the `x-ratelimit-reset` header (epoch milliseconds).
    pub fn from_response(status: u16, ratelimit_reset_ms: Option<i64>, body: &[u8]) -> Self {
        // A long body is an answer read whole that says it failed: only its
        // error fields are built.
        let parsed: Option<ErrorBody> = if body.len() > crate::rest::ERROR_BODY_MAX {
            crate::rest::error_fields(body).and_then(|b| serde_json::from_slice(&b).ok())
        } else {
            serde_json::from_slice(body).ok()
        };
        let retry_after = || {
            ratelimit_reset_ms.map(|reset| {
                let now = chrono::Utc::now().timestamp_millis();
                Duration::from_millis(u64::try_from(reset.saturating_sub(now)).unwrap_or(0))
            })
        };
        let Some(b) = parsed else {
            let text = String::from_utf8_lossy(&body[..body.len().min(4 * ERROR_TEXT_MAX)])
                .chars()
                .take(ERROR_TEXT_MAX)
                .collect::<String>();
            return match status {
                401 => Error::Unauthorized {
                    message: (!text.is_empty()).then_some(text),
                    code: None,
                },
                429 => Error::RateLimited {
                    retry_after: retry_after(),
                    message: (!text.is_empty()).then_some(text),
                },
                _ => Error::Status { status, body: text },
            };
        };
        let b = b.bounded();
        let error = match &b.error {
            Some(Value::String(s)) => Some(s.clone()),
            Some(Value::Number(n)) => Some(n.to_string()),
            _ => None,
        };
        let code = b.error_type.as_deref().or(error.as_deref());
        let message = b.message.clone().or_else(|| b.reason.clone());
        match code {
            Some("totp-required") => {
                return Error::TwoFactorRequired(TwoFactorChallenge::from_details(
                    b.details.as_ref(),
                ));
            }
            Some("totp-invalid") => {
                return Error::TwoFactorInvalid(TwoFactorChallenge::from_details(
                    b.details.as_ref(),
                ));
            }
            _ => {}
        }
        let too_many = code == Some("error-too-many-requests")
            || error
                .as_deref()
                .is_some_and(|e| e.contains("[error-too-many-requests]"));
        if status == 429 || too_many {
            return Error::RateLimited {
                retry_after: retry_after(),
                message: message.or(error),
            };
        }
        let not_logged_in =
            |s: &Option<String>| s.as_deref().is_some_and(|m| m.starts_with(NOT_LOGGED_IN));
        if status == 401 || not_logged_in(&error) || not_logged_in(&message) {
            return Error::Unauthorized {
                code: b.error_type.clone().or_else(|| error.clone()),
                message: message.or(error),
            };
        }
        Error::Api {
            status,
            error,
            error_type: b.error_type,
            message,
            details: b.details,
        }
    }
}

/// The prefix of the server's answer to a request without a valid session
/// (`authenticationHono.ts`, also before 8.x).
const NOT_LOGGED_IN: &str = "You must be logged in";

/// Characters of an error answer's text fields kept.
const ERROR_TEXT_MAX: usize = 512;
/// JSON size up to which an error answer's `details` is kept.
const ERROR_DETAILS_MAX: usize = 64 << 10;

#[derive(Deserialize)]
struct ErrorBody {
    #[serde(default)]
    error: Option<Value>,
    #[serde(default, rename = "errorType")]
    error_type: Option<String>,
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    reason: Option<String>,
    #[serde(default)]
    details: Option<Value>,
}

impl ErrorBody {
    /// The text fields cut to [`ERROR_TEXT_MAX`] characters, `details` only
    /// up to [`ERROR_DETAILS_MAX`] of JSON: a server's error stays small in
    /// every error text and log line made from it.
    fn bounded(mut self) -> Self {
        if let Some(Value::String(e)) = &mut self.error {
            cut_error_text(e);
        }
        for s in [&mut self.error_type, &mut self.message, &mut self.reason]
            .into_iter()
            .flatten()
        {
            cut_error_text(s);
        }
        if !details_fit(self.details.as_ref()) {
            self.details = None;
        }
        self
    }
}

impl MethodError {
    /// The texts cut to `ERROR_TEXT_MAX` characters and `details` dropped
    /// past `ERROR_DETAILS_MAX`, as an HTTP error body (`ErrorBody::bounded`):
    /// a `method.call` or DDP error stays small in every text and log line.
    pub fn bounded(mut self) -> Self {
        if let Some(Value::String(e)) = &mut self.error {
            cut_error_text(e);
        }
        for s in [&mut self.reason, &mut self.message, &mut self.error_type]
            .into_iter()
            .flatten()
        {
            cut_error_text(s);
        }
        if !details_fit(self.details.as_ref()) {
            self.details = None;
        }
        self
    }
}

/// `s` cut to [`ERROR_TEXT_MAX`] characters.
fn cut_error_text(s: &mut String) {
    if let Some(at) = crate::bound::text::char_index(s, ERROR_TEXT_MAX) {
        crate::bound::text::cut_owned(s, at, None);
    }
}

/// Whether an error's `details` is at most [`ERROR_DETAILS_MAX`] of JSON (or absent).
fn details_fit(d: Option<&Value>) -> bool {
    d.is_none_or(|d| crate::bound::json_size(d, ERROR_DETAILS_MAX, 128).is_some())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// A last owner's room list past what is read of an error body is still
    /// the last-owner answer, without names; another cut answer is not.
    #[test]
    fn a_cut_last_owner_answer_is_still_one() {
        let answer = |code: &str| {
            let mut b = format!(
                r#"{{"success":false,"error":"[{code}]","errorType":"{code}","details":{{"shouldBeRemoved":[],"shouldChangeOwner":["{}"#,
                "x".repeat(70_000)
            );
            b.truncate(crate::rest::ERROR_BODY_MAX);
            Error::from_response(400, None, b.as_bytes())
        };
        let e = answer("user-last-owner");
        assert!(matches!(e, Error::Status { .. }));
        assert_eq!(e.last_owner_rooms(), Some(LastOwnerRooms::default()));
        assert!(answer("error-not-allowed").last_owner_rooms().is_none());
    }

    /// A `method.call` or DDP error is cut like an HTTP error body.
    #[test]
    fn method_errors_are_bounded() {
        let big = || MethodError {
            error: Some(serde_json::json!("e".repeat(2000))),
            reason: Some("é".repeat(100_000)),
            message: Some("m".repeat(100_000)),
            error_type: Some("t".repeat(2000)),
            details: Some(serde_json::json!({"k": "v".repeat(100_000)})),
        };
        let chars = |s: &Option<String>| s.as_deref().map_or(0, |s| s.chars().count());
        match Error::from_method_error(big()) {
            Error::Method(m) => {
                for (name, s) in [
                    ("reason", &m.reason),
                    ("message", &m.message),
                    ("errorType", &m.error_type),
                ] {
                    assert!(chars(s) <= ERROR_TEXT_MAX, "{name}: {}", chars(s));
                }
                let code = m.code().unwrap_or_default().chars().count();
                assert!(code <= ERROR_TEXT_MAX, "error: {code}");
                assert_eq!(m.details, None);
            }
            e => panic!("{:?}", std::mem::discriminant(&e)),
        }
        let limited = MethodError {
            error: Some(serde_json::json!("too-many-requests")),
            ..big()
        };
        match Error::from_method_error(limited) {
            Error::RateLimited { message, .. } => {
                assert!(chars(&message) <= ERROR_TEXT_MAX, "{}", chars(&message));
            }
            e => panic!("{:?}", std::mem::discriminant(&e)),
        }
    }

    #[test]
    fn totp_required_email() {
        let body = br#"{"success":false,"error":"totp-required","status":"error","details":{"method":"email","emailOrUsername":"carol","codeGenerated":false,"codeExpires":"2026-11-07T16:59:48.818Z","availableMethods":["email"]},"message":"TOTP Required"}"#;
        match Error::from_response(401, None, body) {
            Error::TwoFactorRequired(c) => {
                assert_eq!(c.method, TwoFactorMethod::Email);
                assert_eq!(c.available_methods, vec![TwoFactorMethod::Email]);
                assert_eq!(c.email_or_username.as_deref(), Some("carol"));
                assert_eq!(c.code_generated, Some(false));
                assert!(c.code_expires.is_some());
            }
            e => panic!("{e:?}"),
        }
    }

    #[test]
    fn totp_invalid() {
        let body = br#"{"success":false,"error":"totp-invalid","status":"error","details":{"method":"totp"},"message":"TOTP Invalid"}"#;
        assert!(matches!(
            Error::from_response(401, None, body),
            Error::TwoFactorInvalid(TwoFactorChallenge {
                method: TwoFactorMethod::Totp,
                ..
            })
        ));
    }

    #[test]
    fn unauthorized_variants() {
        let b1 = br#"{"success":false,"error":"Unauthorized","status":"error","message":"Unauthorized"}"#;
        assert!(Error::from_response(401, None, b1).is_unauthorized());
        let b2 = br#"{"success":false,"error":"You must be logged in to do this.","status":"error","message":"You must be logged in to do this."}"#;
        assert!(Error::from_response(401, None, b2).is_unauthorized());
        assert!(Error::from_response(200, None, b2).is_unauthorized());
        assert!(Error::from_response(401, None, b"").is_unauthorized());
        let b3 = br#"{"success":false,"error":"error-login-blocked-for-user","message":"Blocked"}"#;
        match Error::from_response(401, None, b3) {
            Error::Unauthorized { code, message } => {
                assert_eq!(code.as_deref(), Some("error-login-blocked-for-user"));
                assert_eq!(message.as_deref(), Some("Blocked"));
            }
            e => panic!("{e:?}"),
        }
    }

    #[test]
    fn api_error() {
        let b = br#"{"success":false,"error":"The required \"roomId\" param provided does not match any channel [error-room-not-found]","errorType":"error-room-not-found"}"#;
        let e = Error::from_response(400, None, b);
        assert_eq!(e.api_error_code(), Some("error-room-not-found"));
        assert!(!e.is_duplicate_room_name());
        // groups.create with a taken name (8.9.1).
        let b = br#"{"success":false,"error":"A channel with name 'x' exists [error-duplicate-channel-name]","errorType":"error-duplicate-channel-name","details":{"function":"RocketChat.getValidRoomName","channel_name":"x"}}"#;
        assert!(Error::from_response(400, None, b).is_duplicate_room_name());
        let b = br#"{"status":"error","message":"Something broke"}"#;
        match Error::from_response(500, None, b) {
            Error::Api { message, error, .. } => {
                assert_eq!(message.as_deref(), Some("Something broke"));
                assert!(error.is_none());
            }
            e => panic!("{e:?}"),
        }
    }

    #[test]
    fn rate_limited() {
        let reset = chrono::Utc::now().timestamp_millis() + 30_000;
        let b = br#"{"success":false,"error":"Error, too many requests. Please slow down. You must wait 30 seconds before trying this endpoint again. [error-too-many-requests]"}"#;
        match Error::from_response(429, Some(reset), b) {
            Error::RateLimited { retry_after, .. } => {
                let s = retry_after.unwrap().as_secs();
                assert!((25..=30).contains(&s), "{s}");
            }
            e => panic!("{e:?}"),
        }
        assert!(matches!(
            Error::from_response(429, None, b"<html>"),
            Error::RateLimited {
                retry_after: None,
                ..
            }
        ));
    }

    #[test]
    fn non_json() {
        assert!(matches!(
            Error::from_response(502, None, b"Bad gateway"),
            Error::Status { status: 502, .. }
        ));
    }

    #[test]
    fn method_errors() {
        let e: MethodError = serde_json::from_str(
            r#"{"isClientSafe":true,"error":404,"reason":"Method 'x' not found","message":"Method 'x' not found [404]","errorType":"Meteor.Error"}"#,
        )
        .unwrap();
        assert_eq!(e.code().as_deref(), Some("404"));
        assert!(matches!(Error::from_method_error(e), Error::Method(_)));
        let e: MethodError = serde_json::from_str(
            r#"{"error":"totp-required","reason":"TOTP Required","details":{"method":"password","availableMethods":["password"]}}"#,
        )
        .unwrap();
        assert!(matches!(
            Error::from_method_error(e),
            Error::TwoFactorRequired(TwoFactorChallenge {
                method: TwoFactorMethod::Password,
                ..
            })
        ));
        let e: MethodError = serde_json::from_str(
            r#"{"error":"too-many-requests","reason":"Error, too many requests. Please slow down.","details":{"timeToReset":4321}}"#,
        )
        .unwrap();
        assert!(matches!(
            Error::from_method_error(e),
            Error::RateLimited { retry_after: Some(d), .. } if d.as_millis() == 4321
        ));
    }
}
