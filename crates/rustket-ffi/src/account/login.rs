//! Signing in (design 3.2): the password (or LDAP) login, the login options
//! of the signed-out screen, and what a successful login sets up (3.4
//! `logged_in`). Two-factor codes, resending an e-mailed code and cancelling a
//! login are filled by slice S2.

use rocketchat::models::ServerInfo;
use rocketchat::rest::{LdapLogin, LoginRequest, LoginResult};
use rocketchat::session::log_safe;
use rocketchat::{Error as RcError, RestClient, TwoFactorChallenge};
use rustket_core::accounts::account_secret_keys;
use rustket_core::config::TokenKind;
use rustket_core::login::{LoginMeta, fetch_meta};
use rustket_core::secrets::{SecretStore as _, secret_key};
use rustket_core::session::tls_for;
use rustket_core::workspace::ConnectionState;

use super::actor::{Actor, Done, Reply};
use super::session;
use super::{Account, AccountShared};
use crate::dto::account::{
    AccountNotice, AccountPhase, LoginOptions, LoginOutcome, LoginScreen, TwoFactorMethod,
    TwoFactorPrompt,
};
use crate::dto::text::sanitize_bidi;
use crate::error::{ErrorInfo, ErrorKind};
use crate::secrets::Secrets;
use crate::{FfiError, runtime};

/// Login commands. No `Debug`: a password travels in them.
pub(crate) enum LoginCmd {
    Password {
        user: String,
        password: String,
        reply: Reply<LoginOutcome>,
    },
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

/// A two-factor round: the prompt and the request to repeat with the code.
struct Round {
    prompt: TwoFactorPrompt,
    // Repeated with the code by `submit_two_factor_code` (slice S2).
    #[allow(dead_code)]
    request: LoginRequest,
}

#[derive(Default)]
pub(super) struct LoginState {
    /// The server's login options; `None` while loading.
    pub(super) meta: Option<LoginMeta>,
    options_error: Option<ErrorInfo>,
    /// Grows with every fetch of the options; only the newest one counts.
    options_seq: u64,
    /// The newest fetch has not answered yet.
    options_loading: bool,
    /// Grows with every login request; results of older ones are dropped.
    epoch: u64,
    /// The caller of the login in flight.
    waiter: Option<Reply<LoginOutcome>>,
    /// The request in flight and the user name typed.
    request: Option<(LoginRequest, String)>,
    two_factor: Option<Round>,
}

impl LoginState {
    /// Forgets the login in progress (its password included), keeping the
    /// options. A waiting caller gets `Cancelled`.
    fn clear(&mut self) {
        self.epoch += 1;
        if let Some(w) = self.waiter.take() {
            let _ = w.send(Err(FfiError::Cancelled));
        }
        self.request = None;
        self.two_factor = None;
    }
}

pub(super) fn handle(actor: &mut Actor, cmd: LoginCmd) {
    match cmd {
        LoginCmd::Password {
            user,
            password,
            reply,
        } => password_login(actor, user, password, reply),
    }
}

pub(super) fn done(actor: &mut Actor, done: LoginDone) {
    match done {
        LoginDone::Result {
            epoch,
            client,
            result,
        } => login_result(actor, epoch, client, *result),
        LoginDone::Options { epoch, seq, result } => {
            if seq != actor.login.options_seq {
                tracing::debug!(server = %actor.sid, "dropping the login options of an older fetch");
                return;
            }
            actor.login.options_loading = false;
            if epoch != actor.epoch || actor.is_signed_in() {
                return;
            }
            match *result {
                Ok((_, meta)) => {
                    actor.login.meta = Some(meta);
                    actor.login.options_error = None;
                }
                Err(e) => {
                    tracing::debug!(server = %actor.sid, error = %log_safe(&e), "login options unavailable");
                    actor.login.options_error = Some(ErrorInfo::from(&e));
                }
            }
        }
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
        busy: l.waiter.is_some(),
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

/// Fetches the login options (`fetch_meta`) for the signed-out screen. The
/// result of an earlier fetch still running is dropped when it comes.
pub(super) fn reload_options(actor: &mut Actor) {
    actor.login.options_seq += 1;
    actor.login.options_loading = false;
    let tls = match tls_for(&session::pins(actor)) {
        Ok(t) => t,
        Err(e) => {
            actor.login.options_error = Some(ErrorInfo::from(&e));
            return;
        }
    };
    let client = match RestClient::new(actor.url.clone(), &tls) {
        Ok(c) => c,
        Err(e) => {
            actor.login.options_error = Some(ErrorInfo::from(&e));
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
    actor.login.clear();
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
    let client = match tls_for(&session::pins(actor))
        .and_then(|tls| RestClient::new(actor.url.clone(), &tls))
    {
        Ok(c) => c,
        Err(e) => {
            let _ = reply.send(Err(FfiError::from(&e)));
            return;
        }
    };
    actor.login.waiter = Some(reply);
    actor.login.request = Some((request.clone(), user));
    let (tx, epoch) = (actor.done_tx.clone(), actor.login.epoch);
    tokio::spawn(async move {
        let result = Box::new(client.login(&request, None).await);
        let _ = tx.send(Done::Login(LoginDone::Result {
            epoch,
            client,
            result,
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
                if let Err(e) = client.logout().await {
                    tracing::debug!(error = %log_safe(&e), "revoking a superseded login failed");
                }
            });
        }
        return;
    }
    let waiter = actor.login.waiter.take();
    let request = actor.login.request.take();
    let outcome = match result {
        Ok(r) => {
            logged_in(actor, client, r);
            Ok(LoginOutcome::SignedIn)
        }
        Err(RcError::TwoFactorRequired(ch)) => match request {
            Some((request, user)) => {
                let prompt = prompt(&ch, &user);
                actor.login.two_factor = Some(Round {
                    prompt: prompt.clone(),
                    request,
                });
                Ok(LoginOutcome::TwoFactorRequired { prompt })
            }
            None => Err(FfiError::internal("two-factor challenge without a request")),
        },
        Err(e) => Err(FfiError::from(&e)),
    };
    // A caller that gets its answer sees a state at least as new.
    actor.publish_state();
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
/// session. The token goes only to the secret store.
fn logged_in(actor: &mut Actor, client: RestClient, r: LoginResult) {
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
            // account it replaces is not. Purging pending deletions is S6.
            c.clear_secret_deletions(&account_secret_keys(&sid, &uid));
            if let Some(old) = old.filter(|o| *o != uid) {
                c.mark_secret_deletion(&secret_key(&sid, &old));
            }
        })
    });
    if let Some(Err(e)) = edited {
        tracing::warn!(server = %sid, error = %e, "the account was not recorded in the config");
    }
    actor.login.clear();
    actor.reset_workspace();
    actor.credentials = Some(r.credentials());
    actor.rest = Some(client);
    actor.phase = AccountPhase::SignedIn;
    actor.ws.apply_connection(ConnectionState::Connecting);
    if let Some(me) = r.me {
        actor.ws.apply_me(me);
    }
    let secrets = actor.with_app(|app| app.secrets.clone());
    let (tx, epoch) = (actor.done_tx.clone(), actor.epoch);
    let key = secret_key(&sid, &uid);
    let token = r.auth_token;
    tokio::spawn(async move {
        let result = match secrets {
            Some(s) => store_token(&s, key, token).await,
            None => Err("the app is closing".to_owned()),
        };
        let _ = tx.send(Done::Login(LoginDone::TokenStored { epoch, result }));
    });
    session::start(actor);
}

/// Writes the token on a blocking thread (the host store may block).
async fn store_token(
    secrets: &std::sync::Arc<Secrets>,
    key: String,
    token: String,
) -> Result<(), String> {
    secrets.status().await.map_err(|e| e.to_string())?;
    let store = secrets
        .store()
        .ok_or_else(|| "the secret store is not open".to_owned())?;
    tokio::task::spawn_blocking(move || store.set(&key, &token).map_err(|e| log_safe(&e)))
        .await
        .map_err(|_| "storing the token failed".to_owned())?
}

#[uniffi::export]
impl Account {
    /// Answers a two-factor prompt. Not available yet: `Unsupported`.
    pub async fn submit_two_factor_code(&self, code: String) -> Result<LoginOutcome, FfiError> {
        let _ = code;
        runtime::run(async {
            Err(FfiError::Unsupported {
                reason: "two-factor codes are not supported yet".to_owned(),
            })
        })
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
