use rocketchat::session::log_safe;

/// Errors returned to the Swift and Kotlin code. Every `reason` is safe to log
/// and to show: it never holds a secret, and never echoes user input.
///
/// The variants follow the desktop's error texts (`errors.*`), so the host can
/// pick a localised sentence by variant. Inside snapshots the same error
/// travels as [`ErrorInfo`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiError {
    // Not `message`: in Kotlin that field would clash with Throwable.message.
    /// A bug or an unexpected answer.
    #[error("internal error: {reason}")]
    Internal { reason: String },
    /// The host passed a value the call does not accept.
    #[error("invalid argument: {reason}")]
    InvalidArgument { reason: String },
    /// Not available on this platform or in this version.
    #[error("unsupported: {reason}")]
    Unsupported { reason: String },
    /// A required initialisation has not run (Android: `NativeBridge.initTls`;
    /// `Rustket.start` for calls that need the config).
    #[error("not initialized: {reason}")]
    NotInitialized { reason: String },
    /// The server address cannot be used.
    #[error("invalid server address: {reason}")]
    InvalidUrl { reason: String },
    /// The server could not be reached (worth retrying).
    #[error("network error: {reason}")]
    Network { reason: String },
    /// The server did not answer in time.
    #[error("timed out")]
    Timeout,
    /// The server certificate is not trusted.
    #[error("certificate not trusted{}", .host.as_deref().map(|h| format!(" for {h}")).unwrap_or_default())]
    Certificate { host: Option<String> },
    /// The TLS handshake failed for another reason.
    #[error("TLS error: {reason}")]
    Tls { reason: String },
    /// The address answers, but not as a Rocket.Chat server.
    #[error("not a Rocket.Chat server")]
    NotRocketChat,
    /// The server asks to slow down; `retry_after_ms` when it said for how long.
    #[error("rate limited")]
    RateLimited { retry_after_ms: Option<u64> },
    /// The credentials or the session token were rejected; with
    /// `TwoFactorAttemptsExceeded`, too many wrong two-factor codes, and the
    /// prompt stays.
    #[error("unauthorized ({rejection:?})")]
    Unauthorized { rejection: AuthRejection },
    /// The two-factor code was wrong or expired; the prompt stays.
    #[error("invalid two-factor code")]
    TwoFactorInvalid,
    /// The server refused the request; `reason` is its message.
    #[error("server error: {reason}")]
    Server { reason: String },
    /// A two-factor code or a confirmation came with no login waiting for it.
    #[error("no login in progress")]
    NoLoginInProgress,
    /// The account is signed out.
    #[error("not signed in")]
    NotSignedIn,
    /// The call needs a live connection (suspended, or not connected yet).
    #[error("not connected")]
    NotConnected,
    /// No configured server has this id.
    #[error("unknown server")]
    UnknownServer,
    /// The room is not (or no longer) in the account's room list.
    #[error("unknown room")]
    UnknownRoom,
    /// The server is configured already, as `server_id`.
    #[error("server already added")]
    ServerExists { server_id: String },
    /// The room is end-to-end encrypted, which this version cannot send to.
    #[error("the room requires encryption")]
    EncryptionRequired,
    /// The message is longer than the server's limit of `max` UTF-16 units.
    #[error("message longer than {max}")]
    MessageTooLong { max: u32 },
    /// The operation was cancelled (a newer login, `cancel_login`, shutdown).
    #[error("cancelled")]
    Cancelled,
    /// The account stopped after an internal failure; `Account.reconnect`
    /// restarts it while its `Rustket` exists.
    #[error("account stopped")]
    AccountStopped,
    /// The server's address is `http://` and not this device (loopback),
    /// and the host does not allow cleartext (`Rustket.set_allow_cleartext`):
    /// nothing was sent. A screen can say that the app connects only over
    /// HTTPS. `reason` never quotes the address.
    #[error("cleartext not allowed: {reason}")]
    CleartextNotAllowed { reason: String },
}

/// Why the server refused credentials or a token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum AuthRejection {
    /// Wrong user name or password, or a token the server does not accept.
    InvalidCredentials,
    /// Too many failed attempts: the server blocks this user or address for a
    /// while (`error-login-blocked-for-user`, `error-login-blocked-for-ip`).
    LoginBlocked,
    /// Too many wrong two-factor codes (`totp-max-attempts`; Rocket.Chat
    /// counts the wrong answers to an e-mailed code, five by default, and
    /// sets no limit for authenticator codes). The code was refused and the
    /// prompt stays (`LoginScreen.two_factor`), as after `TwoFactorInvalid`,
    /// but the code mailed before can no longer be counted on: tell the user
    /// to get a new code. `resend_email_code` has the server mail a new one
    /// at once. Otherwise the next code submitted makes the server mail a
    /// new code; that submission is still checked against the code mailed
    /// before, so a wrong one is refused and the new mailed code is the one
    /// to enter. With a limit of two or more (the default five) that refusal
    /// is `TwoFactorInvalid` and the prompt shows `code_sent`; a server that
    /// allows a single wrong code answers `TwoFactorAttemptsExceeded` again,
    /// and the mail it sent does not show in the prompt.
    TwoFactorAttemptsExceeded,
    /// Another refusal (for example a request that needs a session).
    Other,
}

/// The error code of too many wrong two-factor codes. The REST login answers
/// it with status 401 (`rocketchat::Error::Unauthorized`); a DDP method or
/// another status leaves it in `Error::Method` or `Error::Api`.
const TOTP_MAX_ATTEMPTS: &str = "totp-max-attempts";

impl AuthRejection {
    /// From the code of `rocketchat::Error::Unauthorized` (`errorType` or
    /// `error` of the answer).
    fn classify(code: Option<&str>) -> Self {
        match code {
            Some("error-login-blocked-for-user" | "error-login-blocked-for-ip") => {
                Self::LoginBlocked
            }
            Some(TOTP_MAX_ATTEMPTS) => Self::TwoFactorAttemptsExceeded,
            None => Self::InvalidCredentials,
            Some(c)
                if c.eq_ignore_ascii_case("unauthorized")
                    || c == "error-invalid-credentials"
                    || c == "error-login-failed" =>
            {
                Self::InvalidCredentials
            }
            Some(_) => Self::Other,
        }
    }
}

impl FfiError {
    pub(crate) fn internal(reason: impl Into<String>) -> Self {
        Self::Internal {
            reason: reason.into(),
        }
    }

    pub(crate) fn invalid_argument(reason: impl Into<String>) -> Self {
        Self::InvalidArgument {
            reason: reason.into(),
        }
    }

    pub(crate) fn not_initialized(reason: impl Into<String>) -> Self {
        Self::NotInitialized {
            reason: reason.into(),
        }
    }
}

/// [`FfiError`] without its `reason` text: the variant and its structured
/// fields. Used inside snapshots and notices through [`ErrorInfo`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum ErrorKind {
    /// See `FfiError::Internal`.
    Internal,
    /// See `FfiError::InvalidArgument`.
    InvalidArgument,
    /// See `FfiError::Unsupported`.
    Unsupported,
    /// See `FfiError::NotInitialized`.
    NotInitialized,
    /// See `FfiError::InvalidUrl`.
    InvalidUrl,
    /// See `FfiError::Network`.
    Network,
    /// See `FfiError::Timeout`.
    Timeout,
    Certificate {
        host: Option<String>,
    },
    Tls,
    NotRocketChat,
    RateLimited {
        retry_after_ms: Option<u64>,
    },
    Unauthorized {
        rejection: AuthRejection,
    },
    TwoFactorInvalid,
    Server,
    NoLoginInProgress,
    NotSignedIn,
    NotConnected,
    UnknownServer,
    UnknownRoom,
    ServerExists {
        server_id: String,
    },
    EncryptionRequired,
    MessageTooLong {
        max: u32,
    },
    Cancelled,
    AccountStopped,
    /// See `FfiError::CleartextNotAllowed`.
    CleartextNotAllowed,
}

/// An [`FfiError`] as a value, for records (snapshots, notices, failed sends):
/// `reason` is the variant's text field when it has one. Log-safe like
/// `FfiError`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, uniffi::Record)]
pub struct ErrorInfo {
    pub kind: ErrorKind,
    pub reason: Option<String>,
}

impl From<&FfiError> for ErrorInfo {
    fn from(e: &FfiError) -> Self {
        use ErrorKind as K;
        use FfiError as F;
        let (kind, reason) = match e {
            F::Internal { reason } => (K::Internal, Some(reason)),
            F::InvalidArgument { reason } => (K::InvalidArgument, Some(reason)),
            F::Unsupported { reason } => (K::Unsupported, Some(reason)),
            F::NotInitialized { reason } => (K::NotInitialized, Some(reason)),
            F::InvalidUrl { reason } => (K::InvalidUrl, Some(reason)),
            F::Network { reason } => (K::Network, Some(reason)),
            F::Timeout => (K::Timeout, None),
            F::Certificate { host } => (K::Certificate { host: host.clone() }, None),
            F::Tls { reason } => (K::Tls, Some(reason)),
            F::NotRocketChat => (K::NotRocketChat, None),
            F::RateLimited { retry_after_ms } => (
                K::RateLimited {
                    retry_after_ms: *retry_after_ms,
                },
                None,
            ),
            F::Unauthorized { rejection } => (
                K::Unauthorized {
                    rejection: *rejection,
                },
                None,
            ),
            F::TwoFactorInvalid => (K::TwoFactorInvalid, None),
            F::Server { reason } => (K::Server, Some(reason)),
            F::NoLoginInProgress => (K::NoLoginInProgress, None),
            F::NotSignedIn => (K::NotSignedIn, None),
            F::NotConnected => (K::NotConnected, None),
            F::UnknownServer => (K::UnknownServer, None),
            F::UnknownRoom => (K::UnknownRoom, None),
            F::ServerExists { server_id } => (
                K::ServerExists {
                    server_id: server_id.clone(),
                },
                None,
            ),
            F::EncryptionRequired => (K::EncryptionRequired, None),
            F::MessageTooLong { max } => (K::MessageTooLong { max: *max }, None),
            F::Cancelled => (K::Cancelled, None),
            F::AccountStopped => (K::AccountStopped, None),
            F::CleartextNotAllowed { reason } => (K::CleartextNotAllowed, Some(reason)),
        };
        Self {
            kind,
            reason: reason.cloned(),
        }
    }
}

impl From<FfiError> for ErrorInfo {
    fn from(e: FfiError) -> Self {
        Self::from(&e)
    }
}

impl From<&rocketchat::Error> for ErrorInfo {
    fn from(e: &rocketchat::Error) -> Self {
        Self::from(&FfiError::from(e))
    }
}

/// Why a session could not start (`Connection::Reconnecting`), in the
/// variants of [`FfiError`]. The failure's text is already log-safe.
impl From<&rocketchat::ConnectFailure> for ErrorInfo {
    fn from(f: &rocketchat::ConnectFailure) -> Self {
        use rocketchat::ConnectFailureKind as K;
        let reason = f.text.clone();
        Self::from(match f.kind {
            // `FfiError::Network` says "network error" itself.
            K::Network => FfiError::Network {
                reason: f
                    .text
                    .strip_prefix("network error: ")
                    .map_or(reason, str::to_owned),
            },
            K::Timeout => FfiError::Timeout,
            K::RateLimited => FfiError::RateLimited {
                retry_after_ms: None,
            },
            // A WebSocket handshake answered with an HTTP status: the
            // server (or its proxy) refused the connection.
            K::HttpStatus(_) | K::Server => FfiError::Server { reason },
            K::Other => FfiError::Internal { reason },
        })
    }
}

/// The reason of an unexpected foreign exception. Kotlin passes the whole stack
/// trace: only its first line (class and message) is kept, escaped and capped.
pub(crate) fn callback_reason(e: &uniffi::UnexpectedUniFFICallbackError) -> String {
    log_safe(e.reason.lines().next().unwrap_or_default())
}

/// A foreign callback that throws something other than `FfiError` (or breaks the
/// FFI contract) becomes `Internal` instead of a panic in the generated code.
impl From<uniffi::UnexpectedUniFFICallbackError> for FfiError {
    fn from(e: uniffi::UnexpectedUniFFICallbackError) -> Self {
        Self::internal(format!("foreign callback failed: {}", callback_reason(&e)))
    }
}

/// The classification of the desktop's `user_text` (crates/rustket/src/error.rs).
/// Texts go through `log_safe`: server-controlled text is escaped and capped.
impl From<&rocketchat::Error> for FfiError {
    fn from(e: &rocketchat::Error) -> Self {
        use rocketchat::Error as E;
        match e {
            E::Unauthorized { code, .. } => Self::Unauthorized {
                rejection: AuthRejection::classify(code.as_deref()),
            },
            E::TwoFactorInvalid(_) => Self::TwoFactorInvalid,
            E::Method(m) if m.code().as_deref() == Some(TOTP_MAX_ATTEMPTS) => Self::Unauthorized {
                rejection: AuthRejection::TwoFactorAttemptsExceeded,
            },
            E::Api { .. } if e.api_error_code() == Some(TOTP_MAX_ATTEMPTS) => Self::Unauthorized {
                rejection: AuthRejection::TwoFactorAttemptsExceeded,
            },
            // Login turns a challenge into `LoginOutcome::TwoFactorRequired`
            // before it could get here.
            E::TwoFactorRequired(_) => Self::internal("unexpected two-factor challenge"),
            E::Certificate { host, .. } => Self::Certificate { host: host.clone() },
            E::Tls(m) => Self::Tls {
                reason: log_safe(m),
            },
            E::Timeout(_) => Self::Timeout,
            E::RateLimited { retry_after, .. } => Self::RateLimited {
                retry_after_ms: retry_after
                    .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX)),
            },
            E::Url(m) => Self::InvalidUrl {
                reason: log_safe(m),
            },
            E::Http(_) if e.is_transient() => Self::Network {
                reason: log_safe(e),
            },
            E::Status { status: 404, .. } => Self::NotRocketChat,
            // Fixed texts: neither error carries anything the server sent.
            E::Refused => Self::Server {
                reason: "the server sent a record that is too large to load".into(),
            },
            E::BodyTooLarge => Self::Server {
                reason: "the server's response is too large to load".into(),
            },
            E::Api { message, error, .. } => Self::Server {
                reason: message
                    .as_deref()
                    .or(error.as_deref())
                    .map_or_else(|| log_safe(e), log_safe),
            },
            _ => Self::internal(log_safe(e)),
        }
    }
}

impl From<rocketchat::Error> for FfiError {
    fn from(e: rocketchat::Error) -> Self {
        Self::from(&e)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use rocketchat::{Error as E, TwoFactorChallenge, TwoFactorMethod};

    /// A connect failure keeps its kind; a network one does not repeat
    /// "network error" in its reason.
    #[test]
    fn connect_failures() {
        let refused = rocketchat::ConnectFailure::of(&E::Io(std::io::Error::new(
            std::io::ErrorKind::ConnectionRefused,
            "refused",
        )));
        let info = ErrorInfo::from(&refused);
        assert_eq!(info.kind, ErrorKind::Network);
        assert_eq!(info.reason.as_deref(), Some("connection refused"));
        let status = rocketchat::ConnectFailure::of(&E::Status {
            status: 404,
            body: String::new(),
        });
        let info = ErrorInfo::from(&status);
        assert_eq!(info.kind, ErrorKind::Server);
        assert_eq!(
            info.reason.as_deref(),
            Some("WebSocket handshake answered with HTTP 404")
        );
    }

    fn challenge() -> TwoFactorChallenge {
        TwoFactorChallenge {
            method: TwoFactorMethod::Email,
            available_methods: vec![TwoFactorMethod::Email],
            email_or_username: None,
            code_generated: None,
            code_expires: None,
        }
    }

    fn api(message: Option<&str>, error: Option<&str>) -> E {
        E::Api {
            status: 400,
            error: error.map(str::to_owned),
            error_type: None,
            message: message.map(str::to_owned),
            details: None,
        }
    }

    // `Network` needs a real `reqwest::Error`: the server_info tests cover it.
    #[test]
    fn maps_every_class() {
        assert_eq!(
            FfiError::from(E::Unauthorized {
                message: Some("Blocked".into()),
                code: Some("error-login-blocked-for-user".into()),
            }),
            FfiError::Unauthorized {
                rejection: AuthRejection::LoginBlocked
            }
        );
        assert_eq!(
            FfiError::from(E::Unauthorized {
                message: Some("Blocked".into()),
                code: Some("error-login-blocked-for-ip".into()),
            }),
            FfiError::Unauthorized {
                rejection: AuthRejection::LoginBlocked
            }
        );
        // login_unauthorized.json and a body that is not JSON.
        for code in [Some("Unauthorized"), None] {
            assert_eq!(
                FfiError::from(E::Unauthorized {
                    message: Some("Unauthorized".into()),
                    code: code.map(str::to_owned),
                }),
                FfiError::Unauthorized {
                    rejection: AuthRejection::InvalidCredentials
                }
            );
        }
        // error_not_logged_in.json
        assert_eq!(
            FfiError::from(E::Unauthorized {
                message: Some("You must be logged in to do this.".into()),
                code: Some("You must be logged in to do this.".into()),
            }),
            FfiError::Unauthorized {
                rejection: AuthRejection::Other
            }
        );
        assert!(matches!(
            FfiError::from(E::TwoFactorRequired(challenge())),
            FfiError::Internal { reason } if reason.contains("two-factor")
        ));
        assert_eq!(
            FfiError::from(E::TwoFactorInvalid(challenge())),
            FfiError::TwoFactorInvalid
        );
        assert_eq!(
            FfiError::from(E::Certificate {
                host: Some("chat.example.com".into()),
                reason: "UnknownIssuer".into(),
            }),
            FfiError::Certificate {
                host: Some("chat.example.com".into())
            }
        );
        assert_eq!(
            FfiError::from(E::Certificate {
                host: None,
                reason: "UnknownIssuer".into()
            }),
            FfiError::Certificate { host: None }
        );
        assert_eq!(
            FfiError::from(E::Tls("handshake failure".into())),
            FfiError::Tls {
                reason: "handshake failure".into()
            }
        );
        assert_eq!(FfiError::from(E::Timeout("request")), FfiError::Timeout);
        assert_eq!(
            FfiError::from(E::RateLimited {
                retry_after: None,
                message: Some("slow down".into())
            }),
            FfiError::RateLimited {
                retry_after_ms: None
            }
        );
        assert_eq!(
            FfiError::from(E::RateLimited {
                retry_after: Some(std::time::Duration::from_millis(1500)),
                message: None
            }),
            FfiError::RateLimited {
                retry_after_ms: Some(1500)
            }
        );
        assert_eq!(
            FfiError::from(E::RateLimited {
                retry_after: Some(std::time::Duration::MAX),
                message: None
            }),
            FfiError::RateLimited {
                retry_after_ms: Some(u64::MAX)
            }
        );
        assert_eq!(
            FfiError::from(E::Url("missing host".into())),
            FfiError::InvalidUrl {
                reason: "missing host".into()
            }
        );
        assert_eq!(
            FfiError::from(E::Status {
                status: 404,
                body: "Not Found".into()
            }),
            FfiError::NotRocketChat
        );
        assert!(matches!(
            FfiError::from(E::Status {
                status: 502,
                body: "Bad gateway".into()
            }),
            FfiError::Internal { .. }
        ));
        assert_eq!(
            FfiError::from(api(Some("Room not found"), Some("error-room"))),
            FfiError::Server {
                reason: "Room not found".into()
            }
        );
        assert_eq!(
            FfiError::from(api(None, Some("error-room"))),
            FfiError::Server {
                reason: "error-room".into()
            }
        );
        assert!(matches!(
            FfiError::from(api(None, None)),
            FfiError::Server { reason } if reason.contains("unknown error")
        ));
        assert!(matches!(
            FfiError::from(E::Protocol("unexpected".into())),
            FfiError::Internal { reason } if reason.contains("unexpected")
        ));
        assert!(matches!(
            FfiError::from(E::Redirect {
                location: "https://other.example".into(),
                cross_origin: true
            }),
            FfiError::Internal { .. }
        ));
    }

    /// The transport's bounds are the server's doing: fixed texts, nothing
    /// the server sent.
    #[test]
    fn bounds_are_server_errors() {
        assert_eq!(
            FfiError::from(E::Refused),
            FfiError::Server {
                reason: "the server sent a record that is too large to load".into()
            }
        );
        assert_eq!(
            FfiError::from(E::BodyTooLarge),
            FfiError::Server {
                reason: "the server's response is too large to load".into()
            }
        );
    }

    /// Too many wrong two-factor codes, in the forms the facade may get it:
    /// the REST login's 401 (as Rocket.Chat 8.9.1 answered a live probe),
    /// a DDP method error, and another status. Only that code.
    #[test]
    fn too_many_wrong_codes_is_its_own_rejection() {
        let exceeded = FfiError::Unauthorized {
            rejection: AuthRejection::TwoFactorAttemptsExceeded,
        };
        let rest = br#"{"success":false,"error":"totp-max-attempts","status":"error","message":"TOTP Maximun Failed Attempts Reached","details":{"method":"email","codeGenerated":false,"codeExpires":"2026-12-01T10:00:00.000Z","availableMethods":["email"]}}"#;
        let parsed = E::from_response(401, None, rest);
        assert!(matches!(parsed, E::Unauthorized { .. }), "{parsed:?}");
        assert_eq!(FfiError::from(&parsed), exceeded);
        let ddp = E::from_method_error(rocketchat::MethodError {
            error: Some(serde_json::json!("totp-max-attempts")),
            reason: Some("TOTP Maximun Failed Attempts Reached".into()),
            details: Some(serde_json::json!({"method": "email"})),
            ..Default::default()
        });
        assert_eq!(FfiError::from(&ddp), exceeded);
        assert_eq!(
            FfiError::from(api(
                Some("TOTP Maximun Failed Attempts Reached"),
                Some("totp-max-attempts")
            )),
            exceeded
        );
        // Other codes are not this one.
        for code in [
            "totp-invalid-attempts",
            "totp-max",
            "error-too-many-attempts",
        ] {
            assert_eq!(
                FfiError::from(E::Unauthorized {
                    message: None,
                    code: Some(code.into()),
                }),
                FfiError::Unauthorized {
                    rejection: AuthRejection::Other
                },
                "{code}"
            );
        }
        assert!(matches!(
            FfiError::from(E::from_method_error(rocketchat::MethodError {
                error: Some(serde_json::json!("error-not-allowed")),
                ..Default::default()
            })),
            FfiError::Internal { .. }
        ));
        assert_eq!(
            ErrorInfo::from(&exceeded).kind,
            ErrorKind::Unauthorized {
                rejection: AuthRejection::TwoFactorAttemptsExceeded
            }
        );
    }

    #[test]
    fn unexpected_callback_keeps_the_first_line() {
        let e = FfiError::from(uniffi::UnexpectedUniFFICallbackError {
            reason: "java.lang.IllegalStateException: x\u{202e}\n\tat a.b(C.kt:1)\nCaused by: y"
                .into(),
        });
        let FfiError::Internal { reason } = &e else {
            panic!("{e:?}");
        };
        assert!(reason.contains("IllegalStateException: x"), "{reason:?}");
        assert!(!reason.contains("at a.b"), "{reason:?}");
        assert!(!reason.contains("Caused by"), "{reason:?}");
        assert!(!reason.chars().any(char::is_control), "{reason:?}");
        assert!(!reason.contains('\u{202e}'), "{reason:?}");
    }

    #[test]
    fn server_text_is_escaped() {
        let e = FfiError::from(api(Some("line\nbreak\u{202e}"), None));
        let FfiError::Server { reason } = &e else {
            panic!("{e:?}");
        };
        assert!(!reason.chars().any(char::is_control), "{reason:?}");
        assert!(!reason.contains('\u{202e}'), "{reason:?}");
    }

    #[test]
    fn error_info_keeps_kind_fields_and_reason() {
        assert_eq!(
            ErrorInfo::from(FfiError::Server {
                reason: "Room not found".into()
            }),
            ErrorInfo {
                kind: ErrorKind::Server,
                reason: Some("Room not found".into())
            }
        );
        assert_eq!(
            ErrorInfo::from(&FfiError::ServerExists {
                server_id: "s1".into()
            }),
            ErrorInfo {
                kind: ErrorKind::ServerExists {
                    server_id: "s1".into()
                },
                reason: None
            }
        );
        assert_eq!(
            ErrorInfo::from(&E::RateLimited {
                retry_after: Some(std::time::Duration::from_secs(2)),
                message: Some("slow down".into())
            }),
            ErrorInfo {
                kind: ErrorKind::RateLimited {
                    retry_after_ms: Some(2000)
                },
                reason: None
            }
        );
        assert_eq!(
            ErrorInfo::from(FfiError::Unauthorized {
                rejection: AuthRejection::InvalidCredentials
            })
            .kind,
            ErrorKind::Unauthorized {
                rejection: AuthRejection::InvalidCredentials
            }
        );
        assert_eq!(
            ErrorInfo::from(FfiError::MessageTooLong { max: 5000 }).kind,
            ErrorKind::MessageTooLong { max: 5000 }
        );
        assert_eq!(
            ErrorInfo::from(FfiError::Cancelled),
            ErrorInfo {
                kind: ErrorKind::Cancelled,
                reason: None
            }
        );
    }
}
