//! Server checks before signing in: `/api/info`, the public settings that shape
//! the login screen, and the add-server probe with its certificate chain.

use std::sync::Arc;

use rocketchat::models::{LoginServiceConfig, ServerInfo};
use rocketchat::tls::Fingerprint;
use rocketchat::{Error as RcError, RestClient, ServerUrl};

use crate::session::tls_for;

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

/// `/api/info` + public settings + login services.
pub async fn fetch_meta(rest: &RestClient) -> rocketchat::Result<(ServerInfo, LoginMeta)> {
    let info = rest.info().await?;
    let (settings, services) = tokio::join!(
        rest.settings_public_by_ids(META_SETTINGS),
        rest.settings_oauth()
    );
    let settings = settings.unwrap_or_else(|e| {
        tracing::warn!(error = %e, "public settings unavailable");
        Vec::new()
    });
    let services = services.unwrap_or_else(|e| {
        tracing::warn!(error = %e, "login services unavailable");
        Vec::new()
    });
    let get = |id: &str| settings.iter().find(|s| s.id == id);
    let cas_enabled = get("CAS_enabled").and_then(|s| s.as_bool()) == Some(true);
    let meta = LoginMeta {
        site_name: get("Site_Name")
            .and_then(|s| s.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("Rocket.Chat")
            .to_owned(),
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
            .filter(|s| !s.is_empty()),
        gitlab_url: get("API_Gitlab_URL")
            .and_then(|s| s.as_str())
            .map(str::to_owned)
            .filter(|s| !s.is_empty()),
        services: services.into_iter().filter(|s| s.is_visible()).collect(),
    };
    Ok((info, meta))
}

/// Whether OAuth buttons use the server-side flow (`/oauth/{service}?loginClient=desktop`).
/// Rocket.Chat 9.0 removed the legacy Meteor flow together with
/// `Accounts_OAuth_Use_Modern_Flow`; older servers follow the setting.
pub fn modern_oauth(info: &ServerInfo, setting: Option<bool>) -> bool {
    info.version_tuple().is_some_and(|(major, ..)| major >= 9) || setting == Some(true)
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
                None => rocketchat::tls::probe_certificate(&url)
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
}
