//! Where a request goes, and what the server is answered.
//!
//! The answer 406 makes Rocket.Chat delete the push token. A [`Reply`] can carry 406
//! only through two functions: [`send_reply`] for a token cached ours that Firebase
//! reported `UNREGISTERED` on a real send, and [`relay_reply`] when the relay was made
//! on [`RelayBasis::Foreign`]. Every other reply is built from a fixed status that is
//! not 406.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Service {
    Gcm,
    Apn,
}

impl Service {
    pub fn as_str(self) -> &'static str {
        match self {
            Service::Gcm => "gcm",
            Service::Apn => "apn",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    /// Forward to Rocket.Chat's gateway; the token is not ours.
    Relay,
    /// Ask Firebase whether the token is ours (through the cache) and send it there.
    Firebase,
}

/// The one decision of where a request goes when Firebase is configured.
///
/// Every `apn` request is relayed: the sender for Apple comes with the iOS app, and
/// then an `apn` request whose `topic` is our app is routed to it here.
pub fn route(service: Service, _token: &str) -> Route {
    match service {
        Service::Gcm => Route::Firebase,
        Service::Apn => Route::Relay,
    }
}

/// An answer to the Rocket.Chat server. Its `Debug` shows the status and the body's
/// length only: a relayed body may echo a token.
#[derive(Clone, PartialEq, Eq)]
pub struct Reply {
    status: u16,
    body: Vec<u8>,
    content_type: Option<String>,
}

impl std::fmt::Debug for Reply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Reply")
            .field("status", &self.status)
            .field("body_len", &self.body.len())
            .finish_non_exhaustive()
    }
}

impl Reply {
    fn text(status: Fixed, text: &'static str) -> Self {
        Self {
            status: status as u16,
            body: text.as_bytes().to_vec(),
            content_type: (!text.is_empty()).then(|| "text/plain".into()),
        }
    }

    pub fn status(&self) -> u16 {
        self.status
    }

    pub fn body(&self) -> &[u8] {
        &self.body
    }

    pub fn content_type(&self) -> Option<&str> {
        self.content_type.as_deref()
    }

    pub fn ok_text(text: &'static str) -> Self {
        Self::text(Fixed::Ok, text)
    }

    pub fn fixed_status(status: Fixed) -> Self {
        Self::text(status, status.text())
    }

    /// A 503 of the gateway's own.
    pub fn unavailable(why: Unavailable) -> Self {
        Self::text(Fixed::Unavailable, why.text())
    }
}

/// Statuses the gateway answers by itself. 406 is deliberately not among them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
pub enum Fixed {
    Ok = 200,
    BadRequest = 400,
    Unauthorized = 401,
    NotFound = 404,
    MethodNotAllowed = 405,
    RequestTimeout = 408,
    LengthRequired = 411,
    PayloadTooLarge = 413,
    Unprocessable = 422,
    HeadersTooLarge = 431,
    BadGateway = 502,
    Unavailable = 503,
}

impl Fixed {
    /// The answer's body. Rocket.Chat writes it to its log and nothing else of an
    /// answer, not even the status, so it says what is wrong. Constant texts only.
    fn text(self) -> &'static str {
        match self {
            Fixed::Ok => "",
            Fixed::BadRequest => "rustket push gateway: malformed request",
            Fixed::Unauthorized => {
                "rustket push gateway: this workspace is not in the gateway's list (workspaces)"
            }
            Fixed::NotFound => {
                "rustket push gateway: unknown address (check the path secret and a trailing slash)"
            }
            Fixed::MethodNotAllowed => "rustket push gateway: method not allowed",
            Fixed::RequestTimeout => "rustket push gateway: the request did not arrive in time",
            Fixed::LengthRequired => "rustket push gateway: the request has no Content-Length",
            Fixed::PayloadTooLarge => "rustket push gateway: the request is too large",
            Fixed::Unprocessable => "rustket push gateway: not a push request it can send",
            Fixed::HeadersTooLarge => "rustket push gateway: the request's headers are too large",
            Fixed::BadGateway => {
                "rustket push gateway: no usable answer from Rocket.Chat's gateway"
            }
            Fixed::Unavailable => "rustket push gateway: not available now",
        }
    }
}

/// Why the gateway answers 503. The server tries all of them again, except a push for
/// an incoming call, which it sends once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unavailable {
    Busy,
    Stopping,
    Deadline,
    UpstreamTimeout,
    UpstreamPaused,
    /// A relay that was refused while it was not known whose token it is.
    Unsure,
    Firebase,
}

impl Unavailable {
    fn text(self) -> &'static str {
        match self {
            Unavailable::Busy => "rustket push gateway: too many requests at once",
            Unavailable::Stopping => "rustket push gateway: stopping",
            Unavailable::Deadline => "rustket push gateway: not done in time",
            Unavailable::UpstreamTimeout => {
                "rustket push gateway: Rocket.Chat's gateway did not answer in time"
            }
            Unavailable::UpstreamPaused => {
                "rustket push gateway: Rocket.Chat's gateway does not answer; not asked for now"
            }
            Unavailable::Unsure => {
                "rustket push gateway: Firebase could not be asked about a token that Rocket.Chat's gateway refused"
            }
            Unavailable::Firebase => "rustket push gateway: Firebase did not take the push",
        }
    }
}

/// Why a relay is being made; it decides whether an upstream answer that ends the push
/// (406, 401, 422) may pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RelayBasis {
    /// The token is not ours: relay-only mode, a token cached (or just probed) as not
    /// ours, or an `apn` request. Upstream's answer passes.
    Foreign,
    /// The probe could not find out. An upstream 406 (the server would delete the
    /// token), 401 or 422 (it would not try again) becomes 503.
    Unsure,
}

/// What came back from Rocket.Chat's gateway.
pub enum UpstreamAnswer {
    Answered {
        status: u16,
        /// Already cut to the upstream body limit.
        body: Vec<u8>,
        content_type: Option<String>,
    },
    /// A network error or an answer that is not HTTP.
    Failed,
    /// The request's deadline left no time, or ran out.
    TimedOut,
    /// Not asked: it gave no answer several times in a row (`breaker`).
    Paused,
}

impl std::fmt::Debug for UpstreamAnswer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            UpstreamAnswer::Answered { status, body, .. } => f
                .debug_struct("Answered")
                .field("status", status)
                .field("body_len", &body.len())
                .finish_non_exhaustive(),
            UpstreamAnswer::Failed => f.write_str("Failed"),
            UpstreamAnswer::TimedOut => f.write_str("TimedOut"),
            UpstreamAnswer::Paused => f.write_str("Paused"),
        }
    }
}

/// The answer for a relayed request. A status Rocket.Chat cannot use (outside
/// 200..=599, or a redirect, which its fetch would follow without a `Location`)
/// becomes 502, which it retries.
pub fn relay_reply(answer: UpstreamAnswer, basis: RelayBasis) -> Reply {
    match answer {
        UpstreamAnswer::Failed => Reply::fixed_status(Fixed::BadGateway),
        UpstreamAnswer::TimedOut => Reply::unavailable(Unavailable::UpstreamTimeout),
        UpstreamAnswer::Paused => Reply::unavailable(Unavailable::UpstreamPaused),
        UpstreamAnswer::Answered { status, .. }
            if !(200..=599).contains(&status) || (300..400).contains(&status) =>
        {
            Reply::fixed_status(Fixed::BadGateway)
        }
        UpstreamAnswer::Answered {
            status: 401 | 406 | 422,
            ..
        } if basis == RelayBasis::Unsure => Reply::unavailable(Unavailable::Unsure),
        UpstreamAnswer::Answered {
            status,
            body,
            content_type,
        } => Reply {
            status,
            body,
            content_type,
        },
    }
}

/// Why a Firebase call did not give a clear answer (named in logs).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailKind {
    QuotaExceeded,
    Unavailable,
    Internal,
    ThirdPartyAuth,
    Unauthorized,
    Forbidden,
    OtherCode,
    Unreadable,
    Network,
    Timeout,
    NoAccessToken,
    TooLarge,
    /// Not asked: Google gave no answer several times in a row (`breaker`).
    Paused,
}

impl FailKind {
    pub fn as_str(self) -> &'static str {
        match self {
            FailKind::QuotaExceeded => "QUOTA_EXCEEDED",
            FailKind::Unavailable => "UNAVAILABLE",
            FailKind::Internal => "INTERNAL",
            FailKind::ThirdPartyAuth => "THIRD_PARTY_AUTH_ERROR",
            FailKind::Unauthorized => "http-401",
            FailKind::Forbidden => "http-403",
            FailKind::OtherCode => "other-error",
            FailKind::Unreadable => "unreadable-answer",
            FailKind::Network => "network-error",
            FailKind::Timeout => "timeout",
            FailKind::NoAccessToken => "no-access-token",
            FailKind::TooLarge => "message-too-large",
            FailKind::Paused => "paused",
        }
    }
}

/// The outcome of one `messages:send` call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendOutcome {
    Sent,
    Unregistered,
    SenderIdMismatch,
    InvalidArgument,
    Failed(FailKind),
}

impl SendOutcome {
    /// The `FcmError` code of a token-is-not-ours answer.
    pub fn not_ours_code(self) -> Option<&'static str> {
        match self {
            SendOutcome::Unregistered => Some("UNREGISTERED"),
            SendOutcome::SenderIdMismatch => Some("SENDER_ID_MISMATCH"),
            SendOutcome::InvalidArgument => Some("INVALID_ARGUMENT"),
            _ => None,
        }
    }
}

/// The answer for a real send of a token cached ours.
pub fn send_reply(outcome: SendOutcome) -> Reply {
    match outcome {
        SendOutcome::Sent => Reply::fixed_status(Fixed::Ok),
        // Ours and dead: the server deletes the token.
        SendOutcome::Unregistered => Reply {
            status: 406,
            body: Vec::new(),
            content_type: None,
        },
        SendOutcome::InvalidArgument => Reply::fixed_status(Fixed::Unprocessable),
        SendOutcome::SenderIdMismatch | SendOutcome::Failed(_) => {
            Reply::unavailable(Unavailable::Firebase)
        }
    }
}

/// What a probe (`validate_only`) says about a token.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProbeVerdict {
    Ours,
    NotOurs,
    Unknown(FailKind),
}

pub fn probe_verdict(outcome: SendOutcome) -> ProbeVerdict {
    match outcome {
        SendOutcome::Sent => ProbeVerdict::Ours,
        // The probe's message is constant, so only the token can be wrong.
        SendOutcome::Unregistered
        | SendOutcome::SenderIdMismatch
        | SendOutcome::InvalidArgument => ProbeVerdict::NotOurs,
        SendOutcome::Failed(k) => ProbeVerdict::Unknown(k),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answered(status: u16) -> UpstreamAnswer {
        UpstreamAnswer::Answered {
            status,
            body: b"x".to_vec(),
            content_type: None,
        }
    }

    #[test]
    fn unusable_upstream_statuses_become_502() {
        for s in [101, 199, 301, 302, 307, 399, 600, 999] {
            for basis in [RelayBasis::Foreign, RelayBasis::Unsure] {
                assert_eq!(relay_reply(answered(s), basis).status(), 502, "{s}");
            }
        }
        assert_eq!(
            relay_reply(UpstreamAnswer::TimedOut, RelayBasis::Foreign).status(),
            503
        );
    }

    #[test]
    fn debug_shows_no_body() {
        let r = relay_reply(
            UpstreamAnswer::Answered {
                status: 500,
                body: b"echo TOKENMARKER".to_vec(),
                content_type: None,
            },
            RelayBasis::Foreign,
        );
        assert!(!format!("{r:?}").contains("TOKENMARKER"));
        let a = UpstreamAnswer::Answered {
            status: 500,
            body: b"echo TOKENMARKER".to_vec(),
            content_type: None,
        };
        assert!(!format!("{a:?}").contains("TOKENMARKER"));
    }

    #[test]
    fn upstream_answers_pass_on_foreign_basis() {
        for s in [200, 401, 406, 422, 500, 599] {
            assert_eq!(relay_reply(answered(s), RelayBasis::Foreign).status(), s);
        }
        assert_eq!(
            relay_reply(UpstreamAnswer::Failed, RelayBasis::Foreign).status(),
            502
        );
    }

    #[test]
    fn unsure_relay_never_answers_406() {
        for (s, want) in [
            (200, 200),
            (400, 400),
            (401, 503),
            (406, 503),
            (422, 503),
            (500, 500),
        ] {
            let r = relay_reply(answered(s), RelayBasis::Unsure);
            assert_eq!(r.status(), want, "{s}");
        }
    }

    #[test]
    fn a_paused_peer_is_a_503() {
        for basis in [RelayBasis::Foreign, RelayBasis::Unsure] {
            assert_eq!(relay_reply(UpstreamAnswer::Paused, basis).status(), 503);
        }
        assert_eq!(
            send_reply(SendOutcome::Failed(FailKind::Paused)).status(),
            503
        );
    }

    #[test]
    fn refusals_say_who_and_why() {
        let fixed = [
            Fixed::BadRequest,
            Fixed::Unauthorized,
            Fixed::NotFound,
            Fixed::MethodNotAllowed,
            Fixed::RequestTimeout,
            Fixed::LengthRequired,
            Fixed::PayloadTooLarge,
            Fixed::Unprocessable,
            Fixed::HeadersTooLarge,
            Fixed::BadGateway,
            Fixed::Unavailable,
        ];
        let unavailable = [
            Unavailable::Busy,
            Unavailable::Stopping,
            Unavailable::Deadline,
            Unavailable::UpstreamTimeout,
            Unavailable::UpstreamPaused,
            Unavailable::Unsure,
            Unavailable::Firebase,
        ];
        let mut seen = std::collections::HashSet::new();
        for r in fixed
            .map(Reply::fixed_status)
            .into_iter()
            .chain(unavailable.map(Reply::unavailable))
        {
            let text = std::str::from_utf8(r.body()).expect("text");
            let why = text.strip_prefix("rustket push gateway: ");
            assert!(why.is_some_and(|w| !w.is_empty()), "{r:?}");
            assert!(text.len() < 120 && r.content_type() == Some("text/plain"));
            assert!(seen.insert(text.to_string()), "twice: {text}");
        }
        assert!(Reply::fixed_status(Fixed::Ok).body().is_empty());
        assert!(send_reply(SendOutcome::Unregistered).body().is_empty());
    }

    #[test]
    fn send_replies() {
        assert_eq!(send_reply(SendOutcome::Sent).status(), 200);
        assert_eq!(send_reply(SendOutcome::Unregistered).status(), 406);
        assert_eq!(send_reply(SendOutcome::SenderIdMismatch).status(), 503);
        assert_eq!(send_reply(SendOutcome::InvalidArgument).status(), 422);
        assert_eq!(
            send_reply(SendOutcome::Failed(FailKind::Timeout)).status(),
            503
        );
    }

    #[test]
    fn apn_is_relayed_gcm_goes_to_firebase() {
        assert_eq!(route(Service::Apn, "t"), Route::Relay);
        assert_eq!(route(Service::Gcm, "t"), Route::Firebase);
    }
}
