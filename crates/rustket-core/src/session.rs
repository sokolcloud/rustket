//! A running `rocketchat::Session` as the app holds it ([`SessionHandle`]),
//! the inputs that start one ([`SessionSpec`]) and its TLS context.

use std::hash::{Hash, Hasher};
use std::sync::Arc;

use rocketchat::rest::RestConfig;
use rocketchat::tls::{Fingerprint, parse_fingerprint};
use rocketchat::{
    Credentials, RestClient, ServerUrl, Session, SessionOptions, TlsConfig, TlsContext,
};

use crate::ServerId;
use crate::config::PinnedCertificate;

pub mod dispatch;
pub mod runner;
pub mod watch;

pub use dispatch::{Followup, apply_event, apply_event_for, map_connection};

/// Cheap, cloneable handle to a running session. The session closes when the
/// app drops its last handle (logout, token change, server removal).
#[derive(Clone)]
pub struct SessionHandle(pub Arc<Session>, LastDdpSession);

/// The DDP session id of the last live connection.
type LastDdpSession = Arc<std::sync::Mutex<Option<String>>>;

impl SessionHandle {
    pub fn rest(&self) -> &RestClient {
        self.0.rest()
    }

    pub fn session(&self) -> &Session {
        &self.0
    }

    pub fn new(session: Arc<Session>) -> Self {
        Self(session, LastDdpSession::default())
    }

    /// The DDP session id of the live connection, or of the last one while
    /// reconnecting (what `force_logout` names when it targets one session;
    /// the server may close the connection right after sending it).
    pub fn ddp_session_id(&self) -> Option<String> {
        let mut last = self
            .1
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(id) = self.0.ddp_session_id() {
            *last = Some(id);
        }
        last.clone()
    }
}

impl std::fmt::Debug for SessionHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("SessionHandle")
            .field(&self.0.server().as_str())
            .finish()
    }
}

/// Identity and inputs of a session: the hash changes with server, URL, user,
/// token, pins or an explicit retry `generation` (the desktop's iced
/// subscription restarts on it).
///
/// `config` is not part of that identity: an app starts all its sessions with
/// the same bounds.
#[derive(Clone)]
pub struct SessionSpec {
    pub server_id: ServerId,
    pub url: ServerUrl,
    pub credentials: Credentials,
    pub pins: Vec<(String, Fingerprint)>,
    pub generation: u64,
    pub config: SessionConfig,
}

/// The settings of a session and of its REST client; the defaults are the
/// desktop's.
#[derive(Debug, Clone, Default)]
pub struct SessionConfig {
    pub options: SessionOptions,
    pub rest: RestConfig,
}

impl std::fmt::Debug for SessionSpec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionSpec")
            .field("server_id", &self.server_id)
            .field("url", &self.url.as_str())
            .field("user_id", &self.credentials.user_id)
            .field("generation", &self.generation)
            .finish_non_exhaustive()
    }
}

impl Hash for SessionSpec {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.server_id.hash(state);
        self.url.as_str().hash(state);
        self.credentials.user_id.hash(state);
        self.credentials.auth_token.hash(state);
        self.pins.hash(state);
        self.generation.hash(state);
    }
}

pub fn tls_for(pins: &[(String, Fingerprint)]) -> Result<TlsContext, rocketchat::Error> {
    pins.iter()
        .fold(TlsConfig::new(), |c, (host, fp)| c.trust(host, *fp))
        .build()
}

/// The valid pins of a server entry; invalid ones are logged and skipped.
pub fn parse_pins(pins: &[PinnedCertificate]) -> Vec<(String, Fingerprint)> {
    pins.iter()
        .filter_map(|p| match parse_fingerprint(&p.sha256) {
            Ok(fp) => Some((p.host.clone(), fp)),
            Err(e) => {
                tracing::warn!(host = %p.host, error = %e, "ignoring invalid certificate pin");
                None
            }
        })
        .collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn hash_of(spec: &SessionSpec) -> u64 {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        spec.hash(&mut h);
        h.finish()
    }

    #[test]
    fn subscription_identity() {
        let spec = SessionSpec {
            server_id: ServerId("s1".into()),
            url: ServerUrl::parse("http://localhost:3000").unwrap(),
            credentials: Credentials::new("u1", "tok"),
            pins: vec![],
            generation: 0,
            config: SessionConfig::default(),
        };
        let same = spec.clone();
        assert_eq!(hash_of(&spec), hash_of(&same));
        let mut token = spec.clone();
        token.credentials.auth_token = "other".into();
        assert_ne!(hash_of(&spec), hash_of(&token));
        let mut server = spec.clone();
        server.server_id = ServerId("s2".into());
        assert_ne!(hash_of(&spec), hash_of(&server));
        let mut retry = spec.clone();
        retry.generation = 1;
        assert_ne!(hash_of(&spec), hash_of(&retry));
        let mut url = spec.clone();
        url.url = ServerUrl::parse("https://localhost:3000").unwrap();
        assert_ne!(hash_of(&spec), hash_of(&url));
        let mut user = spec.clone();
        user.credentials.user_id = "u2".into();
        assert_ne!(hash_of(&spec), hash_of(&user));
        let mut pins = spec.clone();
        pins.pins = vec![("localhost".into(), [1; 32])];
        assert_ne!(hash_of(&spec), hash_of(&pins));
        // Debug output never contains the token.
        assert!(!format!("{spec:?}").contains("tok\""));
        assert!(!format!("{spec:?}").contains("auth_token"));
    }

    #[test]
    fn parse_pins_skips_invalid() {
        let pin = |host: &str, sha256: String| PinnedCertificate {
            host: host.into(),
            sha256,
        };
        let colons = vec!["ab"; 32].join(":");
        let pins = parse_pins(&[
            pin("colons", colons),
            pin("plain", "01".repeat(32)),
            pin("short", "ab".repeat(31)),
            pin("not-hex", "zz".repeat(32)),
        ]);
        assert_eq!(
            pins,
            vec![
                ("colons".to_owned(), [0xab; 32]),
                ("plain".to_owned(), [0x01; 32]),
            ]
        );
        assert!(tls_for(&pins).is_ok());
    }
}
