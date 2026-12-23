//! Where a request goes, and what the server is answered.
//!
//! The answer 406 makes Rocket.Chat delete the push token. A [`Reply`] can carry 406
//! only through three functions: [`send_reply`] for a token cached ours that Firebase
//! reported `UNREGISTERED` on a real send, [`apple_reply`] for one of ours that Apple
//! answered 410 for with a reason we know, and [`relay_reply`] when the relay was made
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
    /// Ask Firebase whether the token is ours (through the cache) and send it there;
    /// without Firebase, relay.
    Firebase,
    /// Our iPhone app: send it to this environment of Apple.
    Apple(ApnsEnv),
    /// Our iPhone app, and it cannot be sent. Never relayed: Rocket.Chat's gateway
    /// cannot deliver it, would see its text, and its 406 would delete the token.
    AppleRefused(NoApple),
}

/// Apple's two push services. A device token belongs to one of them and does not say to
/// which; the app's registered name does ([`AppleTopics`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ApnsEnv {
    /// TestFlight and the App Store.
    Production,
    /// Development builds.
    Sandbox,
}

impl ApnsEnv {
    pub fn as_str(self) -> &'static str {
        match self {
            ApnsEnv::Production => "production",
            ApnsEnv::Sandbox => "sandbox",
        }
    }
}

/// Why a push of our own app cannot go to Apple.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoApple {
    /// No key for its environment.
    NotConfigured,
    /// The configuration names another app.
    OtherTopic,
    /// A token for calls, which the app does not register.
    Voip,
}

/// The bundle id of Rustket for the iPhone. Always ours, whatever the configuration says:
/// a mistyped `topic` must not make its tokens foreign. (The bundle id of another build is
/// known from the configuration alone.)
pub const RUSTKET_TOPIC: &str = "io.github.sokolcloud.rustket";
/// Behind the bundle id in the name that a development build registers.
pub const SANDBOX_SUFFIX: &str = ".sandbox";
/// Rocket.Chat puts it behind the app's name when it sends to a token for calls.
pub const VOIP_SUFFIX: &str = ".voip";

/// Which registered names are our app's, and which keys there are.
#[derive(Clone, Debug, Default)]
pub struct AppleTopics {
    configured: Option<Topic>,
}

#[derive(Clone, Debug)]
struct Topic {
    name: String,
    production: bool,
    sandbox: bool,
}

impl AppleTopics {
    /// Without an `[apns]` table: [`Default`].
    pub fn new(topic: &str, production: bool, sandbox: bool) -> Self {
        Self {
            configured: Some(Topic {
                name: topic.to_string(),
                production,
                sandbox,
            }),
        }
    }

    /// Letter by letter: `None` for a name that is not ours.
    fn route(&self, registered: &str) -> Option<Route> {
        if let Some(t) = &self.configured
            && let Some(form) = Form::of(registered, &t.name)
        {
            return Some(match form {
                Form::App(env) => {
                    let key = match env {
                        ApnsEnv::Production => t.production,
                        ApnsEnv::Sandbox => t.sandbox,
                    };
                    if key {
                        Route::Apple(env)
                    } else {
                        Route::AppleRefused(NoApple::NotConfigured)
                    }
                }
                Form::Calls => Route::AppleRefused(NoApple::Voip),
            });
        }
        Some(Route::AppleRefused(
            match (Form::of(registered, RUSTKET_TOPIC)?, &self.configured) {
                (Form::Calls, _) => NoApple::Voip,
                (Form::App(_), Some(_)) => NoApple::OtherTopic,
                (Form::App(_), None) => NoApple::NotConfigured,
            },
        ))
    }
}

enum Form {
    App(ApnsEnv),
    Calls,
}

impl Form {
    fn of(registered: &str, topic: &str) -> Option<Self> {
        let rest = registered.strip_prefix(topic)?;
        let (rest, env) = match rest.strip_prefix(SANDBOX_SUFFIX) {
            Some(r) => (r, ApnsEnv::Sandbox),
            None => (rest, ApnsEnv::Production),
        };
        match rest {
            "" => Some(Form::App(env)),
            VOIP_SUFFIX => Some(Form::Calls),
            _ => None,
        }
    }
}

/// The one decision of where a request goes. `topic` is the app's registered name, which
/// only an `apn` request carries.
pub fn route(service: Service, topic: Option<&str>, ours: &AppleTopics) -> Route {
    match service {
        Service::Gcm => Route::Firebase,
        Service::Apn => topic.and_then(|t| ours.route(t)).unwrap_or(Route::Relay),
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
            status: status.status(),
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
pub enum Fixed {
    Ok,
    BadRequest,
    Unauthorized,
    NotFound,
    MethodNotAllowed,
    RequestTimeout,
    LengthRequired,
    PayloadTooLarge,
    Unprocessable,
    /// Our iPhone app without a key for it.
    AppleNotSetUp,
    /// Apple will not take this push, however often it comes.
    AppleRefused,
    HeadersTooLarge,
    BadGateway,
    Unavailable,
}

impl Fixed {
    fn status(self) -> u16 {
        match self {
            Fixed::Ok => 200,
            Fixed::BadRequest => 400,
            Fixed::Unauthorized => 401,
            Fixed::NotFound => 404,
            Fixed::MethodNotAllowed => 405,
            Fixed::RequestTimeout => 408,
            Fixed::LengthRequired => 411,
            Fixed::PayloadTooLarge => 413,
            Fixed::Unprocessable | Fixed::AppleNotSetUp | Fixed::AppleRefused => 422,
            Fixed::HeadersTooLarge => 431,
            Fixed::BadGateway => 502,
            Fixed::Unavailable => 503,
        }
    }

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
            Fixed::AppleNotSetUp => {
                "rustket push gateway: no Apple key for this app or this build of it (table [apns])"
            }
            Fixed::AppleRefused => {
                "rustket push gateway: Apple does not take this push or this device token"
            }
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
    Apple,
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
            Unavailable::Apple => "rustket push gateway: Apple did not take the push",
        }
    }
}

/// Why a relay is being made; it decides whether an upstream answer that ends the push
/// (406, 401, 422) may pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RelayBasis {
    /// The token is not ours: relay-only mode, a token cached (or just probed) as not
    /// ours, or an `apn` request of another app. Upstream's answer passes.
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

/// The outcome of a push to Apple.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppleOutcome {
    Sent,
    /// 410 with a reason we know: the token is dead.
    Gone,
    /// Nothing that a repeat could change.
    BadRequest,
    /// Apple does not know the token in this environment or for this app. That can be a
    /// mistake of ours (mixed keys), so it deletes nothing.
    WrongToken,
    /// Apple refuses the key or the topic, which only the operator can mend.
    Refused,
    /// Apple is busy or down.
    Busy,
    /// Anything we cannot tell the meaning of.
    Unclear,
    Network,
    Timeout,
    /// Not asked: no answer several times in a row, or the key was just refused.
    Paused,
}

/// The reasons of Apple's page "Handling notification responses from APNs".
pub const APPLE_REASONS: [&str; 32] = [
    "BadCollapseId",
    "BadDeviceToken",
    "BadExpirationDate",
    "BadMessageId",
    "BadPriority",
    "BadTopic",
    "DeviceTokenNotForTopic",
    "DuplicateHeaders",
    "IdleTimeout",
    "InvalidPushType",
    "MissingDeviceToken",
    "MissingTopic",
    "PayloadEmpty",
    "TopicDisallowed",
    "BadCertificate",
    "BadCertificateEnvironment",
    "ExpiredProviderToken",
    "Forbidden",
    "InvalidProviderToken",
    "MissingProviderToken",
    "UnrelatedKeyIdInToken",
    "BadEnvironmentKeyIdInToken",
    "BadPath",
    "MethodNotAllowed",
    "ExpiredToken",
    "Unregistered",
    "PayloadTooLarge",
    "TooManyProviderTokenUpdates",
    "TooManyRequests",
    "InternalServerError",
    "ServiceUnavailable",
    "Shutdown",
];

/// The `reason` of an answer's body, as far as it may be shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppleReason {
    Known(&'static str),
    /// Readable, and not on Apple's page.
    Other,
    /// No body, a cut one, or none with a reason.
    None,
}

impl AppleReason {
    pub fn of(body: &[u8]) -> Self {
        #[derive(serde::Deserialize)]
        struct Answer {
            reason: String,
        }
        match serde_json::from_slice::<Answer>(body) {
            Ok(a) if !a.reason.is_empty() => match APPLE_REASONS.iter().find(|r| **r == a.reason) {
                Some(r) => AppleReason::Known(r),
                None => AppleReason::Other,
            },
            _ => AppleReason::None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            AppleReason::Known(r) => r,
            AppleReason::Other => "other",
            AppleReason::None => "none",
        }
    }
}

/// What an answer of Apple's means. Two of them are worth a second try, which `apns`
/// decides; without it they are `Refused` (`ExpiredProviderToken`) and `Unclear`
/// (`IdleTimeout`).
pub fn apple_outcome(status: u16, reason: AppleReason) -> AppleOutcome {
    use AppleReason::{Known, Other};
    match (status, reason) {
        (200, _) => AppleOutcome::Sent,
        (410, Known("Unregistered" | "ExpiredToken")) => AppleOutcome::Gone,
        // Readable, and not that the token is dead: it ends the repeats, deletes nothing.
        (410, Known(_) | Other) => AppleOutcome::BadRequest,
        (400, Known("BadDeviceToken" | "DeviceTokenNotForTopic")) => AppleOutcome::WrongToken,
        (400, Known("TopicDisallowed" | "BadTopic")) => AppleOutcome::Refused,
        (400, Known("IdleTimeout")) => AppleOutcome::Unclear,
        (400, Known(_)) => AppleOutcome::BadRequest,
        (403, Known("Forbidden")) => AppleOutcome::BadRequest,
        (403, _) => AppleOutcome::Refused,
        (404 | 405 | 413, _) => AppleOutcome::BadRequest,
        (429, Known("TooManyProviderTokenUpdates")) => AppleOutcome::Refused,
        (429, Known("TooManyRequests")) | (500..=599, _) => AppleOutcome::Busy,
        _ => AppleOutcome::Unclear,
    }
}

/// The answer for a push of our iPhone app.
pub fn apple_reply(outcome: AppleOutcome) -> Reply {
    match outcome {
        AppleOutcome::Sent => Reply::fixed_status(Fixed::Ok),
        // Ours and dead: the server deletes the token.
        AppleOutcome::Gone => Reply {
            status: 406,
            body: Vec::new(),
            content_type: None,
        },
        AppleOutcome::BadRequest | AppleOutcome::WrongToken => {
            Reply::fixed_status(Fixed::AppleRefused)
        }
        AppleOutcome::Refused
        | AppleOutcome::Busy
        | AppleOutcome::Unclear
        | AppleOutcome::Network
        | AppleOutcome::Timeout
        | AppleOutcome::Paused => Reply::unavailable(Unavailable::Apple),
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
            Fixed::AppleNotSetUp,
            Fixed::AppleRefused,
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
            Unavailable::Apple,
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
        assert!(apple_reply(AppleOutcome::Gone).body().is_empty());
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

    fn apn(topic: &str, ours: &AppleTopics) -> Route {
        route(Service::Apn, Some(topic), ours)
    }

    #[test]
    fn a_foreign_apn_is_relayed_gcm_goes_to_firebase() {
        for ours in [
            AppleTopics::default(),
            AppleTopics::new(RUSTKET_TOPIC, true, true),
        ] {
            for topic in [
                None,
                Some("chat.rocket.ios"),
                Some("chat.rocket.ios.voip"),
                Some(""),
            ] {
                assert_eq!(route(Service::Apn, topic, &ours), Route::Relay);
            }
            // a gcm request says nothing about the app
            assert_eq!(
                route(Service::Gcm, Some(RUSTKET_TOPIC), &ours),
                Route::Firebase
            );
        }
    }

    #[test]
    fn our_topic_never_relays() {
        use ApnsEnv::{Production, Sandbox};
        use NoApple::{NotConfigured, OtherTopic, Voip};
        let no = Route::AppleRefused;
        let yes = Route::Apple;
        let app = RUSTKET_TOPIC.to_string();
        let (dev, call, dev_call) = (
            format!("{app}.sandbox"),
            format!("{app}.voip"),
            format!("{app}.sandbox.voip"),
        );
        for (ours, prod, sandbox) in [
            (AppleTopics::default(), no(NotConfigured), no(NotConfigured)),
            (
                AppleTopics::new(&app, true, true),
                yes(Production),
                yes(Sandbox),
            ),
            (
                AppleTopics::new(&app, true, false),
                yes(Production),
                no(NotConfigured),
            ),
            (
                AppleTopics::new(&app, false, true),
                no(NotConfigured),
                yes(Sandbox),
            ),
            // another app, and a slip of the pen
            (
                AppleTopics::new("org.example.app", true, true),
                no(OtherTopic),
                no(OtherTopic),
            ),
            (
                AppleTopics::new("io.github.sokolcloud.rustkte", true, true),
                no(OtherTopic),
                no(OtherTopic),
            ),
        ] {
            assert_eq!(apn(&app, &ours), prod, "{ours:?}");
            assert_eq!(apn(&dev, &ours), sandbox, "{ours:?}");
            assert_eq!(apn(&call, &ours), no(Voip), "{ours:?}");
            assert_eq!(apn(&dev_call, &ours), no(Voip), "{ours:?}");
        }
        // the other app is ours too, in each of its forms
        let ours = AppleTopics::new("org.example.app", true, false);
        assert_eq!(apn("org.example.app", &ours), yes(Production));
        assert_eq!(apn("org.example.app.sandbox", &ours), no(NotConfigured));
        assert_eq!(apn("org.example.app.sandbox.voip", &ours), no(Voip));
    }

    #[test]
    fn a_topic_is_ours_only_letter_by_letter() {
        let ours = AppleTopics::new(RUSTKET_TOPIC, true, true);
        for t in [
            "IO.github.sokolcloud.rustket",
            "io.github.sokolcloud.rustket ",
            " io.github.sokolcloud.rustket",
            "io.github.sokolcloud.rustket.",
            "io.github.sokolcloud.rustket.Sandbox",
            "io.github.sokolcloud.rustket.sandbox.sandbox",
            "io.github.sokolcloud.rustket.voip.sandbox",
            "io.github.sokolcloud.rustket.trial",
            "io.github.sokolcloud.rustkets",
            "io.github.sokolcloud",
            "chat.rocket.ios",
        ] {
            assert_eq!(apn(t, &ours), Route::Relay, "{t}");
        }
    }

    /// Every reason of Apple's page, two unknown ones, and bodies without one.
    fn bodies() -> Vec<(Vec<u8>, &'static str)> {
        let with =
            |r: &str| format!(r#"{{"reason":"{r}","timestamp":1454948015990}}"#).into_bytes();
        let mut all: Vec<_> = APPLE_REASONS.iter().map(|r| (with(r), *r)).collect();
        all.push((with("SomethingNew"), "other"));
        all.push((with("unregistered"), "other"));
        for broken in [
            &b""[..],
            br#"{"reason":"Unregi"#,
            br#"{"reason":""}"#,
            br#"{"reason":5}"#,
            br#"{"timestamp":1}"#,
            b"<html>Unregistered</html>",
            b"\xff\xfe",
        ] {
            all.push((broken.to_vec(), "none"));
        }
        all
    }

    #[test]
    fn only_a_410_with_a_known_reason_is_a_406() {
        let mut gone = 0;
        for status in 200..=599u16 {
            for (body, reason) in bodies() {
                let r = AppleReason::of(&body);
                assert_eq!(r.as_str(), reason);
                let reply = apple_reply(apple_outcome(status, r));
                let dead = status == 410 && ["Unregistered", "ExpiredToken"].contains(&reason);
                assert_eq!(reply.status() == 406, dead, "{status} {reason}");
                gone += u32::from(dead);
            }
        }
        assert_eq!(gone, 2);
    }

    #[test]
    fn every_answer_has_one_row() {
        use AppleOutcome::*;
        for status in 200..=599u16 {
            for (body, reason) in bodies() {
                let want = match (status, reason) {
                    (200, _) => Sent,
                    (410, "Unregistered" | "ExpiredToken") => Gone,
                    (410, "none") => Unclear,
                    (410, _) => BadRequest,
                    (400, "BadDeviceToken" | "DeviceTokenNotForTopic") => WrongToken,
                    (400, "TopicDisallowed" | "BadTopic") => Refused,
                    (400, "IdleTimeout" | "other" | "none") => Unclear,
                    (400, _) => BadRequest,
                    (403, "Forbidden") => BadRequest,
                    (403, _) => Refused,
                    (404 | 405 | 413, _) => BadRequest,
                    (429, "TooManyProviderTokenUpdates") => Refused,
                    (429, "TooManyRequests") => Busy,
                    (500..=599, _) => Busy,
                    _ => Unclear,
                };
                let got = apple_outcome(status, AppleReason::of(&body));
                assert_eq!(got, want, "{status} {reason}");
                let answer = match want {
                    Sent => 200,
                    Gone => 406,
                    BadRequest | WrongToken => 422,
                    _ => 503,
                };
                assert_eq!(apple_reply(got).status(), answer, "{status} {reason}");
            }
        }
        for o in [Network, Timeout, Paused] {
            assert_eq!(apple_reply(o).status(), 503);
        }
    }
}
