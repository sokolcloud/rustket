//! Cloneable error wrapper for messages and user-facing error texts.

use std::fmt;
use std::sync::Arc;

use rust_i18n::t;

/// A `rocketchat::Error` that can travel inside a (cloneable) iced message.
#[derive(Clone)]
pub struct Failure(pub Arc<rocketchat::Error>);

impl Failure {
    pub fn error(&self) -> &rocketchat::Error {
        &self.0
    }

    /// Localised, user-facing text.
    pub fn user_text(&self) -> String {
        user_text(&self.0)
    }
}

impl From<rocketchat::Error> for Failure {
    fn from(e: rocketchat::Error) -> Self {
        Self(Arc::new(e))
    }
}

impl fmt::Debug for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&*self.0, f)
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&*self.0, f)
    }
}

pub type Res<T> = Result<T, Failure>;

/// The result of an action whose answer carries a record, where only its
/// success is read (a join, a team room change): a record the gate refused
/// (`Error::Refused`) came with a success answer, so the server acted and
/// it reads as done. Any other error stays. Not for calls whose record is
/// used (`im.create`, room creation).
pub fn acted(r: Res<()>) -> Res<()> {
    match r {
        Err(f) if matches!(f.error(), rocketchat::Error::Refused) => {
            tracing::debug!("action done; its answer's record was refused");
            Ok(())
        }
        r => r,
    }
}

/// Maps a protocol error to a short localised sentence.
pub fn user_text(e: &rocketchat::Error) -> String {
    use rocketchat::Error as E;
    match e {
        E::Unauthorized { code, .. } => match code.as_deref() {
            Some("error-login-blocked-for-user") | Some("error-login-blocked-for-ip") => {
                t!("errors.login_blocked").into_owned()
            }
            _ => t!("errors.unauthorized").into_owned(),
        },
        E::TwoFactorInvalid(_) => t!("errors.two_factor_invalid").into_owned(),
        E::TwoFactorRequired(_) => t!("errors.two_factor_required").into_owned(),
        E::Certificate { host, .. } => {
            t!("errors.certificate", host = host.as_deref().unwrap_or("?")).into_owned()
        }
        E::Tls(m) => t!("errors.tls", reason = m).into_owned(),
        E::Timeout(_) => t!("errors.timeout").into_owned(),
        E::RateLimited { .. } => t!("errors.rate_limited").into_owned(),
        E::Url(m) => t!("errors.bad_url", reason = m).into_owned(),
        E::Http(_) if e.is_transient() => t!("errors.network").into_owned(),
        E::Status { status: 404, .. } => t!("errors.not_rocketchat").into_owned(),
        E::BodyTooLarge => t!("errors.response_too_large").into_owned(),
        E::Refused | E::ServiceDataUnreadable => t!("errors.response_too_large").into_owned(),
        E::Api { message, error, .. } => message
            .clone()
            .or_else(|| error.clone())
            .unwrap_or_else(|| e.to_string()),
        _ => e.to_string(),
    }
}

/// Why a session could not start (`ConnectionState::Reconnecting`), as a
/// short localised sentence: the `errors.*` texts of [`user_text`], and the
/// WebSocket handshake answered with an HTTP status.
pub fn connect_text(f: &rocketchat::ConnectFailure) -> String {
    use rocketchat::ConnectFailureKind as K;
    match f.kind {
        K::Network => t!("errors.network").into_owned(),
        K::Timeout => t!("errors.timeout").into_owned(),
        K::RateLimited => t!("errors.rate_limited").into_owned(),
        // A server down behind its proxy; not the proxy's configuration.
        K::HttpStatus(status) if status >= 500 => {
            t!("errors.websocket_unavailable", status = status).into_owned()
        }
        K::HttpStatus(status) => t!("errors.websocket_status", status = status).into_owned(),
        K::Server | K::Other => t!("errors.unexpected_answer").into_owned(),
    }
}

/// The reason shown with the reconnecting state: from the second failed
/// attempt on, so that a one-off failure does not flash an error.
pub fn reconnect_reason(
    attempt: u32,
    reason: Option<&rocketchat::ConnectFailure>,
) -> Option<String> {
    reason.filter(|_| attempt >= 2).map(connect_text)
}

/// The reconnecting strip's text, with the reason of the failed start from
/// the second attempt on ([`reconnect_reason`]).
pub fn reconnecting_text(attempt: u32, reason: Option<&rocketchat::ConnectFailure>) -> String {
    match reconnect_reason(attempt, reason) {
        Some(error) => t!(
            "connection.reconnecting_reason",
            error = error,
            attempt = attempt
        )
        .into_owned(),
        None => t!("connection.reconnecting", attempt = attempt).into_owned(),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use rocketchat::{ConnectFailure, Error};

    use super::*;

    /// A body past its size bound has its own localised text.
    #[test]
    fn a_response_too_large_is_said_so() {
        let shown = user_text(&Error::BodyTooLarge);
        assert_eq!(shown, t!("errors.response_too_large"));
        assert_ne!(shown, "errors.response_too_large", "a missing key");
        assert_eq!(user_text(&Error::Refused), t!("errors.response_too_large"));
    }

    /// The reason shows from the second failed attempt on; a refused
    /// WebSocket handshake says so, with its status, and a network failure
    /// is the network text. Nothing of the error's own text gets through.
    #[test]
    fn reconnect_reason_from_the_second_attempt() {
        let handshake = ConnectFailure::of(&Error::Status {
            status: 404,
            body: "X-Auth-Token: SECRET".into(),
        });
        let refused = ConnectFailure::of(&Error::Io(std::io::Error::new(
            std::io::ErrorKind::ConnectionRefused,
            "https://user:SECRET@example.org",
        )));
        assert_eq!(reconnect_reason(1, Some(&handshake)), None);
        assert_eq!(reconnect_reason(2, None), None);
        let shown = reconnect_reason(2, Some(&handshake)).unwrap();
        assert_eq!(shown, t!("errors.websocket_status", status = 404));
        assert!(shown.contains("404"), "{shown}");
        let shown = reconnect_reason(5, Some(&refused)).unwrap();
        assert_eq!(shown, t!("errors.network"));
        // A server down behind its proxy is not blamed on the proxy.
        let down = ConnectFailure::of(&Error::Status {
            status: 502,
            body: String::new(),
        });
        let shown = reconnect_reason(2, Some(&down)).unwrap();
        assert_eq!(shown, t!("errors.websocket_unavailable", status = 502));
        assert!(shown.contains("502"), "{shown}");
        for f in [&handshake, &refused] {
            let text = reconnecting_text(3, Some(f));
            assert!(text.contains(&connect_text(f)), "{text}");
            assert!(!text.contains("SECRET"), "{text}");
            assert_eq!(
                reconnecting_text(1, Some(f)),
                t!("connection.reconnecting", attempt = 1)
            );
        }
    }
}
