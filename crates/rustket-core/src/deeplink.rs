//! Acceptance rules for `rocketchat://` links.
//!
//! Auth links are attacker-controllable (any web page can open one), so they are
//! only acted upon when they match a login this app started:
//! - OAuth / SAML links must match a pending login of the same kind for the
//!   exact server (`DeepLink::matches`) and its `credentialToken`;
//! - Rocket.Chat 8.9.1+ hands SAML logins over with a token the server
//!   generated, not ours: such a link is accepted once per pending SAML login,
//!   and the account must be confirmed like a Token link;
//! - Token links (modern OAuth, "sign in with browser") carry no nonce: they are
//!   accepted only while a browser/modern login for that server is pending, and
//!   even then the user has to confirm the account first (login CSRF);
//!   One pending login accepts exactly one Token link; a second one is treated
//!   as an attack and cancels the login.
//! - Error links are shown (as a notice, without cancelling anything) only for
//!   a pending login of that server.
//!
//! Room and invite links switch to a known server or offer to add the server;
//! a link to another scheme/port of a configured host is never offered, and a
//! host that is not configured is offered over https, whatever the link says
//! (only this device may be offered over http).

use std::time::{Duration, Instant};

use crate::cleartext::https_url;
use crate::room_list::is_group_dm;
use crate::workspace::RoomEntry;
use crate::{ServerId, Workspace};
use rocketchat::auth::{AuthDeepLink, DeepLink};
use rocketchat::models::RoomType;
use rocketchat::{Credentials, ServerUrl};

/// How long a pending browser login waits for its deep link.
pub const PENDING_TTL: Duration = Duration::from_secs(15 * 60);

#[derive(Clone, PartialEq, Eq)]
pub enum PendingKind {
    /// Legacy OAuth: expects `type=oauth` with this credential token.
    OAuth { credential_token: String },
    /// SAML: expects `type=saml` with this credential token (or polling).
    Saml { credential_token: String },
    /// CAS: polling only; no deep link expected.
    Cas { credential_token: String },
    /// Modern OAuth flow: expects a Token link.
    ModernOAuth,
    /// "Sign in with browser": expects a Token link.
    Browser,
}

impl std::fmt::Debug for PendingKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::OAuth { .. } => "OAuth(<redacted>)",
            Self::Saml { .. } => "Saml(<redacted>)",
            Self::Cas { .. } => "Cas(<redacted>)",
            Self::ModernOAuth => "ModernOAuth",
            Self::Browser => "Browser",
        })
    }
}

impl PendingKind {
    pub fn expects_token(&self) -> bool {
        matches!(self, Self::ModernOAuth | Self::Browser)
    }
}

#[derive(Clone)]
pub struct PendingLogin {
    pub server_id: ServerId,
    pub server: ServerUrl,
    pub kind: PendingKind,
    pub started: Instant,
    /// The Token link accepted for this login (one per login; the same link
    /// again is a repeat, a different one an attack).
    pub token_claim: Option<Credentials>,
    /// The SAML link with a server-generated token accepted for this login.
    pub saml_claim: Option<String>,
}

impl std::fmt::Debug for PendingLogin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PendingLogin")
            .field("server_id", &self.server_id)
            .field("server", &self.server.as_str())
            .field("kind", &self.kind)
            .field("token_claimed", &self.token_claim.is_some())
            .finish()
    }
}

impl PendingLogin {
    pub fn new(server_id: ServerId, server: ServerUrl, kind: PendingKind) -> Self {
        Self {
            server_id,
            server,
            kind,
            started: Instant::now(),
            token_claim: None,
            saml_claim: None,
        }
    }

    pub fn is_expired(&self, now: Instant) -> bool {
        now.duration_since(self.started) > PENDING_TTL
    }
}

/// What to do with a link.
#[derive(Clone, PartialEq, Eq)]
pub enum Decision {
    LoginOAuth {
        server_id: ServerId,
        credential_token: String,
        credential_secret: String,
    },
    LoginSaml {
        server_id: ServerId,
        credential_token: String,
    },
    /// Log in with a server-generated SAML token, then ask the user to
    /// confirm the account (as for [`Decision::ConfirmToken`]).
    ConfirmSaml {
        server_id: ServerId,
        credential_token: String,
    },
    /// Fetch `me` with the token and ask the user to confirm the account.
    ConfirmToken {
        server_id: ServerId,
        user_id: String,
        token: String,
    },
    /// A second Token link for a login that already got one: cancel the login.
    DuplicateToken {
        server_id: ServerId,
    },
    AuthError {
        server_id: ServerId,
        error: String,
    },
    OpenRoom {
        server_id: ServerId,
        rid: Option<String>,
        path: Option<String>,
    },
    OpenInvite {
        server_id: ServerId,
        path: String,
    },
    /// Unknown server: offer to add it (URL built from the untrusted link).
    OfferAddServer {
        url: ServerUrl,
    },
    /// The link names a configured host with another scheme or port: never
    /// offer it as a new server; warn instead.
    OtherOrigin {
        server_id: ServerId,
        url: ServerUrl,
    },
    Ignore(&'static str),
}

impl std::fmt::Debug for Decision {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::LoginOAuth { server_id, .. } => write!(f, "LoginOAuth({server_id}, <redacted>)"),
            Self::LoginSaml { server_id, .. } => write!(f, "LoginSaml({server_id}, <redacted>)"),
            Self::ConfirmSaml { server_id, .. } => {
                write!(f, "ConfirmSaml({server_id}, <redacted>)")
            }
            Self::ConfirmToken {
                server_id, user_id, ..
            } => write!(f, "ConfirmToken({server_id}, {user_id}, <redacted>)"),
            Self::DuplicateToken { server_id } => write!(f, "DuplicateToken({server_id})"),
            Self::AuthError { server_id, .. } => write!(f, "AuthError({server_id})"),
            Self::OpenRoom {
                server_id,
                rid,
                path,
            } => write!(f, "OpenRoom({server_id}, {rid:?}, {path:?})"),
            Self::OpenInvite { server_id, .. } => write!(f, "OpenInvite({server_id})"),
            Self::OfferAddServer { url } => write!(f, "OfferAddServer({})", url.as_str()),
            Self::OtherOrigin { server_id, url } => {
                write!(f, "OtherOrigin({server_id}, {})", url.as_str())
            }
            Self::Ignore(r) => write!(f, "Ignore({r})"),
        }
    }
}

pub fn decide(
    link: &DeepLink,
    pending: &[PendingLogin],
    servers: &[(ServerId, ServerUrl)],
    now: Instant,
) -> Decision {
    let live = || {
        pending
            .iter()
            .filter(move |p| !p.is_expired(now) && link.matches(&p.server))
    };
    match link {
        DeepLink::Auth(AuthDeepLink::OAuth {
            credential_token,
            credential_secret,
            ..
        }) => live()
            .find(|p| {
                matches!(&p.kind, PendingKind::OAuth { credential_token: t } if t == credential_token)
            })
            .map_or(Decision::Ignore("no matching pending OAuth login"), |p| {
                Decision::LoginOAuth {
                    server_id: p.server_id.clone(),
                    credential_token: credential_token.clone(),
                    credential_secret: credential_secret.clone(),
                }
            }),
        DeepLink::Auth(AuthDeepLink::Saml {
            credential_token, ..
        }) => {
            let saml = || live().filter(|p| matches!(p.kind, PendingKind::Saml { .. }));
            if let Some(p) = saml().find(|p| {
                matches!(&p.kind, PendingKind::Saml { credential_token: t } if t == credential_token)
            }) {
                return Decision::LoginSaml {
                    server_id: p.server_id.clone(),
                    credential_token: credential_token.clone(),
                };
            }
            match saml().next() {
                None => Decision::Ignore("no matching pending SAML login"),
                Some(p) => match (&p.saml_claim, &p.token_claim) {
                    (Some(t), _) if t == credential_token => Decision::Ignore("same SAML link again"),
                    (Some(_), _) | (None, Some(_)) => Decision::DuplicateToken {
                        server_id: p.server_id.clone(),
                    },
                    (None, None) => Decision::ConfirmSaml {
                        server_id: p.server_id.clone(),
                        credential_token: credential_token.clone(),
                    },
                },
            }
        }
        DeepLink::Auth(AuthDeepLink::Token { user_id, token, .. }) => {
            match live().find(|p| p.kind.expects_token()) {
                None => Decision::Ignore("no pending browser login"),
                Some(p) => match &p.token_claim {
                    Some(c) if c.user_id == *user_id && c.auth_token == *token => {
                        Decision::Ignore("same token link again")
                    }
                    Some(_) => Decision::DuplicateToken {
                        server_id: p.server_id.clone(),
                    },
                    None => Decision::ConfirmToken {
                        server_id: p.server_id.clone(),
                        user_id: user_id.clone(),
                        token: token.clone(),
                    },
                },
            }
        }
        DeepLink::Auth(AuthDeepLink::Error { error, .. }) => live()
            .next()
            .map_or(Decision::Ignore("auth error for no pending login"), |p| {
                Decision::AuthError {
                    server_id: p.server_id.clone(),
                    error: error.clone(),
                }
            }),
        DeepLink::Room(r) => match servers.iter().find(|(_, url)| link.matches(url)) {
            Some((id, _)) => Decision::OpenRoom {
                server_id: id.clone(),
                rid: r.rid.clone(),
                path: r.path.clone(),
            },
            None => offer(link, servers),
        },
        DeepLink::Invite { path, .. } => match servers.iter().find(|(_, url)| link.matches(url)) {
            Some((id, _)) => Decision::OpenInvite {
                server_id: id.clone(),
                path: path.clone(),
            },
            None => offer(link, servers),
        },
    }
}

fn offer(link: &DeepLink, servers: &[(ServerId, ServerUrl)]) -> Decision {
    let Ok(url) = link.untrusted_server_url() else {
        return Decision::Ignore("invalid host");
    };
    let host = |u: &ServerUrl| {
        u.url()
            .host_str()
            .map(|h| h.trim_end_matches('.').to_ascii_lowercase())
    };
    match servers.iter().find(|(_, s)| host(s) == host(&url)) {
        Some((id, _)) => Decision::OtherOrigin {
            server_id: id.clone(),
            url,
        },
        None => Decision::OfferAddServer {
            url: https_url(url),
        },
    }
}

/// Room name from a `path` such as `channel/general`, `group/x?msg=…`, `direct/bob`.
pub fn room_name_from_path(path: &str) -> Option<(&str, &str)> {
    let path = path.split('?').next().unwrap_or(path).trim_matches('/');
    let (kind, name) = path.split_once('/')?;
    let name = name.split('/').next().unwrap_or(name);
    (!name.is_empty()).then_some((kind, name))
}

/// Percent-decodes a path segment (`%D0%BA` → `к`); invalid UTF-8 is
/// replaced, `+` and `&` stay as they are.
pub fn percent_decode(segment: &str) -> String {
    let query = format!("x={}", segment.replace('+', "%2B").replace('&', "%26"));
    url::form_urlencoded::parse(query.as_bytes())
        .next()
        .map(|(_, v)| v.into_owned())
        .unwrap_or_default()
}

/// The `msg` query parameter of a room path (`group/x?msg=abc`): the
/// message a permalink points at.
pub fn message_id_from_path(path: &str) -> Option<String> {
    let (_, query) = path.split_once('?')?;
    url::form_urlencoded::parse(query.as_bytes())
        .find(|(k, _)| k == "msg")
        .map(|(_, v)| v.into_owned())
        .filter(|v| !v.is_empty() && v.len() <= 64)
}

/// Room path (`channel/general?msg=abc`) of a web permalink to a message
/// of this server ([`ours`]: `site_url` is its `Site_Url`); other URLs give
/// `None`.
pub fn permalink_path(link: &str, server: &ServerUrl, site_url: Option<&str>) -> Option<String> {
    let addresses = Addresses::new(server, site_url);
    addresses.room_message(link)?;
    let u = url::Url::parse(link).ok()?;
    addresses.owners(link).find_map(|s| {
        let path = u
            .path()
            .strip_prefix(s.path_prefix())?
            .trim_start_matches('/');
        room_name_from_path(path).filter(|(kind, _)| has_messages(kind))?;
        let path = format!("{path}?{}", u.query()?);
        message_id_from_path(&path).map(|_| path)
    })
}

/// The longest address looked at by [`ours`], in bytes: a longer one is
/// taken for foreign and not parsed.
pub const MAX_LINK_LEN: usize = 8 * 1024;

/// `site_url` without the white space around it, when it is a full `http(s)`
/// address.
fn full_address(site_url: &str) -> Option<&str> {
    let site = site_url.trim();
    let full = ["http://", "https://"].iter().any(|scheme| {
        site.get(..scheme.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(scheme))
    });
    full.then_some(site)
}

/// The address a server names itself by in its pushes (`host`), from its
/// settings `Site_Url` (`None` unless a full `http(s)` address) and
/// `Force_SSL`: with that one on, the server (Meteor's `absoluteUrl`) writes
/// `https` for `http`, the port kept, except for `localhost` and `127.0.0.1`.
pub fn push_host(site_url: &str, force_ssl: bool) -> Option<ServerUrl> {
    let site = full_address(site_url)?;
    let secured = site
        .strip_prefix("http://")
        .filter(|_| force_ssl)
        .filter(|rest| {
            let host = rest.split([':', '/']).next();
            !matches!(host, Some("localhost" | "127.0.0.1"))
        })
        .map(|rest| format!("https://{rest}"));
    ServerUrl::parse(secured.as_deref().unwrap_or(site)).ok()
}

/// The addresses that are the account's own server: the one it signs in
/// with and the server's `Site_Url`, on which the server builds its links.
pub(crate) struct Addresses<'a> {
    server: &'a ServerUrl,
    site: Option<ServerUrl>,
}

impl<'a> Addresses<'a> {
    /// `site_url` counts only when it is a full `http(s)` address.
    pub(crate) fn new(server: &'a ServerUrl, site_url: Option<&str>) -> Self {
        Self {
            server,
            site: site_url
                .and_then(full_address)
                .and_then(|s| ServerUrl::parse(s).ok()),
        }
    }

    /// The addresses `url` belongs to ([`ServerUrl::owns`]): both when one
    /// lies below the other.
    fn owners(&self, url: &str) -> impl Iterator<Item = &ServerUrl> {
        std::iter::once(self.server)
            .chain(&self.site)
            .filter(move |s| url.len() <= MAX_LINK_LEN && s.owns(url))
    }

    fn owns(&self, url: &str) -> bool {
        self.owners(url).next().is_some()
    }

    /// The id of the message `link` names when it is ours and the web's
    /// address of a message in a room: the path of a room and exactly one
    /// `msg`, which is a message id.
    pub(crate) fn room_message(&self, link: &str) -> Option<String> {
        if !link.contains('?') {
            return None;
        }
        let mut owners = self.owners(link).peekable();
        owners.peek()?;
        let u = url::Url::parse(link).ok()?;
        let in_room = |s: &ServerUrl| {
            let path = u.path().strip_prefix(s.path_prefix());
            path.and_then(room_name_from_path)
                .is_some_and(|(kind, _)| has_messages(kind))
        };
        if !owners.any(in_room) {
            return None;
        }
        let mut ids = u.query_pairs().filter(|(k, _)| k == "msg");
        let id = ids.next()?.1;
        (ids.next().is_none() && is_message_id(&id)).then(|| id.into_owned())
    }
}

/// Whether the address `url` is the account's own server's: below the
/// address it signs in with, or below the server's `Site_Url` when that is a
/// full `http(s)` address (`None` or anything else: only the former counts).
/// The one test of this; an address is never compared by its first letters.
pub fn ours(server: &ServerUrl, site_url: Option<&str>, url: &str) -> bool {
    Addresses::new(server, site_url).owns(url)
}

/// The id of the message `link` names, when it is one of a room of ours: what
/// [`permalink_path`] takes, so that what offers a jump makes one.
pub fn quoted_id(server: &ServerUrl, site_url: Option<&str>, link: &str) -> Option<String> {
    permalink_path(link, server, site_url)?;
    Addresses::new(server, site_url).room_message(link)
}

/// Whether the web's path of a room of `kind` can name a message in it.
fn has_messages(kind: &str) -> bool {
    matches!(kind, "channel" | "group" | "direct" | "live")
}

fn is_message_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
}

/// The room of the workspace that a link's path names by its `kind` and its
/// room segment (percent-decoded), as Rocket.Chat reads it: by its id, else a
/// `direct` room by the user name of the other user, a `channel` or `group`
/// by the room's own name. The kind has to fit (a channel may have become a
/// private group since). A shown name (`fname`) names no room: anybody can
/// give a room of theirs that of another.
pub fn find_room(ws: &Workspace, kind: &str, name: &str) -> Option<String> {
    let fits = |e: &RoomEntry| match kind {
        "channel" | "group" => matches!(e.room_type(), RoomType::Channel | RoomType::Private),
        "direct" => e.room_type() == RoomType::Direct,
        "live" => e.room_type() == RoomType::Livechat,
        _ => false,
    };
    if let Some(e) = ws.room(name).filter(|e| fits(e)) {
        return Some(e.rid().to_owned());
    }
    match kind {
        "channel" | "group" => {
            let mut rooms = ws.rooms().values();
            let found = rooms.find(|e| fits(e) && !e.is_service_room() && e.name() == name);
            found.map(|e| e.rid().to_owned())
        }
        // The name of a group's is that of its members: only its id names it.
        "direct" => crate::open::local_dm(ws, name)
            .filter(|rid| ws.room(rid).is_some_and(|e| !is_group_dm(e))),
        _ => None,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// As Meteor's `absoluteUrl` with Rocket.Chat's two settings writes it,
    /// normalised.
    #[test]
    fn a_servers_own_address_in_its_pushes() {
        let host = |site: &str, ssl| push_host(site, ssl).map(|u| u.as_str().to_owned());
        for (site, plain, secured) in [
            (
                "https://chat.example.com/",
                "https://chat.example.com",
                "https://chat.example.com",
            ),
            (
                "http://chat.example.com",
                "http://chat.example.com",
                "https://chat.example.com",
            ),
            (
                "http://chat.example.com:3000/",
                "http://chat.example.com:3000",
                "https://chat.example.com:3000",
            ),
            (
                "http://chat.example.com:80",
                "http://chat.example.com",
                "https://chat.example.com:80",
            ),
            (
                "http://example.com/chat/",
                "http://example.com/chat",
                "https://example.com/chat",
            ),
            (
                "http://localhost:3000",
                "http://localhost:3000",
                "http://localhost:3000",
            ),
            ("http://localhost", "http://localhost", "http://localhost"),
            (
                "http://127.0.0.1:3000/",
                "http://127.0.0.1:3000",
                "http://127.0.0.1:3000",
            ),
            (
                "http://localhost.example.com",
                "http://localhost.example.com",
                "https://localhost.example.com",
            ),
            (
                " https://ЧАТ.example.com ",
                "https://xn--80a0bn.example.com",
                "https://xn--80a0bn.example.com",
            ),
        ] {
            assert_eq!(host(site, false).as_deref(), Some(plain), "{site}");
            assert_eq!(host(site, true).as_deref(), Some(secured), "{site}");
        }
        for none in [
            "",
            " ",
            "chat.example.com",
            "ftp://chat.example.com",
            "https://",
            "https://u:p@chat.example.com",
        ] {
            assert_eq!(host(none, false), None, "{none}");
            assert_eq!(host(none, true), None, "{none}");
        }
    }
    use rocketchat::auth::parse_deep_link;

    fn server() -> ServerUrl {
        ServerUrl::parse("http://localhost:3000").unwrap()
    }

    fn pending(kind: PendingKind) -> PendingLogin {
        PendingLogin::new(ServerId("s1".into()), server(), kind)
    }

    fn servers() -> Vec<(ServerId, ServerUrl)> {
        vec![(ServerId("s1".into()), server())]
    }

    fn link(s: &str) -> DeepLink {
        parse_deep_link(s).unwrap()
    }

    #[test]
    fn oauth_needs_matching_pending_login() {
        let l = link(
            "rocketchat://auth?host=http://localhost:3000/&type=oauth&credentialToken=T1&credentialSecret=S",
        );
        let now = Instant::now();
        // Nothing pending.
        assert!(matches!(
            decide(&l, &[], &servers(), now),
            Decision::Ignore(_)
        ));
        // Wrong token.
        let p = pending(PendingKind::OAuth {
            credential_token: "OTHER".into(),
        });
        assert!(matches!(
            decide(&l, &[p], &servers(), now),
            Decision::Ignore(_)
        ));
        // Wrong kind (SAML pending with the same token).
        let p = pending(PendingKind::Saml {
            credential_token: "T1".into(),
        });
        assert!(matches!(
            decide(&l, &[p], &servers(), now),
            Decision::Ignore(_)
        ));
        // Match.
        let p = pending(PendingKind::OAuth {
            credential_token: "T1".into(),
        });
        assert_eq!(
            decide(&l, std::slice::from_ref(&p), &servers(), now),
            Decision::LoginOAuth {
                server_id: ServerId("s1".into()),
                credential_token: "T1".into(),
                credential_secret: "S".into()
            }
        );
        // Another server (port differs) does not match.
        let other = link(
            "rocketchat://auth?host=http://localhost:3001/&type=oauth&credentialToken=T1&credentialSecret=S",
        );
        assert!(matches!(
            decide(&other, std::slice::from_ref(&p), &servers(), now),
            Decision::Ignore(_)
        ));
        // Expired.
        let later = now + PENDING_TTL + Duration::from_secs(1);
        assert!(matches!(
            decide(&l, &[p], &servers(), later),
            Decision::Ignore(_)
        ));
    }

    #[test]
    fn saml_matches_token() {
        let l = link("rocketchat://auth?host=http://localhost:3000&type=saml&credentialToken=T2");
        let p = pending(PendingKind::Saml {
            credential_token: "T2".into(),
        });
        assert_eq!(
            decide(&l, &[p], &servers(), Instant::now()),
            Decision::LoginSaml {
                server_id: ServerId("s1".into()),
                credential_token: "T2".into()
            }
        );
    }

    #[test]
    fn saml_with_server_token_needs_confirmation_once() {
        let l = link("rocketchat://auth?host=http://localhost:3000&type=saml&credentialToken=SRV");
        let now = Instant::now();
        assert!(matches!(
            decide(&l, &[], &servers(), now),
            Decision::Ignore(_)
        ));
        let mut p = pending(PendingKind::Saml {
            credential_token: "MINE".into(),
        });
        let confirm = Decision::ConfirmSaml {
            server_id: ServerId("s1".into()),
            credential_token: "SRV".into(),
        };
        assert_eq!(decide(&l, &[p.clone()], &servers(), now), confirm);
        p.saml_claim = Some("SRV".into());
        assert!(matches!(
            decide(&l, &[p.clone()], &servers(), now),
            Decision::Ignore(_)
        ));
        let other =
            link("rocketchat://auth?host=http://localhost:3000&type=saml&credentialToken=OTHER");
        assert_eq!(
            decide(&other, &[p], &servers(), now),
            Decision::DuplicateToken {
                server_id: ServerId("s1".into())
            }
        );
        // Not for another kind of pending login.
        assert!(matches!(
            decide(&l, &[pending(PendingKind::Browser)], &servers(), now),
            Decision::Ignore(_)
        ));
    }

    #[test]
    fn token_link_requires_pending_browser_login_and_confirmation() {
        let l = link("rocketchat://auth?host=http://localhost:3000&userId=U&token=TOK");
        let now = Instant::now();
        // Unsolicited token link (login CSRF): ignored.
        assert!(matches!(
            decide(&l, &[], &servers(), now),
            Decision::Ignore(_)
        ));
        // Pending OAuth (legacy) does not accept token links.
        let p = pending(PendingKind::OAuth {
            credential_token: "T".into(),
        });
        assert!(matches!(
            decide(&l, &[p], &servers(), now),
            Decision::Ignore(_)
        ));
        // Pending browser login: confirmation, never a silent login.
        for kind in [PendingKind::Browser, PendingKind::ModernOAuth] {
            assert_eq!(
                decide(&l, &[pending(kind)], &servers(), now),
                Decision::ConfirmToken {
                    server_id: ServerId("s1".into()),
                    user_id: "U".into(),
                    token: "TOK".into()
                }
            );
        }
    }

    #[test]
    fn error_links_only_for_pending() {
        let l = link("rocketchat://auth?host=http://localhost:3000&error=denied");
        assert!(matches!(
            decide(&l, &[], &servers(), Instant::now()),
            Decision::Ignore(_)
        ));
        assert_eq!(
            decide(
                &l,
                &[pending(PendingKind::Browser)],
                &servers(),
                Instant::now()
            ),
            Decision::AuthError {
                server_id: ServerId("s1".into()),
                error: "denied".into()
            }
        );
    }

    #[test]
    fn room_links() {
        let l = link("rocketchat://room?host=localhost:3000&rid=R1&path=channel/general");
        // `localhost:3000` without scheme means https: not the configured
        // http server, and never offered as a duplicate of it (review #8).
        assert!(matches!(
            decide(&l, &[], &servers(), Instant::now()),
            Decision::OtherOrigin { .. }
        ));
        let other_port = link("rocketchat://room?host=http://localhost:4000&rid=R1");
        assert!(matches!(
            decide(&other_port, &[], &servers(), Instant::now()),
            Decision::OtherOrigin { .. }
        ));
        let l = link("rocketchat://room?host=http://localhost:3000&rid=R1&path=channel/general");
        assert_eq!(
            decide(&l, &[], &servers(), Instant::now()),
            Decision::OpenRoom {
                server_id: ServerId("s1".into()),
                rid: Some("R1".into()),
                path: Some("channel/general".into())
            }
        );
        let l = link("rocketchat://invite?host=https://chat.example.com&path=invite/ABC");
        assert_eq!(
            decide(&l, &[], &servers(), Instant::now()),
            Decision::OfferAddServer {
                url: ServerUrl::parse("https://chat.example.com").unwrap()
            }
        );
        assert_eq!(
            room_name_from_path("channel/general?msg=x"),
            Some(("channel", "general"))
        );
        assert_eq!(room_name_from_path("direct/bob"), Some(("direct", "bob")));
        assert_eq!(room_name_from_path("nothing"), None);
    }

    /// A server that a link offers is never one on plain http elsewhere.
    #[test]
    fn http_links_become_https() {
        for (host, offered) in [
            ("http://chat.example.com", "https://chat.example.com"),
            ("HTTP://Chat.Example.com/", "https://chat.example.com"),
            ("http://chat.example.com:80", "https://chat.example.com"),
            ("http://chat.example.com:443", "https://chat.example.com"),
            (
                "http://chat.example.com:8080/sub/",
                "https://chat.example.com:8080/sub",
            ),
            ("http://192.168.1.10:3000", "https://192.168.1.10:3000"),
            ("http://[fe80::1]:3000", "https://[fe80::1]:3000"),
            (
                "http://localhost.example.com",
                "https://localhost.example.com",
            ),
            (
                "http://127.0.0.1.example.com",
                "https://127.0.0.1.example.com",
            ),
            ("http://chat.example.com.", "https://chat.example.com"),
            (
                "http://b\u{fc}cher.example",
                "https://xn--bcher-kva.example",
            ),
            ("http://0.0.0.0:3000", "https://0.0.0.0:3000"),
            ("http://[::ffff:10.0.0.1]", "https://[::ffff:a00:1]"),
            // Left as they are.
            ("https://chat.example.com", "https://chat.example.com"),
            ("https://chat.example.com:80", "https://chat.example.com:80"),
            ("chat.example.com:3000", "https://chat.example.com:3000"),
            ("http://localhost:3000", "http://localhost:3000"),
            ("http://127.0.0.1:3000", "http://127.0.0.1:3000"),
            ("http://[::1]:3000", "http://[::1]:3000"),
            ("http://localhost.:3000", "http://localhost:3000"),
            ("http://0x7f.1", "http://127.0.0.1"),
            ("http://2130706433", "http://127.0.0.1"),
            ("http://[::ffff:127.0.0.1]", "http://[::ffff:7f00:1]"),
        ] {
            for l in [
                format!("rocketchat://room?host={host}&rid=R1"),
                format!("rocketchat://invite?host={host}&path=invite/ABC"),
            ] {
                let Decision::OfferAddServer { url } = decide(&link(&l), &[], &[], Instant::now())
                else {
                    panic!("no offer: {l}");
                };
                assert_eq!(url.as_str(), offered, "{l}");
            }
        }
        let l = link("rocketchat://room?host=http://localhost@chat.example.com&rid=R1");
        assert!(matches!(
            decide(&l, &[], &[], Instant::now()),
            Decision::Ignore(_)
        ));
    }

    #[test]
    fn percent_decoding() {
        assert_eq!(percent_decode("dev"), "dev");
        assert_eq!(percent_decode("%D0%BA%D0%BE%D1%82"), "кот");
        assert_eq!(percent_decode("a+b%20c"), "a+b c");
        assert_eq!(percent_decode("a&b=c"), "a&b=c");
    }

    /// A workspace with `rooms`: id, kind, own name, shown name.
    fn workspace(rooms: &[(&str, RoomType, &str, &str)]) -> Workspace {
        let mut ws = Workspace::new();
        for (rid, t, name, fname) in rooms {
            let sub = serde_json::json!({"_id": format!("s{rid}"), "rid": rid, "t": t, "name": name,
                "fname": fname, "open": true, "u": {"_id": "me", "username": "me"}});
            ws.apply_subscription(
                crate::workspace::Change::Inserted,
                serde_json::from_value(sub).unwrap(),
            );
        }
        ws
    }

    /// A link opens a room of its own kind only, by its id or its own name.
    /// Fifty workspaces: the rooms of each stand in another order.
    #[test]
    fn a_link_opens_only_its_kind() {
        use RoomType::{Channel, Direct, Livechat, Private};
        for _ in 0..50 {
            let ws = workspace(&[
                ("c1", Channel, "general", "general"),
                ("p1", Private, "bob", "bob"),
                ("d1", Direct, "bob", "Bob"),
                ("d2", Direct, "general", "General"),
                ("p2", Private, "c1", "c1"),
                ("p3", Private, "плаn", "Plan"),
                ("l1", Livechat, "guest", "Guest"),
            ]);
            for (kind, name, rid) in [
                ("channel", "general", Some("c1")),
                ("group", "general", Some("c1")),
                ("direct", "general", Some("d2")),
                ("channel", "bob", Some("p1")),
                ("group", "bob", Some("p1")),
                ("direct", "bob", Some("d1")),
                // An id goes before a name that is the same.
                ("channel", "c1", Some("c1")),
                ("group", "плаn", Some("p3")),
                ("direct", "d1", Some("d1")),
                ("direct", "c1", None),
                ("channel", "d1", None),
                ("live", "general", None),
                ("live", "l1", Some("l1")),
                ("live", "c1", None),
                ("admin", "c1", None),
                ("channel", "nobody", None),
            ] {
                assert_eq!(find_room(&ws, kind, name).as_deref(), rid, "{kind}/{name}");
            }
        }
    }

    /// The client's own service room is no place a link leads to by name, nor
    /// is a group's direct room, whose name are its members.
    #[test]
    fn a_link_names_no_service_room_and_no_group() {
        use rocketchat::models::{FLAGS_KEY, Room, ServiceFields, Subscription};
        let mut ws = workspace(&[("d1", RoomType::Direct, "ann, bob", "Ann, Bob")]);
        let mut fields = ServiceFields::new("me");
        fields.set(FLAGS_KEY, serde_json::json!({}));
        let sub = serde_json::json!({"_id": "s", "rid": "p1", "t": "p", "name": "rustket-sync-me",
            "open": true, "roles": ["owner"], "u": {"_id": "me", "username": "me"}});
        let mut sub: Subscription = serde_json::from_value(sub).unwrap();
        sub.custom_fields = Some(fields.to_custom_fields());
        let room = serde_json::json!({"_id": "p1", "t": "p", "name": "rustket-sync-me",
            "usersCount": 1, "u": {"_id": "me", "username": "me"}});
        let mut room: Room = serde_json::from_value(room).unwrap();
        room.custom_fields = sub.custom_fields.clone();
        ws.apply_subscription(crate::workspace::Change::Inserted, sub);
        ws.apply_room(crate::workspace::Change::Inserted, room);
        assert!(ws.is_service_room("p1"));
        assert_eq!(find_room(&ws, "group", "rustket-sync-me"), None);
        assert_eq!(find_room(&ws, "direct", "ann, bob"), None);
        assert_eq!(find_room(&ws, "direct", "d1").as_deref(), Some("d1"));
    }

    #[test]
    fn a_shown_name_opens_nothing() {
        let ws = workspace(&[
            ("p1", RoomType::Private, "finance-1", "finance"),
            ("d1", RoomType::Direct, "eve", "boss"),
        ]);
        for kind in ["channel", "group", "direct", "live"] {
            assert_eq!(find_room(&ws, kind, "finance"), None, "{kind}");
            assert_eq!(find_room(&ws, kind, "boss"), None, "{kind}");
        }
        assert_eq!(find_room(&ws, "group", "finance-1").as_deref(), Some("p1"));
    }

    #[test]
    fn permalinks() {
        assert_eq!(
            message_id_from_path("group/x?msg=abc&foo=1").as_deref(),
            Some("abc")
        );
        assert_eq!(message_id_from_path("group/x"), None);
        let server = ServerUrl::parse("https://chat.example.com/sub/").unwrap();
        let site = Some("http://intern:3000");
        let path = |link: &str| permalink_path(link, &server, site);
        for (link, named) in [
            (
                "https://chat.example.com/sub/channel/dev?msg=m1",
                "channel/dev?msg=m1",
            ),
            (
                "https://CHAT.example.com:443/sub/channel/dev?msg=m1#a",
                "channel/dev?msg=m1",
            ),
            ("http://intern:3000/direct/abc?msg=m1", "direct/abc?msg=m1"),
            ("http://intern:3000/live/r1?msg=m1", "live/r1?msg=m1"),
        ] {
            assert_eq!(path(link).as_deref(), Some(named), "{link}");
            assert_eq!(
                quoted_id(&server, site, link).as_deref(),
                Some("m1"),
                "{link}"
            );
        }
        for link in [
            // No message.
            "https://chat.example.com/sub/channel/dev",
            "https://chat.example.com/subway/channel/dev?msg=1",
            "https://chat.example.com/channel/dev?msg=1",
            "https://evil.example/channel/dev?msg=m1",
            "https://chat.example.com@evil.example/sub/channel/dev?msg=m1",
            "https://chat.example.com/sub@evil.example/channel/dev?msg=m1",
            "https://chat.example.com/sub/../channel/dev?msg=m1",
            "http://intern:3000.evil.example/channel/dev?msg=m1",
            "https://chat.example.com/sub/admin/x?msg=1",
            // One of our pages that is no room, and two messages.
            "https://chat.example.com/sub/home?msg=1",
            "https://chat.example.com/sub/channel/dev?msg=1&msg=2",
        ] {
            assert_eq!(path(link), None, "{link}");
            assert_eq!(quoted_id(&server, site, link), None, "{link}");
        }
    }

    /// "Ours" is the address the account signs in with and the server's
    /// `Site_Url` read as a full web address, both by origin and path.
    #[test]
    fn ours_knows_both_addresses() {
        const SERVER: &str = "https://chat.example.com/sub";
        const SITE: &str = "https://talk.example.org";
        let table = [
            // The account's own address, with and without a `Site_Url`.
            (None, "https://chat.example.com/sub/group/x?msg=a", true),
            (None, "https://CHAT.example.com:443/sub", true),
            (Some(SITE), "https://chat.example.com/sub/group/x", true),
            // The server's other address counts once it is known.
            (Some(SITE), "https://talk.example.org/group/x?msg=a", true),
            (
                Some(" https://talk.example.org/ "),
                "https://talk.example.org/x",
                true,
            ),
            (
                Some("HTTPS://talk.example.org"),
                "https://talk.example.org/x",
                true,
            ),
            (None, "https://talk.example.org/group/x?msg=a", false),
            // A `Site_Url` that is no full web address counts for nothing.
            (Some(""), "https://talk.example.org/x", false),
            (Some("?"), "?msg=a", false),
            (Some("h"), "https://talk.example.org/x", false),
            (Some("https://"), "https://talk.example.org/x", false),
            (
                Some("talk.example.org"),
                "https://talk.example.org/x",
                false,
            ),
            (
                Some("ftp://talk.example.org"),
                "ftp://talk.example.org/x",
                false,
            ),
            // Addresses that only begin or look alike.
            (
                Some(SITE),
                "https://talk.example.org.other.example/x?msg=a",
                false,
            ),
            (
                Some(SITE),
                "https://talk.example.org@other.example/x?msg=a",
                false,
            ),
            (Some(SITE), "https://talk.example.organic/x", false),
            (
                Some(SITE),
                "https://other.example/https://talk.example.org/x",
                false,
            ),
            (Some(SITE), "http://talk.example.org/x", false),
            (Some(SITE), "https://talk.example.org:8443/x", false),
            (Some(SITE), "//talk.example.org/x", false),
            (Some(SITE), "/group/x?msg=a", false),
            (None, "https://chat.example.com/subway/x", false),
            (None, "https://chat.example.com/sub/../other/x", false),
            (None, "https://chat.example.com/group/x", false),
        ];
        let server = ServerUrl::parse(SERVER).unwrap();
        for (site, url, expected) in table {
            assert_eq!(ours(&server, site, url), expected, "{site:?} {url}");
        }
        let long = format!("https://chat.example.com/sub/{}", "x".repeat(MAX_LINK_LEN));
        assert!(!ours(&server, None, &long), "not parsed");
    }

    /// Review #24: one pending login accepts exactly one Token link.
    #[test]
    fn second_token_link_is_a_duplicate() {
        let l = link("rocketchat://auth?host=http://localhost:3000&userId=U&token=TOK");
        let mut p = pending(PendingKind::Browser);
        p.token_claim = Some(Credentials::new("OTHER", "T9"));
        assert_eq!(
            decide(&l, std::slice::from_ref(&p), &servers(), Instant::now()),
            Decision::DuplicateToken {
                server_id: ServerId("s1".into())
            }
        );
        // Review #10: the same link again is a harmless repeat.
        p.token_claim = Some(Credentials::new("U", "TOK"));
        assert!(matches!(
            decide(&l, &[p], &servers(), Instant::now()),
            Decision::Ignore(_)
        ));
    }

    #[test]
    fn debug_redacts_secrets() {
        let d = Decision::ConfirmToken {
            server_id: ServerId("s".into()),
            user_id: "U".into(),
            token: "TOKEN-SECRET".into(),
        };
        assert!(!format!("{d:?}").contains("TOKEN-SECRET"));
        let d = Decision::LoginOAuth {
            server_id: ServerId("s".into()),
            credential_token: "CT".into(),
            credential_secret: "OAUTH-SECRET".into(),
        };
        assert!(!format!("{d:?}").contains("OAUTH-SECRET"));
        let k = PendingKind::Saml {
            credential_token: "SAML-NONCE".into(),
        };
        assert!(!format!("{k:?}").contains("SAML-NONCE"));
        assert!(!format!("{:?}", pending(k)).contains("SAML-NONCE"));
    }

    /// Review #25: server binding, expiry and kind rules.
    mod decide_gaps {
        use super::*;

        fn url(s: &str) -> ServerUrl {
            ServerUrl::parse(s).unwrap()
        }
        fn pending_at(id: &str, server: &str, kind: PendingKind, started: Instant) -> PendingLogin {
            let mut p = PendingLogin::new(ServerId(id.into()), url(server), kind);
            p.started = started;
            p
        }
        fn servers() -> Vec<(ServerId, ServerUrl)> {
            vec![
                (ServerId("a".into()), url("http://localhost:3000")),
                (ServerId("b".into()), url("https://chat.example.com")),
            ]
        }

        #[test]
        fn token_link_bound_to_pending_server() {
            let now = Instant::now();
            let p = [pending_at(
                "a",
                "http://localhost:3000",
                PendingKind::Browser,
                now,
            )];
            let foreign =
                parse_deep_link("rocketchat://auth?host=https://chat.example.com&userId=U&token=T")
                    .unwrap();
            assert!(matches!(
                decide(&foreign, &p, &servers(), now),
                Decision::Ignore(_)
            ));
        }

        #[test]
        fn token_link_expired_pending() {
            let now = Instant::now();
            let l =
                parse_deep_link("rocketchat://auth?host=http://localhost:3000&userId=U&token=T")
                    .unwrap();
            let later = now + PENDING_TTL + Duration::from_secs(1);
            for kind in [PendingKind::ModernOAuth, PendingKind::Browser] {
                let p = [pending_at("a", "http://localhost:3000", kind, now)];
                assert!(matches!(
                    decide(&l, &p, &servers(), later),
                    Decision::Ignore(_)
                ));
            }
        }

        #[test]
        fn token_link_not_for_saml_or_cas() {
            let now = Instant::now();
            let l =
                parse_deep_link("rocketchat://auth?host=http://localhost:3000&userId=U&token=T")
                    .unwrap();
            for kind in [
                PendingKind::Saml {
                    credential_token: "x".into(),
                },
                PendingKind::Cas {
                    credential_token: "x".into(),
                },
            ] {
                let p = [pending_at("a", "http://localhost:3000", kind, now)];
                assert!(matches!(
                    decide(&l, &p, &servers(), now),
                    Decision::Ignore(_)
                ));
            }
        }

        #[test]
        fn saml_wrong_token_and_error_foreign_server() {
            let now = Instant::now();
            let p = [pending_at(
                "a",
                "http://localhost:3000",
                PendingKind::Saml {
                    credential_token: "GOOD".into(),
                },
                now,
            )];
            let l = parse_deep_link(
                "rocketchat://auth?host=http://localhost:3000&type=saml&credentialToken=EVIL",
            )
            .unwrap();
            // A token the server generated (8.9.1+): never a silent login.
            assert_eq!(
                decide(&l, &p, &servers(), now),
                Decision::ConfirmSaml {
                    server_id: ServerId("a".into()),
                    credential_token: "EVIL".into()
                }
            );
            let e =
                parse_deep_link("rocketchat://auth?host=https://chat.example.com&error=x").unwrap();
            assert!(matches!(
                decide(&e, &p, &servers(), now),
                Decision::Ignore(_)
            ));
        }

        #[test]
        fn invite_for_known_server_and_second_server_picked() {
            let now = Instant::now();
            let l = parse_deep_link(
                "rocketchat://invite?host=https://chat.example.com&path=invite/ABC",
            )
            .unwrap();
            assert_eq!(
                decide(&l, &[], &servers(), now),
                Decision::OpenInvite {
                    server_id: ServerId("b".into()),
                    path: "invite/ABC".into()
                }
            );
        }
    }
}
