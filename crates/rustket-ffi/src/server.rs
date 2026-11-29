//! Unauthenticated server checks.

use rocketchat::session::log_safe;
use rocketchat::{RestClient, ServerUrl, TlsConfig};

use crate::FfiError;

const CREDENTIALS_IN_URL: &str = "credentials in the server URL are not supported";

/// A Rocket.Chat server as `/api/info` describes it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ServerInfo {
    /// The normalised server URL (`https://host[:port][/prefix]`).
    pub url: String,
    /// The server version (without authentication only `major.minor`).
    pub version: String,
}

/// `GET /api/info` with the platform trust store and no pinned certificate.
pub(crate) async fn fetch(url: &str) -> Result<ServerInfo, FfiError> {
    let server = parse(url)?;
    let tls = TlsConfig::new().build()?;
    let rest = RestClient::new(server.clone(), &tls)?;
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

/// `ServerUrl::parse` echoes the input in some errors, and the input may hold a
/// password or a token: the reason keeps only the parser's own text.
fn parse(input: &str) -> Result<ServerUrl, FfiError> {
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
