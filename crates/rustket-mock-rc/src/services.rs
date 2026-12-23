//! The login services of the scenes `services`, `services-modern` and
//! `services-only`, and the server's side of a sign-in through the browser, in
//! the shapes of Rocket.Chat 8.9.1 (`server/lib/oauth`, `server/lib/saml`,
//! `server/lib/cas`, `server/api/v1/settings.ts`). The mock is the identity
//! provider of each service as well; `pages.rs` has the pages.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Value, json};
use url::Url;
use url::form_urlencoded::Serializer;

use crate::mock_rc::{MockRc, Reply, Request};
use crate::pages::{self, Session};

/// The label of 60 letters.
const LONG_LABEL: &str = "Sign-in of the Northern Research and Development Departments";
/// 200 for a session that is still good, else 401. Not `/api/v1/me`: that one
/// is held and cut by `/__mock/answer` for the app.
const SESSION: &str = "/api/v1/mock.session";
/// The `code` with which the provider's page asks for an HTTP redirect.
const BY_REDIRECT: &str = "by-redirect";

/// What the pages gave out and a login redeems, each once.
#[derive(Clone, Default)]
pub struct Credentials(Arc<Mutex<Held>>);

#[derive(Default)]
struct Held {
    /// [`MockRc::mark`]: no other server takes what this one made.
    mark: String,
    made: u32,
    /// Legacy OAuth: the secret by the app's credential token.
    oauth: HashMap<String, String>,
    /// CAS: the app's credential tokens whose ticket came back.
    cas: HashSet<String>,
    /// SAML: tokens the server made. The app's own one never gets in here, so
    /// that its poll is refused for good.
    saml: HashSet<String>,
    /// The modern flow's `loginCode`s.
    codes: HashSet<String>,
}

impl Credentials {
    fn lock(&self) -> MutexGuard<'_, Held> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether the credential of `login` is good, and uses it up; `None` for a
    /// login that is none of OAuth, SAML and CAS.
    pub fn redeem(&self, login: &Value) -> Option<bool> {
        let mut held = self.lock();
        if let Some(sent) = login.get("oauth") {
            let token = sent["credentialToken"].as_str().unwrap_or_default();
            let good = held.oauth.get(token).map(String::as_str)
                == sent["credentialSecret"].as_str()
                && held.oauth.contains_key(token);
            if good {
                held.oauth.remove(token);
            }
            Some(good)
        } else if let Some(sent) = login.get("cas") {
            let token = sent["credentialToken"].as_str().unwrap_or_default();
            Some(held.cas.remove(token))
        } else if login["saml"] == true {
            let token = login["credentialToken"].as_str().unwrap_or_default();
            Some(held.saml.remove(token))
        } else {
            None
        }
    }
}

impl Held {
    /// A new value, unlike every other one of every server.
    fn make(&mut self, kind: &str) -> String {
        self.made += 1;
        format!("{kind}{}{:04}", self.mark, self.made)
    }
}

/// Everything of the services but `POST /api/v1/login`, which redeems the
/// credentials returned. `modern`: `Accounts_OAuth_Use_Modern_Flow`.
pub fn install(mock: &MockRc, modern: bool) -> Credentials {
    let web = Web {
        url: mock.url(),
        mock: mock.clone(),
        modern,
        held: Credentials::default(),
    };
    web.held.lock().mark = mock.mark();
    for (id, value) in [
        ("LDAP_Enable", json!(true)),
        ("Accounts_OAuth_Use_Modern_Flow", json!(modern)),
        ("API_Gitlab_URL", json!(web.url)),
        ("CAS_enabled", json!(true)),
        ("CAS_login_url", json!(format!("{}/cas/login", web.url))),
    ] {
        mock.set_setting(id, value);
    }
    let services = json!({"services": list(&web.url, modern), "success": true});
    mock.route("GET", "/api/v1/settings.oauth", Reply::json(200, services));
    mock.route("GET", SESSION, Reply::json(200, json!({"success": true})));

    let page = |path: &str, f: fn(&Web, &Request) -> Option<Reply>| {
        let web = web.clone();
        mock.route_fn("GET", path, move |r| f(&web, r).unwrap_or_else(refused));
    };
    // The rest of the path, percent-encoded as it came, is the third argument.
    let below = |prefix: &'static str, f: fn(&Web, &Request, &str) -> Option<Reply>| {
        let web = web.clone();
        mock.route_prefix("GET", prefix, move |r| {
            let rest = r.path.strip_prefix(prefix).unwrap_or_default();
            f(&web, r, rest).unwrap_or_else(refused)
        });
    };
    page("/home", Web::home);
    page("/oauth/authorize", Web::provider);
    page("/cas/login", Web::cas_provider);
    below("/oauth/", Web::modern_start);
    below("/_oauth/", Web::oauth_end);
    below("/_saml/authorize/", Web::saml_provider);
    below("/_saml/validate/", Web::saml_validated);
    below("/saml/", Web::saml_end);
    below("/_cas/", Web::cas_end);
    web.held
}

/// A request no app or page of ours makes.
fn refused() -> Reply {
    Reply::raw(400, "text/plain", "Bad Request")
}

/// `settings.oauth`, in the order of the buttons.
fn list(url: &str, modern: bool) -> Vec<Value> {
    let custom = |name: &str, label: &str, client: &str| {
        json!({"_id": format!("demo-{name}"), "service": name, "clientId": client, "custom": true,
               "serverURL": url, "authorizePath": "/oauth/authorize", "tokenPath": "/oauth/token",
               "identityPath": "/me", "scope": "openid", "accessTokenParam": "access_token",
               "buttonLabelText": label, "buttonLabelColor": "#FFFFFF", "buttonColor": "#1d74f5",
               "loginStyle": "redirect", "showButton": true, "hideButtonOnMobile": modern})
    };
    let mut hidden = custom("hidden", "Hidden login", "demo");
    hidden["showButton"] = json!(false);
    let mut services = vec![
        custom("keycloak", "Company login", "demo"),
        json!({"_id": "demo-saml", "service": "saml", "buttonLabelText": "Company SSO",
               "buttonLabelColor": "#FFFFFF", "buttonColor": "#1d74f5",
               "clientConfig": {"provider": "demo-saml"},
               "entryPoint": format!("{url}/_saml/authorize/demo-saml"), "issuer": "demo",
               "hideButtonOnMobile": modern}),
        json!({"_id": "demo-cas", "service": "cas", "enabled": true, "base_url": url,
               "login_url": format!("{url}/cas/login"), "buttonLabelText": "Library",
               "buttonLabelColor": "#FFFFFF", "buttonColor": "#1d74f5", "width": 810,
               "height": 610, "autoclose": true, "hideButtonOnMobile": false}),
        json!({"_id": "demo-gitlab", "name": "gitlab", "clientId": "demo", "buttonLabelText": "",
               "buttonColor": "", "buttonLabelColor": "", "custom": false,
               "hideButtonOnMobile": modern}),
        custom("departments", LONG_LABEL, "demo"),
        custom("unfinished", "Unfinished login", ""),
        hidden,
    ];
    if modern {
        let mut popup = custom("popup", "Pop-up login", "demo");
        popup["loginStyle"] = json!("popup");
        services.push(popup);
    }
    services
}

/// The routes of the browser.
#[derive(Clone)]
struct Web {
    mock: MockRc,
    url: String,
    modern: bool,
    held: Credentials,
}

impl Web {
    fn session(&self) -> Session {
        Session {
            user_id: self.mock.user(),
            token: self.mock.new_token(),
        }
    }

    /// The query with which the web app hands a login to the app, kept from
    /// page to page (the real server keeps it in its session).
    fn login_client(&self, r: &Request) -> &'static str {
        let client = r.query_param("loginClient");
        match client.as_deref() {
            Some("desktop") if self.modern => "&loginClient=desktop",
            Some("mobile") if self.modern => "&loginClient=mobile",
            _ => "",
        }
    }

    /// The web app, or the end of the modern flow: the real page redeems the
    /// code itself (`loginCode.redeem`).
    fn home(&self, r: &Request) -> Option<Reply> {
        let Some(code) = r.query_param("loginCode") else {
            return Some(pages::web_app(&self.session(), SESSION));
        };
        if !self.held.lock().codes.remove(&code) {
            return Some(pages::redirect("/home"));
        }
        let session = self.session();
        if self.login_client(r).is_empty() {
            return Some(pages::signed_in(&session));
        }
        let Session { user_id, token } = session;
        let link = format!(
            "rocketchat://auth?host={}&token={token}&userId={user_id}",
            self.url
        );
        Some(pages::open_app(&link, false))
    }

    /// The provider's page of the legacy flow, for a custom service and GitLab.
    fn provider(&self, r: &Request) -> Option<Reply> {
        let state = r.query_param("state")?;
        let back = r.query_param("redirect_uri")?;
        if !back.starts_with(&format!("{}/_oauth/", self.url)) {
            return None;
        }
        let to = |name: &str, value: &str| {
            let mut to = Url::parse(&back).ok()?;
            to.query_pairs_mut()
                .append_pair(name, value)
                .append_pair("state", &state);
            Some(to.to_string())
        };
        Some(pages::links(&[
            ("Sign in", &to("code", "ok")?),
            ("Sign in by redirect", &to("code", BY_REDIRECT)?),
            ("Refuse", &to("error", "access_denied")?),
        ]))
    }

    /// `/oauth/<service>`: the provider's page of the modern flow. The pop-up
    /// service ends at once, on the page that posts to its opener.
    fn modern_start(&self, r: &Request, service: &str) -> Option<Reply> {
        match service {
            "popup" => Some(pages::post_to_opener(&self.session())),
            "keycloak" | "gitlab" | "departments" if self.modern => {
                let client = self.login_client(r);
                let to = format!("/_oauth/{service}?code=ok{client}");
                Some(pages::links(&[("Sign in", &to)]))
            }
            // No such route: the flow is off, or the service has no client id.
            _ => Some(Reply::not_found()),
        }
    }

    /// `/_oauth/<service>`: the provider's return.
    fn oauth_end(&self, r: &Request, _service: &str) -> Option<Reply> {
        let code = r.query_param("code");
        if self.modern {
            code?;
            let code = {
                let mut held = self.held.lock();
                let code = held.make("code");
                held.codes.insert(code.clone());
                code
            };
            let client = self.login_client(r);
            return Some(pages::redirect(&format!("/home?loginCode={code}{client}")));
        }
        let token = state_token(&r.query_param("state")?)?;
        // The server names its root with a slash at the end.
        let link = format!("rocketchat://auth?host={}/&type=oauth", self.url);
        if let Some(error) = r.query_param("error") {
            let error = Serializer::new(String::new())
                .append_pair("error", &error)
                .finish();
            return Some(pages::open_app(&format!("{link}&{error}"), false));
        }
        let code = code?;
        let secret = {
            let mut held = self.held.lock();
            let secret = held.make("secret");
            held.oauth.insert(token.clone(), secret.clone());
            secret
        };
        let link = format!("{link}&credentialToken={token}&credentialSecret={secret}");
        Some(if code == BY_REDIRECT {
            pages::redirect(&link)
        } else {
            pages::open_app(&link, false)
        })
    }

    /// `/_saml/authorize/<provider>/<token>`: the provider's page. The app's
    /// token goes no further, as on the server.
    fn saml_provider(&self, r: &Request, rest: &str) -> Option<Reply> {
        let (provider, token) = rest.split_once('/')?;
        if provider != "demo-saml" || token.is_empty() {
            return None;
        }
        let client = self.login_client(r);
        let to = format!("/_saml/validate/{provider}?SAMLResponse=ok{client}");
        Some(pages::links(&[("Sign in", &to)]))
    }

    /// `/_saml/validate/<provider>`: the provider's answer (a `POST` on the
    /// real server) becomes a token the server makes.
    fn saml_validated(&self, r: &Request, _provider: &str) -> Option<Reply> {
        r.query_param("SAMLResponse")?;
        let token = {
            let mut held = self.held.lock();
            let token = held.make("saml");
            held.saml.insert(token.clone());
            token
        };
        let client = self.login_client(r);
        let to = format!("/saml/{token}?saml_idp_credentialToken={token}{client}");
        Some(pages::redirect(&to))
    }

    /// `/saml/<token>`: the web app hands the token to the app with the modern
    /// flow, and signs itself in without.
    fn saml_end(&self, r: &Request, token: &str) -> Option<Reply> {
        if self.login_client(r).is_empty() {
            return Some(if self.held.lock().saml.remove(token) {
                pages::signed_in(&self.session())
            } else {
                pages::redirect("/home")
            });
        }
        if !is_token(token) {
            return None;
        }
        let query = Serializer::new(String::new())
            .append_pair("type", "saml")
            .append_pair("host", &self.url)
            .append_pair("credentialToken", token)
            .finish();
        Some(pages::open_app(&format!("rocketchat://auth?{query}"), true))
    }

    /// The CAS server's page.
    fn cas_provider(&self, r: &Request) -> Option<Reply> {
        let service = r.query_param("service")?;
        if !service.starts_with(&format!("{}/_cas/", self.url)) {
            return None;
        }
        let mut to = Url::parse(&service).ok()?;
        to.query_pairs_mut().append_pair("ticket", "ST-1");
        Some(pages::links(&[("Sign in", to.as_str())]))
    }

    /// `/_cas/<token>`: closes itself whatever the ticket is worth.
    fn cas_end(&self, r: &Request, token: &str) -> Option<Reply> {
        if r.query_param("ticket").is_some_and(|t| t == "ST-1") && is_token(token) {
            self.held.lock().cas.insert(token.to_owned());
        }
        Some(pages::close())
    }
}

/// The app's credential token in the `state` of a legacy OAuth login that is
/// to return to the app.
fn state_token(state: &str) -> Option<String> {
    let state = URL_SAFE_NO_PAD.decode(state.trim_end_matches('=')).ok()?;
    let state: Value = serde_json::from_slice(&state).ok()?;
    if state["loginStyle"] != "redirect" || state["redirectUrl"] != "rocketchat://auth" {
        return None;
    }
    let token = state["credentialToken"].as_str()?;
    is_token(token).then(|| token.to_owned())
}

/// Letters that need no escape in an address or a script.
fn is_token(token: &str) -> bool {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b == b'-' || b == b'_';
    !token.is_empty() && token.bytes().all(plain)
}
