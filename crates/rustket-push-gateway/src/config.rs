//! The configuration file (TOML, unknown keys refused), the service-account key and
//! Apple's keys.
//!
//! Error texts name the key and the rule, never a value of the path secret, of the
//! key file or of the private key: a TOML error is reduced to its line and, for a
//! missing or unknown key, the key's name. An Apple key's error does not even name the
//! file: Apple calls it after the key's id.

use std::fmt;
use std::io::Read;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use aws_lc_rs::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, RsaKeyPair};
use rustls_pki_types::PrivatePkcs8KeyDer;
use rustls_pki_types::pem::PemObject;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::decision::{RUSTKET_TOPIC, SANDBOX_SUFFIX, VOIP_SUFFIX};
use crate::limits::{MAX_KEY_FILE_BYTES, MAX_SECRET_FILE_BYTES};

pub const DEFAULT_UPSTREAM: &str = "https://gateway.rocket.chat";
pub const GOOGLE_TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
pub const FCM_API_BASE: &str = "https://fcm.googleapis.com";
pub const APPLE_PRODUCTION: &str = "https://api.push.apple.com";
pub const APPLE_SANDBOX: &str = "https://api.sandbox.push.apple.com";
/// Longest `topic`, in bytes.
const MAX_TOPIC: usize = 155;
/// Shortest path secret, in characters.
pub const MIN_PATH_SECRET: usize = 32;

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("cannot read the {what} file {}: {kind}", path.display())]
    Read {
        what: &'static str,
        path: PathBuf,
        kind: std::io::ErrorKind,
    },
    #[error("the {what} file {} is not a regular file", path.display())]
    NotAFile { what: &'static str, path: PathBuf },
    #[error("the {what} file {} is larger than {limit} bytes", path.display())]
    TooLarge {
        what: &'static str,
        path: PathBuf,
        limit: u64,
    },
    #[error("configuration line {line}: {detail}")]
    Syntax { line: usize, detail: String },
    #[error("{key}: {rule}")]
    Invalid {
        key: &'static str,
        rule: &'static str,
    },
    #[error("service account file: {key}: {rule}")]
    KeyFile {
        key: &'static str,
        rule: &'static str,
    },
    /// `key` names the table and the key; never the file.
    #[error("{key}: {rule}")]
    ApnsKey {
        key: &'static str,
        rule: &'static str,
    },
}

fn invalid(key: &'static str, rule: &'static str) -> ConfigError {
    ConfigError::Invalid { key, rule }
}

fn key_file(key: &'static str, rule: &'static str) -> ConfigError {
    ConfigError::KeyFile { key, rule }
}

/// What the message for Firebase or Apple carries (see the guide, "The Firebase message"
/// and "The message for Apple").
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub enum Content {
    #[serde(rename = "full")]
    Full,
    #[serde(rename = "id-only")]
    IdOnly,
}

// The raw file. No Debug: it carries the path secret.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfig {
    listen: String,
    path_secret: Option<String>,
    path_secret_file: Option<PathBuf>,
    upstream: Option<String>,
    workspaces: Option<Vec<String>>,
    allow_from: Option<Vec<String>>,
    fcm: Option<RawFcm>,
    apns: Option<RawApns>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFcm {
    service_account: PathBuf,
    content: Option<Content>,
    token_url: Option<String>,
    api_base: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawApns {
    team_id: String,
    topic: Option<String>,
    content: Option<Content>,
    production: Option<RawApnsKey>,
    sandbox: Option<RawApnsKey>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawApnsKey {
    key_file: PathBuf,
    key_id: String,
    api_base: Option<String>,
}

/// A validated configuration. Holds only the digest of the path secret.
pub struct Config {
    pub listen: SocketAddr,
    secret_digest: [u8; 32],
    /// Without a trailing slash.
    pub upstream: String,
    pub workspaces: Option<Vec<String>>,
    /// When set, only peers inside one of these networks are served.
    pub allow_from: Option<Vec<AllowNet>>,
    pub fcm: Option<FcmConfig>,
    pub apns: Option<ApnsConfig>,
}

/// An address or a network (`10.0.0.0/24`) in `allow_from`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AllowNet {
    addr: IpAddr,
    prefix: u8,
}

impl AllowNet {
    /// `<address>` or `<address>/<prefix>`, IPv4 or IPv6. An IPv4-mapped entry
    /// (`::ffff:a.b.c.d`, with a prefix of 96 or more) is the IPv4 address or network,
    /// since peers are compared in their IPv4 form; with a shorter prefix it is refused.
    pub fn parse(s: &str) -> Option<Self> {
        let (a, p) = match s.split_once('/') {
            Some((a, p)) => (a, Some(p)),
            None => (s, None),
        };
        let addr: IpAddr = a.parse().ok()?;
        let max = if addr.is_ipv4() { 32 } else { 128 };
        let prefix = match p {
            None => max,
            Some(p) if !p.is_empty() && p.len() <= 3 && p.bytes().all(|b| b.is_ascii_digit()) => {
                p.parse::<u8>().ok().filter(|n| *n <= max)?
            }
            Some(_) => return None,
        };
        if let IpAddr::V6(v6) = addr
            && let Some(v4) = v6.to_ipv4_mapped()
        {
            return Some(Self {
                addr: IpAddr::V4(v4),
                prefix: prefix.checked_sub(96)?,
            });
        }
        Some(Self { addr, prefix })
    }

    /// Whether `ip` is inside; an IPv4 address mapped into IPv6 counts as IPv4.
    pub fn contains(&self, ip: IpAddr) -> bool {
        match (self.addr, ip.to_canonical()) {
            (IpAddr::V4(net), IpAddr::V4(ip)) => {
                let mask = u32::MAX
                    .checked_shl(32 - u32::from(self.prefix))
                    .unwrap_or(0);
                u32::from(net) & mask == u32::from(ip) & mask
            }
            (IpAddr::V6(net), IpAddr::V6(ip)) => {
                let mask = u128::MAX
                    .checked_shl(128 - u32::from(self.prefix))
                    .unwrap_or(0);
                u128::from(net) & mask == u128::from(ip) & mask
            }
            _ => false,
        }
    }
}

/// Whether a peer may be served under `allow_from`.
pub fn peer_allowed(allow: Option<&[AllowNet]>, ip: IpAddr) -> bool {
    allow.is_none_or(|nets| nets.iter().any(|n| n.contains(ip)))
}

impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Config")
            .field("listen", &self.listen)
            .field("path_secret", &"<redacted>")
            .field("upstream", &self.upstream)
            .field("workspaces", &self.workspaces)
            .field("allow_from", &self.allow_from)
            .field("fcm", &self.fcm)
            .field("apns", &self.apns)
            .finish()
    }
}

pub struct FcmConfig {
    pub account: ServiceAccount,
    pub content: Content,
    pub token_url: String,
    pub api_base: String,
}

impl fmt::Debug for FcmConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FcmConfig")
            .field("project_id", &self.account.project_id)
            .field("content", &self.content)
            .field("token_url", &self.token_url)
            .field("api_base", &self.api_base)
            .finish_non_exhaustive()
    }
}

/// Sending to Apple, for one app and at least one of its environments.
pub struct ApnsConfig {
    /// The app's bundle id.
    pub topic: String,
    pub team_id: String,
    pub content: Content,
    pub production: Option<ApnsKey>,
    pub sandbox: Option<ApnsKey>,
}

impl ApnsConfig {
    /// The environments with a key, for a line to the operator.
    pub fn environments(&self) -> &'static str {
        match (&self.production, &self.sandbox) {
            (Some(_), Some(_)) => "production, sandbox",
            (Some(_), None) => "production",
            _ => "sandbox",
        }
    }
}

impl fmt::Debug for ApnsConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ApnsConfig")
            .field("topic", &self.topic)
            .field("content", &self.content)
            .field("environments", &self.environments())
            .field("keys", &"<redacted>")
            .finish_non_exhaustive()
    }
}

/// Apple's key for one environment (the `.p8` file), parsed once at start.
pub struct ApnsKey {
    pub key_id: String,
    pub(crate) key: Arc<EcdsaKeyPair>,
    pub api_base: String,
}

impl fmt::Debug for ApnsKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ApnsKey(<redacted>)")
    }
}

/// The names of one environment's table in error texts.
struct ApnsTable {
    key_file: &'static str,
    key_id: &'static str,
    api_base: &'static str,
    default_base: &'static str,
}

const PRODUCTION_TABLE: ApnsTable = ApnsTable {
    key_file: "[apns.production] key_file",
    key_id: "[apns.production] key_id",
    api_base: "[apns.production] api_base",
    default_base: APPLE_PRODUCTION,
};
const SANDBOX_TABLE: ApnsTable = ApnsTable {
    key_file: "[apns.sandbox] key_file",
    key_id: "[apns.sandbox] key_id",
    api_base: "[apns.sandbox] api_base",
    default_base: APPLE_SANDBOX,
};

/// Apple's ids of a key and of a team.
fn is_apple_id(s: &str) -> bool {
    s.len() == 10
        && s.bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
}

const ID_RULE: &str = "must be the 10 characters (A-Z, 0-9) that Apple shows";

impl ApnsConfig {
    fn from_raw(raw: RawApns) -> Result<Self, ConfigError> {
        if !is_apple_id(&raw.team_id) {
            return Err(invalid("[apns] team_id", ID_RULE));
        }
        let topic = raw.topic.unwrap_or_else(|| RUSTKET_TOPIC.to_string());
        if topic.is_empty()
            || topic.len() > MAX_TOPIC
            || !topic
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
        {
            return Err(invalid(
                "[apns] topic",
                "must be the app's bundle id: A-Z, a-z, 0-9, '.' and '-', at most 155 characters",
            ));
        }
        if topic.ends_with(VOIP_SUFFIX) || topic.ends_with(SANDBOX_SUFFIX) {
            return Err(invalid(
                "[apns] topic",
                "must be the bundle id itself, without .voip or .sandbox behind it",
            ));
        }
        if raw.production.is_none() && raw.sandbox.is_none() {
            return Err(invalid(
                "[apns]",
                "needs a table [apns.production] or [apns.sandbox] with key_file and key_id",
            ));
        }
        let key =
            |raw: Option<RawApnsKey>, table| raw.map(|r| ApnsKey::from_raw(r, table)).transpose();
        Ok(Self {
            topic,
            team_id: raw.team_id,
            content: raw.content.unwrap_or(Content::Full),
            production: key(raw.production, &PRODUCTION_TABLE)?,
            sandbox: key(raw.sandbox, &SANDBOX_TABLE)?,
        })
    }
}

impl ApnsKey {
    fn from_raw(raw: RawApnsKey, table: &ApnsTable) -> Result<Self, ConfigError> {
        if !is_apple_id(&raw.key_id) {
            return Err(invalid(table.key_id, ID_RULE));
        }
        let api_base = match raw.api_base {
            Some(u) => test_url(table.api_base, &u)?,
            None => table.default_base.to_string(),
        };
        let bad = |rule| ConfigError::ApnsKey {
            key: table.key_file,
            rule,
        };
        let pem = read_bounded(&raw.key_file, "Apple key", MAX_KEY_FILE_BYTES).map_err(|e| {
            bad(match e {
                ConfigError::Read { kind, .. } => match kind {
                    std::io::ErrorKind::NotFound => "there is no such file",
                    std::io::ErrorKind::PermissionDenied => {
                        "this user may not read the file (mode 0640 and the service's group)"
                    }
                    _ => "the file cannot be read",
                },
                ConfigError::NotAFile { .. } => "it is not a regular file",
                _ => "the file is larger than 65536 bytes",
            })
        })?;
        let der = PrivatePkcs8KeyDer::from_pem_slice(&pem)
            .map_err(|_| bad("must be the .p8 file as Apple gives it (PEM, a private key)"))?;
        let key =
            EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, der.secret_pkcs8_der())
                .map_err(|_| bad("must hold a key for the curve P-256, as Apple's keys are"))?;
        Ok(Self {
            key_id: raw.key_id,
            key: Arc::new(key),
            api_base,
        })
    }
}

/// Google's service-account key, parsed once at start.
pub struct ServiceAccount {
    pub client_email: String,
    pub private_key_id: String,
    pub project_id: String,
    pub(crate) key: Arc<RsaKeyPair>,
}

impl fmt::Debug for ServiceAccount {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ServiceAccount")
            .field("project_id", &self.project_id)
            .field("private_key", &"<redacted>")
            .finish_non_exhaustive()
    }
}

impl Config {
    /// Reads and validates the file and everything it names.
    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        let text = read_bounded(path, "configuration", MAX_KEY_FILE_BYTES)?;
        let text = String::from_utf8(text).map_err(|_| ConfigError::Syntax {
            line: 1,
            detail: "the file is not UTF-8".into(),
        })?;
        Self::from_toml(&text)
    }

    /// Validates a configuration given as text; file names in it are read.
    pub fn from_toml(text: &str) -> Result<Self, ConfigError> {
        let raw: RawConfig = toml::from_str(text).map_err(|e| toml_error(text, &e))?;
        let listen: SocketAddr = raw
            .listen
            .parse()
            .map_err(|_| invalid("listen", "must be an IP address and a port"))?;
        let secret = match (raw.path_secret, raw.path_secret_file) {
            (Some(s), None) => s,
            (None, Some(p)) => {
                let bytes = read_bounded(&p, "path secret", MAX_SECRET_FILE_BYTES)?;
                String::from_utf8(bytes)
                    .map_err(|_| invalid("path_secret_file", "the file must be UTF-8"))?
                    .trim()
                    .to_string()
            }
            _ => {
                return Err(invalid(
                    "path_secret",
                    "exactly one of path_secret and path_secret_file is required",
                ));
            }
        };
        if secret.chars().count() < MIN_PATH_SECRET
            || !secret
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            return Err(invalid(
                "path_secret",
                "must be at least 32 characters of A-Z, a-z, 0-9, '_' and '-'",
            ));
        }
        let upstream = match raw.upstream {
            Some(u) => base_url("upstream", &u)?,
            None => DEFAULT_UPSTREAM.to_string(),
        };
        if let Some(ws) = &raw.workspaces {
            if ws.is_empty() {
                return Err(invalid("workspaces", "must not be empty when set"));
            }
            if ws.iter().any(|w| w.is_empty()) {
                return Err(invalid("workspaces", "an entry must not be empty"));
            }
        }
        let allow_from = match &raw.allow_from {
            None => None,
            Some(list) if list.is_empty() => {
                return Err(invalid("allow_from", "must not be empty when set"));
            }
            Some(list) => Some(
                list.iter()
                    .map(|e| AllowNet::parse(e))
                    .collect::<Option<Vec<_>>>()
                    .ok_or_else(|| {
                        invalid(
                            "allow_from",
                            "each entry must be an IP address or an address/prefix",
                        )
                    })?,
            ),
        };
        let fcm = match raw.fcm {
            None => None,
            Some(f) => Some(FcmConfig {
                account: ServiceAccount::load(&f.service_account)?,
                content: f.content.unwrap_or(Content::Full),
                token_url: match f.token_url {
                    Some(u) => test_url("fcm.token_url", &u)?,
                    None => GOOGLE_TOKEN_URL.to_string(),
                },
                api_base: match f.api_base {
                    Some(u) => test_url("fcm.api_base", &u)?,
                    None => FCM_API_BASE.to_string(),
                },
            }),
        };
        let apns = raw.apns.map(ApnsConfig::from_raw).transpose()?;
        Ok(Self {
            listen,
            secret_digest: Sha256::digest(secret.as_bytes()).into(),
            upstream,
            workspaces: raw.workspaces,
            allow_from,
            fcm,
            apns,
        })
    }

    /// Whether `candidate` is the path secret. Compares SHA-256 digests, so the time
    /// taken does not tell how much of a guess was right.
    pub fn secret_matches(&self, candidate: &[u8]) -> bool {
        let d: [u8; 32] = Sha256::digest(candidate).into();
        d.iter()
            .zip(self.secret_digest.iter())
            .fold(0u8, |acc, (a, b)| acc | (a ^ b))
            == 0
    }
}

impl ServiceAccount {
    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        let bytes = read_bounded(path, "service account", MAX_KEY_FILE_BYTES)?;
        Self::from_json(&bytes)
    }

    /// Parses Google's service-account JSON; fields other than the four used are ignored.
    pub fn from_json(bytes: &[u8]) -> Result<Self, ConfigError> {
        let v: serde_json::Value = serde_json::from_slice(bytes)
            .map_err(|_| key_file("(file)", "must be a JSON object"))?;
        if !v.is_object() {
            return Err(key_file("(file)", "must be a JSON object"));
        }
        let field = |name: &'static str| -> Result<String, ConfigError> {
            match v.get(name) {
                Some(serde_json::Value::String(s)) if !s.is_empty() => Ok(s.clone()),
                _ => Err(key_file(name, "a non-empty string is required")),
            }
        };
        let client_email = field("client_email")?;
        let private_key_id = field("private_key_id")?;
        let project_id = field("project_id")?;
        let pem = field("private_key")?;
        if !(4..=40).contains(&project_id.len())
            || !project_id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return Err(key_file("project_id", "must match [a-z0-9-]{4,40}"));
        }
        let der = PrivatePkcs8KeyDer::from_pem_slice(pem.as_bytes())
            .map_err(|_| key_file("private_key", "must be a PEM PKCS#8 private key"))?;
        let key = RsaKeyPair::from_pkcs8(der.secret_pkcs8_der())
            .map_err(|_| key_file("private_key", "must be an RSA key of 2048 bits or more"))?;
        Ok(Self {
            client_email,
            private_key_id,
            project_id,
            key: Arc::new(key),
        })
    }
}

fn read_bounded(path: &Path, what: &'static str, limit: u64) -> Result<Vec<u8>, ConfigError> {
    let err = |e: std::io::Error| ConfigError::Read {
        what,
        path: path.to_path_buf(),
        kind: e.kind(),
    };
    // A FIFO or a device would block or never end.
    if !std::fs::metadata(path).map_err(err)?.is_file() {
        return Err(ConfigError::NotAFile {
            what,
            path: path.to_path_buf(),
        });
    }
    let file = std::fs::File::open(path).map_err(err)?;
    let mut out = Vec::new();
    file.take(limit + 1).read_to_end(&mut out).map_err(err)?;
    if out.len() as u64 > limit {
        return Err(ConfigError::TooLarge {
            what,
            path: path.to_path_buf(),
            limit,
        });
    }
    Ok(out)
}

/// The test-only URLs (`[fcm] token_url`, `api_base`): as [`base_url`], and to a
/// loopback host only, so that a configuration cannot send the access token elsewhere.
fn test_url(key: &'static str, value: &str) -> Result<String, ConfigError> {
    let (url, loopback) = parse_url(key, value)?;
    if !loopback {
        return Err(invalid(key, "exists for tests: only a loopback host"));
    }
    check_url(key, &url, loopback)
}

/// `https` (or `http` to a loopback host), no user-info, query or fragment; the
/// trailing slash dropped.
fn base_url(key: &'static str, value: &str) -> Result<String, ConfigError> {
    let (url, loopback) = parse_url(key, value)?;
    check_url(key, &url, loopback)
}

fn parse_url(key: &'static str, value: &str) -> Result<(url::Url, bool), ConfigError> {
    let url = url::Url::parse(value).map_err(|_| invalid(key, "must be an absolute URL"))?;
    let loopback = match url.host() {
        Some(url::Host::Ipv4(ip)) => IpAddr::V4(ip).is_loopback(),
        Some(url::Host::Ipv6(ip)) => IpAddr::V6(ip).is_loopback(),
        Some(url::Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
        None => return Err(invalid(key, "must name a host")),
    };
    Ok((url, loopback))
}

fn check_url(key: &'static str, url: &url::Url, loopback: bool) -> Result<String, ConfigError> {
    match url.scheme() {
        "https" => {}
        "http" if loopback => {}
        _ => return Err(invalid(key, "must be https (http only to a loopback host)")),
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(invalid(key, "must not carry a user name or password"));
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err(invalid(key, "must not carry a query or a fragment"));
    }
    Ok(url.as_str().trim_end_matches('/').to_string())
}

/// A TOML error reduced to what may be shown: the line, and the name of a missing or
/// unknown key. toml's own text quotes the source line and may quote a value.
fn toml_error(text: &str, e: &toml::de::Error) -> ConfigError {
    let line = e
        .span()
        .map(|s| {
            text.as_bytes()[..s.start.min(text.len())]
                .iter()
                .filter(|b| **b == b'\n')
                .count()
                + 1
        })
        .unwrap_or(1);
    let msg = e.message();
    let named = |prefix: &str| -> Option<String> {
        let rest = msg.strip_prefix(prefix)?;
        let name = rest.split('`').next()?;
        // A name as long as a path secret is not printed: it may be one.
        // Nor one with an id of Apple's in it, as the name of Apple's key file has.
        let safe = !name.is_empty()
            && name.len() < MIN_PATH_SECRET
            && !name
                .split(|c: char| !c.is_ascii_uppercase() && !c.is_ascii_digit())
                .any(is_apple_id)
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'.');
        Some(if safe {
            name.to_string()
        } else {
            "(a key)".to_string()
        })
    };
    let detail = if let Some(k) = named("unknown field `") {
        format!("unknown key `{k}`")
    } else if let Some(k) = named("missing field `") {
        format!("missing key `{k}`")
    } else {
        "not valid TOML, or a value of the wrong type".to_string()
    };
    ConfigError::Syntax { line, detail }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &str = "Abcdefghijklmnopqrstuvwxyz012345_-";

    fn cfg(extra: &str) -> String {
        format!("listen = \"127.0.0.1:8787\"\npath_secret = \"{SECRET}\"\n{extra}")
    }

    #[test]
    fn minimal_file_is_accepted_with_defaults() {
        let c = Config::from_toml(&cfg("")).expect("valid");
        assert_eq!(c.listen, "127.0.0.1:8787".parse().expect("addr"));
        assert_eq!(c.upstream, DEFAULT_UPSTREAM);
        assert!(c.fcm.is_none());
        assert!(c.workspaces.is_none());
        assert!(c.secret_matches(SECRET.as_bytes()));
        assert!(!c.secret_matches(b"Abcdefghijklmnopqrstuvwxyz012345_x"));
    }

    #[test]
    fn listen_must_be_address_and_port() {
        for bad in ["localhost:80", "127.0.0.1", "", "[::1]"] {
            let t = format!("listen = \"{bad}\"\npath_secret = \"{SECRET}\"\n");
            let e = Config::from_toml(&t).expect_err(bad).to_string();
            assert!(e.starts_with("listen:"), "{e}");
        }
        let t = format!("listen = \"[::1]:9\"\npath_secret = \"{SECRET}\"\n");
        assert!(Config::from_toml(&t).is_ok());
    }

    #[test]
    fn path_secret_rules() {
        let ok = "a".repeat(32);
        let t = format!("listen = \"127.0.0.1:1\"\npath_secret = \"{ok}\"\n");
        assert!(Config::from_toml(&t).is_ok());
        for bad in [
            "a".repeat(31),
            format!("{}!", "a".repeat(32)),
            format!("{}é", "a".repeat(32)),
            format!("{} ", "a".repeat(32)),
        ] {
            let t = format!("listen = \"127.0.0.1:1\"\npath_secret = \"{bad}\"\n");
            let e = Config::from_toml(&t).expect_err("bad secret").to_string();
            assert!(e.starts_with("path_secret:"), "{e}");
            assert!(!e.contains(&bad), "{e}");
        }
        let t = "listen = \"127.0.0.1:1\"\n";
        assert!(
            Config::from_toml(t)
                .expect_err("none")
                .to_string()
                .contains("exactly one")
        );
    }

    #[test]
    fn path_secret_file_is_read_and_trimmed() {
        let dir = std::env::temp_dir().join(format!("rpg-secret-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let p = dir.join("secret");
        std::fs::write(&p, format!("  {SECRET}\n")).expect("write");
        let t = format!(
            "listen = \"127.0.0.1:1\"\npath_secret_file = {:?}\n",
            p.to_str().expect("utf8")
        );
        let c = Config::from_toml(&t).expect("valid");
        assert!(c.secret_matches(SECRET.as_bytes()));
        // both at once
        let t2 = format!("{t}path_secret = \"{SECRET}\"\n");
        assert!(Config::from_toml(&t2).is_err());
        // short secret in the file: refused without quoting it
        std::fs::write(&p, "short-secret-value").expect("write");
        let e = Config::from_toml(&t).expect_err("short").to_string();
        assert!(
            e.starts_with("path_secret:") && !e.contains("short-secret-value"),
            "{e}"
        );
        // missing file
        let t3 = format!(
            "listen = \"127.0.0.1:1\"\npath_secret_file = {:?}\n",
            dir.join("nope").to_str().expect("utf8")
        );
        assert!(
            Config::from_toml(&t3)
                .expect_err("missing")
                .to_string()
                .contains("path secret file")
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn upstream_rules() {
        for (u, want) in [
            ("https://gw.example.org/", "https://gw.example.org"),
            (
                "https://gw.example.org/base/",
                "https://gw.example.org/base",
            ),
            ("http://127.0.0.1:9000", "http://127.0.0.1:9000"),
            ("http://[::1]:9000/", "http://[::1]:9000"),
            ("http://localhost:9000", "http://localhost:9000"),
        ] {
            let c = Config::from_toml(&cfg(&format!("upstream = \"{u}\"\n"))).expect(u);
            assert_eq!(c.upstream, want);
        }
        for u in [
            "http://gw.example.org",
            "ftp://127.0.0.1",
            "https://user:pw@gw.example.org",
            "https://user@gw.example.org",
            "https://gw.example.org/?a=1",
            "https://gw.example.org/?",
            "https://gw.example.org/#x",
            "not a url",
            "http://10.0.0.1",
        ] {
            let e = Config::from_toml(&cfg(&format!("upstream = \"{u}\"\n"))).expect_err(u);
            assert!(e.to_string().starts_with("upstream:"), "{e}");
        }
    }

    #[test]
    fn workspaces_rules() {
        let c = Config::from_toml(&cfg("workspaces = [\"a\", \"b\"]\n")).expect("ok");
        assert_eq!(
            c.workspaces.as_deref(),
            Some(&["a".to_string(), "b".to_string()][..])
        );
        assert!(Config::from_toml(&cfg("workspaces = []\n")).is_err());
        assert!(Config::from_toml(&cfg("workspaces = [\"\"]\n")).is_err());
    }

    #[test]
    fn unknown_keys_are_refused() {
        let e = Config::from_toml(&cfg("listne = \"x\"\n")).expect_err("unknown");
        assert_eq!(e.to_string(), "configuration line 3: unknown key `listne`");
        let e = Config::from_toml(&cfg("[fcm]\nservice_account = \"x\"\nkontent = \"full\"\n"))
            .expect_err("unknown in fcm");
        assert!(e.to_string().contains("unknown key `kontent`"), "{e}");
    }

    #[test]
    fn toml_errors_never_quote_the_file() {
        let t = format!("listen = \"127.0.0.1:1\"\npath_secret = \"{SECRET}\" trailing\n");
        let e = Config::from_toml(&t).expect_err("syntax");
        let (s, d) = (e.to_string(), format!("{e:?}"));
        assert!(!s.contains(SECRET) && !d.contains(SECRET), "{s} {d}");
        assert!(s.starts_with("configuration line 2"), "{s}");
        let t = format!("listen = \"127.0.0.1:1\"\npath_secret = [\"{SECRET}\"]\n");
        let e = Config::from_toml(&t).expect_err("type");
        assert!(!e.to_string().contains(SECRET) && !format!("{e:?}").contains(SECRET));
        let e = Config::from_toml("path_secret = \"x\"\n").expect_err("missing");
        assert!(e.to_string().contains("missing key `listen`"), "{e}");
    }

    #[test]
    fn config_debug_hides_the_secret() {
        let c = Config::from_toml(&cfg("")).expect("valid");
        let d = format!("{c:?}");
        assert!(!d.contains(SECRET) && d.contains("<redacted>"), "{d}");
    }

    #[test]
    fn content_values() {
        // The [fcm] table fails later on the missing key file; the content key itself
        // must parse or be refused by name.
        let e = Config::from_toml(&cfg(
            "[fcm]\nservice_account = \"/nonexistent-rpg\"\ncontent = \"partial\"\n",
        ))
        .expect_err("bad content");
        assert!(e.to_string().starts_with("configuration line"), "{e}");
        let e = Config::from_toml(&cfg(
            "[fcm]\nservice_account = \"/nonexistent-rpg\"\ncontent = \"id-only\"\n",
        ))
        .expect_err("no file");
        assert!(e.to_string().contains("service account file"), "{e}");
    }

    #[test]
    fn service_account_json_rules() {
        let e = ServiceAccount::from_json(b"[1]").expect_err("not object");
        assert!(e.to_string().contains("JSON object"));
        let e = ServiceAccount::from_json(b"{\"client_email\":\"a@b\"}").expect_err("missing");
        assert!(e.to_string().contains("private_key_id"), "{e}");
        let base = |pid: &str, key: &str| {
            serde_json::json!({
                "client_email": "a@b", "private_key_id": "k1", "project_id": pid, "private_key": key
            })
            .to_string()
        };
        for pid in ["abc", "Abcd", "a_bcd", &"a".repeat(41)] {
            let e = ServiceAccount::from_json(base(pid, "x").as_bytes()).expect_err(pid);
            assert!(e.to_string().contains("project_id"), "{e}");
        }
        let marker = "PRIVATE-KEY-MARKER-0123456789";
        let e = ServiceAccount::from_json(base("abcd", marker).as_bytes()).expect_err("pem");
        assert!(e.to_string().contains("private_key") && !e.to_string().contains(marker));
        assert!(!format!("{e:?}").contains(marker));
    }

    #[test]
    fn allow_from_rules() {
        let c = Config::from_toml(&cfg(
            "allow_from = [\"10.0.0.5\", \"10.1.0.0/16\", \"::1\", \"fd00::/8\", \"0.0.0.0/0\"]\n",
        ))
        .expect("valid");
        assert_eq!(c.allow_from.as_ref().map(Vec::len), Some(5));
        for bad in [
            "[]",
            "[\"10.0.0.0/33\"]",
            "[\"::/129\"]",
            "[\"host.example\"]",
            "[\"10.0.0.0/\"]",
            "[\"10.0.0.0/+8\"]",
            "[\"10.0.0.1 \"]",
        ] {
            let e = Config::from_toml(&cfg(&format!("allow_from = {bad}\n"))).expect_err(bad);
            assert!(e.to_string().starts_with("allow_from:"), "{e}");
        }
        let net = |s: &str| AllowNet::parse(s).expect(s);
        let ip = |s: &str| s.parse::<IpAddr>().expect(s);
        assert!(net("10.0.0.0/24").contains(ip("10.0.0.255")));
        assert!(!net("10.0.0.0/24").contains(ip("10.0.1.0")));
        assert!(net("10.0.0.5").contains(ip("10.0.0.5")));
        assert!(!net("10.0.0.5").contains(ip("10.0.0.6")));
        assert!(net("0.0.0.0/0").contains(ip("192.0.2.1")));
        assert!(net("10.0.0.0/8").contains(ip("::ffff:10.2.3.4")));
        assert!(net("fd00::/8").contains(ip("fd12::1")));
        assert!(!net("fd00::/8").contains(ip("fe80::1")));
        assert!(!net("::1").contains(ip("127.0.0.1")));
        assert!(net("::/0").contains(ip("2001:db8::1")));
        assert!(peer_allowed(None, ip("192.0.2.1")));
        // an IPv4-mapped entry is the IPv4 address or network
        assert_eq!(net("::ffff:127.0.0.2"), net("127.0.0.2"));
        assert_eq!(net("::ffff:10.0.0.0/104"), net("10.0.0.0/8"));
        assert_eq!(net("::ffff:0:0/96"), net("0.0.0.0/0"));
        assert!(net("::ffff:127.0.0.2").contains(ip("127.0.0.2")));
        assert!(net("::ffff:127.0.0.2").contains(ip("::ffff:127.0.0.2")));
        assert!(!net("::ffff:127.0.0.2").contains(ip("127.0.0.3")));
        assert!(net("::ffff:0:0/96").contains(ip("192.0.2.1")));
        assert!(AllowNet::parse("::ffff:10.0.0.0/95").is_none());
        // an IPv4 entry takes a peer that arrives IPv4-mapped
        assert!(net("127.0.0.2").contains(ip("::ffff:127.0.0.2")));
        assert!(!net("127.0.0.2").contains(ip("::ffff:127.0.0.3")));
        // IPv6 boundaries: /128 and a /10 at both of its ends
        assert!(net("::1").contains(ip("::1")));
        assert!(!net("::1").contains(ip("::")));
        assert!(!net("::1/128").contains(ip("::3")));
        assert!(net("fe80::/10").contains(ip("fe80::")));
        assert!(net("fe80::/10").contains(ip("febf:ffff:ffff:ffff:ffff:ffff:ffff:ffff")));
        assert!(!net("fe80::/10").contains(ip("fec0::")));
        assert!(!net("fe80::/10").contains(ip("fe7f:ffff:ffff:ffff:ffff:ffff:ffff:ffff")));
        assert!(!peer_allowed(Some(&[net("127.0.0.1")]), ip("192.0.2.1")));
    }

    #[test]
    fn test_urls_only_to_loopback() {
        for (u, ok) in [
            ("http://127.0.0.1:9/token", true),
            ("https://localhost/x", true),
            ("https://oauth2.example.org/token", false),
            ("http://10.0.0.1/token", false),
        ] {
            let t = cfg(&format!(
                "[fcm]\nservice_account = \"/nonexistent-rpg\"\ntoken_url = \"{u}\"\n"
            ));
            let e = Config::from_toml(&t).expect_err("no key file").to_string();
            // the URL is checked after the key file; check the URL rule directly too
            assert!(e.contains("service account file"), "{e}");
            assert_eq!(test_url("fcm.token_url", u).is_ok(), ok, "{u}");
        }
    }

    #[test]
    fn a_key_name_like_an_apple_id_is_not_printed() {
        for table in [
            "apns.ABCDE12345",
            "apns.AuthKey_ABCDE12345",
            "apns.\"AuthKey_ABCDE12345.p8\"",
        ] {
            let e = Config::from_toml(&cfg(&format!("[{table}]\nkey_file = \"x\"\n")))
                .expect_err("unknown")
                .to_string();
            assert!(e.contains("(a key)") && !e.contains("ABCDE12345"), "{e}");
        }
    }

    #[test]
    fn a_key_name_like_a_secret_is_not_printed() {
        let e = Config::from_toml(&cfg(&format!(
            "{} = 1\n",
            "Zyxwvutsrqponmlkjihgfedcba987654"
        )))
        .expect_err("unknown");
        assert_eq!(e.to_string(), "configuration line 3: unknown key `(a key)`");
        let e = Config::from_toml(&cfg(&format!("{} = 1\n", "z".repeat(31)))).expect_err("unknown");
        assert!(e.to_string().contains(&"z".repeat(31)));
    }

    #[cfg(unix)]
    #[test]
    fn a_fifo_is_refused_without_blocking() {
        let dir = std::env::temp_dir().join(format!("rpg-fifo-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let fifo = dir.join("fifo");
        let made = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .expect("mkfifo");
        assert!(made.success());
        let e = Config::load(&fifo).expect_err("fifo").to_string();
        assert!(e.contains("not a regular file"), "{e}");
        let t = format!(
            "listen = \"127.0.0.1:1\"\npath_secret_file = {:?}\n",
            fifo.to_str().expect("utf8")
        );
        assert!(
            Config::from_toml(&t)
                .expect_err("fifo")
                .to_string()
                .contains("not a regular file")
        );
        std::fs::remove_dir_all(&dir).ok();
    }
}
