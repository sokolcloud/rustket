//! Server checks before signing in: `/api/info`, the public settings that shape
//! the login screen, and the add-server probe with its certificate chain. Also
//! the browser logins: which URL a login service opens, and the polling that
//! finishes SAML and CAS logins.

use std::sync::Arc;
use std::time::{Duration, Instant};

use rocketchat::auth::{
    OAuthOptions, browser_login_url, cas_login, modern_oauth_url, oauth_login, saml_login,
};
use rocketchat::bound::text::{ELLIPSIS, cut_owned, label_cut_chars};
use rocketchat::bound::{MAX_ID, MAX_URL};
use rocketchat::models::{LoginServiceConfig, LoginServiceKind, ServerInfo};
use rocketchat::rest::{LoginRequest, LoginResult};
use rocketchat::tls::Fingerprint;
use rocketchat::{Error as RcError, RestClient, ServerUrl};
use tokio::sync::watch;

use crate::config::server_name;
use crate::deeplink::PendingKind;
use crate::session::tls_for;

/// How long SAML/CAS logins are polled.
pub const POLL_LIMIT: Duration = Duration::from_secs(5 * 60);

/// Public settings that shape the login screen.
#[derive(Debug, Clone, Default)]
pub struct LoginMeta {
    pub site_name: String,
    /// `Accounts_ShowFormLogin`.
    pub show_form: bool,
    /// `LDAP_Enable`: the form logs in with `{ldap: true}`.
    pub ldap: bool,
    /// `Accounts_OAuth_Use_Modern_Flow`.
    pub modern_oauth: bool,
    pub cas_login_url: Option<String>,
    pub gitlab_url: Option<String>,
    /// Visible login services (`settings.oauth`, filtered by `showButton`).
    pub services: Vec<LoginServiceConfig>,
}

/// Result of checking a server before adding it.
#[derive(Debug, Clone)]
pub struct ServerProbe {
    pub url: ServerUrl,
    pub info: ServerInfo,
    pub meta: LoginMeta,
}

#[derive(Debug, Clone, thiserror::Error)]
pub enum ProbeError {
    /// Untrusted certificate; `chain` is what the server presented (leaf first).
    #[error("untrusted certificate for {host}")]
    Certificate {
        host: String,
        chain: Vec<rocketchat::CertificateInfo>,
    },
    #[error(transparent)]
    Other(Arc<rocketchat::Error>),
}

const META_SETTINGS: &[&str] = &[
    "Site_Name",
    "Accounts_ShowFormLogin",
    "LDAP_Enable",
    "Accounts_OAuth_Use_Modern_Flow",
    "CAS_enabled",
    "CAS_login_url",
    "API_Gitlab_URL",
];

/// Login services shown (the first ones).
const MAX_SERVICES: usize = 50;
/// Characters of a service's button text.
const MAX_SERVICE_LABEL: usize = 100;
/// Bytes of a CSS colour.
const MAX_COLOR: usize = 64;

/// `text` when it is an address or a parameter of ordinary length: it is
/// used as it is or not at all, never cut.
fn whole(text: String) -> Option<String> {
    (!text.is_empty() && text.len() <= MAX_URL).then_some(text)
}

/// `s` with its texts bounded; `None` for one whose name, which the sign-in
/// is asked for by, is over an id's length.
fn bounded_service(mut s: LoginServiceConfig) -> Option<LoginServiceConfig> {
    if s.service_name().len() > MAX_ID {
        return None;
    }
    if let Some(l) = &mut s.button_label_text
        && let Some(at) = label_cut_chars(l, MAX_SERVICE_LABEL)
    {
        cut_owned(l, at, Some(ELLIPSIS));
    }
    for color in [&mut s.button_color, &mut s.button_label_color] {
        color.take_if(|c| c.len() > MAX_COLOR);
    }
    if let Some(c) = &mut s.client_config {
        c.provider.take_if(|p| p.len() > MAX_ID);
        c.request_permissions
            .take_if(|p| p.iter().map(|x| x.len() + 1).sum::<usize>() > MAX_URL);
    }
    for text in [
        &mut s.id,
        &mut s.service,
        &mut s.name,
        &mut s.client_id,
        &mut s.app_id,
        &mut s.consumer_key,
        &mut s.server_url,
        &mut s.authorize_path,
        &mut s.token_path,
        &mut s.identity_path,
        &mut s.scope,
        &mut s.login_style,
        &mut s.entry_point,
        &mut s.issuer,
        &mut s.login_url,
        &mut s.base_url,
    ] {
        text.take_if(|t| t.len() > MAX_URL);
    }
    Some(s)
}

/// `/api/info` + public settings + login services. When the network kept the
/// server's answer to either of the last two away ([`no_answer`]), that is
/// the error (the settings' one when both failed): the defaults could hide
/// the only way to sign in. An answer that is of no use gives the defaults,
/// so that a server with a broken endpoint stays usable with a password.
pub async fn fetch_meta(rest: &RestClient) -> rocketchat::Result<(ServerInfo, LoginMeta)> {
    let info = rest.info().await?;
    let (settings, services) = tokio::join!(
        rest.settings_public_by_ids(META_SETTINGS),
        rest.settings_oauth()
    );
    let settings = answer_or_default(settings, "public settings unavailable")?;
    let services = answer_or_default(services, "login services unavailable")?;
    let get = |id: &str| settings.iter().find(|s| s.id == id);
    let cas_enabled = get("CAS_enabled").and_then(|s| s.as_bool()) == Some(true);
    let meta = LoginMeta {
        site_name: get("Site_Name")
            .and_then(|s| s.as_str())
            .map(server_name)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Rocket.Chat".to_owned()),
        show_form: get("Accounts_ShowFormLogin")
            .and_then(|s| s.as_bool())
            .unwrap_or(true),
        ldap: get("LDAP_Enable")
            .and_then(|s| s.as_bool())
            .unwrap_or(false),
        modern_oauth: modern_oauth(
            &info,
            get("Accounts_OAuth_Use_Modern_Flow").and_then(|s| s.as_bool()),
        ),
        cas_login_url: cas_enabled
            .then(|| {
                get("CAS_login_url")
                    .and_then(|s| s.as_str())
                    .map(str::to_owned)
            })
            .flatten()
            .and_then(whole),
        gitlab_url: get("API_Gitlab_URL")
            .and_then(|s| s.as_str())
            .map(str::to_owned)
            .and_then(whole),
        services: services
            .into_iter()
            .filter(LoginServiceConfig::is_visible)
            .filter_map(bounded_service)
            .take(MAX_SERVICES)
            .collect(),
    };
    Ok((info, meta))
}

/// `result`, with an empty list in place of an answer of no use.
fn answer_or_default<T>(
    result: rocketchat::Result<Vec<T>>,
    unavailable: &str,
) -> rocketchat::Result<Vec<T>> {
    result.or_else(|e| {
        if no_answer(&e) {
            return Err(e);
        }
        tracing::warn!(error = %e, "{unavailable}");
        Ok(Vec::new())
    })
}

/// Whether `e` says that the network, not the server, kept a usable answer
/// away: the connection could not be made (TLS and certificates included),
/// broke before or while the answer was read, or timed out; also a rate
/// limit, which passes by itself. Any other error is the server's answer:
/// an HTTP status (5xx too, unlike [`RcError::is_transient`]; also when the
/// error's body broke off), an API error, a body that does not parse or
/// decompress or whose chunks are misframed.
fn no_answer(e: &RcError) -> bool {
    match e {
        RcError::Http(h) => {
            h.is_timeout()
                || h.is_connect()
                || h.is_request()
                || ((h.is_body() || h.is_decode()) && !is_garbled(h))
        }
        RcError::RateLimited { .. }
        | RcError::Timeout(_)
        | RcError::Certificate { .. }
        | RcError::Tls(_)
        | RcError::Proxy(_) => true,
        _ => false,
    }
}

/// Whether [`fetch_meta`] failed for want of a connection to the server, so
/// that the same request can work a while later without anybody doing
/// anything: also when the proxy, or the web server in front of Rocket.Chat
/// (502, 503, 504), did not reach it. Not a certificate, an answer of another
/// kind of server, a proxy setting, or a proxy that wants a sign-in: that one
/// is not presented again by itself, it could lock an account.
pub fn is_unreached(e: &RcError) -> bool {
    use rocketchat::proxy::ProxyFailure as P;
    match e {
        RcError::Http(_) | RcError::Timeout(_) => no_answer(e),
        RcError::Proxy(p) => {
            matches!(p, P::Unreachable | P::NoAnswer | P::Timeout | P::Refused)
        }
        RcError::Status { status, .. } => matches!(status, 502..=504),
        _ => false,
    }
}

/// Whether reading a body failed at its compression (`InvalidData`) or its
/// chunk framing (`InvalidInput`), not at the connection (reqwest calls all
/// of them decode errors).
fn is_garbled(e: &(dyn std::error::Error + 'static)) -> bool {
    use std::io::ErrorKind::{InvalidData, InvalidInput};
    std::iter::successors(e.source(), |e| e.source())
        .filter_map(|e| e.downcast_ref::<std::io::Error>())
        .any(|e| matches!(e.kind(), InvalidData | InvalidInput))
}

/// Whether OAuth buttons use the server-side flow (`/oauth/{service}?loginClient=desktop`).
/// Rocket.Chat 9.0 removed the legacy Meteor flow together with
/// `Accounts_OAuth_Use_Modern_Flow`; older servers follow the setting.
pub fn modern_oauth(info: &ServerInfo, setting: Option<bool>) -> bool {
    info.version_tuple().is_some_and(|(major, ..)| major >= 9) || setting == Some(true)
}

/// Whether the server hands a SAML login back to a client that signs in through an external
/// browser, by a `rocketchat://auth?type=saml` link: only with the modern flow
/// ([`LoginMeta::modern_oauth`]: `Accounts_OAuth_Use_Modern_Flow` on, or Rocket.Chat 9.0 or
/// later).
///
/// Known for 8.9.1, from a live run and its source: the server stores the login under a
/// token it makes itself, so the poll with the client's token never succeeds; only with the
/// modern flow does its web page pass that token on in the link, otherwise the page signs
/// the browser into the web app. `docs/protocol.md` dates the server-made token to 8.9.1's
/// security hotfix (the changelog does not say what it changed), and `/api/info` reports
/// only `major.minor`, so 8.9.0 is answered like 8.9.1. By the changelog the setting exists
/// from 8.7.0 and the link flow from 8.8.0: 8.7 with the setting on counts as "by link",
/// though whether its SAML login comes back is not known. That 9.0 counts as on comes from
/// its OAuth change (PR #42369); 9.0's SAML code is not at hand. What servers before 8.9.1
/// do with the poll is not known (their source is not at hand; they may finish by it), so
/// [`start_service`] still polls and does not call this.
pub fn saml_returns_by_link(meta: &LoginMeta) -> bool {
    meta.modern_oauth
}

/// Checks a server for the add-server screen.
pub async fn probe(
    url: ServerUrl,
    pins: Vec<(String, Fingerprint)>,
) -> Result<ServerProbe, ProbeError> {
    let tls = tls_for(&pins).map_err(|e| ProbeError::Other(e.into()))?;
    let rest = RestClient::new(url.clone(), &tls).map_err(|e| ProbeError::Other(e.into()))?;
    match fetch_meta(&rest).await {
        Ok((info, meta)) => Ok(ServerProbe { url, info, meta }),
        Err(RcError::Certificate { host, reason }) => {
            let host = host.unwrap_or_else(|| url.url().host_str().unwrap_or_default().to_owned());
            let chain = match tls.take_rejected_chain(&host) {
                Some(c) => c,
                None => rocketchat::tls::probe_certificate(&url, &tls)
                    .await
                    .unwrap_or_default(),
            };
            if chain.is_empty() {
                return Err(ProbeError::Other(
                    RcError::Certificate {
                        host: Some(host),
                        reason,
                    }
                    .into(),
                ));
            }
            Err(ProbeError::Certificate { host, chain })
        }
        Err(e) => Err(ProbeError::Other(e.into())),
    }
}

/// What a login service opens in the browser and how the login finishes.
#[derive(Clone)]
pub struct ServiceStart {
    /// What the returning link must match.
    pub kind: PendingKind,
    /// The URL to open; it embeds the credential token.
    pub url: String,
    /// The request to poll with ([`poll_login`]): SAML and CAS.
    pub poll: Option<LoginRequest>,
}

impl std::fmt::Debug for ServiceStart {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The URL embeds the credential token, so it is left out.
        f.debug_struct("ServiceStart")
            .field("kind", &self.kind)
            .field("poll", &self.poll)
            .finish_non_exhaustive()
    }
}

/// Why a login service cannot start.
#[derive(Debug, thiserror::Error)]
pub enum StartError {
    /// No web address to open: a CAS service without a login URL, or one
    /// configured with another kind of address.
    #[error("login service unavailable")]
    Unavailable,
    /// The service's configuration does not make an authorize URL.
    #[error(transparent)]
    Rc(#[from] rocketchat::Error),
}

/// The browser URL, the pending-login kind and the polling request for one
/// login service of `meta`. The URL is a web address (`http` or `https`
/// with a host), whatever the server's configuration makes of it.
pub fn start_service(
    server: &ServerUrl,
    meta: &LoginMeta,
    service: &LoginServiceConfig,
) -> Result<ServiceStart, StartError> {
    let mut start = service_start(server, meta, service)?;
    let url = url::Url::parse(&start.url).map_err(|_| StartError::Unavailable)?;
    let host = url.host_str().is_some_and(|h| !h.is_empty());
    if !host || !matches!(url.scheme(), "http" | "https") {
        return Err(StartError::Unavailable);
    }
    // As checked: what the parser drops (white space, line ends) is not
    // handed on.
    start.url = url.into();
    Ok(start)
}

fn service_start(
    server: &ServerUrl,
    meta: &LoginMeta,
    service: &LoginServiceConfig,
) -> Result<ServiceStart, StartError> {
    let modern = meta.modern_oauth;
    match service.kind() {
        LoginServiceKind::Saml => {
            let provider = service
                .client_config
                .as_ref()
                .and_then(|c| c.provider.clone())
                .unwrap_or_else(|| service.service_name().to_owned());
            let bl = saml_login(server, &provider);
            let token = bl.credential_token.clone().unwrap_or_default();
            Ok(ServiceStart {
                kind: PendingKind::Saml {
                    credential_token: token.clone(),
                },
                url: bl.url,
                poll: Some(LoginRequest::Saml {
                    credential_token: token,
                }),
            })
        }
        LoginServiceKind::Cas => {
            let Some(cas_url) = service
                .login_url
                .clone()
                .or_else(|| meta.cas_login_url.clone())
            else {
                return Err(StartError::Unavailable);
            };
            let bl = cas_login(server, cas_url.trim());
            let token = bl.credential_token.clone().unwrap_or_default();
            Ok(ServiceStart {
                kind: PendingKind::Cas {
                    credential_token: token.clone(),
                },
                url: bl.url,
                poll: Some(LoginRequest::Cas {
                    credential_token: token,
                }),
            })
        }
        // The server ends this login on a page that posts to `window.opener`, which a page
        // opened by the app does not have: the user presses the service's button in the web
        // app instead. Built-in services never end so, whatever their style says
        // (`docs/protocol.md`).
        LoginServiceKind::CustomOAuth
            if modern && service.login_style.as_deref() == Some("popup") =>
        {
            Ok(ServiceStart {
                kind: PendingKind::Browser,
                url: browser_login_url(server),
                poll: None,
            })
        }
        LoginServiceKind::OAuth | LoginServiceKind::CustomOAuth if modern => Ok(ServiceStart {
            kind: PendingKind::ModernOAuth,
            url: modern_oauth_url(server, service.service_name()),
            poll: None,
        }),
        LoginServiceKind::OAuth | LoginServiceKind::CustomOAuth => {
            let opts = OAuthOptions {
                gitlab_url: meta.gitlab_url.clone(),
            };
            let bl = oauth_login(service, server, &opts)?;
            Ok(ServiceStart {
                kind: PendingKind::OAuth {
                    credential_token: bl.credential_token.clone().unwrap_or_default(),
                },
                url: bl.url,
                poll: None,
            })
        }
    }
}

/// Polls a SAML/CAS login until it succeeds, needs 2FA, or [`POLL_LIMIT`] passes.
pub async fn poll_login(
    rest: &RestClient,
    request: LoginRequest,
) -> rocketchat::Result<LoginResult> {
    let (_stop, stopped) = watch::channel(());
    match poll_login_until_stopped(rest, &request, stopped).await {
        Some(result) => result,
        // The sender lives as long as the poll.
        None => Err(RcError::Timeout("browser login")),
    }
}

/// [`poll_login`] that ends when the sender of `stop` is dropped: at once while
/// it waits, but never within a request, since the server may already have made
/// the login. `None` when it was stopped without one; a login that was made
/// nevertheless is for the caller to use or to sign out.
pub async fn poll_login_until_stopped<T>(
    rest: &RestClient,
    request: &LoginRequest,
    mut stop: watch::Receiver<T>,
) -> Option<rocketchat::Result<LoginResult>> {
    let started = Instant::now();
    let mut delay = Duration::from_secs(2);
    loop {
        tokio::select! {
            () = tokio::time::sleep(delay) => {}
            () = async { while stop.changed().await.is_ok() {} } => return None,
        }
        match rest.login(request, None).await {
            Ok(r) => return Some(Ok(r)),
            Err(_) if stop.has_changed().is_err() => return None,
            Err(e @ RcError::TwoFactorRequired(_)) => return Some(Err(e)),
            Err(e) if e.is_certificate_error() => return Some(Err(e)),
            Err(e) => tracing::debug!(error = %e, "login poll: not finished yet"),
        }
        if started.elapsed() >= POLL_LIMIT {
            return Some(Err(RcError::Timeout("browser login")));
        }
        delay = (delay.mul_f32(1.5)).min(Duration::from_secs(10));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modern_oauth_on_9_0_regardless_of_setting() {
        let info = |v: &str| ServerInfo {
            version: Some(v.into()),
            ..Default::default()
        };
        assert!(modern_oauth(&info("9.0"), None));
        assert!(modern_oauth(&info("9.0.0-rc.8"), Some(false)));
        assert!(!modern_oauth(&info("8.9.1"), None));
        assert!(!modern_oauth(&info("8.9.1"), Some(false)));
        assert!(modern_oauth(&info("8.9.1"), Some(true)));
        assert!(!modern_oauth(&ServerInfo::default(), None));
    }

    #[test]
    fn saml_returns_by_link_only_with_the_modern_flow() {
        let meta = |v: Option<&str>, setting: Option<bool>| {
            let info = ServerInfo {
                version: v.map(Into::into),
                ..Default::default()
            };
            LoginMeta {
                modern_oauth: modern_oauth(&info, setting),
                ..Default::default()
            }
        };
        assert!(saml_returns_by_link(&meta(Some("9.0"), None)));
        assert!(saml_returns_by_link(&meta(Some("9.1.0"), Some(false))));
        assert!(saml_returns_by_link(&meta(Some("8.9.1"), Some(true))));
        assert!(saml_returns_by_link(&meta(Some("8.8.0"), Some(true))));
        // The setting exists from 8.7, the link flow from 8.8: 8.7 is taken as the setting says.
        assert!(saml_returns_by_link(&meta(Some("8.7"), Some(true))));
        assert!(!saml_returns_by_link(&meta(Some("8.7"), Some(false))));
        assert!(!saml_returns_by_link(&meta(Some("8.9.1"), Some(false))));
        assert!(!saml_returns_by_link(&meta(Some("8.9.1"), None)));
        assert!(!saml_returns_by_link(&meta(None, None)));
        assert!(!saml_returns_by_link(&LoginMeta::default()));
    }

    /// One row per service kind and OAuth flow: the URL shape, the pending
    /// kind, and whether the login is polled.
    #[test]
    #[allow(clippy::unwrap_used)]
    fn start_service_kinds() {
        let server = ServerUrl::parse("https://chat.example.com").unwrap();
        let svc = |json: &str| -> LoginServiceConfig { serde_json::from_str(json).unwrap() };
        let legacy = LoginMeta {
            // As typed into the setting.
            cas_login_url: Some(" https://cas.example.com/login ".into()),
            gitlab_url: Some("https://git.example.com".into()),
            ..Default::default()
        };
        let modern = LoginMeta {
            modern_oauth: true,
            ..legacy.clone()
        };
        let token_of = |k: &PendingKind| match k {
            PendingKind::OAuth { credential_token }
            | PendingKind::Saml { credential_token }
            | PendingKind::Cas { credential_token } => Some(credential_token.clone()),
            PendingKind::ModernOAuth | PendingKind::Browser => None,
        };
        let poll_token = |r: &Option<LoginRequest>| match r {
            Some(LoginRequest::Saml { credential_token }) => {
                Some(("saml", credential_token.clone()))
            }
            Some(LoginRequest::Cas { credential_token }) => Some(("cas", credential_token.clone())),
            Some(_) => Some(("other", String::new())),
            None => None,
        };

        // (meta, service, URL prefix, kind name, polled as)
        let rows: &[(&LoginMeta, &str, &str, &str, Option<&str>)] = &[
            (
                &legacy,
                r#"{"service":"saml","clientConfig":{"provider":"okta"}}"#,
                "https://chat.example.com/_saml/authorize/okta/",
                "Saml",
                Some("saml"),
            ),
            (
                &legacy,
                r#"{"service":"saml"}"#,
                "https://chat.example.com/_saml/authorize/saml/",
                "Saml",
                Some("saml"),
            ),
            (
                &legacy,
                r#"{"service":"cas","login_url":"https://own.example.com/cas"}"#,
                "https://own.example.com/cas?service=",
                "Cas",
                Some("cas"),
            ),
            (
                &legacy,
                r#"{"service":"cas"}"#,
                "https://cas.example.com/login?service=",
                "Cas",
                Some("cas"),
            ),
            (
                &legacy,
                r#"{"name":"google","clientId":"gid"}"#,
                "https://accounts.google.com/o/oauth2/auth?",
                "OAuth",
                None,
            ),
            (
                &legacy,
                r#"{"name":"gitlab","clientId":"gid"}"#,
                "https://git.example.com/oauth/authorize?",
                "OAuth",
                None,
            ),
            (
                &legacy,
                r#"{"service":"keycloak","custom":true,"clientId":"kc","serverURL":"https://kc.example.com"}"#,
                "https://kc.example.com/oauth/authorize?",
                "OAuth",
                None,
            ),
            (
                &modern,
                r#"{"name":"google","clientId":"gid"}"#,
                "https://chat.example.com/oauth/google?loginClient=desktop",
                "ModernOAuth",
                None,
            ),
            (
                &modern,
                r#"{"service":"keycloak","custom":true,"clientId":"kc"}"#,
                "https://chat.example.com/oauth/keycloak?loginClient=desktop",
                "ModernOAuth",
                None,
            ),
            (
                &legacy,
                r#"{"service":"keycloak","custom":true,"clientId":"kc","serverURL":"https://kc.example.com","loginStyle":"popup"}"#,
                "https://kc.example.com/oauth/authorize?",
                "OAuth",
                None,
            ),
            (
                &modern,
                r#"{"service":"keycloak","custom":true,"clientId":"kc","loginStyle":"popup"}"#,
                "https://chat.example.com/home?loginClient=desktop",
                "Browser",
                None,
            ),
            (
                &modern,
                r#"{"service":"keycloak","custom":true,"loginStyle":"redirect"}"#,
                "https://chat.example.com/oauth/keycloak?loginClient=desktop",
                "ModernOAuth",
                None,
            ),
            (
                &modern,
                r#"{"service":"keycloak","custom":true,"loginStyle":""}"#,
                "https://chat.example.com/oauth/keycloak?loginClient=desktop",
                "ModernOAuth",
                None,
            ),
            (
                &modern,
                r#"{"service":"keycloak","custom":true,"loginStyle":"other"}"#,
                "https://chat.example.com/oauth/keycloak?loginClient=desktop",
                "ModernOAuth",
                None,
            ),
            // Built-in: the server ignores the style.
            (
                &modern,
                r#"{"service":"apple","loginStyle":"popup"}"#,
                "https://chat.example.com/oauth/apple?loginClient=desktop",
                "ModernOAuth",
                None,
            ),
            (
                &modern,
                r#"{"service":"saml"}"#,
                "https://chat.example.com/_saml/authorize/saml/",
                "Saml",
                Some("saml"),
            ),
            (
                &modern,
                r#"{"service":"cas"}"#,
                "https://cas.example.com/login?service=",
                "Cas",
                Some("cas"),
            ),
        ];
        for (meta, json, prefix, kind, polled) in rows {
            let s = start_service(&server, meta, &svc(json)).unwrap();
            assert!(s.url.starts_with(prefix), "{json}: {}", s.url);
            let name = match s.kind {
                PendingKind::OAuth { .. } => "OAuth",
                PendingKind::Saml { .. } => "Saml",
                PendingKind::Cas { .. } => "Cas",
                PendingKind::ModernOAuth => "ModernOAuth",
                PendingKind::Browser => "Browser",
            };
            assert_eq!(name, *kind, "{json}");
            let token = token_of(&s.kind);
            if let Some(t) = &token {
                assert!(!t.is_empty(), "{json}");
                // SAML and CAS carry the token in the URL; legacy OAuth in `state`.
                if polled.is_some() {
                    assert!(s.url.contains(t.as_str()), "{json}");
                }
            }
            match (poll_token(&s.poll), polled) {
                (None, None) => {}
                (Some((as_, t)), Some(want)) => {
                    assert_eq!(as_, *want, "{json}");
                    assert_eq!(Some(t), token, "{json}");
                }
                (got, want) => panic!("{json}: polled {got:?}, want {want:?}"),
            }
        }

        // A CAS service without a URL, in the service or in the settings.
        let no_cas = LoginMeta::default();
        assert!(matches!(
            start_service(&server, &no_cas, &svc(r#"{"service":"cas"}"#)),
            Err(StartError::Unavailable)
        ));
        // A legacy OAuth service the client cannot build a URL for.
        assert!(matches!(
            start_service(&server, &legacy, &svc(r#"{"name":"google"}"#)),
            Err(StartError::Rc(RcError::Protocol(_)))
        ));
        // The modern flow needs no client id.
        assert!(start_service(&server, &modern, &svc(r#"{"name":"google"}"#)).is_ok());
    }

    /// The browser is given web addresses only.
    #[test]
    #[allow(clippy::unwrap_used)]
    fn only_web_addresses_start_a_service() {
        let server = ServerUrl::parse("https://chat.example.com").unwrap();
        let meta = LoginMeta::default();
        let cas = |url: &str| LoginServiceConfig {
            service: Some("cas".into()),
            login_url: Some(url.into()),
            ..Default::default()
        };
        for bad in [
            "file:///etc/hosts",
            "smb://host/share",
            "javascript:alert(1)",
            "ms-settings:about",
            "/usr/bin/true",
            "https://",
            "",
        ] {
            let r = start_service(&server, &meta, &cas(bad));
            assert!(matches!(r, Err(StartError::Unavailable)), "{bad}");
        }
        for good in ["https://sso.example/cas", " HTTP://sso.example/cas\n"] {
            let s = start_service(&server, &meta, &cas(good)).unwrap();
            let web = ["https://sso.example/", "http://sso.example/"];
            assert!(web.iter().any(|w| s.url.starts_with(w)), "{good}");
        }
        let oauth = |url: &str| LoginServiceConfig {
            service: Some("kc".into()),
            custom: Some(true),
            client_id: Some("id".into()),
            server_url: Some(url.into()),
            ..Default::default()
        };
        assert!(start_service(&server, &meta, &oauth("file:///x")).is_err());
        assert!(start_service(&server, &meta, &oauth("https://kc.example")).is_ok());
    }

    /// What the sign-in page asks again for by itself.
    #[test]
    fn only_a_lost_connection_is_unreached() {
        use rocketchat::proxy::ProxyFailure as P;
        let raw = |status| RcError::from_response(status, None, b"text");
        for e in [
            RcError::Timeout("the test"),
            RcError::Proxy(P::Unreachable),
            RcError::Proxy(P::NoAnswer),
            RcError::Proxy(P::Timeout),
            RcError::Proxy(P::Refused),
            raw(502),
            raw(503),
            raw(504),
        ] {
            assert!(is_unreached(&e), "{e:?}");
        }
        for e in [
            RcError::Proxy(P::SignIn { refused: true }),
            RcError::Proxy(P::SignIn { refused: false }),
            RcError::Proxy(P::NoBasic),
            RcError::Proxy(P::Unusable),
            RcError::Proxy(P::BadAnswer),
            RcError::Tls("handshake".into()),
            RcError::Certificate {
                host: None,
                reason: "expired".into(),
            },
            RcError::Url("x".into()),
            RcError::Destination,
            raw(404),
            raw(429),
            raw(500),
        ] {
            assert!(!is_unreached(&e), "{e:?}");
        }
    }

    /// The errors that need no connection; `tests/login_meta.rs` has the
    /// transport's.
    #[test]
    fn no_answer_is_the_networks_failure_not_the_servers() {
        let api =
            |status| RcError::from_response(status, None, br#"{"success":false,"error":"e"}"#);
        let raw = |status| RcError::from_response(status, None, b"text");
        for e in [
            raw(429),
            api(429),
            RcError::Timeout("the test"),
            RcError::Tls("handshake".into()),
            RcError::Proxy(rocketchat::proxy::ProxyFailure::Refused),
            RcError::Certificate {
                host: None,
                reason: "expired".into(),
            },
        ] {
            assert!(no_answer(&e), "{e:?}");
        }
        for e in [
            raw(500),
            raw(503),
            api(500),
            raw(404),
            api(400),
            raw(401),
            RcError::Protocol("invalid JSON".into()),
            RcError::BodyTooLarge,
            RcError::Redirect {
                location: "https://sso.example.com".into(),
                cross_origin: true,
            },
        ] {
            assert!(!no_answer(&e), "{e:?}");
        }
    }
}
