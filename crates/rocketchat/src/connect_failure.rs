//! Why an attempt to connect failed, in a form that is safe to show and to
//! log.

use crate::Error;
use crate::proxy::ProxyFailure;

/// The kind of a failed connection attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ConnectFailureKind {
    /// The server could not be reached, or the connection broke while it was
    /// set up.
    Network,
    /// The server did not answer in time.
    Timeout,
    /// The WebSocket handshake was answered with this HTTP status instead of
    /// the upgrade: a proxy that passes only plain HTTP requests, a server
    /// that is down behind its proxy. ([`crate::Session::start`] returns no
    /// other HTTP status.)
    HttpStatus(u16),
    /// The proxy on the way to the server ended the attempt.
    Proxy(ProxyFailure),
    /// The server asked to slow down.
    RateLimited,
    /// The server refuses every sign-in over the live connection
    /// (`error-invalid-login-attempt`). Since 8.9.2 it does so where it
    /// cannot tell the caller's address, as behind a proxy with a wrong
    /// `HTTP_FORWARDED_COUNT`: only its administrator can change that. The
    /// token stays valid.
    SignInsRefused,
    /// The server answered the login or a subscription with an error.
    Server,
    /// Anything else: an unexpected answer, a rejected login, TLS.
    Other,
}

/// The server's code for [`ConnectFailureKind::SignInsRefused`].
pub const SIGN_INS_REFUSED: &str = "error-invalid-login-attempt";

/// Why an attempt to connect failed: its kind and a short English text for
/// logs. The text is fixed per kind and error variant, with at most an HTTP
/// status, an I/O error kind or the name of our own step: nothing the server
/// sent, no URL, no credential.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ConnectFailure {
    pub kind: ConnectFailureKind,
    pub text: String,
}

impl ConnectFailure {
    fn new(kind: ConnectFailureKind, text: impl Into<String>) -> Self {
        Self {
            kind,
            text: text.into(),
        }
    }

    /// The failure behind the code of a refused login, where the code alone
    /// tells it.
    pub(crate) fn of_login_code(code: &str) -> Option<Self> {
        (code == SIGN_INS_REFUSED).then(|| {
            Self::new(
                ConnectFailureKind::SignInsRefused,
                "the server refuses every sign-in (HTTP_FORWARDED_COUNT)",
            )
        })
    }

    /// The failure of an attempt that the proxy ended.
    pub fn of_proxy(failure: ProxyFailure) -> Self {
        use ProxyFailure as F;
        let text = match failure {
            F::Unusable => "proxy: address not usable",
            F::Unreachable => "proxy: not reachable",
            F::NoAnswer => "proxy: no answer",
            F::Timeout => "proxy: timed out",
            F::SignIn { refused: true } => "proxy: sign-in not accepted",
            F::SignIn { refused: false } => "proxy: sign-in needed",
            F::NoBasic => "proxy: kind of sign-in not supported",
            F::Refused => "proxy: did not connect to the server",
            F::BadAnswer => "proxy: unexpected answer",
        };
        Self::new(ConnectFailureKind::Proxy(failure), text)
    }

    /// Whether it does not pass by itself, so that it is said after the first
    /// failed attempt already.
    pub fn is_standing(&self) -> bool {
        use ProxyFailure as F;
        matches!(
            self.kind,
            ConnectFailureKind::SignInsRefused
                | ConnectFailureKind::Proxy(F::Unusable | F::SignIn { .. } | F::NoBasic)
        )
    }

    /// The failure that `e`, an error of [`crate::Session::start`],
    /// describes.
    pub fn of(e: &Error) -> Self {
        use ConnectFailureKind as K;
        match e {
            Error::Io(io) if io.kind() == std::io::ErrorKind::TimedOut => {
                Self::new(K::Timeout, "timed out")
            }
            Error::Io(io) => Self::new(K::Network, format!("network error: {}", io.kind())),
            Error::Http(h) if h.is_timeout() => Self::new(K::Timeout, "timed out"),
            Error::Http(_) if e.is_transient() => Self::new(K::Network, "network error"),
            Error::Http(_) => Self::new(K::Other, "HTTP request failed"),
            Error::Timeout(what) => Self::new(K::Timeout, format!("timed out: {what}")),
            Error::Status { status, .. } => Self::new(
                K::HttpStatus(*status),
                format!("WebSocket handshake answered with HTTP {status}"),
            ),
            Error::Proxy(failure) => Self::of_proxy(*failure),
            Error::RateLimited { .. } => Self::new(K::RateLimited, "rate limited"),
            Error::Method(m) => m
                .code()
                .as_deref()
                .and_then(Self::of_login_code)
                .unwrap_or_else(|| Self::new(K::Server, "server error")),
            Error::Api { .. } => Self::new(K::Server, "server error"),
            Error::Unauthorized { .. } => Self::new(K::Other, "unauthorized"),
            Error::TwoFactorRequired(_) | Error::TwoFactorInvalid(_) => {
                Self::new(K::Other, "two-factor authentication required")
            }
            Error::Redirect { .. } => Self::new(K::Other, "redirect not followed"),
            Error::Json(_) => Self::new(K::Other, "invalid JSON"),
            Error::Url(_) => Self::new(K::Other, "invalid URL"),
            Error::Destination => Self::new(K::Other, "destination not allowed"),
            Error::Tls(_) => Self::new(K::Other, "TLS error"),
            Error::Certificate { .. } => Self::new(K::Other, "certificate not trusted"),
            Error::Protocol(_) => Self::new(K::Other, "unexpected response"),
            Error::Refused => Self::new(K::Other, "record too large"),
            Error::ServiceDataUnreadable => Self::new(K::Other, "service data too large"),
            Error::BodyTooLarge => Self::new(K::Other, "response too large"),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::io;

    use super::*;

    const SECRET: &str = "SECRET-TOKEN";

    fn of(e: Error) -> ConnectFailure {
        let f = ConnectFailure::of(&e);
        let debug = format!("{f:?}");
        for needle in [SECRET, "user:pass", "example.org"] {
            assert!(!debug.contains(needle), "{debug} (from {e:?})");
        }
        f
    }

    #[test]
    fn kinds_and_texts() {
        use ConnectFailureKind as K;
        let refused = of(Error::Io(io::Error::new(
            io::ErrorKind::ConnectionRefused,
            format!("https://user:pass@example.org/websocket {SECRET}"),
        )));
        assert_eq!(refused.kind, K::Network);
        assert_eq!(refused.text, "network error: connection refused");
        let timed_out = of(Error::Io(io::Error::new(io::ErrorKind::TimedOut, SECRET)));
        assert_eq!(timed_out.kind, K::Timeout);
        assert_eq!(
            of(Error::Timeout("DDP connect")).text,
            "timed out: DDP connect"
        );
        let status = of(Error::Status {
            status: 404,
            body: format!("X-Auth-Token: {SECRET}"),
        });
        assert_eq!(status.kind, K::HttpStatus(404));
        assert_eq!(status.text, "WebSocket handshake answered with HTTP 404");
        assert_eq!(
            of(Error::RateLimited {
                retry_after: None,
                message: Some(SECRET.into())
            })
            .kind,
            K::RateLimited
        );
        let server = of(Error::Method(Box::new(crate::MethodError {
            error: Some(SECRET.into()),
            reason: Some(SECRET.into()),
            ..Default::default()
        })));
        assert_eq!(
            (server.kind, server.text.as_str()),
            (K::Server, "server error")
        );
        let refused = of(Error::Method(Box::new(crate::MethodError {
            error: Some(SIGN_INS_REFUSED.into()),
            reason: Some(SECRET.into()),
            ..Default::default()
        })));
        assert_eq!(refused.kind, K::SignInsRefused);
        assert!(refused.is_standing() && !server.is_standing());
        for e in [
            Error::Protocol(format!(
                "login failed: https://user:pass@example.org {SECRET}"
            )),
            Error::Url(format!("https://user:pass@example.org/?t={SECRET}")),
            Error::Tls(SECRET.into()),
            Error::Unauthorized {
                message: Some(SECRET.into()),
                code: Some(SECRET.into()),
            },
            Error::Redirect {
                location: format!("https://user:pass@example.org/{SECRET}"),
                cross_origin: true,
            },
            Error::Certificate {
                host: Some("example.org".into()),
                reason: SECRET.into(),
            },
        ] {
            assert_eq!(of(e).kind, K::Other);
        }
    }
}
