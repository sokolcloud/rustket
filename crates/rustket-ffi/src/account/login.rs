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
use rustket_core::session::tls_for;
use rustket_core::workspace::ConnectionState;
use tokio::sync::mpsc;

use super::actor::{Actor, Cmd, Done, Reply};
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
}

#[derive(Default)]
pub(super) struct LoginState {
    /// The server's login options; `None` while loading.
    pub(super) meta: Option<LoginMeta>,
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
    two_factor: Option<Round>,
    /// Two-factor rounds built so far.
    rounds: u64,
}

/// Callers whose login or wait for the options ended; they get `Cancelled`
/// once the state that shows it is published ([`Self::cancel`]).
#[must_use]
pub(super) struct Ended {
    waiter: Option<Reply<LoginOutcome>>,
    options: Vec<Reply<LoginOptions>>,
}

impl Ended {
    /// Answers the callers `Cancelled`; call it after `publish_state`.
    pub(super) fn cancel(self) {
        if let Some(w) = self.waiter {
            let _ = w.send(Err(FfiError::Cancelled));
        }
        for w in self.options {
            let _ = w.send(Err(FfiError::Cancelled));
        }
    }
}

impl LoginState {
    /// Forgets the login in progress (its password and its two-factor round
    /// included), keeping the options. Returns its caller, to be answered
    /// `Cancelled` after the publish.
    fn clear(&mut self) -> Ended {
        self.epoch += 1;
        self.request = None;
        self.two_factor = None;
        Ended {
            waiter: self.waiter.take(),
            options: Vec::new(),
        }
    }

    /// The account signs in: the login in progress ends, and so does the
    /// wait for the options. Returns the callers to answer `Cancelled` after
    /// the publish.
    pub(super) fn end_for_sign_in(&mut self) -> Ended {
        let mut ended = self.clear();
        ended.options = std::mem::take(&mut self.options_waiters);
        ended
    }

    /// The account signs out: the login in progress ends; callers waiting
    /// for the options stay, for the fetch the sign-out starts.
    pub(super) fn end_for_sign_out(&mut self) -> Ended {
        self.clear()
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
                let ended = actor.login.clear();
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
        Ok((_, meta)) => {
            let options = LoginOptions::from(&meta);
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
        busy: l.request.is_some(),
        two_factor: l.two_factor.as_ref().map(|r| r.prompt.clone()),
        browser: None,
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
    let client = match tls_for(&session::pins(actor))
        .and_then(|tls| RestClient::new(actor.url.clone(), &tls))
    {
        Ok(c) => c,
        Err(e) => {
            actor.login.options_error = Some(ErrorInfo::from(&e));
            if !actor.login.options_waiters.is_empty() {
                actor.publish_state();
                actor.login.answer_options(|| Err(FfiError::from(&e)));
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
fn login_client(actor: &Actor) -> rocketchat::Result<RestClient> {
    tls_for(&session::pins(actor)).and_then(|tls| RestClient::new(actor.url.clone(), &tls))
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
    // Without the options it is unknown whether the form signs in through
    // LDAP (the desktop shows no form until they are in).
    let Some(ldap) = actor.login.meta.as_ref().map(|m| m.ldap) else {
        if !actor.login.options_loading {
            reload_options(actor);
        }
        let _ = reply.send(Err(FfiError::NotConnected));
        return;
    };
    // A newer login replaces the one in progress.
    let replaced = actor.login.clear();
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
            send_login(actor, client, request, user, None, reply);
            None
        }
        Err(e) => Some((reply, FfiError::from(&e))),
    };
    // The callers see the replaced round gone when they get their answer.
    actor.publish_state();
    replaced.cancel();
    if let Some((reply, e)) = failed {
        let _ = reply.send(Err(e));
    }
}

/// Spawns `request` (with `code`) on `client`; its answer goes through
/// [`login_result`] in the current login epoch.
fn send_login(
    actor: &mut Actor,
    client: RestClient,
    request: LoginRequest,
    user: String,
    code: Option<TwoFactorCode>,
    reply: Reply<LoginOutcome>,
) {
    actor.login.waiter = Some(reply);
    actor.login.request = Some((request.clone(), user));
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
async fn revoke(client: &RestClient, failed: &str) {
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
            if let Done::Login(LoginDone::Result { client, result, .. }) = done
                && result.is_ok()
            {
                revoke(&client, "revoking the login of an ended account failed").await;
            }
        }
    });
}

/// Repeats the round's request with `code`. The round stays until the
/// account signs in, the login is cancelled or replaced.
fn submit_code(actor: &mut Actor, code: &str, reply: Reply<LoginOutcome>) {
    let Some(round) = actor.login.two_factor.as_ref() else {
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
    let (request, user) = (round.request.clone(), round.user.clone());
    let client = match login_client(actor) {
        Ok(c) => c,
        Err(e) => {
            let _ = reply.send(Err(FfiError::from(&e)));
            return;
        }
    };
    send_login(actor, client, request, user, Some(code), reply);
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
    let client = match login_client(actor) {
        Ok(c) => c,
        Err(e) => {
            let _ = reply.send(Err(FfiError::from(&e)));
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
    let waiter = actor.login.waiter.take();
    let request = actor.login.request.take();
    let mut ended = None;
    let outcome = match result {
        Ok(r) => {
            ended = Some(logged_in(actor, client, r));
            Ok(LoginOutcome::SignedIn)
        }
        // A challenge, also one answering a code: a new round.
        Err(RcError::TwoFactorRequired(ch)) => match request {
            Some((request, user)) => {
                let prompt = prompt(&ch, &user);
                actor.login.rounds += 1;
                actor.login.two_factor = Some(Round {
                    seq: actor.login.rounds,
                    prompt: prompt.clone(),
                    request,
                    user,
                    method: match ch.method {
                        rocketchat::TwoFactorMethod::Unknown => rocketchat::TwoFactorMethod::Totp,
                        m => m,
                    },
                });
                Ok(LoginOutcome::TwoFactorRequired { prompt })
            }
            None => Err(FfiError::internal("two-factor challenge without a request")),
        },
        // Any failure keeps a round: the user may try again or cancel.
        Err(e) => Err(FfiError::from(&e)),
    };
    // A caller that gets its answer sees a state at least as new.
    actor.publish_state();
    if let Some(ended) = ended {
        ended.cancel();
    }
    settle(&actor.shared, waiter, outcome);
}

/// Hands `outcome` to the waiting caller; without one, or when the caller
/// stopped waiting (Kotlin cancellation), it becomes a notice.
fn settle(
    shared: &AccountShared,
    waiter: Option<Reply<LoginOutcome>>,
    outcome: Result<LoginOutcome, FfiError>,
) {
    let unclaimed = match waiter {
        Some(w) => w.send(outcome).err(),
        None => Some(outcome),
    };
    if let Some(outcome) = unclaimed {
        shared.notice(match outcome {
            Ok(outcome) => AccountNotice::LoginProgress { outcome },
            Err(e) => AccountNotice::LoginFailed { error: e.into() },
        });
    }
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
        email_or_username: ch
            .email_or_username
            .clone()
            .or_else(|| Some(user.to_owned())),
        code_sent: ch.code_generated == Some(true),
        expires_at_ms: ch.code_expires.map(|d| d.timestamp_millis()),
    }
}

/// A successful login (the desktop's `logged_in`): records the user on the
/// server entry, replaces the workspace, stores the token and starts the
/// session. The token goes only to the secret store. Returns the callers to
/// answer `Cancelled` once the state is published.
fn logged_in(actor: &mut Actor, client: RestClient, r: LoginResult) -> Ended {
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
    /// replaces the old one. A wrong code is `TwoFactorInvalid`.
    ///
    /// These end with no prompt: `NoLoginInProgress` (there was none),
    /// `Cancelled` (`cancel_login`, a new `login_password` or a sign-in from
    /// the stored token ended the round), `AccountStopped`. Every other
    /// error keeps the prompt, so the user may try again (or
    /// `cancel_login`): for example `TwoFactorInvalid`, `RateLimited`,
    /// `Unauthorized`, network and server errors, `InvalidArgument` for an
    /// empty code or while a login request is in flight (`LoginScreen.busy`).
    /// When it resolves, `state()` already shows the outcome, except for
    /// `AccountStopped`; when the caller stopped waiting, the outcome
    /// arrives as a notice (`LoginProgress`, `LoginFailed`).
    pub async fn submit_two_factor_code(&self, code: String) -> Result<LoginOutcome, FfiError> {
        self.ask(|reply| Cmd::Login(LoginCmd::Code { code, reply }))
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
    /// two-factor prompt goes and the password is forgotten. A login request
    /// that succeeds afterwards is signed out again on the server. Does
    /// nothing while signed in; the login options stay.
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
    use std::sync::mpsc::{Sender, channel};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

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
