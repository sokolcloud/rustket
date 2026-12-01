//! Unauthenticated server checks: `server_info` and the add-server probe.

use std::sync::Arc;

use rocketchat::session::log_safe;
use rocketchat::{RestClient, ServerUrl, TlsConfig};
use rustket_core::login::{ProbeError, ServerProbe};

use crate::dto::account::ServerCandidateInfo;
use crate::{FfiError, Rustket, platform_ready, runtime};

const CREDENTIALS_IN_URL: &str = "credentials in the server URL are not supported";

/// A Rocket.Chat server as `/api/info` describes it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ServerInfo {
    /// The normalised server URL (`https://host[:port][/prefix]`).
    pub url: String,
    /// The server version (without authentication only `major.minor`).
    pub version: String,
}

/// `GET /api/info` with the platform trust store and no pinned certificate;
/// `cleartext`: whether `http://` servers other than this device are allowed.
pub(crate) async fn fetch(url: &str, cleartext: bool) -> Result<ServerInfo, FfiError> {
    let server = parse(url)?;
    crate::cleartext::check(cleartext, &server)?;
    let tls = TlsConfig::new().build()?;
    let rest = RestClient::with_config(
        server.clone(),
        &tls,
        crate::cleartext::rest_config(cleartext, &server),
    )?;
    let info = rest.info().await.map_err(|e| match e {
        // A 200 answer that is not the JSON of /api/info: a web page, an SPA fallback.
        rocketchat::Error::Protocol(_) | rocketchat::Error::Json(_) => FfiError::NotRocketChat,
        e => e.into(),
    })?;
    let version = info
        .best_version()
        .filter(|v| !v.trim().is_empty())
        .ok_or(FfiError::NotRocketChat)?;
    Ok(ServerInfo {
        url: server.as_str().to_owned(),
        version: version.to_owned(),
    })
}

/// A probed server, ready for `Rustket.add_server`. Opaque, so the host cannot
/// forge the login metadata the account starts with.
#[derive(uniffi::Object)]
pub struct ServerCandidate {
    pub(crate) probe: ServerProbe,
    existing_server_id: Option<String>,
}

#[uniffi::export]
impl ServerCandidate {
    /// What the probe found. `existing_server_id` reflects the config at probe
    /// time.
    pub fn info(&self) -> ServerCandidateInfo {
        ServerCandidateInfo::new(&self.probe, self.existing_server_id.clone())
    }
}

#[uniffi::export]
impl Rustket {
    /// Checks the server at `url` (user input such as `chat.example.com`):
    /// `/api/info`, the public login settings and the login services, with the
    /// platform trust store. An untrusted certificate is `Certificate`; this
    /// version offers no way to trust it. `CleartextNotAllowed` for an
    /// `http://` server that is not this device unless `set_allow_cleartext`
    /// allows it (an address without a scheme is `https://`). Works before
    /// `start`, but only after it does `existing_server_id` see the
    /// configured servers.
    pub async fn probe_server(&self, url: String) -> Result<Arc<ServerCandidate>, FfiError> {
        let shared = self.shared.clone();
        let cleartext = shared.cleartext_allowed();
        runtime::run(async move {
            platform_ready()?;
            let probe = probe(&url, cleartext).await?;
            let existing_server_id = shared
                .config
                .read(|c| {
                    c.servers
                        .iter()
                        .find(|s| s.url == probe.url.as_str())
                        .map(|s| s.id.as_str().to_owned())
                })
                .ok()
                .flatten();
            Ok(Arc::new(ServerCandidate {
                probe,
                existing_server_id,
            }))
        })
        .await
    }

    /// Adds the probed server to the config and returns its account, signed
    /// out. `ServerExists` when its URL is configured already; `NotInitialized`
    /// before `start`.
    pub fn add_server(
        &self,
        candidate: Arc<ServerCandidate>,
    ) -> Result<Arc<crate::Account>, FfiError> {
        self.shared.add_server(&candidate.probe)
    }
}

/// The add-server probe: `fetch_meta` with the platform trust store and no
/// pinned certificate. The input is never echoed into an error. Its requests
/// all go to `server` (API calls follow only same-origin redirects), so the
/// check covers them.
pub(crate) async fn probe(url: &str, cleartext: bool) -> Result<ServerProbe, FfiError> {
    let server = parse(url)?;
    crate::cleartext::check(cleartext, &server)?;
    let probe = rustket_core::login::probe(server, Vec::new())
        .await
        .map_err(|e| match e {
            // The presented chain is dropped: no "trust this certificate" on
            // mobile yet.
            ProbeError::Certificate { host, .. } => FfiError::Certificate { host: Some(host) },
            ProbeError::Other(e) => match &*e {
                rocketchat::Error::Protocol(_) | rocketchat::Error::Json(_) => {
                    FfiError::NotRocketChat
                }
                e => e.into(),
            },
        })?;
    if probe
        .info
        .best_version()
        .is_none_or(|v| v.trim().is_empty())
    {
        return Err(FfiError::NotRocketChat);
    }
    Ok(probe)
}

/// `ServerUrl::parse` echoes the input in some errors, and the input may hold a
/// password or a token: the reason keeps only the parser's own text.
pub(crate) fn parse(input: &str) -> Result<ServerUrl, FfiError> {
    ServerUrl::parse(input).map_err(|e| match e {
        rocketchat::Error::Url(message) => {
            let trimmed = input.trim();
            let reason = if has_userinfo(trimmed) {
                CREDENTIALS_IN_URL.to_owned()
            } else {
                match message.strip_prefix(trimmed) {
                    Some(rest) => log_safe(rest.trim_start_matches(": ")),
                    None => log_safe(&message),
                }
            };
            FfiError::InvalidUrl { reason }
        }
        e => e.into(),
    })
}

/// Whether the authority part of `input` (after `scheme://`, up to the path,
/// query or fragment) has a `user[:password]@`.
fn has_userinfo(input: &str) -> bool {
    let rest = input.split_once("://").map_or(input, |(_, rest)| rest);
    rest.split(['/', '\\', '?', '#'])
        .next()
        .is_some_and(|authority| authority.contains('@'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reason(input: &str) -> String {
        match parse(input) {
            Err(FfiError::InvalidUrl { reason }) => reason,
            other => panic!("{input}: {other:?}"),
        }
    }

    #[test]
    fn invalid_url_reasons_never_echo_the_input() {
        for input in [
            "https://alice:S3cretPw@[::1",
            "alice:S3cretPw@chat.example.com:99999",
            "https://alice:S3cretPw@chat example.com",
            "https://alice:S3cretPw@",
            "https://user:S3cretPw@example.com",
        ] {
            assert_eq!(reason(input), CREDENTIALS_IN_URL, "{input}");
        }
        for input in [
            "https://chat example.com/?token=S3cretPw",
            "https://[::1/?token=S3cretPw",
            "chat.example.com:99999/?token=S3cretPw",
        ] {
            let r = reason(input);
            assert!(!r.contains("S3cretPw"), "{input}: {r}");
            assert!(!r.is_empty(), "{input}");
        }
        assert_eq!(reason(""), "empty server address");
        assert_eq!(reason("ftp://example.com"), "unsupported scheme: ftp");
    }

    #[test]
    fn userinfo_is_found_in_the_authority_only() {
        assert!(has_userinfo("https://a:b@host"));
        assert!(has_userinfo("a@host/x"));
        assert!(!has_userinfo("https://host/a@b"));
        assert!(!has_userinfo("https://host?mail=a@b"));
        assert!(!has_userinfo("host#a@b"));
    }
}
