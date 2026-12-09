//! `Rustket.handle_url` and the pending browser logins its `rocketchat://`
//! links are checked against (design 3.3).
//!
//! The rule of which link may sign a user in is the core's
//! [`deeplink::decide`]: a link is honoured only for a pending login of that
//! account that matches it. This module keeps the pending logins of every
//! account ([`LinkState`]), takes the decision and the claim it implies in one
//! critical section, and routes the decision: login work goes to the
//! account's actor (`account::browser`), which owns the browser login.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use rocketchat::auth::{DeepLink, parse_deep_link};
use rocketchat::rest::LoginRequest;
use rocketchat::session::log_safe;
use rocketchat::{Credentials, ServerUrl};
use rustket_core::ServerId;
use rustket_core::deeplink::{self, Decision, PendingKind, PendingLogin};
use tokio::sync::oneshot;

use crate::account::browser::{BrowserCmd, LinkAction};
use crate::account::{AccountShared, Cmd};
use crate::dto::account::{AccountNotice, LinkOutcome, LoginOutcome};
use crate::dto::text::sanitize_bidi;
use crate::{AppShared, FfiError, Rustket, runtime};

/// A pending browser login and the id its account knows it by.
struct Entry {
    id: u64,
    login: PendingLogin,
}

/// The pending browser logins of every account, at most one per account.
/// Its lock is a leaf: nothing else is taken, nothing logged and no foreign
/// object dropped while it is held.
#[derive(Default)]
pub(crate) struct LinkState {
    pending: Mutex<Vec<Entry>>,
    /// The last id given to a pending login or a confirmation.
    last_id: AtomicU64,
    /// Milliseconds [`Self::decide`] waits between the core's decision and
    /// its claim (the concurrency test).
    #[cfg(test)]
    decide_pause_ms: AtomicU64,
}

/// The longest error text of an error link the host gets, in characters
/// (the desktop's `quote_untrusted(error, 120)`).
const LINK_ERROR_MAX: usize = 120;

/// A decision and the pending login it is about, after the claim.
pub(crate) struct Claimed {
    pub(crate) decision: Decision,
    pub(crate) pending: Option<u64>,
}

impl LinkState {
    fn lock(&self) -> MutexGuard<'_, Vec<Entry>> {
        self.pending.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A new id for a pending login or a confirmation (never 0).
    pub(crate) fn next_id(&self) -> u64 {
        self.last_id.fetch_add(1, Ordering::Relaxed) + 1
    }

    /// Records `login` as the pending login of its account, replacing an
    /// earlier one of that account; returns its id.
    pub(crate) fn insert(&self, login: PendingLogin) -> u64 {
        let id = self.next_id();
        let mut pending = self.lock();
        pending.retain(|e| e.login.server_id != login.server_id);
        pending.push(Entry { id, login });
        id
    }

    /// Forgets pending login `id` (ended, replaced, cancelled).
    pub(crate) fn remove(&self, id: u64) {
        self.lock().retain(|e| e.id != id);
    }

    /// Forgets every pending login of `sid` (its server is removed).
    pub(crate) fn remove_server(&self, sid: &ServerId) {
        self.lock().retain(|e| e.login.server_id != *sid);
    }

    /// The core's decision for `link`, and the claim it implies, in one
    /// critical section: a Token link or a SAML link with a server token
    /// that asks for confirmation claims its pending login (a second such
    /// link is then a duplicate); a legacy OAuth or SAML return and a
    /// duplicate consume it (a repeat of the link finds nothing). `decide`
    /// is pure (no logging), so it runs under the lock.
    pub(crate) fn decide(
        &self,
        link: &DeepLink,
        servers: &[(ServerId, ServerUrl)],
        now: Instant,
    ) -> Claimed {
        let mut pending = self.lock();
        let logins: Vec<PendingLogin> = pending.iter().map(|e| e.login.clone()).collect();
        let decision = deeplink::decide(link, &logins, servers, now);
        #[cfg(test)]
        match self.decide_pause_ms.load(Ordering::Relaxed) {
            0 => {}
            ms => std::thread::sleep(std::time::Duration::from_millis(ms)),
        }
        let sid = match &decision {
            Decision::LoginOAuth { server_id, .. }
            | Decision::LoginSaml { server_id, .. }
            | Decision::ConfirmSaml { server_id, .. }
            | Decision::ConfirmToken { server_id, .. }
            | Decision::DuplicateToken { server_id }
            | Decision::AuthError { server_id, .. } => server_id.clone(),
            _ => {
                return Claimed {
                    decision,
                    pending: None,
                };
            }
        };
        // `decide` matched one of `logins`: one per account.
        let Some(i) = pending.iter().position(|e| e.login.server_id == sid) else {
            return Claimed {
                decision: Decision::Ignore("no pending login"),
                pending: None,
            };
        };
        let id = pending[i].id;
        match &decision {
            Decision::LoginOAuth { .. }
            | Decision::LoginSaml { .. }
            | Decision::DuplicateToken { .. } => {
                pending.remove(i);
            }
            Decision::ConfirmToken { user_id, token, .. } => {
                pending[i].login.token_claim = Some(Credentials::new(user_id, token));
            }
            Decision::ConfirmSaml {
                credential_token, ..
            } => pending[i].login.saml_claim = Some(credential_token.clone()),
            _ => {}
        }
        Claimed {
            decision,
            pending: Some(id),
        }
    }

    /// Pending login `id` is live (not expired) and accepted exactly
    /// `credentials`: from a Token link, or from the login with a SAML token
    /// the server generated (the desktop's `token_claim_matches`).
    pub(crate) fn token_claim_live(
        &self,
        id: u64,
        credentials: &Credentials,
        now: Instant,
    ) -> bool {
        self.lock()
            .iter()
            .any(|e| token_claimed(e, id, credentials, now))
    }

    /// Accepting a confirmation: when pending login `id` holds the claim of
    /// [`Self::token_claim_live`], takes it out and returns `true`, in one
    /// critical section, so that a duplicate link decided meanwhile either
    /// finds nothing or has already made this fail.
    pub(crate) fn take_claimed(&self, id: u64, credentials: &Credentials, now: Instant) -> bool {
        let mut pending = self.lock();
        let Some(i) = pending
            .iter()
            .position(|e| token_claimed(e, id, credentials, now))
        else {
            return false;
        };
        pending.remove(i);
        true
    }

    /// Pending login `id` is live and accepted the SAML link with
    /// `credential_token` (the desktop's `saml_claim_matches`).
    pub(crate) fn saml_claim_live(&self, id: u64, credential_token: &str, now: Instant) -> bool {
        self.lock().iter().any(|e| {
            e.id == id
                && !e.login.is_expired(now)
                && e.login.saml_claim.as_deref() == Some(credential_token)
        })
    }

    /// The login of a SAML link signed in as `credentials`: the confirmation
    /// is bound to them.
    pub(crate) fn claim_token(&self, id: u64, credentials: &Credentials) {
        if let Some(e) = self.lock().iter_mut().find(|e| e.id == id) {
            e.login.token_claim = Some(credentials.clone());
        }
    }

    /// Releases the claims of pending login `id` that a failed lookup made
    /// (`credentials`: a Token link's or a SAML login's; `saml`: the SAML
    /// link's token), so that the same link can be delivered again.
    pub(crate) fn release(&self, id: u64, credentials: Option<&Credentials>, saml: Option<&str>) {
        if let Some(e) = self.lock().iter_mut().find(|e| e.id == id) {
            if credentials.is_some() && e.login.token_claim.as_ref() == credentials {
                e.login.token_claim = None;
            }
            if saml.is_some() && e.login.saml_claim.as_deref() == saml {
                e.login.saml_claim = None;
            }
        }
    }

    /// The ids of the pending logins of `sid`.
    #[cfg(test)]
    pub(crate) fn ids_of(&self, sid: &ServerId) -> Vec<u64> {
        self.lock()
            .iter()
            .filter(|e| e.login.server_id == *sid)
            .map(|e| e.id)
            .collect()
    }
}

/// Entry `e` is pending login `id`, live, and accepted exactly
/// `credentials`.
fn token_claimed(e: &Entry, id: u64, credentials: &Credentials, now: Instant) -> bool {
    let p = &e.login;
    let saml_link = matches!(p.kind, PendingKind::Saml { .. }) && p.saml_claim.is_some();
    e.id == id
        && (p.kind.expects_token() || saml_link)
        && !p.is_expired(now)
        && p.token_claim.as_ref() == Some(credentials)
}

/// The error text of an error link, for the host to quote: from the
/// sender, so bidi-cleaned, escaped to one line and cut at
/// [`LINK_ERROR_MAX`] characters (`…` marks the cut).
fn link_error_reason(error: &str) -> String {
    let safe = log_safe(sanitize_bidi(error));
    if safe.chars().count() <= LINK_ERROR_MAX {
        return safe;
    }
    let mut cut: String = safe.chars().take(LINK_ERROR_MAX).collect();
    cut.push('…');
    cut
}

/// The outcome of a link, and the account whose login it moved (for the
/// notice when the caller stopped waiting).
struct Routed {
    outcome: Result<LinkOutcome, FfiError>,
    account: Option<Arc<AccountShared>>,
}

impl From<Result<LinkOutcome, FfiError>> for Routed {
    fn from(outcome: Result<LinkOutcome, FfiError>) -> Self {
        Self {
            outcome,
            account: None,
        }
    }
}

/// `handle_url`: parses `url`, takes the decision and routes it.
async fn handle(app: &Arc<AppShared>, url: &str) -> Routed {
    let servers = match app.config.read(|c| {
        c.servers
            .iter()
            .filter_map(|e| Some((e.id.clone(), ServerUrl::parse(&e.url).ok()?)))
            .collect::<Vec<_>>()
    }) {
        Ok(s) => s,
        Err(e) => return Err(e).into(),
    };
    let url = url.trim();
    // Only the app's scheme: no `https://go.rocket.chat/` link reaches it.
    if !url.starts_with("rocketchat://") {
        return Ok(LinkOutcome::Ignored).into();
    }
    let Some(link) = parse_deep_link(url) else {
        return Ok(LinkOutcome::Ignored).into();
    };
    let Claimed { decision, pending } = app.links.decide(&link, &servers, Instant::now());
    drop(link);
    tracing::debug!(decision = decision_kind(&decision), "deep link");
    let (sid, action) = match decision {
        Decision::LoginOAuth {
            server_id,
            credential_token,
            credential_secret,
        } => (
            server_id,
            LinkAction::Login(LoginRequest::OAuth {
                credential_token,
                credential_secret,
            }),
        ),
        Decision::LoginSaml {
            server_id,
            credential_token,
        } => (
            server_id,
            LinkAction::Login(LoginRequest::Saml { credential_token }),
        ),
        Decision::ConfirmSaml {
            server_id,
            credential_token,
        } => (server_id, LinkAction::Saml(credential_token)),
        Decision::ConfirmToken {
            server_id,
            user_id,
            token,
        } => (
            server_id,
            LinkAction::Token(Credentials::new(user_id, token)),
        ),
        Decision::DuplicateToken { server_id } => (server_id, LinkAction::Duplicate),
        Decision::AuthError { server_id, error } => {
            return Ok(LinkOutcome::AuthError {
                server_id: server_id.as_str().to_owned(),
                reason: link_error_reason(&error),
            })
            .into();
        }
        Decision::OpenRoom {
            server_id,
            rid,
            path,
        } => {
            return Ok(LinkOutcome::OpenRoom {
                server_id: server_id.as_str().to_owned(),
                rid,
                path,
            })
            .into();
        }
        Decision::OpenInvite { .. } => return Ok(LinkOutcome::Unsupported).into(),
        Decision::OfferAddServer { url } => {
            return Ok(LinkOutcome::OfferAddServer {
                url: url.as_str().to_owned(),
            })
            .into();
        }
        Decision::OtherOrigin { server_id, url } => {
            return Ok(LinkOutcome::OtherOrigin {
                server_id: server_id.as_str().to_owned(),
                url: url.as_str().to_owned(),
            })
            .into();
        }
        Decision::Ignore(_) => return Ok(LinkOutcome::Ignored).into(),
    };
    match pending {
        Some(pending) => route(app, sid, pending, action).await,
        None => Ok(LinkOutcome::Ignored).into(),
    }
}

/// Hands a link's login work to the actor of `sid`, which owns pending
/// login `pending`, and maps its answer.
async fn route(app: &Arc<AppShared>, sid: ServerId, pending: u64, action: LinkAction) -> Routed {
    let account = app.accounts_lock().get(&sid).map(|a| a.shared.clone());
    let Some(account) = account else {
        // No actor owns the pending login: nothing can use the link.
        app.links.remove(pending);
        return Ok(LinkOutcome::Ignored).into();
    };
    let duplicate = matches!(action, LinkAction::Duplicate);
    let (reply, rx) = oneshot::channel();
    let answer = match account.send(Cmd::Browser(BrowserCmd::Link {
        pending,
        action,
        reply,
    })) {
        Ok(()) => rx.await.unwrap_or(Err(FfiError::AccountStopped)),
        Err(e) => Err(e),
    };
    let server_id = sid.as_str().to_owned();
    let outcome = match answer {
        // A duplicate: what the actor did with it. `Cancelled` is the end
        // of the browser login; `NoLoginInProgress` (below) means the
        // account signed in, or another browser login replaced this one,
        // before the actor took the link.
        Err(FfiError::Cancelled) if duplicate => Ok(LinkOutcome::LoginCancelled { server_id }),
        Ok(LoginOutcome::ConfirmAccount { confirmation }) => {
            Ok(LinkOutcome::ConfirmAccount { confirmation })
        }
        Ok(outcome) => Ok(LinkOutcome::Login { server_id, outcome }),
        // The pending login ended before its actor took the link.
        Err(FfiError::NoLoginInProgress) => Ok(LinkOutcome::Ignored),
        Err(e) => Err(e),
    };
    Routed {
        outcome,
        account: Some(account),
    }
}

/// The decision's name, for the log (the decision itself may quote the link).
fn decision_kind(d: &Decision) -> &'static str {
    match d {
        Decision::LoginOAuth { .. } => "login-oauth",
        Decision::LoginSaml { .. } => "login-saml",
        Decision::ConfirmSaml { .. } => "confirm-saml",
        Decision::ConfirmToken { .. } => "confirm-token",
        Decision::DuplicateToken { .. } => "duplicate-token",
        Decision::AuthError { .. } => "auth-error",
        Decision::OpenRoom { .. } => "open-room",
        Decision::OpenInvite { .. } => "open-invite",
        Decision::OfferAddServer { .. } => "offer-add-server",
        Decision::OtherOrigin { .. } => "other-origin",
        Decision::Ignore(_) => "ignore",
    }
}

#[uniffi::export]
impl Rustket {
    /// Handles a `rocketchat://` link: one the app was opened with, or the
    /// return of a browser login (`ASWebAuthenticationSession`, Auth Tab or
    /// the `VIEW` intent). A login link carries a login token: never log or
    /// keep it.
    ///
    /// A login link is honoured only for the browser login an account
    /// started (`Account.begin_browser_login`) and that the link matches (a
    /// Token link carries nothing that ties it to one login: any Token link
    /// of that server reaches the confirmation while a login that returns by
    /// one is pending):
    /// - `Login`: a legacy OAuth or SAML return signed the account in
    ///   (`SignedIn`), or asks for a two-factor code (`TwoFactorRequired`:
    ///   answer it with `Account.submit_two_factor_code`). A legacy SAML
    ///   return whose login is being polled sends no login of its own: the
    ///   poll's next request goes out at once and its outcome is the
    ///   answer (`LoginScreen.busy` meanwhile; a failure of the poll, its
    ///   time limit included, is the error).
    /// - `ConfirmAccount`: the link names an account that may not be the
    ///   user's (any web page can open such a link). Ask "sign in as …?"
    ///   and pass the answer to `Account.confirm_account`. A two-factor
    ///   prompt may come first (`Login` with `TwoFactorRequired`); the
    ///   answer to its code is then this confirmation. The account's
    ///   `LoginScreen.confirmation` shows it too, until it is answered or
    ///   its browser login ends.
    /// - `LoginCancelled`: a second account link for one browser login
    ///   (someone else may be sending links); the browser login ended and
    ///   the account's observer gets `BrowserLoginEnded`. A second link
    ///   that comes after the account signed in, or after a new browser
    ///   login replaced the one it was for, is `Ignored`.
    /// - `AuthError`: the browser login reported an error. `reason` is the
    ///   sender's text (any web page can open such a link), cleaned to one
    ///   line and cut at 120 characters: show it only quoted inside the
    ///   app's own message, never as a sentence of the app. The browser
    ///   login goes on.
    ///
    /// Other links: `OpenRoom` for a room of a configured server (`rid`
    /// and/or `path`: identifiers from the link, see `LinkOutcome`),
    /// `Unsupported` for an invite, `OfferAddServer` for an unknown server
    /// (ask before adding; the address comes from the link), `OtherOrigin`
    /// for a configured host under another scheme or port (warn, never add
    /// it), `Ignored` for anything else, a login link nothing waits for
    /// included.
    ///
    /// Errors: `NotInitialized` before `Rustket.start`; the failure of a
    /// login link's request (`Unauthorized`, `Network`, ...);
    /// `Unauthorized` when the account a link names is another user than
    /// the link's; `Cancelled` when the browser login ended (cancelled,
    /// replaced, expired) while the link's account was being looked up.
    /// Which links can be handled again:
    /// - an account link (a Token link, a SAML link with a token the server
    ///   made) is released by a transient failure (`Network`, a timeout, a
    ///   server error, `RateLimited`; for the lookup of its account also an
    ///   answer cut off while it was read): the same link may be handled
    ///   again while its browser login is pending (a SAML link only within
    ///   the 60 seconds the server keeps its token);
    /// - an account link whose account cannot be looked up for another
    ///   reason (`Unauthorized`, a 4xx answer, a certificate, ...) or names
    ///   another user ends its browser login: `state()` no longer shows it
    ///   when the error arrives, `BrowserLoginEnded` follows, a login
    ///   obtained for the link (a SAML link's) is signed out again, and
    ///   any later link for that login is `Ignored`: start a new one;
    /// - a SAML link whose own login request is refused for another reason
    ///   keeps its claim: the browser login stays pending but cannot finish
    ///   by a link (the same link again is `Ignored`, another SAML link
    ///   with a server token cancels it with `LoginCancelled`; its poll,
    ///   and with it the login's own legacy SAML return, goes on); call
    ///   `Account.cancel_login` and start a new one;
    /// - a legacy OAuth or SAML return is used by its first try: after any
    ///   failure the browser login is over, start a new one.
    ///
    /// Runs to completion when the caller stops waiting; a login outcome
    /// then arrives as the account's notice (`LoginProgress`, `LoginFailed`).
    pub async fn handle_url(&self, url: String) -> Result<LinkOutcome, FfiError> {
        let app = self.shared.clone();
        let (tx, rx) = oneshot::channel();
        runtime::runtime()?.spawn(async move {
            let routed = handle(&app, &url).await;
            drop(url);
            if let Err(routed) = tx.send(routed) {
                unclaimed(routed);
            }
        });
        runtime::Claim::new(rx, unclaimed).await.map_or_else(
            |_| Err(FfiError::internal("the link task ended")),
            |r| r.outcome,
        )
    }
}

/// Raises the notice of a login outcome whose caller stopped waiting.
fn unclaimed(routed: Routed) {
    let Routed { outcome, account } = routed;
    let Some(account) = account else {
        return;
    };
    match outcome {
        Ok(LinkOutcome::Login { outcome, .. }) => {
            account.notice(AccountNotice::LoginProgress { outcome });
        }
        Ok(LinkOutcome::ConfirmAccount { confirmation }) => {
            account.notice(AccountNotice::LoginProgress {
                outcome: LoginOutcome::ConfirmAccount { confirmation },
            });
        }
        Err(e) => account.notice(AccountNotice::LoginFailed { error: e.into() }),
        Ok(_) => {}
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::time::Duration;

    use rustket_core::deeplink::PENDING_TTL;

    use super::*;

    fn server() -> ServerUrl {
        ServerUrl::parse("http://localhost:3000").unwrap()
    }

    fn servers() -> Vec<(ServerId, ServerUrl)> {
        vec![(ServerId("s1".into()), server())]
    }

    fn link(s: &str) -> DeepLink {
        parse_deep_link(s).unwrap()
    }

    fn token_link(token: &str) -> DeepLink {
        link(&format!(
            "rocketchat://auth?host=http://localhost:3000&userId=U&token={token}"
        ))
    }

    fn state(kind: PendingKind) -> (LinkState, u64) {
        let links = LinkState::default();
        let id = links.insert(PendingLogin::new(ServerId("s1".into()), server(), kind));
        (links, id)
    }

    /// The first Token link claims the pending login in the same critical
    /// section as its decision: a second, different one is a duplicate (and
    /// consumes the pending login), the same one again a repeat.
    #[test]
    fn token_claim_is_taken_with_the_decision() {
        let (links, id) = state(PendingKind::Browser);
        let now = Instant::now();
        let first = links.decide(&token_link("T1"), &servers(), now);
        assert!(matches!(first.decision, Decision::ConfirmToken { .. }));
        assert_eq!(first.pending, Some(id));
        assert!(links.token_claim_live(id, &Credentials::new("U", "T1"), now));
        let again = links.decide(&token_link("T1"), &servers(), now);
        assert!(matches!(again.decision, Decision::Ignore(_)));
        let second = links.decide(&token_link("T2"), &servers(), now);
        assert!(matches!(second.decision, Decision::DuplicateToken { .. }));
        assert_eq!(second.pending, Some(id));
        assert!(links.ids_of(&ServerId("s1".into())).is_empty());
        assert!(matches!(
            links.decide(&token_link("T1"), &servers(), now).decision,
            Decision::Ignore(_)
        ));
    }

    /// Links racing for one pending login: exactly one is taken for
    /// confirmation. Every decision waits a while before its claim, so a
    /// claim taken outside the decision's critical section lets several
    /// links through.
    #[test]
    fn concurrent_token_links_claim_once() {
        let (links, _) = state(PendingKind::ModernOAuth);
        links.decide_pause_ms.store(20, Ordering::Relaxed);
        let links = Arc::new(links);
        let barrier = Arc::new(std::sync::Barrier::new(8));
        let handles: Vec<_> = (0..8)
            .map(|i| {
                let (links, barrier) = (links.clone(), barrier.clone());
                std::thread::spawn(move || {
                    barrier.wait();
                    links
                        .decide(&token_link(&format!("T{i}")), &servers(), Instant::now())
                        .decision
                })
            })
            .collect();
        let deadline = Instant::now() + Duration::from_secs(10);
        let decisions: Vec<Decision> = handles
            .into_iter()
            .map(|h| {
                while !h.is_finished() {
                    assert!(Instant::now() < deadline, "a decision hangs");
                    std::thread::sleep(Duration::from_millis(5));
                }
                h.join().unwrap()
            })
            .collect();
        let confirms = decisions
            .iter()
            .filter(|d| matches!(d, Decision::ConfirmToken { .. }))
            .count();
        assert_eq!(confirms, 1, "{decisions:?}");
    }

    /// A released claim lets the same link through again; releasing other
    /// credentials changes nothing.
    #[test]
    fn released_claim_accepts_the_link_again() {
        let (links, id) = state(PendingKind::Browser);
        let now = Instant::now();
        let creds = Credentials::new("U", "T1");
        links.decide(&token_link("T1"), &servers(), now);
        links.release(id, Some(&Credentials::new("U", "OTHER")), None);
        assert!(links.token_claim_live(id, &creds, now));
        links.release(id, Some(&creds), None);
        assert!(!links.token_claim_live(id, &creds, now));
        assert!(matches!(
            links.decide(&token_link("T1"), &servers(), now).decision,
            Decision::ConfirmToken { .. }
        ));
    }

    /// A SAML link with a server token claims the pending SAML login; a
    /// release frees it; our own token signs in and consumes the login.
    #[test]
    fn saml_claim_and_release() {
        let (links, id) = state(PendingKind::Saml {
            credential_token: "MINE".into(),
        });
        let now = Instant::now();
        let l = link("rocketchat://auth?host=http://localhost:3000&type=saml&credentialToken=SRV");
        assert!(matches!(
            links.decide(&l, &servers(), now).decision,
            Decision::ConfirmSaml { .. }
        ));
        assert!(links.saml_claim_live(id, "SRV", now));
        assert!(matches!(
            links.decide(&l, &servers(), now).decision,
            Decision::Ignore(_)
        ));
        links.release(id, None, Some("SRV"));
        assert!(!links.saml_claim_live(id, "SRV", now));
        let own =
            link("rocketchat://auth?host=http://localhost:3000&type=saml&credentialToken=MINE");
        let c = links.decide(&own, &servers(), now);
        assert!(matches!(c.decision, Decision::LoginSaml { .. }));
        assert_eq!(c.pending, Some(id));
        assert!(links.ids_of(&ServerId("s1".into())).is_empty());
    }

    /// An expired pending login takes no link, and its claim is not live.
    #[test]
    fn expired_pending_login_takes_nothing() {
        let (links, id) = state(PendingKind::Browser);
        links.decide(&token_link("T1"), &servers(), Instant::now());
        let later = Instant::now() + PENDING_TTL + Duration::from_secs(1);
        assert!(!links.token_claim_live(id, &Credentials::new("U", "T1"), later));
        assert!(matches!(
            links.decide(&token_link("T2"), &servers(), later).decision,
            Decision::Ignore(_)
        ));
    }

    /// Accepting takes the claimed pending login out with its check: a
    /// duplicate decided afterwards finds nothing; one decided before makes
    /// the accept fail.
    #[test]
    fn take_claimed_checks_and_removes_at_once() {
        let (links, id) = state(PendingKind::Browser);
        let now = Instant::now();
        let creds = Credentials::new("U", "T1");
        links.decide(&token_link("T1"), &servers(), now);
        assert!(!links.take_claimed(id, &Credentials::new("U", "T2"), now));
        assert!(!links.take_claimed(id + 1, &creds, now));
        assert!(links.take_claimed(id, &creds, now));
        assert!(links.ids_of(&ServerId("s1".into())).is_empty());
        assert!(matches!(
            links.decide(&token_link("T2"), &servers(), now).decision,
            Decision::Ignore(_)
        ));

        let (links, id) = state(PendingKind::Browser);
        links.decide(&token_link("T1"), &servers(), now);
        assert!(matches!(
            links.decide(&token_link("T2"), &servers(), now).decision,
            Decision::DuplicateToken { .. }
        ));
        assert!(!links.take_claimed(id, &creds, now));
    }

    /// An error link's text is one line, without bidi controls, and cut at
    /// 120 characters.
    #[test]
    fn link_error_reason_is_cleaned_and_capped() {
        assert_eq!(link_error_reason("access denied"), "access denied");
        let reason = link_error_reason("a\u{202E}b\nc");
        assert!(
            !reason.chars().any(|c| c.is_control() || c == '\u{202E}'),
            "{reason:?}"
        );
        let long = "x".repeat(500);
        let cut = link_error_reason(&long);
        assert_eq!(cut.chars().count(), LINK_ERROR_MAX + 1);
        assert!(cut.ends_with('…'));
        assert_eq!(link_error_reason(&"y".repeat(120)), "y".repeat(120));
    }

    /// One pending login per account: a new one replaces the old.
    #[test]
    fn insert_replaces_the_accounts_pending_login() {
        let (links, first) = state(PendingKind::Browser);
        let second = links.insert(PendingLogin::new(
            ServerId("s1".into()),
            server(),
            PendingKind::ModernOAuth,
        ));
        assert_ne!(first, second);
        assert_eq!(links.ids_of(&ServerId("s1".into())), [second]);
        links.remove_server(&ServerId("s1".into()));
        assert!(links.ids_of(&ServerId("s1".into())).is_empty());
    }
}
