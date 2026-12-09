//! Signing in (design 3.2): the password (or LDAP) login and its two-factor
//! round (answering it, resending an e-mailed code), cancelling a login, the
//! login options of the signed-out screen, and what a successful login sets
//! up (3.4 `logged_in`).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};

use rocketchat::auth::TwoFactorCode;
use rocketchat::models::ServerInfo;
use rocketchat::rest::{LdapLogin, LoginRequest, LoginResult};
use rocketchat::session::log_safe;
use rocketchat::{Error as RcError, RestClient, TwoFactorChallenge};
use rustket_core::ServerId;
use rustket_core::accounts::account_secret_keys;
use rustket_core::config::TokenKind;
use rustket_core::login::{LoginMeta, fetch_meta};
use rustket_core::secrets::{SecretStore as _, secret_key};
use rustket_core::workspace::ConnectionState;
use tokio::sync::mpsc;

use super::actor::{Actor, Cmd, Done, Reply};
use super::browser::{self, BrowserLogin, LinkLogin};
use super::{Account, AccountShared};
use super::{session, signout};
use crate::dto::account::{
    AccountNotice, AccountPhase, LoginOptions, LoginOutcome, LoginScreen, TwoFactorMethod,
    TwoFactorPrompt,
};
use crate::dto::text::sanitize_bidi;
use crate::error::{ErrorInfo, ErrorKind};
use crate::secrets::Secrets;
use crate::{AppShared, FfiError, runtime};

/// Login commands. No `Debug`: a password or a code travels in them.
pub(crate) enum LoginCmd {
    Password {
        user: String,
        password: String,
        reply: Reply<LoginOutcome>,
    },
    /// Answers the two-factor round.
    Code {
        code: String,
        reply: Reply<LoginOutcome>,
    },
    /// E-mails a new code for the two-factor round.
    Resend { reply: Reply<()> },
    /// Forgets the login in progress.
    Cancel,
    /// Fetches the login options (or waits for the fetch running).
    ReloadOptions { reply: Reply<LoginOptions> },
}

/// Results of spawned login work.
pub(crate) enum LoginDone {
    /// A login request finished; `client` is the client it ran on (it holds
    /// the credentials after a success).
    Result {
        epoch: u64,
        client: RestClient,
        result: Box<rocketchat::Result<LoginResult>>,
    },
    /// A new e-mailed code was asked for two-factor round number `round`.
    Resent {
        round: u64,
        result: Box<rocketchat::Result<()>>,
        reply: Reply<()>,
    },
    /// The login options of the signed-out screen, fetch number `seq`.
    Options {
        epoch: u64,
        seq: u64,
        result: Box<rocketchat::Result<(ServerInfo, LoginMeta)>>,
    },
    /// The token of a fresh login was stored, or why not (log-safe).
    TokenStored {
        epoch: u64,
        result: Result<(), String>,
    },
}

/// A two-factor round: what answering it needs. No `Debug`: the request may
/// hold a password.
struct Round {
    /// Grows with every round of the account ([`LoginState::rounds`]).
    seq: u64,
    prompt: TwoFactorPrompt,
    /// The request to repeat with the code.
    request: LoginRequest,
    /// The user name typed.
    user: String,
    /// The method the code answers (`Unknown` asked for as `Totp`).
    method: rocketchat::TwoFactorMethod,
    /// The round of a SAML link's login: its success is a confirmation.
    link: Option<LinkLogin>,
    /// Successful resends of the round's code.
    resends: u64,
    /// `resends` when the code last submitted was sent: a resend that
    /// succeeded after it replaced the code that refusal speaks of.
    resends_at_submit: u64,
}

#[derive(Default)]
pub(super) struct LoginState {
    /// The server's login options; `None` while loading.
    pub(super) meta: Option<LoginMeta>,
    /// The server version of the options' last successful fetch
    /// (`AccountInfo.server_version` while signed out).
    pub(super) server_version: Option<String>,
    options_error: Option<ErrorInfo>,
    /// Grows with every fetch of the options; only the newest one counts
    /// (an older success also counts while no options are held).
    options_seq: u64,
    /// The newest fetch has not answered yet.
    options_loading: bool,
    /// Callers of `reload_login_options` waiting for the fetch that counts.
    options_waiters: Vec<Reply<LoginOptions>>,
    /// Grows with every login started anew or cancelled; results of older
    /// requests are dropped. A code submission keeps it (one request at a
    /// time).
    epoch: u64,
    /// The caller of the login in flight.
    waiter: Option<Reply<LoginOutcome>>,
    /// The request in flight and the user name typed.
    request: Option<(LoginRequest, String)>,
    /// The request in flight answers a SAML link: its success is a
    /// confirmation (`browser::link_signed_in`).
    link: Option<LinkLogin>,
    /// A legacy SAML return that equals the poll's own request: its caller
    /// waits for the poll of pending login `.0` (`browser::poll_done`)
    /// instead of sending the request a second time.
    poll_waiter: Option<(u64, Reply<LoginOutcome>)>,
    two_factor: Option<Round>,
    /// Two-factor rounds built so far.
    rounds: u64,
    /// The pending browser login (`browser`); dropping it ends it.
    pub(super) browser: Option<BrowserLogin>,
}

/// Callers whose login or wait for the options ended; they get `Cancelled`
/// once the state that shows it is published ([`Self::cancel`]). Also the
/// browser login that ended, so that its `BrowserLoginEnded` follows that
/// state.
#[must_use]
pub(super) struct Ended {
    waiter: Option<Reply<LoginOutcome>>,
    poll_waiter: Option<Reply<LoginOutcome>>,
    options: Vec<Reply<LoginOptions>>,
    browser: Option<BrowserLogin>,
}

impl Ended {
    /// Answers the callers `Cancelled` and ends the browser login; call it
    /// after `publish_state`.
    pub(super) fn cancel(self) {
        for w in self.waiter.into_iter().chain(self.poll_waiter) {
            let _ = w.send(Err(FfiError::Cancelled));
        }
        for w in self.options {
            let _ = w.send(Err(FfiError::Cancelled));
        }
        drop(self.browser);
    }
}

impl LoginState {
    /// Forgets the login in progress (its password and its two-factor round
    /// included), keeping the options. Returns its caller, to be answered
    /// `Cancelled` after the publish.
    pub(super) fn clear(&mut self) -> Ended {
        self.epoch += 1;
        self.request = None;
        self.link = None;
        self.two_factor = None;
        Ended {
            waiter: self.waiter.take(),
            poll_waiter: self.poll_waiter.take().map(|(_, w)| w),
            options: Vec::new(),
            browser: None,
        }
    }

    /// [`Self::clear`], and the browser login ends too.
    pub(super) fn end_all(&mut self) -> Ended {
        let mut ended = self.clear();
        ended.browser = self.browser.take();
        ended
    }

    /// The account signs in: the login in progress ends, and so do the
    /// browser login and the wait for the options. Returns the callers to
    /// answer `Cancelled` after the publish.
    pub(super) fn end_for_sign_in(&mut self) -> Ended {
        let mut ended = self.end_all();
        ended.options = std::mem::take(&mut self.options_waiters);
        ended
    }

    /// The account signs out: the login in progress and the browser login
    /// end; callers waiting for the options stay, for the fetch the
    /// sign-out starts.
    pub(super) fn end_for_sign_out(&mut self) -> Ended {
        self.end_all()
    }

    /// The request in flight or the two-factor round answers a SAML link of
    /// pending browser login `pending`.
    pub(super) fn serves_link(&self, pending: u64) -> bool {
        let of = |l: &Option<LinkLogin>| l.as_ref().is_some_and(|l| l.pending == pending);
        of(&self.link) || self.two_factor.as_ref().is_some_and(|r| of(&r.link))
    }

    /// The request in flight is `request` (the same SAML or CAS credential
    /// token) and not a SAML link's: takes its caller, whose answer is then
    /// that request's outcome.
    pub(super) fn take_waiter_of(
        &mut self,
        request: &LoginRequest,
    ) -> Option<Option<Reply<LoginOutcome>>> {
        let same = self.link.is_none()
            && self
                .request
                .as_ref()
                .is_some_and(|(r, _)| same_credential(r, request));
        same.then(|| self.waiter.take())
    }

    /// The caller of a legacy SAML return now waits for the poll of pending
    /// login `pending`; call [`Self::clear`] first.
    pub(super) fn wait_for_poll(&mut self, pending: u64, reply: Reply<LoginOutcome>) {
        self.poll_waiter = Some((pending, reply));
    }

    /// A link's caller waits for the poll of pending login `pending`.
    pub(super) fn waits_for_poll(&self, pending: u64) -> bool {
        self.poll_waiter
            .as_ref()
            .is_some_and(|(p, _)| *p == pending)
    }

    /// Takes the caller waiting for the poll of pending login `pending`.
    pub(super) fn take_poll_waiter(&mut self, pending: u64) -> Option<Reply<LoginOutcome>> {
        if !self.waits_for_poll(pending) {
            return None;
        }
        self.poll_waiter.take().map(|(_, w)| w)
    }

    /// The two-factor round is answered (a SAML link's login succeeded).
    pub(super) fn end_round(&mut self) {
        self.two_factor = None;
    }

    fn answer_options(&mut self, outcome: impl Fn() -> Result<LoginOptions, FfiError>) {
        for w in self.options_waiters.drain(..) {
            let _ = w.send(outcome());
        }
    }
}

pub(super) fn handle(actor: &mut Actor, cmd: LoginCmd) {
    match cmd {
        LoginCmd::Password {
            user,
            password,
            reply,
        } => password_login(actor, user, password, reply),
        LoginCmd::Code { code, reply } => submit_code(actor, &code, reply),
        LoginCmd::Resend { reply } => resend_code(actor, reply),
        LoginCmd::Cancel => {
            if !actor.is_signed_in() {
                // The browser login ends too (`BrowserLoginEnded`).
                let ended = actor.login.end_all();
                // The caller sees the round gone when it gets its answer.
                actor.publish_state();
                ended.cancel();
            }
        }
        LoginCmd::ReloadOptions { reply } => {
            if actor.is_signed_in() {
                let _ = reply.send(Err(FfiError::invalid_argument("already signed in")));
                return;
            }
            actor.login.options_waiters.push(reply);
            if !actor.login.options_loading {
                reload_options(actor);
            }
        }
    }
}

pub(super) fn done(actor: &mut Actor, done: LoginDone) {
    match done {
        LoginDone::Result {
            epoch,
            client,
            result,
        } => login_result(actor, epoch, client, *result),
        LoginDone::Resent {
            round: seq,
            result,
            reply,
        } => {
            // Only the round the code was asked for: a newer one (a new
            // challenge, a new login) keeps its prompt.
            if result.is_ok()
                && let Some(round) = actor.login.two_factor.as_mut().filter(|r| r.seq == seq)
            {
                round.prompt.code_sent = true;
                // The expiry of the new code is unknown.
                round.prompt.expires_at_ms = None;
                round.resends += 1;
            }
            if let Err(e) = &*result {
                tracing::debug!(server = %actor.sid, error = %log_safe(e), "resending the code failed");
            }
            // A caller that gets its answer sees a state at least as new.
            actor.publish_state();
            let _ = reply.send(result.map_err(|e| FfiError::from(&e)));
        }
        LoginDone::Options { epoch, seq, result } => options_done(actor, epoch, seq, *result),
        LoginDone::TokenStored { epoch, result } => {
            if let Err(reason) = result {
                tracing::warn!(server = %actor.sid, error = %reason, "the token was not stored");
                if epoch == actor.epoch {
                    actor.shared.notice(AccountNotice::TokenNotSaved {
                        error: ErrorInfo {
                            kind: ErrorKind::Internal,
                            reason: Some(reason),
                        },
                    });
                }
            }
        }
    }
}

fn options_done(
    actor: &mut Actor,
    epoch: u64,
    seq: u64,
    result: rocketchat::Result<(ServerInfo, LoginMeta)>,
) {
    let current = epoch == actor.epoch && !actor.is_signed_in();
    let l = &mut actor.login;
    if seq != l.options_seq {
        // An older fetch: its success still fills a screen without options
        // (a newer fetch may hang); the newer fetch's result is then dropped.
        if !(current && l.meta.is_none() && result.is_ok()) {
            tracing::debug!(server = %actor.sid, "dropping the login options of an older fetch");
            return;
        }
        l.options_seq += 1;
    }
    l.options_loading = false;
    if !current {
        if !l.options_waiters.is_empty() {
            actor.publish_state();
            actor.login.answer_options(|| Err(FfiError::Cancelled));
        }
        return;
    }
    let answer = match result {
        Ok((info, meta)) => {
            let options = LoginOptions::from(&meta);
            l.server_version = info.best_version().map(str::to_owned);
            l.meta = Some(meta);
            l.options_error = None;
            Ok(options)
        }
        Err(e) => {
            tracing::debug!(server = %actor.sid, error = %log_safe(&e), "login options unavailable");
            l.options_error = Some(ErrorInfo::from(&e));
            Err(FfiError::from(&e))
        }
    };
    if !actor.login.options_waiters.is_empty() {
        actor.publish_state();
        actor.login.answer_options(|| answer.clone());
    }
}

/// What the login screen shows while signed out.
pub(super) fn screen(actor: &Actor) -> Option<LoginScreen> {
    if actor.is_signed_in() {
        return None;
    }
    let l = &actor.login;
    let site_name = l
        .meta
        .as_ref()
        .map_or(actor.site_name.as_str(), |m| m.site_name.as_str());
    Some(LoginScreen {
        site_name: sanitize_bidi(site_name).into_owned(),
        options: l.meta.as_ref().map(LoginOptions::from),
        options_error: l.options_error.clone(),
        busy: l.request.is_some() || l.poll_waiter.is_some(),
        two_factor: l.two_factor.as_ref().map(|r| r.prompt.clone()),
        browser: l.browser.as_ref().map(|b| b.completion),
        confirmation: l.browser.as_ref().and_then(browser::confirmation_shown),
    })
}

/// The login options are worth fetching again: they are missing (a fetch
/// still running may hang), or the last fetch failed and none runs now (the
/// previous options may still be shown).
pub(super) fn options_stale(actor: &Actor) -> bool {
    let l = &actor.login;
    l.meta.is_none() || (l.options_error.is_some() && !l.options_loading)
}

/// A fetch of the login options is running.
pub(super) fn options_loading(actor: &Actor) -> bool {
    actor.login.options_loading
}

/// Fetches the login options (`fetch_meta`) for the signed-out screen. The
/// result of an earlier fetch still running is dropped when it comes (unless
/// it is a success and no options are held then). When the fetch cannot
/// start, the callers waiting for the options get the error at once.
pub(super) fn reload_options(actor: &mut Actor) {
    actor.login.options_seq += 1;
    actor.login.options_loading = false;
    let client = match session::client(actor) {
        Ok(c) => c,
        Err(e) => {
            actor.login.options_error = Some(ErrorInfo::from(&e));
            if !actor.login.options_waiters.is_empty() {
                actor.publish_state();
                actor.login.answer_options(|| Err(e.clone()));
            }
            return;
        }
    };
    let (tx, epoch, seq) = (actor.done_tx.clone(), actor.epoch, actor.login.options_seq);
    actor.login.options_loading = true;
    tokio::spawn(async move {
        let result = Box::new(fetch_meta(&client).await);
        let _ = tx.send(Done::Login(LoginDone::Options { epoch, seq, result }));
    });
}

/// An unauthenticated client for login requests to the account's server.
pub(super) fn login_client(actor: &Actor) -> Result<RestClient, FfiError> {
    session::client(actor)
}

fn password_login(actor: &mut Actor, user: String, password: String, reply: Reply<LoginOutcome>) {
    if actor.is_signed_in() {
        let _ = reply.send(Err(FfiError::invalid_argument("already signed in")));
        return;
    }
    let user = user.trim().to_owned();
    if user.is_empty() || password.is_empty() {
        let _ = reply.send(Err(FfiError::invalid_argument(
            "a user name and a password are required",
        )));
        return;
    }
    // A cleartext server the host does not allow has no options either:
    // the refusal says why, not `NotConnected`.
    if let Err(e) = actor.check_cleartext() {
        let _ = reply.send(Err(e));
        return;
    }
    // Without the options it is unknown whether the form signs in through
    // LDAP (the desktop shows no form until they are in).
    let Some(ldap) = actor.login.meta.as_ref().map(|m| m.ldap) else {
        if !actor.login.options_loading {
            reload_options(actor);
        }
        let _ = reply.send(Err(FfiError::NotConnected));
        return;
    };
    // A newer login replaces the one in progress. When that one answers the
    // SAML link of the pending browser login, the browser login cannot
    // finish any more (the link was used): it ends too.
    let link_ended = actor
        .login
        .browser
        .as_ref()
        .is_some_and(|b| actor.login.serves_link(b.id));
    let replaced = if link_ended {
        actor.login.end_all()
    } else {
        actor.login.clear()
    };
    let request = if ldap {
        LoginRequest::Ldap(LdapLogin {
            username: user.clone(),
            password,
        })
    } else {
        LoginRequest::Password {
            user: user.clone(),
            password,
        }
    };
    let failed = match login_client(actor) {
        Ok(client) => {
            send_login(actor, client, request, user, None, reply, None);
            None
        }
        Err(e) => Some((reply, e)),
    };
    // The callers see the replaced round gone when they get their answer.
    actor.publish_state();
    replaced.cancel();
    if let Some((reply, e)) = failed {
        let _ = reply.send(Err(e));
    }
}

/// Both are the SAML or the CAS login with the same credential token.
pub(super) fn same_credential(a: &LoginRequest, b: &LoginRequest) -> bool {
    match (a, b) {
        (
            LoginRequest::Saml {
                credential_token: a,
            },
            LoginRequest::Saml {
                credential_token: b,
            },
        )
        | (
            LoginRequest::Cas {
                credential_token: a,
            },
            LoginRequest::Cas {
                credential_token: b,
            },
        ) => a == b,
        _ => false,
    }
}

/// Spawns `request` (with `code`) on `client`; its answer goes through
/// [`login_result`] in the current login epoch. `link`: the request answers
/// a SAML link, so its success becomes a confirmation.
pub(super) fn send_login(
    actor: &mut Actor,
    client: RestClient,
    request: LoginRequest,
    user: String,
    code: Option<TwoFactorCode>,
    reply: Reply<LoginOutcome>,
    link: Option<LinkLogin>,
) {
    actor.login.waiter = Some(reply);
    actor.login.request = Some((request.clone(), user));
    actor.login.link = link;
    let (tx, epoch) = (actor.done_tx.clone(), actor.login.epoch);
    tokio::spawn(async move {
        let result = Box::new(client.login(&request, code.as_ref()).await);
        let sent = tx.send(Done::Login(LoginDone::Result {
            epoch,
            client,
            result,
        }));
        // The actor is gone: nothing uses the token, so it is revoked.
        if let Err(mpsc::error::SendError(Done::Login(LoginDone::Result {
            client, result, ..
        }))) = sent
            && result.is_ok()
        {
            revoke(&client, "revoking the login of an ended account failed").await;
        }
    });
}

/// Signs a successful login out again on the server (its token is not used).
pub(super) async fn revoke(client: &RestClient, failed: &str) {
    if let Err(e) = client.logout().await {
        tracing::debug!(error = %log_safe(&e), "{failed}");
    }
}

/// The actor ends (also by a panic: this runs while unwinding, so it must
/// not panic): results still queued are dropped, a successful login among
/// them revoked. Closes `done_rx` first, so that a task finishing later fails
/// to send and revokes its login itself; a task on the global runtime then
/// receives until every send admitted before the close is in. Without the
/// runtime nothing is revoked.
pub(super) fn revoke_queued(mut done_rx: mpsc::UnboundedReceiver<Done>) {
    done_rx.close();
    let Ok(rt) = runtime::runtime() else {
        return;
    };
    // `Runtime::spawn`, not `tokio::spawn`: an actor may be dropped outside
    // the runtime.
    rt.spawn(async move {
        while let Some(done) = done_rx.recv().await {
            match done {
                Done::Login(LoginDone::Result { client, result, .. }) if result.is_ok() => {
                    revoke(&client, "revoking the login of an ended account failed").await;
                }
                Done::Browser(d) => browser::revoke_unused(d).await,
                _ => {}
            }
        }
    });
}

/// Repeats the round's request with `code`. The round stays until the
/// account signs in, the login is cancelled or replaced.
fn submit_code(actor: &mut Actor, code: &str, reply: Reply<LoginOutcome>) {
    let Some(round) = actor.login.two_factor.as_mut() else {
        let _ = reply.send(Err(FfiError::NoLoginInProgress));
        return;
    };
    if code.trim().is_empty() {
        let _ = reply.send(Err(FfiError::invalid_argument("a code is required")));
        return;
    }
    // Not replaced: the request in flight may just have signed in with a
    // one-time code.
    if actor.login.request.is_some() {
        let _ = reply.send(Err(FfiError::invalid_argument(
            "a login request is already in flight",
        )));
        return;
    }
    let code = match &round.method {
        rocketchat::TwoFactorMethod::Password => TwoFactorCode::password(code),
        m => TwoFactorCode::new(code, m.clone()),
    };
    round.resends_at_submit = round.resends;
    let (request, user, link) = (
        round.request.clone(),
        round.user.clone(),
        round.link.clone(),
    );
    let client = match login_client(actor) {
        Ok(c) => c,
        Err(e) => {
            let _ = reply.send(Err(e));
            return;
        }
    };
    send_login(actor, client, request, user, Some(code), reply, link);
}

/// Asks the server to e-mail a new code for the round.
fn resend_code(actor: &mut Actor, reply: Reply<()>) {
    let Some(round) = actor.login.two_factor.as_ref() else {
        let _ = reply.send(Err(FfiError::NoLoginInProgress));
        return;
    };
    let who = round
        .prompt
        .email_or_username
        .clone()
        .unwrap_or_else(|| round.user.clone());
    // A browser login's challenge may name no address.
    if who.is_empty() {
        let _ = reply.send(Err(FfiError::invalid_argument(
            "the server named no address for a new code",
        )));
        return;
    }
    let client = match login_client(actor) {
        Ok(c) => c,
        Err(e) => {
            let _ = reply.send(Err(e));
            return;
        }
    };
    let (tx, round) = (actor.done_tx.clone(), round.seq);
    tokio::spawn(async move {
        let result = Box::new(client.send_email_2fa_code(&who).await);
        let _ = tx.send(Done::Login(LoginDone::Resent {
            round,
            result,
            reply,
        }));
    });
}

fn login_result(
    actor: &mut Actor,
    epoch: u64,
    client: RestClient,
    result: rocketchat::Result<LoginResult>,
) {
    if epoch != actor.login.epoch {
        // A login replaced or cancelled meanwhile: a token it got is
        // orphaned, so it is revoked.
        if result.is_ok() {
            tokio::spawn(async move {
                revoke(&client, "revoking a superseded login failed").await;
            });
        }
        return;
    }
    let mut waiter = actor.login.waiter.take();
    let request = actor.login.request.take();
    let link = actor.login.link.take();
    let mut ended = None;
    let outcome = match result {
        // A SAML link's login: a confirmation, not a sign-in.
        Ok(r) => match link {
            Some(link) => browser::link_signed_in(actor, link, client, r, &mut waiter),
            None => {
                ended = Some(logged_in(actor, client, r));
                Some(Ok(LoginOutcome::SignedIn))
            }
        },
        // A challenge, also one answering a code: a new round.
        Err(RcError::TwoFactorRequired(ch)) => Some(match request {
            Some((request, user)) => {
                let prompt = start_round(actor, &ch, request, user, link);
                Ok(LoginOutcome::TwoFactorRequired { prompt })
            }
            None => Err(FfiError::internal("two-factor challenge without a request")),
        }),
        // Any failure keeps a round: the user may try again or cancel. A
        // SAML link that failed for now, before any round, may come again.
        Err(e) => {
            if let RcError::TwoFactorInvalid(ch) = &e {
                refused_code(actor, ch);
            }
            if let Some(link) =
                link.filter(|_| e.is_transient() && actor.login.two_factor.is_none())
            {
                browser::release_saml(actor, &link);
            }
            Some(Err(FfiError::from(&e)))
        }
    };
    // A caller that gets its answer sees a state at least as new.
    actor.publish_state();
    if let Some(ended) = ended {
        ended.cancel();
    }
    if let Some(outcome) = outcome {
        settle(&actor.shared, waiter, outcome);
    }
}

/// A code of the round was refused with challenge details `ch`: a new code
/// the server mailed with the refusal, or a new expiry, shows in the prompt.
/// With a round, the request just answered was its code (every other login
/// request ends the round first). An expiry alone is the code checked then:
/// when a resend succeeded meanwhile, the newer code's expiry stays unknown.
fn refused_code(actor: &mut Actor, ch: &TwoFactorChallenge) {
    let Some(round) = actor.login.two_factor.as_mut() else {
        return;
    };
    let expires = ch.code_expires.map(|d| d.timestamp_millis());
    if ch.code_generated == Some(true) {
        round.prompt.code_sent = true;
        round.prompt.expires_at_ms = expires;
    } else if expires.is_some() && round.resends == round.resends_at_submit {
        round.prompt.expires_at_ms = expires;
    }
}

/// Starts a two-factor round for challenge `ch`, to answer by repeating
/// `request` with the code; replaces a round in progress.
pub(super) fn start_round(
    actor: &mut Actor,
    ch: &TwoFactorChallenge,
    request: LoginRequest,
    user: String,
    link: Option<LinkLogin>,
) -> TwoFactorPrompt {
    let prompt = prompt(ch, &user);
    actor.login.rounds += 1;
    actor.login.two_factor = Some(Round {
        seq: actor.login.rounds,
        prompt: prompt.clone(),
        request,
        user,
        method: match &ch.method {
            rocketchat::TwoFactorMethod::Unknown => rocketchat::TwoFactorMethod::Totp,
            m => m.clone(),
        },
        link,
        resends: 0,
        resends_at_submit: 0,
    });
    prompt
}

/// Hands `outcome` to the waiting caller; without one, or when the caller
/// stopped waiting (Kotlin cancellation), it becomes a notice.
pub(super) fn settle(
    shared: &AccountShared,
    waiter: Option<Reply<LoginOutcome>>,
    outcome: Result<LoginOutcome, FfiError>,
) {
    let unclaimed = match waiter {
        Some(w) => w.send(outcome).err(),
        None => Some(outcome),
    };
    if let Some(outcome) = unclaimed {
        self::unclaimed(shared, outcome);
    }
}

/// Raises the notice of a login outcome no caller took.
pub(super) fn unclaimed(shared: &AccountShared, outcome: Result<LoginOutcome, FfiError>) {
    shared.notice(match outcome {
        Ok(outcome) => AccountNotice::LoginProgress { outcome },
        Err(e) => AccountNotice::LoginFailed { error: e.into() },
    });
}

fn prompt(ch: &TwoFactorChallenge, user: &str) -> TwoFactorPrompt {
    let mut available: Vec<TwoFactorMethod> = Vec::new();
    for m in ch
        .available_methods
        .iter()
        .map(|m| TwoFactorMethod::from(m.clone()))
    {
        if !available.contains(&m) {
            available.push(m);
        }
    }
    TwoFactorPrompt {
        method: ch.method.clone().into(),
        available,
        // A browser login has no user name typed.
        email_or_username: ch
            .email_or_username
            .clone()
            .or_else(|| Some(user.to_owned()).filter(|u| !u.is_empty())),
        code_sent: ch.code_generated == Some(true),
        expires_at_ms: ch.code_expires.map(|d| d.timestamp_millis()),
    }
}

/// A successful login (the desktop's `logged_in`): records the user on the
/// server entry, replaces the workspace, stores the token and starts the
/// session. The token goes only to the secret store. Returns the callers to
/// answer `Cancelled` once the state is published.
pub(super) fn logged_in(actor: &mut Actor, client: RestClient, r: LoginResult) -> Ended {
    let sid = actor.sid.clone();
    let uid = r.user_id.clone();
    let username = r.me.as_ref().and_then(|m| m.username.clone());
    let edited = actor.with_app(|app| {
        app.config.edit(|c| {
            let old = c.server_mut(&sid).and_then(|e| {
                e.username = username;
                e.token_kind = Some(TokenKind::Login);
                e.user_id.replace(uid.clone())
            });
            // The secrets of this account are in use again; the token of the
            // account it replaces is not.
            c.clear_secret_deletions(&account_secret_keys(&sid, &uid));
            old.filter(|o| *o != uid)
                .map(|old| secret_key(&sid, &old))
                .filter(|key| c.mark_secret_deletion(key))
        })
    });
    match edited {
        Some(Err(e)) => {
            tracing::warn!(server = %sid, error = %e, "the account was not recorded in the config");
        }
        Some(Ok(Some(key))) => {
            actor.with_app(|app| signout::request_purge(app, Some((&actor.shared, vec![key]))));
        }
        _ => {}
    }
    let ended = actor.login.end_for_sign_in();
    actor.reset_workspace();
    actor.credentials = Some(r.credentials());
    actor.rest = Some(client);
    actor.phase = AccountPhase::SignedIn;
    actor.ws.apply_connection(ConnectionState::Connecting);
    if let Some(me) = r.me {
        actor.ws.apply_me(me);
    }
    let (tx, epoch, app) = (actor.done_tx.clone(), actor.epoch, actor.app.clone());
    let secrets = actor.with_app(|app| (app.secrets.clone(), app.secret_writes.clone()));
    let write = TokenWrite {
        key: secret_key(&sid, &uid),
        token: r.auth_token,
        sid,
        signouts: actor.shared.signouts.clone(),
        signouts_seen: actor.shared.signouts.load(Ordering::SeqCst),
    };
    tokio::spawn(async move {
        let result = match secrets {
            Some((secrets, writes)) => store_token(&secrets, &app, &writes, write).await,
            None => Err("the app is closing".to_owned()),
        };
        let _ = tx.send(Done::Login(LoginDone::TokenStored { epoch, result }));
    });
    session::start(actor);
    ended
}

/// The token of a fresh login, to store. No `Debug`: it carries the token.
struct TokenWrite {
    key: String,
    token: String,
    sid: ServerId,
    /// The account's sign-out count, and its value at the login.
    signouts: Arc<AtomicU64>,
    signouts_seen: u64,
}

/// Writes the token on a blocking thread (the host store may block). The
/// write completes even when the `Rustket` goes meanwhile; the app is held
/// only to wake the accounts waiting for the store. Holds `writes` (the
/// app's `secret_writes`) around the write, so that a purge that read its
/// list before this login cleared the token's mark has finished deleting
/// first. Skipped when the account signed out since the login: the sign-out
/// marked the key, and a purge would have to delete the token again.
async fn store_token(
    secrets: &Arc<Secrets>,
    app: &Weak<AppShared>,
    writes: &tokio::sync::Mutex<()>,
    write: TokenWrite,
) -> Result<(), String> {
    AppShared::check_secrets_of(secrets, app)
        .await
        .map_err(|e| e.to_string())?;
    let store = secrets
        .store()
        .ok_or_else(|| "the secret store is not open".to_owned())?;
    tracing::trace!(server = %write.sid, "storing the token");
    let _writing = writes.lock().await;
    if write.signouts.load(Ordering::SeqCst) != write.signouts_seen {
        tracing::debug!(server = %write.sid, "signed out before the token was stored");
        return Ok(());
    }
    let TokenWrite { key, token, .. } = write;
    tokio::task::spawn_blocking(move || store.set(&key, &token).map_err(|e| log_safe(&e)))
        .await
        .map_err(|_| "storing the token failed".to_owned())?
}

#[uniffi::export]
impl Account {
    /// Answers the two-factor prompt of the login in progress
    /// (`LoginScreen.two_factor`) with `code`: the code of the prompt's
    /// method, or the account password when the method is `Password`.
    /// Returns `SignedIn`, or `TwoFactorRequired` with a new prompt that
    /// replaces the old one; for the prompt of a SAML link
    /// (`Rustket.handle_url`), `ConfirmAccount` instead of `SignedIn`. A
    /// wrong code is `TwoFactorInvalid`; when the server mailed a new code
    /// with that answer, the prompt shows it (`code_sent`, `expires_at_ms`).
    /// Too many wrong codes is `Unauthorized` with `TwoFactorAttemptsExceeded`.
    ///
    /// These end with no prompt: `NoLoginInProgress` (there was none),
    /// `Cancelled` (`cancel_login`, a new `login_password` or
    /// `begin_browser_login`, the end of the browser login of a SAML link's
    /// prompt, or a sign-in from
    /// the stored token ended the round), `AccountStopped`. Every other
    /// error keeps the prompt, so the user may try again (or
    /// `cancel_login`): for example `TwoFactorInvalid`, `RateLimited`,
    /// `Unauthorized`, network and server errors, `InvalidArgument` for an
    /// empty code or while a login request is in flight (`LoginScreen.busy`).
    /// When it resolves, `state()` already shows the outcome, except for
    /// `AccountStopped`; when the caller stopped waiting, the outcome
    /// arrives as a notice (`LoginProgress`, `LoginFailed`).
    pub async fn submit_two_factor_code(&self, code: String) -> Result<LoginOutcome, FfiError> {
        self.ask_login(|reply| Cmd::Login(LoginCmd::Code { code, reply }))
            .await
    }

    /// Asks the server to e-mail a new code for the two-factor prompt. Offer
    /// it when `prompt.method` is `Email`; the method is not checked here.
    /// On success, if the prompt is still the one the code was asked for,
    /// it shows `code_sent` and no `expires_at_ms` (the new code's expiry is
    /// unknown); a newer prompt (a new challenge, a new login) or a
    /// cancelled round stays as it is, though the call still returns `Ok`.
    /// A failure leaves the prompt as it was. Fails with
    /// `NoLoginInProgress` without a prompt. Allowed while a code is being
    /// checked.
    pub async fn resend_email_code(&self) -> Result<(), FfiError> {
        self.ask(|reply| Cmd::Login(LoginCmd::Resend { reply }))
            .await
    }

    /// Cancels the login in progress: its caller gets `Cancelled`, the
    /// two-factor prompt goes and the password is forgotten. A pending
    /// browser login ends too, with its confirmation (`BrowserLoginEnded`).
    /// A login request that succeeds afterwards is signed out again on the
    /// server. Does nothing while signed in; the login options stay.
    pub fn cancel_login(&self) {
        let _ = self.send(Cmd::Login(LoginCmd::Cancel));
    }

    /// Fetches the login options again and returns them (they also appear
    /// in `LoginScreen.options`); while a fetch runs, waits for it instead
    /// of starting another. Fails with the fetch's error (also shown as
    /// `LoginScreen.options_error`), with `InvalidArgument` when signed in,
    /// and with `Cancelled` when the account signs in meanwhile or its
    /// server is removed. When the account signs out meanwhile (`logout`),
    /// returns the options fetched for its login screen.
    pub async fn reload_login_options(&self) -> Result<LoginOptions, FfiError> {
        self.ask(|reply| Cmd::Login(LoginCmd::ReloadOptions { reply }))
            .await
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::mpsc::{Sender, channel};
    use std::sync::{Arc, Mutex};
    use std::task::{Context, Poll, Waker};
    use std::time::{Duration, Instant};

    use rustket_core::ServerId;
    use tokio::sync::oneshot;

    use super::*;
    use crate::account::AccountObserver;
    use crate::dto::account::AccountSnapshot;
    use crate::dto::room_list::RoomListSnapshot;
    use crate::error::AuthRejection;
    use crate::notify::Notifier;

    struct Notices(Mutex<Sender<AccountNotice>>);

    impl AccountObserver for Notices {
        fn on_state(&self, _: AccountSnapshot) -> Result<(), FfiError> {
            Ok(())
        }
        fn on_room_list(&self, _: RoomListSnapshot) -> Result<(), FfiError> {
            Ok(())
        }
        fn on_notice(&self, notice: AccountNotice) -> Result<(), FfiError> {
            self.0.lock().unwrap().send(notice).unwrap();
            Ok(())
        }
    }

    /// A token write whose login is older than the account's last sign-out
    /// stores nothing; one of the current login does.
    #[test]
    fn token_write_after_a_sign_out_stores_nothing() {
        use crate::secrets::tests::TestStore;
        use crate::secrets::{Secrets, Source};
        use rustket_core::secrets::SecretStore as _;

        let store = Arc::new(TestStore::default());
        let secrets = Secrets::new(Source::host(store.clone()));
        let writes = tokio::sync::Mutex::new(());
        let rt = crate::runtime::runtime().unwrap();
        rt.block_on(secrets.status()).unwrap();
        let signouts = Arc::new(AtomicU64::new(0));
        let write = |token: &str, seen: u64| TokenWrite {
            key: "token-key".into(),
            token: token.into(),
            sid: ServerId("srv".into()),
            signouts: signouts.clone(),
            signouts_seen: seen,
        };
        let sets = store.sets.load(Ordering::SeqCst);
        // The account signed out after the login.
        signouts.fetch_add(1, Ordering::SeqCst);
        let skipped = rt.block_on(store_token(
            &secrets,
            &Weak::new(),
            &writes,
            write("old", 0),
        ));
        assert_eq!(skipped, Ok(()));
        assert_eq!(
            store.sets.load(Ordering::SeqCst),
            sets,
            "the token was written"
        );
        let opened = secrets.store().unwrap();
        assert_eq!(opened.get("token-key").unwrap(), None);
        // A login after that sign-out writes its token.
        let stored = rt.block_on(store_token(
            &secrets,
            &Weak::new(),
            &writes,
            write("new", 1),
        ));
        assert_eq!(stored, Ok(()));
        assert_eq!(opened.get("token-key").unwrap().as_deref(), Some("new"));
    }

    /// An account whose commands go to the returned receiver (no actor), with
    /// its notices on the other receiver.
    fn stub_account() -> (
        Account,
        mpsc::UnboundedReceiver<Cmd>,
        std::sync::mpsc::Receiver<AccountNotice>,
        Notifier,
    ) {
        let n = Notifier::new().unwrap();
        let shared = AccountShared::new(ServerId("srv".into()), n.handle());
        let (tx, notices) = channel();
        shared.observer.set(Some(Arc::new(Notices(Mutex::new(tx)))));
        let (cmd_tx, cmds) = mpsc::unbounded_channel();
        shared.link().tx = Some(cmd_tx);
        let account = Account {
            server_id: ServerId("srv".into()),
            app: Weak::new(),
            shared,
        };
        (account, cmds, notices, n)
    }

    fn password_reply(cmds: &mut mpsc::UnboundedReceiver<Cmd>) -> Reply<LoginOutcome> {
        match cmds.try_recv() {
            Ok(Cmd::Login(LoginCmd::Password { reply, .. })) => reply,
            _ => panic!("no password login was asked for"),
        }
    }

    fn code_reply(cmds: &mut mpsc::UnboundedReceiver<Cmd>) -> Reply<LoginOutcome> {
        match cmds.try_recv() {
            Ok(Cmd::Login(LoginCmd::Code { reply, .. })) => reply,
            _ => panic!("no code was submitted"),
        }
    }

    /// The notices raised so far (the callback thread runs them in order).
    fn notices_so_far(
        n: &Notifier,
        notices: &std::sync::mpsc::Receiver<AccountNotice>,
    ) -> Vec<AccountNotice> {
        let (done_tx, done) = channel();
        assert!(n.handle().run(move || done_tx.send(()).unwrap()));
        done.recv_timeout(Duration::from_secs(10)).unwrap();
        notices.try_iter().collect()
    }

    /// Polls a call's future once, as a foreign executor does.
    fn poll_once<F: Future>(call: Pin<&mut F>) -> Poll<F::Output> {
        call.poll(&mut Context::from_waker(Waker::noop()))
    }

    /// Keeps every worker of the facade runtime busy until the returned
    /// senders are dropped: no task of it runs meanwhile.
    fn hold_workers() -> Vec<Sender<()>> {
        let rt = crate::runtime::runtime().unwrap();
        let (entered_tx, entered) = channel();
        let releases: Vec<Sender<()>> = (0..rt.metrics().num_workers())
            .map(|_| {
                let (release, released) = channel::<()>();
                let entered_tx = entered_tx.clone();
                rt.spawn(async move {
                    entered_tx.send(()).unwrap();
                    let _ = released.recv();
                });
                release
            })
            .collect();
        for _ in &releases {
            entered
                .recv_timeout(Duration::from_secs(10))
                .expect("a runtime worker stayed busy");
        }
        releases
    }

    /// A login outcome that comes after the caller stopped waiting (Kotlin's
    /// cancellation freed the call's future) is a notice, also when no
    /// runtime worker ran in between.
    #[test]
    fn outcome_after_the_caller_left_is_a_notice() {
        let (account, mut cmds, notices, n) = stub_account();
        let refused = FfiError::Unauthorized {
            rejection: AuthRejection::InvalidCredentials,
        };
        let held = hold_workers();
        let mut call = Box::pin(account.login_password("user".into(), "pass".into()));
        assert!(poll_once(call.as_mut()).is_pending());
        drop(call);
        settle(
            &account.shared,
            Some(password_reply(&mut cmds)),
            Err(refused.clone()),
        );
        drop(held);
        assert_eq!(
            notices_so_far(&n, &notices),
            [AccountNotice::LoginFailed {
                error: refused.into()
            }]
        );
    }

    /// A login outcome sent to a caller that stopped waiting before reading
    /// it is a notice; one the caller read is not.
    #[test]
    fn outcome_sent_but_never_read_is_a_notice() {
        let (account, mut cmds, notices, n) = stub_account();
        let refused = FfiError::Unauthorized {
            rejection: AuthRejection::InvalidCredentials,
        };
        let mut call = Box::pin(account.login_password("user".into(), "pass".into()));
        assert!(poll_once(call.as_mut()).is_pending());
        settle(
            &account.shared,
            Some(password_reply(&mut cmds)),
            Err(refused.clone()),
        );
        drop(call);
        let mut read = Box::pin(account.login_password("user".into(), "pass".into()));
        assert!(poll_once(read.as_mut()).is_pending());
        settle(
            &account.shared,
            Some(password_reply(&mut cmds)),
            Ok(LoginOutcome::SignedIn),
        );
        let deadline = Instant::now() + Duration::from_secs(10);
        let got = loop {
            if let Poll::Ready(got) = poll_once(read.as_mut()) {
                break got;
            }
            assert!(Instant::now() < deadline, "the read call never resolved");
            std::thread::yield_now();
        };
        assert_eq!(got, Ok(LoginOutcome::SignedIn));
        drop(read);
        assert_eq!(
            notices_so_far(&n, &notices),
            [AccountNotice::LoginFailed {
                error: refused.into()
            }]
        );
    }

    /// A code's outcome sent to a caller that stopped waiting before reading
    /// it is a notice too.
    #[test]
    fn code_outcome_sent_but_never_read_is_a_notice() {
        let (account, mut cmds, notices, n) = stub_account();
        let mut call = Box::pin(account.submit_two_factor_code("123456".into()));
        assert!(poll_once(call.as_mut()).is_pending());
        settle(
            &account.shared,
            Some(code_reply(&mut cmds)),
            Ok(LoginOutcome::SignedIn),
        );
        drop(call);
        assert_eq!(
            notices_so_far(&n, &notices),
            [AccountNotice::LoginProgress {
                outcome: LoginOutcome::SignedIn
            }]
        );
    }

    /// A `Cancelled` answer (the host's own cancel, a newer login) that the
    /// caller did not read is no notice.
    #[test]
    fn unread_cancel_is_no_notice() {
        let (account, mut cmds, notices, n) = stub_account();
        let mut call = Box::pin(account.login_password("user".into(), "pass".into()));
        assert!(poll_once(call.as_mut()).is_pending());
        password_reply(&mut cmds)
            .send(Err(FfiError::Cancelled))
            .unwrap();
        drop(call);
        let got = notices_so_far(&n, &notices);
        assert!(got.is_empty(), "{got:?}");
    }

    #[test]
    fn outcome_nobody_waits_for_becomes_a_notice() {
        let n = Notifier::new().unwrap();
        let shared = AccountShared::new(ServerId("srv".into()), n.handle());
        let (tx, rx) = channel();
        shared.observer.set(Some(Arc::new(Notices(Mutex::new(tx)))));
        let refused = FfiError::Unauthorized {
            rejection: AuthRejection::InvalidCredentials,
        };
        // The caller stopped waiting: Kotlin's cancellation dropped the receiver.
        let (gone, dropped) = oneshot::channel();
        drop(dropped);
        settle(&shared, Some(gone), Err(refused.clone()));
        // A caller still waiting gets the outcome, and no notice is raised.
        let (waiter, waiting) = oneshot::channel();
        settle(&shared, Some(waiter), Ok(LoginOutcome::SignedIn));
        assert_eq!(waiting.blocking_recv().unwrap(), Ok(LoginOutcome::SignedIn));
        // No caller at all (a login that finished without one).
        settle(&shared, None, Ok(LoginOutcome::SignedIn));
        let (done_tx, done) = channel();
        assert!(n.handle().run(move || done_tx.send(()).unwrap()));
        done.recv_timeout(Duration::from_secs(10)).unwrap();
        let notices: Vec<AccountNotice> = rx.try_iter().collect();
        assert_eq!(
            notices,
            [
                AccountNotice::LoginFailed {
                    error: refused.into()
                },
                AccountNotice::LoginProgress {
                    outcome: LoginOutcome::SignedIn
                },
            ]
        );
    }
}
