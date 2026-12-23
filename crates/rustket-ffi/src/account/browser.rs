//! Browser logins (design 3.3): OAuth, SAML, CAS and "sign in with browser",
//! finished by a `rocketchat://` link (`Rustket.handle_url`, `crate::links`)
//! or by polling (SAML, CAS), and the confirmation of the account a link
//! names.
//!
//! The account's pending browser login ([`BrowserLogin`]) lives in its login
//! state; its matching data ([`rustket_core::deeplink::PendingLogin`]) lives
//! in the app's [`crate::links::LinkState`], where `handle_url` decides and
//! claims under one lock. Whatever ends a browser login drops its
//! [`BrowserLogin`], which forgets the shared entry, stops its poll and
//! expiry, revokes a login obtained for a confirmation that was never
//! accepted and tells the host (`BrowserLoginEnded`).

use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use rocketchat::auth::browser_login_url;
use rocketchat::models::User;
use rocketchat::rest::{LoginRequest, LoginResult};
use rocketchat::session::log_safe;
use rocketchat::{Credentials, Error as RcError, RestClient};
use rustket_core::deeplink::{PENDING_TTL, PendingKind, PendingLogin};
use rustket_core::login::{POLL_LIMIT, start_service};
use tokio::sync::{mpsc, watch};
use tokio::task::AbortHandle;

use super::actor::{Actor, Cmd, Done, Reply};
use super::{Account, AccountShared, lifecycle, login};
use crate::dto::account::{
    AccountConfirmation, AccountNotice, BrowserCompletion, BrowserLoginRequest, LoginOutcome,
};
use crate::dto::room_list::AVATAR_PX;
use crate::dto::text::{MAX_ID_LEN, MAX_LABEL, label};
use crate::error::AuthRejection;
use crate::{AppShared, FfiError, runtime};

/// The scheme every browser login returns with: the server hard-codes
/// `rocketchat://auth`.
const CALLBACK_SCHEME: &str = "rocketchat";

/// What a link asks of the pending login it matched (`crate::links`). No
/// `Debug`: credentials travel in it.
pub(crate) enum LinkAction {
    /// A legacy OAuth or SAML return with this login's own token: sign in.
    Login(LoginRequest),
    /// A SAML return with a token the server generated: log in with it,
    /// then ask for confirmation.
    Saml(String),
    /// A Token link: look the account up, then ask for confirmation.
    Token(Credentials),
    /// A second account link: the browser login is cancelled.
    Duplicate,
}

/// Browser-login commands. No `Debug`: credentials travel in them.
pub(crate) enum BrowserCmd {
    Begin {
        service: Option<String>,
        reply: Reply<BrowserLoginRequest>,
    },
    Confirm {
        id: u64,
        accept: bool,
        reply: Reply<LoginOutcome>,
    },
    /// A link `handle_url` matched to pending login `pending` of this account.
    Link {
        pending: u64,
        action: LinkAction,
        reply: Reply<LoginOutcome>,
    },
    /// Feeds a result to the actor (the unit tests).
    #[cfg(test)]
    Inject(Box<BrowserDone>),
    /// The pending browser login reaches its expiry now, without its timer
    /// (the unit tests).
    #[cfg(test)]
    ExpireNow,
    /// The poll of the pending browser login is over, as after a SAML link's
    /// login (the unit tests).
    #[cfg(test)]
    StopPoll,
    /// Whether the pending browser login polls and its poll runs now:
    /// `None` without a poll (the unit tests).
    #[cfg(test)]
    PollRuns(tokio::sync::oneshot::Sender<Option<bool>>),
}

/// Results of spawned browser-login work. No `Debug`: they hold logins.
pub(crate) enum BrowserDone {
    /// The poll of pending login `pending` ended; `client` holds the login
    /// after a success.
    Poll {
        pending: u64,
        client: RestClient,
        request: LoginRequest,
        result: Box<rocketchat::Result<LoginResult>>,
    },
    /// The account a link names was looked up.
    User {
        pending: u64,
        fetch: UserFetch,
        result: Box<rocketchat::Result<User>>,
    },
    /// Pending login `pending` reached [`PENDING_TTL`].
    Expired { pending: u64 },
}

/// A lookup of the account a link names, and what it needs afterwards.
pub(crate) struct UserFetch {
    credentials: Credentials,
    /// Holds `credentials`.
    client: RestClient,
    /// The SAML link's token when the credentials come from our login with
    /// it: that login is revoked unless it is accepted.
    saml: Option<String>,
    waiter: Option<Reply<LoginOutcome>>,
}

/// A login request that answers a SAML link with a server-generated token:
/// its success becomes a confirmation, never a sign-in. No `Debug`.
#[derive(Clone)]
pub(super) struct LinkLogin {
    pub(super) pending: u64,
    credential_token: String,
}

/// An account waiting for the user's confirmation. No `Debug`.
struct Confirmation {
    id: u64,
    /// What the host got for it, and what `LoginScreen.confirmation` shows
    /// while it waits (no credentials in it).
    shown: AccountConfirmation,
    user: User,
    credentials: Credentials,
    /// Holds `credentials`; becomes the account's client when accepted.
    client: RestClient,
    /// The login is ours (SAML): revoked unless accepted.
    obtained: bool,
}

/// The poll of a browser login (SAML, CAS). No `Debug`: the request holds
/// the login's credential token.
struct Poll {
    request: LoginRequest,
    /// The running poll: a value sent wakes it (its next request goes out at
    /// once), dropping it stops it between its requests, never during one
    /// ([`poll`]). `None` while the app is suspended: the poll starts again
    /// on resume.
    run: Option<watch::Sender<()>>,
}

/// The pending browser login of an account. Dropping it ends it.
pub(super) struct BrowserLogin {
    pub(super) id: u64,
    pub(super) completion: BrowserCompletion,
    /// `None` when the login does not poll, or no longer: the poll ended,
    /// or a SAML link's login took over.
    poll: Option<Poll>,
    /// When the pending login expires ([`PENDING_TTL`] after its start, as
    /// its shared entry); its timer is `expiry`.
    expires_at: Instant,
    expiry: Option<AbortHandle>,
    confirmation: Option<Confirmation>,
    app: Weak<AppShared>,
    shared: Arc<AccountShared>,
    /// Ends without `BrowserLoginEnded` (a new browser login replaced it,
    /// or the actor ends).
    silent: bool,
}

impl BrowserLogin {
    /// Forgets the shared entry (no link matches it any more) and stops the
    /// poll and the expiry. Idempotent.
    fn unlink(&mut self) {
        self.stop_poll();
        if let Some(h) = self.expiry.take() {
            h.abort();
        }
        if let Some(app) = self.app.upgrade() {
            app.links.remove(self.id);
        }
    }

    /// Stops the poll for good.
    fn stop_poll(&mut self) {
        self.poll = None;
    }

    /// Stops the poll until [`resume`] starts it again.
    fn pause_poll(&mut self) {
        if let Some(p) = self.poll.as_mut() {
            p.run = None;
        }
    }

    /// The poll was paused by a suspension.
    fn poll_paused(&self) -> bool {
        self.poll.as_ref().is_some_and(|p| p.run.is_none())
    }

    /// The poll sends `request`: the same SAML or CAS credential token.
    fn polls(&self, request: &LoginRequest) -> bool {
        self.poll
            .as_ref()
            .is_some_and(|p| login::same_credential(&p.request, request))
    }

    /// Wakes the running poll; `false` when none runs (paused, or its task
    /// has ended).
    fn wake_poll(&self) -> bool {
        self.poll
            .as_ref()
            .and_then(|p| p.run.as_ref())
            .is_some_and(|run| run.send(()).is_ok())
    }

    /// The actor ends: the browser login ends without `BrowserLoginEnded`
    /// (the supervisor raises it after a panic, once `Failed` is published).
    pub(super) fn mute(&mut self) {
        self.silent = true;
    }
}

/// The confirmation the pending browser login waits for, as the login
/// screen shows it.
pub(super) fn confirmation_shown(b: &BrowserLogin) -> Option<AccountConfirmation> {
    b.confirmation.as_ref().map(|c| c.shown.clone())
}

/// Runs where the browser login ends (also when the actor ends or unwinds:
/// it must not panic).
impl Drop for BrowserLogin {
    fn drop(&mut self) {
        self.unlink();
        if let Some(c) = self.confirmation.take()
            && c.obtained
        {
            revoke_later(c.client);
        }
        if !self.silent {
            self.shared.notice(AccountNotice::BrowserLoginEnded);
        }
    }
}

/// Signs an unused login out again on the server, in the background.
fn revoke_later(client: RestClient) {
    if let Ok(rt) = runtime::runtime() {
        rt.spawn(async move {
            login::revoke(&client, "revoking an unconfirmed login failed").await;
        });
    }
}

pub(super) fn handle(actor: &mut Actor, cmd: BrowserCmd) {
    match cmd {
        BrowserCmd::Begin { service, reply } => begin(actor, service, reply),
        BrowserCmd::Confirm { id, accept, reply } => confirm(actor, id, accept, reply),
        BrowserCmd::Link {
            pending,
            action,
            reply,
        } => {
            if actor.is_signed_in() || current(actor) != Some(pending) {
                // Ended or replaced since `handle_url` decided.
                let _ = reply.send(Err(FfiError::NoLoginInProgress));
                return;
            }
            match action {
                LinkAction::Login(request) => link_login(actor, pending, request, reply),
                LinkAction::Saml(token) => saml_link(actor, pending, token, reply),
                LinkAction::Token(credentials) => token_link(actor, pending, credentials, reply),
                LinkAction::Duplicate => {
                    end(actor, pending);
                    let _ = reply.send(Err(FfiError::Cancelled));
                }
            }
        }
        #[cfg(test)]
        BrowserCmd::Inject(d) => done(actor, *d),
        #[cfg(test)]
        BrowserCmd::ExpireNow => {
            if let Some(b) = actor.login.browser.as_mut() {
                b.expires_at = Instant::now();
            }
        }
        #[cfg(test)]
        BrowserCmd::StopPoll => {
            if let Some(b) = actor.login.browser.as_mut() {
                b.stop_poll();
            }
        }
        #[cfg(test)]
        BrowserCmd::PollRuns(reply) => {
            let runs = actor
                .login
                .browser
                .as_ref()
                .and_then(|b| b.poll.as_ref())
                .map(|p| p.run.is_some());
            let _ = reply.send(runs);
        }
    }
}

pub(super) fn done(actor: &mut Actor, done: BrowserDone) {
    match done {
        BrowserDone::Poll {
            pending,
            client,
            request,
            result,
        } => poll_done(actor, pending, client, request, *result),
        BrowserDone::User {
            pending,
            fetch,
            result,
        } => user_done(actor, pending, fetch, *result),
        BrowserDone::Expired { pending } => {
            if expire(actor, pending) {
                tracing::debug!(server = %actor.sid, "the browser login expired");
            }
        }
    }
}

/// A result that the ended actor never took: a login in it is revoked.
pub(super) async fn revoke_unused(done: BrowserDone) {
    match done {
        BrowserDone::Poll { client, result, .. } if result.is_ok() => {
            login::revoke(&client, "revoking the login of an ended account failed").await;
        }
        BrowserDone::User { fetch, .. } if fetch.saml.is_some() => {
            login::revoke(
                &fetch.client,
                "revoking the login of an ended account failed",
            )
            .await;
        }
        _ => {}
    }
}

/// The id of the account's pending browser login.
fn current(actor: &Actor) -> Option<u64> {
    actor.login.browser.as_ref().map(|b| b.id)
}

/// Ends pending login `pending` if it is the account's: a login request or
/// two-factor round of its SAML link ends with it, and so does the wait of a
/// link for its poll (their callers get `Cancelled`). Publishes;
/// `BrowserLoginEnded` follows.
fn end(actor: &mut Actor, pending: u64) -> bool {
    end_with(actor, pending, None)
}

/// Pending login `pending` reached its expiry: ends as by [`end`]. One that
/// polls (by its `completion`, also when a link took over from the poll:
/// that link's login or confirmation ends here too) fails first as by the
/// poll's own limit: `Timeout`, to a link waiting for the poll or else as
/// the notice `LoginFailed`. One that only a link finishes ends without a
/// failure.
fn expire(actor: &mut Actor, pending: u64) -> bool {
    let polled = actor
        .login
        .browser
        .as_ref()
        .is_some_and(|b| b.completion != BrowserCompletion::DeepLink);
    let failure = polled.then(|| FfiError::from(&RcError::Timeout("browser login")));
    end_with(actor, pending, failure)
}

/// [`end`]; `failure`, if any, is told before `BrowserLoginEnded`: to the
/// link that waits for the poll, or as a notice without one.
fn end_with(actor: &mut Actor, pending: u64, failure: Option<FfiError>) -> bool {
    if current(actor) != Some(pending) {
        return false;
    }
    let Some(mut browser) = actor.login.browser.take() else {
        return false;
    };
    let failure = failure.map(|e| (actor.login.take_poll_waiter(pending), e));
    browser.unlink();
    let ended = (actor.login.serves_link(pending) || actor.login.waits_for_poll(pending))
        .then(|| actor.login.clear());
    actor.publish_state();
    if let Some(ended) = ended {
        ended.cancel();
    }
    if let Some((waiter, e)) = failure {
        login::settle(&actor.shared, waiter, Err(e));
    }
    drop(browser);
    true
}

fn begin(actor: &mut Actor, service: Option<String>, reply: Reply<BrowserLoginRequest>) {
    if actor.is_signed_in() {
        let _ = reply.send(Err(FfiError::invalid_argument("already signed in")));
        return;
    }
    // Its return could not be used: every login request is refused.
    if let Err(e) = actor.check_cleartext() {
        let _ = reply.send(Err(e));
        return;
    }
    let (kind, url, poll) = match service {
        None => (PendingKind::Browser, browser_login_url(&actor.url), None),
        Some(name) => {
            let Some(meta) = actor.login.meta.as_ref() else {
                if !login::options_loading(actor) {
                    login::reload_options(actor);
                }
                let _ = reply.send(Err(FfiError::NotConnected));
                return;
            };
            let Some(config) = meta.services.iter().find(|s| s.service_name() == name) else {
                let _ = reply.send(Err(FfiError::invalid_argument("unknown login service")));
                return;
            };
            match start_service(&actor.url, meta, config) {
                Ok(start) => (start.kind, start.url, start.poll),
                Err(e) => {
                    tracing::debug!(server = %actor.sid, error = %log_safe(&e), "the login service cannot start");
                    let _ = reply.send(Err(FfiError::invalid_argument(
                        "the login service cannot start",
                    )));
                    return;
                }
            }
        }
    };
    let completion = match kind {
        PendingKind::Saml { .. } => BrowserCompletion::DeepLinkOrPolling,
        PendingKind::Cas { .. } => BrowserCompletion::Polling,
        _ => BrowserCompletion::DeepLink,
    };
    let poll = match poll {
        Some(request) => match login::login_client(actor) {
            Ok(client) => Some((client, request)),
            Err(e) => {
                let _ = reply.send(Err(e));
                return;
            }
        },
        None => None,
    };
    let Some(app) = actor.app.upgrade() else {
        let _ = reply.send(Err(FfiError::AccountStopped));
        return;
    };
    // The host opens the new one: no `BrowserLoginEnded` for the old one.
    if let Some(mut old) = actor.login.browser.take() {
        old.silent = true;
    }
    // A browser login ends the login in progress, as a new password login
    // does.
    let replaced = actor.login.clear();
    let pending = PendingLogin::new(actor.sid.clone(), actor.url.clone(), kind);
    let expires_at = pending.started + PENDING_TTL;
    let id = app.links.insert(pending);
    drop(app);
    // While the app is suspended the poll waits for `resume`.
    let suspended = lifecycle::is_suspended(actor);
    let poll = poll.map(|(client, request)| Poll {
        run: (!suspended).then(|| spawn_poll(actor, id, client, request.clone())),
        request,
    });
    let expiry = spawn_expiry(actor, id);
    actor.login.browser = Some(BrowserLogin {
        id,
        completion,
        poll,
        expires_at,
        expiry: Some(expiry),
        confirmation: None,
        app: actor.app.clone(),
        shared: actor.shared.clone(),
        silent: false,
    });
    actor.publish_state();
    replaced.cancel();
    let _ = reply.send(Ok(BrowserLoginRequest {
        url,
        callback_scheme: CALLBACK_SCHEME.to_owned(),
        completion,
    }));
}

/// Polls `request` (SAML, CAS) until the login finishes or `POLL_LIMIT`
/// passes; the result comes back as [`BrowserDone::Poll`]. A value sent on
/// the returned sender wakes it; dropping the sender stops it between two
/// requests: a request in flight always reports, so a login it obtained is
/// used or revoked.
fn spawn_poll(
    actor: &Actor,
    pending: u64,
    client: RestClient,
    request: LoginRequest,
) -> watch::Sender<()> {
    let (stop, stopped) = watch::channel(());
    let tx = actor.done_tx.clone();
    tokio::spawn(async move {
        let Some(result) = poll(&client, &request, stopped).await else {
            return;
        };
        let sent = tx.send(Done::Browser(BrowserDone::Poll {
            pending,
            client,
            request,
            result: Box::new(result),
        }));
        // The actor is gone: nothing uses the login.
        if let Err(mpsc::error::SendError(Done::Browser(BrowserDone::Poll {
            client, result, ..
        }))) = sent
            && result.is_ok()
        {
            login::revoke(&client, "revoking the login of an ended account failed").await;
        }
    });
    stop
}

/// The loop of the core's `rustket_core::login::poll_login`, with its delays
/// (2 s, growing by half up to 10 s) and its limit (`POLL_LIMIT`). That
/// function can only be stopped by dropping it, which may cut a request the
/// server already took: the login it makes would be neither used nor
/// revoked. This one waits for `stop` only while it sleeps: a value sent
/// ends the sleep (the next request goes out at once), and it returns `None`
/// once the sender is dropped.
async fn poll(
    client: &RestClient,
    request: &LoginRequest,
    mut stop: watch::Receiver<()>,
) -> Option<rocketchat::Result<LoginResult>> {
    let started = Instant::now();
    let mut delay = Duration::from_secs(2);
    loop {
        tokio::select! {
            () = tokio::time::sleep(delay) => {}
            woken = stop.changed() => {
                if woken.is_err() {
                    return None;
                }
            }
        }
        // A wake not yet seen still reads as a change after the sender went:
        // a stopped poll sends nothing more.
        if stop.has_changed().is_err() {
            return None;
        }
        let result = client.login(request, None).await;
        // Stopped while the request was on its way: only a login it made is
        // still news (it is used or revoked), a failure or the limit is not.
        let stopped = stop.has_changed().is_err();
        match result {
            Ok(r) => return Some(Ok(r)),
            Err(_) if stopped => return None,
            Err(e @ RcError::TwoFactorRequired(_)) => return Some(Err(e)),
            Err(e) if e.is_certificate_error() => return Some(Err(e)),
            Err(e) => tracing::debug!(error = %log_safe(&e), "login poll: not finished yet"),
        }
        // A wake that came during the request gets its own request first: a
        // link waiting for this poll must not be answered with the limit.
        let woken = matches!(stop.has_changed(), Ok(true));
        if started.elapsed() >= POLL_LIMIT && !woken {
            return Some(Err(RcError::Timeout("browser login")));
        }
        delay = delay.mul_f32(1.5).min(Duration::from_secs(10));
    }
}

fn spawn_expiry(actor: &Actor, pending: u64) -> AbortHandle {
    let tx = actor.done_tx.clone();
    tokio::spawn(async move {
        tokio::time::sleep(PENDING_TTL).await;
        let _ = tx.send(Done::Browser(BrowserDone::Expired { pending }));
    })
    .abort_handle()
}

/// The poll of pending login `pending` ended. Its result goes the way of a
/// login result: a success signs in, a challenge starts a two-factor round
/// that repeats the poll's request, a failure (the time limit included)
/// ends the browser login. The outcome answers a legacy SAML return waiting
/// for the poll ([`link_login`]); without one it is a notice.
/// `BrowserLoginEnded` follows.
fn poll_done(
    actor: &mut Actor,
    pending: u64,
    client: RestClient,
    request: LoginRequest,
    result: rocketchat::Result<LoginResult>,
) {
    if actor.is_signed_in() || current(actor) != Some(pending) {
        let Ok(r) = result else {
            return;
        };
        // A legacy SAML return took the pending login and sent this same
        // request: the server finishes only one of the two (it drops the
        // credential), so this success is that login's result.
        if !actor.is_signed_in()
            && let Some(waiter) = actor.login.take_waiter_of(&request)
        {
            let ended = login::logged_in(actor, client, r);
            actor.publish_state();
            ended.cancel();
            login::settle(&actor.shared, waiter, Ok(LoginOutcome::SignedIn));
            return;
        }
        revoke_later(client);
        return;
    }
    // A SAML link's login (or its two-factor round) finishes this browser
    // login now; only the user's own login comes first: the poll's success
    // or its two-factor challenge (which ends the link's login).
    if actor.login.serves_link(pending)
        && matches!(&result, Err(e) if !matches!(e, RcError::TwoFactorRequired(_)))
    {
        tracing::debug!(server = %actor.sid, "the poll ended while a SAML link's login runs");
        if let Some(b) = actor.login.browser.as_mut() {
            b.stop_poll();
        }
        return;
    }
    let waiter = actor.login.take_poll_waiter(pending);
    let Some(mut browser) = actor.login.browser.take() else {
        return;
    };
    browser.unlink();
    let (outcome, ended) = match result {
        Ok(r) => (
            Ok(LoginOutcome::SignedIn),
            Some(login::logged_in(actor, client, r)),
        ),
        Err(RcError::TwoFactorRequired(ch)) => {
            let ended = actor.login.clear();
            let prompt = login::start_round(actor, &ch, request, String::new(), None);
            (Ok(LoginOutcome::TwoFactorRequired { prompt }), Some(ended))
        }
        Err(e) => {
            tracing::debug!(server = %actor.sid, error = %log_safe(&e), "the browser login poll ended");
            (Err(FfiError::from(&e)), None)
        }
    };
    actor.publish_state();
    if let Some(ended) = ended {
        ended.cancel();
    }
    login::settle(&actor.shared, waiter, outcome);
    drop(browser);
}

/// The app is suspended: the poll of the pending browser login stops
/// between its requests (a login its request in flight makes is used or
/// revoked as always). The pending login stays, with its claim and expiry.
pub(super) fn suspend(actor: &mut Actor) {
    if let Some(b) = actor.login.browser.as_mut() {
        b.pause_poll();
    }
}

/// The app is back: the poll a suspension stopped starts again, with a time
/// limit of its own; the pending login's expiry still ends it. A pending
/// login that expired meanwhile ends instead ([`expire`]). A legacy SAML
/// return waiting for the poll gets its request at once.
pub(super) fn resume(actor: &mut Actor) {
    let Some(b) = actor.login.browser.as_ref().filter(|b| b.poll_paused()) else {
        return;
    };
    let id = b.id;
    if Instant::now() >= b.expires_at {
        if expire(actor, id) {
            tracing::debug!(server = %actor.sid, "the browser login expired while suspended");
        }
        return;
    }
    let client = match login::login_client(actor) {
        Ok(c) => c,
        Err(e) => {
            tracing::debug!(server = %actor.sid, error = %e, "the browser login poll cannot start again");
            let waiter = actor.login.take_poll_waiter(id);
            let Some(mut browser) = actor.login.browser.take() else {
                return;
            };
            browser.unlink();
            actor.publish_state();
            login::settle(&actor.shared, waiter, Err(e));
            drop(browser);
            return;
        }
    };
    let Some(request) = b.poll.as_ref().map(|p| p.request.clone()) else {
        return;
    };
    let run = spawn_poll(actor, id, client, request);
    let waits = actor.login.waits_for_poll(id);
    if let Some(p) = actor.login.browser.as_mut().and_then(|b| b.poll.as_mut()) {
        if waits {
            let _ = run.send(());
        }
        p.run = Some(run);
    }
}

/// A legacy OAuth or SAML return with this login's own token. When it is
/// the request the running poll sends (a legacy SAML return), no second
/// login goes out: the poll is woken and its result answers the link, so
/// the order in which the server answers two identical requests cannot lose
/// the sign-in. Otherwise the pending login ends and the login request runs
/// (its two-factor round repeats it).
fn link_login(actor: &mut Actor, pending: u64, request: LoginRequest, reply: Reply<LoginOutcome>) {
    if actor
        .login
        .browser
        .as_ref()
        .is_some_and(|b| b.polls(&request) && b.wake_poll())
    {
        let replaced = actor.login.clear();
        actor.login.wait_for_poll(pending, reply);
        actor.publish_state();
        replaced.cancel();
        return;
    }
    let Some(mut browser) = actor.login.browser.take() else {
        let _ = reply.send(Err(FfiError::NoLoginInProgress));
        return;
    };
    browser.unlink();
    let client = match login::login_client(actor) {
        Ok(c) => c,
        Err(e) => {
            actor.publish_state();
            let _ = reply.send(Err(e));
            drop(browser);
            return;
        }
    };
    let replaced = actor.login.clear();
    login::send_login(actor, client, request, String::new(), None, reply, None);
    actor.publish_state();
    replaced.cancel();
    drop(browser);
}

/// A SAML return with a token the server generated (Rocket.Chat 8.9.1+):
/// the login with it runs, and its success (also after a two-factor round)
/// becomes a confirmation (`link_signed_in`). The pending login stays: the
/// confirmation is bound to it. Its poll goes on until that login succeeds:
/// a link with a token someone else made cannot stall the user's own login.
fn saml_link(actor: &mut Actor, pending: u64, token: String, reply: Reply<LoginOutcome>) {
    let client = match login::login_client(actor) {
        Ok(c) => c,
        Err(e) => {
            actor.with_app(|app| app.links.release(pending, None, Some(&token)));
            let _ = reply.send(Err(e));
            return;
        }
    };
    let replaced = actor.login.clear();
    let request = LoginRequest::Saml {
        credential_token: token.clone(),
    };
    let link = LinkLogin {
        pending,
        credential_token: token,
    };
    login::send_login(
        actor,
        client,
        request,
        String::new(),
        None,
        reply,
        Some(link),
    );
    actor.publish_state();
    replaced.cancel();
}

/// The login with a SAML link's token failed for now: the link may come
/// again.
pub(super) fn release_saml(actor: &Actor, link: &LinkLogin) {
    actor.with_app(|app| {
        app.links
            .release(link.pending, None, Some(&link.credential_token));
    });
}

/// A Token link: the account it names is looked up with its credentials,
/// without signing in, and becomes a confirmation (`user_done`).
fn token_link(
    actor: &mut Actor,
    pending: u64,
    credentials: Credentials,
    reply: Reply<LoginOutcome>,
) {
    let client = match login::login_client(actor) {
        Ok(c) => c,
        Err(e) => {
            actor.with_app(|app| app.links.release(pending, Some(&credentials), None));
            let _ = reply.send(Err(e));
            return;
        }
    };
    client.set_credentials(Some(credentials.clone()));
    fetch_user(
        actor,
        pending,
        UserFetch {
            credentials,
            client,
            saml: None,
            waiter: Some(reply),
        },
    );
}

fn fetch_user(actor: &Actor, pending: u64, fetch: UserFetch) {
    let tx = actor.done_tx.clone();
    tokio::spawn(async move {
        let result = Box::new(fetch.client.me().await);
        let sent = tx.send(Done::Browser(BrowserDone::User {
            pending,
            fetch,
            result,
        }));
        if let Err(mpsc::error::SendError(Done::Browser(BrowserDone::User { fetch, .. }))) = sent
            && fetch.saml.is_some()
        {
            login::revoke(
                &fetch.client,
                "revoking the login of an ended account failed",
            )
            .await;
        }
    });
}

/// The login with a SAML link's server token succeeded (directly or after
/// its two-factor round). While the pending login that accepted the link is
/// live, the login's account becomes a confirmation; otherwise the login is
/// revoked. `None` when the account is still being looked up (the waiter
/// went with the lookup).
pub(super) fn link_signed_in(
    actor: &mut Actor,
    link: LinkLogin,
    client: RestClient,
    r: LoginResult,
    waiter: &mut Option<Reply<LoginOutcome>>,
) -> Option<Result<LoginOutcome, FfiError>> {
    let live = current(actor) == Some(link.pending)
        && actor
            .with_app(|app| {
                app.links
                    .saml_claim_live(link.pending, &link.credential_token, Instant::now())
            })
            .unwrap_or(false);
    if !live {
        tracing::debug!(server = %actor.sid, "a SAML link login finished without its pending login");
        revoke_later(client);
        return Some(Err(FfiError::Cancelled));
    }
    // The round, if any, is answered; the confirmation is this browser
    // login's way to finish now.
    actor.login.end_round();
    if let Some(b) = actor.login.browser.as_mut() {
        b.stop_poll();
    }
    let credentials = r.credentials();
    actor.with_app(|app| app.links.claim_token(link.pending, &credentials));
    match r.me {
        Some(user) if user.id == credentials.user_id => {
            Some(Ok(confirmation(actor, user, credentials, client, true)))
        }
        _ => {
            fetch_user(
                actor,
                link.pending,
                UserFetch {
                    credentials,
                    client,
                    saml: Some(link.credential_token),
                    waiter: waiter.take(),
                },
            );
            None
        }
    }
}

/// The account a link names was looked up: a confirmation, while the
/// pending login that accepted exactly these credentials is live. A
/// transient failure releases the claim, so that the link can come again.
/// Any other failure, and an account other than the one the link names,
/// ends the browser login: it could not finish any more (the link used up
/// its one account link), so the state shows it gone before the caller gets
/// the error, and `BrowserLoginEnded` follows. A login obtained for the
/// lookup (a SAML link's) is revoked.
fn user_done(actor: &mut Actor, pending: u64, fetch: UserFetch, result: rocketchat::Result<User>) {
    let UserFetch {
        credentials,
        client,
        saml,
        waiter,
    } = fetch;
    let live = !actor.is_signed_in()
        && current(actor) == Some(pending)
        && actor
            .with_app(|app| {
                app.links
                    .token_claim_live(pending, &credentials, Instant::now())
            })
            .unwrap_or(false);
    if !live {
        tracing::debug!(server = %actor.sid, "a link's account arrived without its pending login");
        if saml.is_some() {
            revoke_later(client);
        }
        login::settle(&actor.shared, waiter, Err(FfiError::Cancelled));
        return;
    }
    let error = match result {
        Ok(user) if user.id == credentials.user_id => {
            let outcome = confirmation(actor, user, credentials, client, saml.is_some());
            actor.publish_state();
            login::settle(&actor.shared, waiter, Ok(outcome));
            return;
        }
        Ok(_) => {
            tracing::debug!(server = %actor.sid, "a link's account is another user");
            FfiError::Unauthorized {
                rejection: AuthRejection::InvalidCredentials,
            }
        }
        Err(e) => {
            tracing::debug!(server = %actor.sid, error = %log_safe(&e), "looking up a link's account failed");
            if lookup_may_pass(&e) {
                if saml.is_some() {
                    revoke_later(client);
                }
                actor.with_app(|app| {
                    app.links
                        .release(pending, Some(&credentials), saml.as_deref());
                });
                actor.publish_state();
                login::settle(&actor.shared, waiter, Err(FfiError::from(&e)));
                return;
            }
            FfiError::from(&e)
        }
    };
    if saml.is_some() {
        revoke_later(client);
    }
    // `live` saw it: always there.
    let Some(mut browser) = actor.login.browser.take() else {
        login::settle(&actor.shared, waiter, Err(error));
        return;
    };
    browser.unlink();
    // As `end`: whatever else waits on this browser login ends with it.
    // Nothing does today: a legacy return that would wait for the poll
    // takes the pending login out of the links first (the lookup then ends
    // `Cancelled` above), and a second SAML link while this one's claim
    // holds is a duplicate. Kept so that a new waiter cannot be dropped.
    let ended = (actor.login.serves_link(pending) || actor.login.waits_for_poll(pending))
        .then(|| actor.login.clear());
    actor.publish_state();
    if let Some(ended) = ended {
        ended.cancel();
    }
    login::settle(&actor.shared, waiter, Err(error));
    drop(browser);
}

/// Whether a failed lookup of a link's account may pass, so that the link
/// may be handled again: the core's transient errors (`is_transient`: a
/// timeout, a connection that failed, rate limits, a server error), and a
/// response broken off while its body was read (a network change halfway),
/// which the core does not count. Anything else ends the browser login.
fn lookup_may_pass(e: &RcError) -> bool {
    e.is_transient() || matches!(e, RcError::Http(h) if h.is_body() || h.is_decode())
}

/// Records the confirmation of `user` on the pending login (the login
/// screen shows it from the next publish on) and returns it for the host.
fn confirmation(
    actor: &mut Actor,
    user: User,
    credentials: Credentials,
    client: RestClient,
    obtained: bool,
) -> LoginOutcome {
    let id = actor
        .with_app(|app| app.links.next_id())
        .unwrap_or_default();
    let shown = |s: &Option<String>| s.as_deref().map(|s| label(s, MAX_LABEL));
    let dto = AccountConfirmation {
        id,
        server_id: actor.sid.as_str().to_owned(),
        username: shown(&user.username),
        name: shown(&user.name),
        // A user name too long for an address is not used in one.
        avatar_url: user
            .username
            .as_deref()
            .filter(|u| u.len() <= MAX_ID_LEN)
            .map(|u| actor.url.avatar_user(u, Some(AVATAR_PX))),
    };
    if let Some(b) = actor.login.browser.as_mut() {
        // One link per pending login: an earlier confirmation is replaced
        // (and its login revoked).
        if let Some(old) = b.confirmation.replace(Confirmation {
            id,
            shown: dto.clone(),
            user,
            credentials,
            client,
            obtained,
        }) && old.obtained
        {
            revoke_later(old.client);
        }
    }
    LoginOutcome::ConfirmAccount { confirmation: dto }
}

/// The user's answer to confirmation `id`. A refusal ends the browser login
/// (a login obtained for it is revoked) and answers `Cancelled`; an
/// acceptance checks the claim again and signs in.
fn confirm(actor: &mut Actor, id: u64, accept: bool, reply: Reply<LoginOutcome>) {
    let found = !actor.is_signed_in()
        && actor
            .login
            .browser
            .as_ref()
            .and_then(|b| b.confirmation.as_ref())
            .is_some_and(|c| c.id == id);
    let Some(mut browser) = found.then(|| actor.login.browser.take()).flatten() else {
        let _ = reply.send(Err(FfiError::NoLoginInProgress));
        return;
    };
    // The claim is checked and the pending login taken out at once: a
    // duplicate link either finds nothing or has already ended this.
    let live = accept
        && browser.confirmation.as_ref().is_some_and(|c| {
            actor
                .with_app(|app| {
                    app.links
                        .take_claimed(browser.id, &c.credentials, Instant::now())
                })
                .unwrap_or(false)
        });
    browser.unlink();
    let confirmed = if live {
        browser.confirmation.take()
    } else {
        None
    };
    let Some(c) = confirmed else {
        actor.publish_state();
        let _ = reply.send(Err(if accept {
            FfiError::NoLoginInProgress
        } else {
            FfiError::Cancelled
        }));
        drop(browser);
        return;
    };
    let r = LoginResult {
        user_id: c.credentials.user_id,
        auth_token: c.credentials.auth_token,
        me: Some(c.user),
    };
    let ended = login::logged_in(actor, c.client, r);
    actor.publish_state();
    ended.cancel();
    let _ = reply.send(Ok(LoginOutcome::SignedIn));
    drop(browser);
}

#[uniffi::export]
impl Account {
    /// Starts a browser login and returns what to open. `service`: the
    /// `name` of one of `LoginScreen.options.services` (OAuth, SAML, CAS);
    /// `None` signs in through the server's web app by any method it offers
    /// ("sign in with browser").
    ///
    /// Open `url` in an authentication session with `callback_scheme`
    /// (`rocketchat`) and pass the URL it returns with to
    /// `Rustket.handle_url`; `completion` says whether the facade also
    /// polls. While pending, `LoginScreen.browser` shows it; it ends when
    /// the login finishes or fails (also when the account a link names
    /// cannot be looked up for a reason that is not transient, or is
    /// another user: see `Rustket.handle_url`), on `cancel_login`, on a
    /// sign-in by any other path and when it expires, each time with the
    /// notice `BrowserLoginEnded` (close the sheet then). A login that
    /// returns by a link (`completion` is `DeepLink`) expires after 15
    /// minutes, with `BrowserLoginEnded` alone. A polled login (SAML, CAS) ends after
    /// 5 minutes of polling with `LoginFailed` (`Timeout`), unless a link
    /// took over first; when it reaches the 15 minutes instead (its poll
    /// paused by a suspension, or a link's login or confirmation left
    /// open), it ends with `LoginFailed` (`Timeout`) too. A polled login
    /// that finishes reports its outcome as a notice (`LoginProgress`,
    /// `LoginFailed`). The `LoginFailed` of the poll and of the expiry comes
    /// before `BrowserLoginEnded`; a legacy SAML return waiting for the poll
    /// gets the error as its answer instead. The outcome of a link whose
    /// caller stopped waiting may arrive as a notice after
    /// `BrowserLoginEnded`.
    ///
    /// While the app is suspended (`Rustket.suspend`) the poll pauses; the
    /// pending login stays and its links are handled as at any time.
    /// `Rustket.resume` starts the poll again, with 5 more minutes of
    /// polling, unless the pending login expired meanwhile (it then ends:
    /// a polled one with `LoginFailed` (`Timeout`), then
    /// `BrowserLoginEnded`). A login started while suspended polls
    /// from the resume on.
    ///
    /// SAML on Rocket.Chat 8.9.1: the server stores the login under a token
    /// it makes itself, so the poll cannot succeed. Only a server with the
    /// setting `Accounts_OAuth_Use_Modern_Flow` on (it is off by default)
    /// hands that token back: its web page at the end of the login (on the
    /// server's `Site_Url`) then opens a `rocketchat://auth` link that names
    /// only that page's origin. The link completes the login through
    /// `Rustket.handle_url` (after `ConfirmAccount`) for an account whose
    /// address is that `Site_Url`, at the root of its host; for any other
    /// address the link is `Ignored` and the login ends after the 5 minutes
    /// of polling with `LoginFailed` (`Timeout`). The server keeps its
    /// token for 60 seconds: pass the link on at once. With the setting off
    /// no link comes (seen live); by the server's source that page signs
    /// the browser itself into the web app instead.
    /// `LoginService.offer_browser_continue` marks such a service
    /// beforehand; start it all the same (a server older than 8.9.1 may
    /// finish it by the poll; not known). While it is pending and
    /// `LoginScreen.browser` is `DeepLinkOrPolling` (on a phone, typically
    /// once the authentication session has closed without a link: keep the
    /// login then, do not call `cancel_login`), offer "Continue from
    /// browser", as the desktop app does: `begin_browser_login(None)`
    /// replaces the pending login (without `BrowserLoginEnded`) and returns
    /// the server's web app (`/home?loginClient=desktop`, completion
    /// `DeepLink`) to open as for any browser login. By the server's source
    /// the web app, signed in there by the SAML login, passes that session
    /// on as a Token link (`ConfirmAccount`), whatever the setting; this
    /// works only for an account whose address is the server's `Site_Url`,
    /// at the root of its host (elsewhere the browser holds no such session
    /// or the link is `Ignored`). A continued login that brings no link stays pending
    /// until `cancel_login` or its 15-minute expiry (`BrowserLoginEnded`
    /// only): cancel it and offer the SAML login again. Not verified in a
    /// mobile authentication session: it needs the SAML login's session and
    /// the continued one to share the browser's web-app session (on iOS
    /// neither may be ephemeral). A login nobody continues ends after the 5
    /// minutes of polling with `LoginFailed` (`Timeout`).
    ///
    /// OAuth with `Accounts_OAuth_Use_Modern_Flow` on (and always from
    /// Rocket.Chat 9.0, which removed the legacy flow: PR #42369, see
    /// `docs/protocol.md`): `url` is the server's
    /// `/oauth/<service>?loginClient=desktop`, and the login ends on the
    /// server's web page, whose script redeems a one-time code (valid 60
    /// seconds) for a new login token and opens a Token link:
    /// `Rustket.handle_url` answers `ConfirmAccount`. The server's session
    /// cookie of this flow is `Secure` in production mode, which the
    /// released server images run, so it needs HTTPS. The identity provider
    /// returns to the server's `Site_Url` and the flow's last page is `/home`
    /// on its origin: the account's address must be that `Site_Url`, at the
    /// root of its host (the link names only the page's origin, and
    /// `handle_url` compares the path too). Otherwise the login ends on the
    /// server's login page, on a page outside a server under a sub-path, or
    /// with a link that is `Ignored`, and the login expires after 15
    /// minutes. A custom service in `popup` style starts in the server's
    /// web app instead (`/home?loginClient=desktop`, as with `None`), where
    /// the user presses the service's button.
    ///
    /// Starting one ends the login in progress of this account (its caller
    /// gets `Cancelled`, a two-factor prompt goes) and replaces an earlier
    /// browser login, without `BrowserLoginEnded` for it. Errors:
    /// `InvalidArgument` when signed in, for an unknown service or one that
    /// cannot start (a CAS service without a login URL, an OAuth service
    /// without a client id); `NotConnected` while the login options for a
    /// named service are not loaded (they are fetched: retry after
    /// `reload_login_options`). When it returns, `state()` already shows
    /// the pending login.
    pub async fn begin_browser_login(
        &self,
        service: Option<String>,
    ) -> Result<BrowserLoginRequest, FfiError> {
        self.ask(|reply| Cmd::Browser(BrowserCmd::Begin { service, reply }))
            .await
    }

    /// Answers a confirmation (`LoginOutcome.ConfirmAccount`,
    /// `LinkOutcome.ConfirmAccount`, or the same record in
    /// `LoginScreen.confirmation`): `accept` signs in as that account
    /// (`SignedIn`; `state()` shows it when this returns). Show the account
    /// for a moment before the accept button works: a link can come from
    /// anyone.
    ///
    /// A refusal fails with `Cancelled`: the account stays signed out, the
    /// browser login ends (`BrowserLoginEnded`) and a login obtained for the
    /// confirmation (a SAML link's) is signed out on the server; the token a
    /// Token link carries is not, it stays valid until the server's expiry.
    /// `NoLoginInProgress` for an unknown, answered or expired confirmation
    /// (it lasts as long as its browser login), also when the browser login
    /// ended meanwhile (`begin_browser_login` says what ends it; a link
    /// whose account cannot be looked up ends it before any confirmation
    /// exists, see `Rustket.handle_url`).
    pub async fn confirm_account(
        &self,
        confirmation_id: u64,
        accept: bool,
    ) -> Result<LoginOutcome, FfiError> {
        self.ask(|reply| {
            Cmd::Browser(BrowserCmd::Confirm {
                id: confirmation_id,
                accept,
                reply,
            })
        })
        .await
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::io::{Read as _, Write as _};
    use std::sync::Mutex;
    use std::sync::mpsc::{Receiver, Sender, channel};
    use std::time::Duration;

    use rocketchat::ServerUrl;
    use rustket_core::ServerId;
    use rustket_core::config::ServerEntry;
    use rustket_core::login::LoginMeta;
    use serde_json::json;
    use tokio::sync::oneshot;

    use super::*;
    use crate::account::AccountObserver;
    use crate::account::restore::StartMode;
    use crate::dto::account::{AccountPhase, AccountSnapshot, LinkOutcome};
    use crate::dto::room_list::RoomListSnapshot;
    use crate::error::ErrorKind;
    use crate::{HostDirs, Rustket};

    const WAIT: Duration = Duration::from_secs(10);

    struct Notices(Mutex<Sender<AccountNotice>>);

    impl AccountObserver for Notices {
        fn on_state(&self, _: AccountSnapshot) -> Result<(), FfiError> {
            Ok(())
        }
        fn on_room_list(&self, _: RoomListSnapshot) -> Result<(), FfiError> {
            Ok(())
        }
        fn on_notice(&self, notice: AccountNotice) -> Result<(), FfiError> {
            let _ = self.0.lock().unwrap().send(notice);
            Ok(())
        }
    }

    fn dirs() -> HostDirs {
        let base = crate::test_dirs::base("browser");
        let dir = |n: &str| base.join(n).to_string_lossy().into_owned();
        HostDirs {
            config_dir: dir("config"),
            data_dir: dir("data"),
            cache_dir: dir("cache"),
        }
    }

    /// A signed-out account whose server accepts connections and never
    /// answers (unless the test reads them), with a SAML and a CAS service,
    /// and the notices of its observer.
    struct Setup {
        _rk: Arc<Rustket>,
        app: Arc<AppShared>,
        account: Arc<Account>,
        url: String,
        listener: std::net::TcpListener,
        notices: Receiver<AccountNotice>,
    }

    fn setup() -> Setup {
        let rk = Rustket::with_memory_secrets(dirs()).unwrap();
        let app = rk.shared.clone();
        let rt = runtime::runtime().unwrap();
        rt.block_on(app.config.load()).unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let sid = app
            .config
            .edit(|c| c.add_server(ServerEntry::new(url.clone(), "Chat")))
            .unwrap();
        let service = |v| serde_json::from_value(v).unwrap();
        let meta = LoginMeta {
            services: vec![
                service(json!({"service": "saml", "clientConfig": {"provider": "p"}})),
                service(json!({"service": "cas", "login_url": "https://cas.example.com/login"})),
            ],
            ..LoginMeta::default()
        };
        let account = app
            .spawn_account(
                sid,
                StartMode::SignedOut {
                    meta,
                    version: None,
                },
            )
            .unwrap();
        let (tx, notices) = channel();
        account.set_observer(Some(Arc::new(Notices(Mutex::new(tx)))));
        Setup {
            _rk: rk,
            app,
            account,
            url,
            listener,
            notices,
        }
    }

    /// Runs `fut` on the runtime from a thread of its own; fails instead of
    /// hanging.
    fn on_runtime<T: Send + 'static>(
        fut: impl std::future::Future<Output = T> + Send + 'static,
    ) -> T {
        let (tx, rx) = channel();
        let thread = std::thread::spawn(move || {
            let _ = tx.send(runtime::runtime().unwrap().block_on(fut));
        });
        let out = rx.recv_timeout(WAIT).expect("the call hangs");
        thread.join().unwrap();
        out
    }

    /// The answer `rx` gets; fails instead of hanging.
    fn answer(
        rx: oneshot::Receiver<Result<LoginOutcome, FfiError>>,
    ) -> Result<LoginOutcome, FfiError> {
        runtime::runtime()
            .unwrap()
            .block_on(async { tokio::time::timeout(WAIT, rx).await })
            .expect("no answer")
            .expect("the reply was dropped")
    }

    fn user(v: serde_json::Value) -> Box<rocketchat::Result<User>> {
        Box::new(Ok(serde_json::from_value(v).unwrap()))
    }

    impl Setup {
        fn sid(&self) -> ServerId {
            self.account.server_id.clone()
        }

        fn begin(&self, service: Option<&str>) -> BrowserLoginRequest {
            let (a, s) = (self.account.clone(), service.map(str::to_owned));
            on_runtime(async move { a.begin_browser_login(s).await }).unwrap()
        }

        fn confirm(&self, id: u64, accept: bool) -> Result<LoginOutcome, FfiError> {
            let a = self.account.clone();
            on_runtime(async move { a.confirm_account(id, accept).await })
        }

        fn pending(&self) -> u64 {
            let ids = self.app.links.ids_of(&self.sid());
            assert_eq!(ids.len(), 1, "{ids:?}");
            ids[0]
        }

        fn inject(&self, done: BrowserDone) {
            self.account
                .send(Cmd::Browser(BrowserCmd::Inject(Box::new(done))))
                .unwrap();
        }

        /// A client for the account's server holding `credentials`.
        fn client(&self, credentials: Option<&Credentials>) -> RestClient {
            let client = RestClient::new(
                ServerUrl::parse(&self.url).unwrap(),
                &rustket_core::session::tls_for(&[]).unwrap(),
            )
            .unwrap();
            client.set_credentials(credentials.cloned());
            client
        }

        /// The next notices, until `last` (inclusive).
        fn notices_until(&self, last: &AccountNotice) -> Vec<AccountNotice> {
            let mut seen = Vec::new();
            loop {
                let n = self.notices.recv_timeout(WAIT).expect("no such notice");
                let done = n == *last;
                seen.push(n);
                if done {
                    return seen;
                }
            }
        }

        /// A new browser login is cancelled: its end is the next notice, so
        /// nothing else was told before it.
        fn cancelled_silently(&self) {
            self.begin(None);
            self.account.cancel_login();
            assert_eq!(
                self.notices_until(&AccountNotice::BrowserLoginEnded),
                [AccountNotice::BrowserLoginEnded]
            );
        }

        /// The next notices are those of a polled login that expired.
        fn told_expired(&self) {
            assert_eq!(
                self.notices_until(&AccountNotice::BrowserLoginEnded),
                [
                    AccountNotice::LoginFailed {
                        error: (&timed_out()).into()
                    },
                    AccountNotice::BrowserLoginEnded
                ]
            );
        }

        fn browser_shown(&self) -> Option<BrowserCompletion> {
            self.account.state().login.and_then(|l| l.browser)
        }

        fn confirmation_shown(&self) -> Option<AccountConfirmation> {
            self.account.state().login.and_then(|l| l.confirmation)
        }

        /// `handle_url`'s decision for a Token link of `uid` and `token`
        /// (not routed to the actor).
        fn decide_token(&self, uid: &str, token: &str) -> crate::links::Claimed {
            let link = rocketchat::auth::parse_deep_link(&format!(
                "rocketchat://auth?host={}&userId={uid}&token={token}",
                self.url
            ))
            .unwrap();
            let servers = vec![(self.sid(), ServerUrl::parse(&self.url).unwrap())];
            self.app.links.decide(&link, &servers, Instant::now())
        }

        /// The lookup of a Token link's account answers `result`; returns
        /// what the link's caller gets.
        fn token_user(
            &self,
            pending: u64,
            credentials: &Credentials,
            result: Box<rocketchat::Result<User>>,
        ) -> Result<LoginOutcome, FfiError> {
            let (reply, rx) = oneshot::channel();
            self.inject(BrowserDone::User {
                pending,
                fetch: UserFetch {
                    credentials: credentials.clone(),
                    client: self.client(Some(credentials)),
                    saml: None,
                    waiter: Some(reply),
                },
                result,
            });
            answer(rx)
        }
    }

    /// A `handle_url` call running on a thread of its own.
    struct Linked {
        rx: Receiver<Result<LinkOutcome, FfiError>>,
        thread: std::thread::JoinHandle<()>,
    }

    impl Linked {
        /// What the link's caller got; fails instead of hanging.
        fn outcome(self) -> Result<LinkOutcome, FfiError> {
            let out = self.rx.recv_timeout(WAIT).expect("the link hangs");
            self.thread.join().unwrap();
            out
        }
    }

    impl Setup {
        /// `Rustket.handle_url(url)`, without waiting for it.
        fn link(&self, url: String) -> Linked {
            let (tx, rx) = channel();
            let rk = self._rk.clone();
            let thread = std::thread::spawn(move || {
                let _ = tx.send(runtime::runtime().unwrap().block_on(rk.handle_url(url)));
            });
            Linked { rx, thread }
        }

        /// A SAML link of the account's server with `token`.
        fn saml_link(&self, token: &str) -> String {
            format!(
                "rocketchat://auth?host={}&type=saml&credentialToken={token}",
                self.url
            )
        }

        /// Whether the pending browser login's poll runs (`None`: no poll);
        /// the actor took every command sent before.
        fn poll_runs(&self) -> Option<bool> {
            let (reply, rx) = oneshot::channel();
            self.account
                .send(Cmd::Browser(BrowserCmd::PollRuns(reply)))
                .unwrap();
            runtime::runtime()
                .unwrap()
                .block_on(async { tokio::time::timeout(WAIT, rx).await })
                .expect("no answer")
                .unwrap()
        }

        fn suspend(&self) {
            let rk = self._rk.clone();
            on_runtime(async move { rk.suspend().await }).unwrap();
        }

        /// Waits until the login screen shows a request in flight.
        fn wait_busy(&self) {
            let deadline = std::time::Instant::now() + WAIT;
            while !self.account.state().login.is_some_and(|l| l.busy) {
                assert!(std::time::Instant::now() < deadline, "never busy");
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }

    /// The credential token of a SAML login URL.
    fn saml_token(req: &BrowserLoginRequest) -> String {
        let url = url::Url::parse(&req.url).unwrap();
        url.path_segments().unwrap().next_back().unwrap().to_owned()
    }

    fn timed_out() -> FfiError {
        FfiError::from(&RcError::Timeout("browser login"))
    }

    /// A poll stopped while its request is on the way reports nothing but a
    /// login: a challenge that comes back (or a failure, or the time limit)
    /// is no news once the browser login it polled for is over.
    #[test]
    fn stopped_poll_reports_only_a_login() {
        if crate::tests::proxied() {
            return;
        }
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let client = RestClient::new(
            ServerUrl::parse(&url).unwrap(),
            &rustket_core::session::tls_for(&[]).unwrap(),
        )
        .unwrap();
        let request = LoginRequest::Saml {
            credential_token: "t".into(),
        };
        let (stop, stopped) = watch::channel(());
        let (entered_tx, entered) = channel();
        let (release, released) = channel::<()>();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut head = Vec::new();
            let mut buf = [0u8; 1024];
            while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = stream.read(&mut buf).unwrap();
                if n == 0 {
                    break;
                }
                head.extend_from_slice(&buf[..n]);
            }
            entered_tx.send(()).unwrap();
            let _ = released.recv_timeout(WAIT);
            let body =
                include_str!("../../../rocketchat/tests/fixtures/login_totp_required_email.json");
            let _ = write!(
                stream,
                "HTTP/1.1 401 Unauthorized\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
        });
        let (tx, rx) = channel();
        runtime::runtime().unwrap().spawn(async move {
            let out = poll(&client, &request, stopped).await;
            let _ = tx.send(out.map(|r| r.is_ok()));
        });
        // The first request leaves after the poll's first wait.
        entered.recv_timeout(WAIT).expect("the poll's request");
        drop(stop);
        release.send(()).unwrap();
        let out = rx.recv_timeout(WAIT).expect("the poll's answer");
        assert_eq!(out, None, "a challenge after the stop was reported");
    }

    /// The poll gave up after its time limit: the browser login ends, the
    /// failure and `BrowserLoginEnded` are raised, in that order. A
    /// certificate failure of a CAS poll ends it the same way.
    #[test]
    fn poll_time_limit_and_failure_end_the_browser_login() {
        let s = setup();
        let req = s.begin(Some("saml"));
        assert_eq!(req.completion, BrowserCompletion::DeepLinkOrPolling);
        assert_eq!(
            s.browser_shown(),
            Some(BrowserCompletion::DeepLinkOrPolling)
        );
        let pending = s.pending();
        let request = LoginRequest::Saml {
            credential_token: "t".into(),
        };
        s.inject(BrowserDone::Poll {
            pending,
            client: s.client(None),
            request: request.clone(),
            result: Box::new(Err(RcError::Timeout("browser login"))),
        });
        assert_eq!(
            s.notices_until(&AccountNotice::BrowserLoginEnded),
            [
                AccountNotice::LoginFailed {
                    error: (&timed_out()).into()
                },
                AccountNotice::BrowserLoginEnded
            ]
        );
        assert_eq!(s.browser_shown(), None);
        assert!(s.app.links.ids_of(&s.sid()).is_empty());
        // A late poll result of that login changes nothing.
        s.inject(BrowserDone::Poll {
            pending,
            client: s.client(None),
            request,
            result: Box::new(Err(RcError::Timeout("browser login"))),
        });

        let req = s.begin(Some("cas"));
        assert_eq!(req.completion, BrowserCompletion::Polling);
        s.inject(BrowserDone::Poll {
            pending: s.pending(),
            client: s.client(None),
            request: LoginRequest::Cas {
                credential_token: "t".into(),
            },
            result: Box::new(Err(RcError::Certificate {
                host: Some("cas.example.com".into()),
                reason: "untrusted".into(),
            })),
        });
        let notices = s.notices_until(&AccountNotice::BrowserLoginEnded);
        assert!(
            matches!(&notices[..], [AccountNotice::LoginFailed { error }, AccountNotice::BrowserLoginEnded]
                if matches!(error.kind, ErrorKind::Certificate { .. })),
            "{notices:?}"
        );
        assert_eq!(s.browser_shown(), None);
        assert!(
            s.notices.try_recv().is_err(),
            "the late result was reported"
        );
    }

    /// The account a Token link names becomes a confirmation; when the
    /// pending login expires, the confirmation expires with it.
    #[test]
    fn expiry_ends_the_pending_login_and_its_confirmation() {
        let s = setup();
        s.begin(None);
        let pending = s.pending();
        let link = rocketchat::auth::parse_deep_link(&format!(
            "rocketchat://auth?host={}&userId=u1&token=tok",
            s.url
        ))
        .unwrap();
        let servers = vec![(s.sid(), ServerUrl::parse(&s.url).unwrap())];
        let claimed = s.app.links.decide(&link, &servers, Instant::now());
        assert_eq!(claimed.pending, Some(pending));
        let credentials = Credentials::new("u1", "tok");
        let (reply, rx) = oneshot::channel();
        s.inject(BrowserDone::User {
            pending,
            fetch: UserFetch {
                credentials: credentials.clone(),
                client: s.client(Some(&credentials)),
                saml: None,
                waiter: Some(reply),
            },
            result: Box::new(Ok(serde_json::from_value(
                json!({"_id": "u1", "username": "ann", "name": "Ann \u{202E}A"}),
            )
            .unwrap())),
        });
        let Ok(LoginOutcome::ConfirmAccount { confirmation }) = answer(rx) else {
            panic!("no confirmation");
        };
        assert_eq!(confirmation.username.as_deref(), Some("ann"));
        assert_eq!(confirmation.name.as_deref(), Some("Ann A"));
        assert_eq!(
            confirmation.avatar_url,
            Some(format!("{}/avatar/ann?size={AVATAR_PX}", s.url))
        );
        assert_eq!(s.confirmation_shown(), Some(confirmation.clone()));

        s.inject(BrowserDone::Expired { pending });
        assert_eq!(
            s.notices_until(&AccountNotice::BrowserLoginEnded),
            [AccountNotice::BrowserLoginEnded]
        );
        assert_eq!(s.browser_shown(), None);
        assert_eq!(s.confirmation_shown(), None);
        assert_eq!(
            s.confirm(confirmation.id, true),
            Err(FfiError::NoLoginInProgress)
        );
        assert!(!s.account.shared.is_signed_in());
    }

    /// A login obtained for a SAML confirmation is revoked when the pending
    /// login expires unanswered; the login polled before its link came, so
    /// the expiry is told.
    #[test]
    fn expired_saml_confirmation_revokes_its_login() {
        if crate::tests::proxied() {
            return;
        }
        let s = setup();
        s.begin(Some("saml"));
        let pending = s.pending();
        let link = rocketchat::auth::parse_deep_link(&format!(
            "rocketchat://auth?host={}&type=saml&credentialToken=srv",
            s.url
        ))
        .unwrap();
        let servers = vec![(s.sid(), ServerUrl::parse(&s.url).unwrap())];
        assert_eq!(
            s.app.links.decide(&link, &servers, Instant::now()).pending,
            Some(pending)
        );
        let credentials = Credentials::new("u1", "saml-login-token");
        s.app.links.claim_token(pending, &credentials);
        let (reply, rx) = oneshot::channel();
        s.inject(BrowserDone::User {
            pending,
            fetch: UserFetch {
                credentials: credentials.clone(),
                client: s.client(Some(&credentials)),
                saml: Some("srv".into()),
                waiter: Some(reply),
            },
            result: Box::new(Ok(serde_json::from_value(
                json!({"_id": "u1", "username": "ann"}),
            )
            .unwrap())),
        });
        assert!(matches!(
            answer(rx),
            Ok(LoginOutcome::ConfirmAccount { .. })
        ));
        s.inject(BrowserDone::Expired { pending });
        // The revoke: the first request that carries the login's token (a
        // poll of the SAML login may come first; it gets no answer).
        let listener = s.listener.try_clone().unwrap();
        let (tx, rx) = channel();
        let reader = std::thread::spawn(move || {
            loop {
                let Ok((mut stream, _)) = listener.accept() else {
                    return;
                };
                let mut head = Vec::new();
                let mut buf = [0u8; 1024];
                while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                    match stream.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => head.extend_from_slice(&buf[..n]),
                    }
                }
                let head = String::from_utf8_lossy(&head).into_owned();
                if head.contains("saml-login-token") {
                    let body = r#"{"success":true}"#;
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = tx.send(head);
                    return;
                }
            }
        });
        let head = rx.recv_timeout(WAIT).expect("the login was not revoked");
        assert!(head.starts_with("POST /api/v1/logout "), "{head}");
        let deadline = std::time::Instant::now() + WAIT;
        while !reader.is_finished() {
            assert!(std::time::Instant::now() < deadline, "the reader hangs");
            std::thread::sleep(Duration::from_millis(5));
        }
        reader.join().unwrap();
        s.told_expired();
    }

    /// A duplicate link decided after the confirmation came (its routing
    /// still on the way): accepting the confirmation finds its claim gone
    /// and signs nothing in.
    #[test]
    fn accept_after_a_duplicate_was_decided_fails() {
        let s = setup();
        s.begin(None);
        let pending = s.pending();
        assert_eq!(s.decide_token("u1", "tok1").pending, Some(pending));
        let creds = Credentials::new("u1", "tok1");
        let Ok(LoginOutcome::ConfirmAccount { confirmation }) = s.token_user(
            pending,
            &creds,
            user(json!({"_id": "u1", "username": "ann"})),
        ) else {
            panic!("no confirmation");
        };
        let duplicate = s.decide_token("u2", "tok2");
        assert!(matches!(
            duplicate.decision,
            rustket_core::deeplink::Decision::DuplicateToken { .. }
        ));
        // Until it is answered or the duplicate reaches the actor.
        assert_eq!(s.confirmation_shown(), Some(confirmation.clone()));
        assert_eq!(
            s.confirm(confirmation.id, true),
            Err(FfiError::NoLoginInProgress)
        );
        assert!(!s.account.shared.is_signed_in());
        assert_eq!(s.browser_shown(), None);
        assert_eq!(s.confirmation_shown(), None);
        assert_eq!(
            s.notices_until(&AccountNotice::BrowserLoginEnded),
            [AccountNotice::BrowserLoginEnded]
        );
    }

    /// A newer confirmation of the same pending login replaces the older one
    /// in the state; the older id is not answered any more, and a refusal
    /// of the newer one clears it.
    #[test]
    fn newer_confirmation_replaces_the_shown_one() {
        let s = setup();
        s.begin(None);
        let pending = s.pending();
        s.decide_token("u1", "tok1");
        let creds = Credentials::new("u1", "tok1");
        let Ok(LoginOutcome::ConfirmAccount {
            confirmation: older,
        }) = s.token_user(
            pending,
            &creds,
            user(json!({"_id": "u1", "username": "ann"})),
        )
        else {
            panic!("no confirmation");
        };
        assert_eq!(s.confirmation_shown(), Some(older.clone()));
        let Ok(LoginOutcome::ConfirmAccount {
            confirmation: newer,
        }) = s.token_user(
            pending,
            &creds,
            user(json!({"_id": "u1", "username": "ann2"})),
        )
        else {
            panic!("no confirmation");
        };
        assert_ne!(newer.id, older.id);
        assert_eq!(s.confirmation_shown(), Some(newer.clone()));
        assert_eq!(s.confirm(older.id, true), Err(FfiError::NoLoginInProgress));
        assert_eq!(s.confirmation_shown(), Some(newer.clone()));
        assert_eq!(s.confirm(newer.id, false), Err(FfiError::Cancelled));
        assert_eq!(s.confirmation_shown(), None);
        assert_eq!(s.browser_shown(), None);
    }

    /// The poll of the pending login signs the user in while a confirmation
    /// waits: the confirmation goes with the browser login.
    #[test]
    fn poll_sign_in_ends_a_shown_confirmation() {
        let s = setup();
        s.begin(Some("saml"));
        let pending = s.pending();
        // A SAML link with a server token took the pending login and its
        // login signed in as `creds` (a poll request was on its way then);
        // the confirmation comes from the lookup of that account.
        let link = rocketchat::auth::parse_deep_link(&s.saml_link("srv")).unwrap();
        let servers = vec![(s.sid(), ServerUrl::parse(&s.url).unwrap())];
        assert_eq!(
            s.app.links.decide(&link, &servers, Instant::now()).pending,
            Some(pending)
        );
        let creds = Credentials::new("u1", "tok1");
        s.app.links.claim_token(pending, &creds);
        let Ok(LoginOutcome::ConfirmAccount { confirmation }) = s.token_user(
            pending,
            &creds,
            user(json!({"_id": "u1", "username": "ann"})),
        ) else {
            panic!("no confirmation");
        };
        assert_eq!(s.confirmation_shown(), Some(confirmation));
        let (tx, rx) = channel();
        s.account
            .set_observer(Some(Arc::new(Timeline(Mutex::new(tx)))));
        s.inject(BrowserDone::Poll {
            pending,
            client: s.client(Some(&Credentials::new("u2", "token-2"))),
            request: LoginRequest::Saml {
                credential_token: "t".into(),
            },
            result: Box::new(Ok(LoginResult {
                user_id: "u2".into(),
                auth_token: "token-2".into(),
                me: None,
            })),
        });
        loop {
            match rx.recv_timeout(WAIT).expect("no sign-in") {
                Event::State(state)
                    if state.phase != (AccountPhase::SignedOut { reason: None }) =>
                {
                    assert_eq!(state.login, None);
                    break;
                }
                Event::State(state) => {
                    assert!(state.login.unwrap().confirmation.is_some());
                }
                Event::Notice(_) => {}
            }
        }
    }

    /// The actor panics while a confirmation waits: the `Failed` state shows
    /// no login screen, so no confirmation.
    #[test]
    fn actor_panic_ends_a_shown_confirmation() {
        let s = setup();
        s.begin(None);
        let pending = s.pending();
        s.decide_token("u1", "tok1");
        let creds = Credentials::new("u1", "tok1");
        assert!(matches!(
            s.token_user(pending, &creds, user(json!({"_id": "u1"}))),
            Ok(LoginOutcome::ConfirmAccount { .. })
        ));
        assert!(s.confirmation_shown().is_some());
        s.account.send(Cmd::Panic).unwrap();
        let deadline = std::time::Instant::now() + WAIT;
        while !matches!(s.account.state().phase, AccountPhase::Failed { .. }) {
            assert!(std::time::Instant::now() < deadline, "never Failed");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(s.account.state().login, None);
    }

    /// A lookup that returns after its claim went (a duplicate link) or
    /// after its pending login ended gives no confirmation.
    #[test]
    fn lookup_after_its_pending_login_ended_is_cancelled() {
        let s = setup();
        s.begin(None);
        let pending = s.pending();
        s.decide_token("u1", "tok1");
        s.decide_token("u2", "tok2");
        let creds = Credentials::new("u1", "tok1");
        assert_eq!(
            s.token_user(pending, &creds, user(json!({"_id": "u1"}))),
            Err(FfiError::Cancelled)
        );

        s.begin(None);
        let pending = s.pending();
        s.decide_token("u1", "tok1");
        s.inject(BrowserDone::Expired { pending });
        assert_eq!(
            s.token_user(pending, &creds, user(json!({"_id": "u1"}))),
            Err(FfiError::Cancelled)
        );
        assert!(!s.account.shared.is_signed_in());
    }

    /// The server names another user than the link: refused, and the
    /// browser login ends (it could not finish any more): the same link and
    /// another one find nothing pending.
    #[test]
    fn lookup_of_another_user_is_refused() {
        let s = setup();
        s.begin(None);
        let pending = s.pending();
        s.decide_token("u1", "tok1");
        let creds = Credentials::new("u1", "tok1");
        assert_eq!(
            s.token_user(
                pending,
                &creds,
                user(json!({"_id": "someone-else", "username": "eve"}))
            ),
            Err(FfiError::Unauthorized {
                rejection: AuthRejection::InvalidCredentials
            })
        );
        // Published before the answer.
        assert_eq!(s.browser_shown(), None);
        assert!(!s.account.shared.is_signed_in());
        s.notices_until(&AccountNotice::BrowserLoginEnded);
        for (uid, token) in [("u1", "tok1"), ("u2", "tok2")] {
            let claimed = s.decide_token(uid, token);
            assert_eq!(claimed.pending, None, "{uid}");
            assert!(matches!(
                claimed.decision,
                rustket_core::deeplink::Decision::Ignore(_)
            ));
        }
    }

    /// The error of a response broken off while its body is read (a network
    /// change halfway through the lookup): a real one, from a server on
    /// 127.0.0.1 that sends half of what its headers announce and closes.
    fn cut_body() -> RcError {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf);
                let _ = stream.write_all(
                    b"HTTP/1.1 200 OK\r\ncontent-type: application/json\r\n\
                      content-length: 100\r\n\r\n{\"_id\":",
                );
            }
        });
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let e = rt.block_on(async move {
            let client = reqwest::Client::builder().no_proxy().build().unwrap();
            let resp = client
                .get(format!("http://127.0.0.1:{port}/api/v1/me"))
                .send()
                .await
                .unwrap();
            resp.bytes().await.unwrap_err()
        });
        assert!(e.is_body() || e.is_decode(), "{e:?}");
        RcError::Http(e)
    }

    /// Every error of the lookup, by kind: a transient one keeps the
    /// browser login and releases the link (it may be handled again), any
    /// other ends the browser login before its caller gets the error, with
    /// `BrowserLoginEnded` after that state. Seen to catch: the classification
    /// by `is_transient` alone (a response cut while its body was read ended
    /// the browser login).
    #[test]
    fn lookup_errors_end_the_browser_login_unless_transient() {
        let status = |status: u16| RcError::Status {
            status,
            body: String::new(),
        };
        let api = |status: u16| RcError::Api {
            status,
            error: Some("error".into()),
            error_type: None,
            message: None,
            details: None,
        };
        let transient = || -> Vec<RcError> {
            vec![
                RcError::Timeout("me"),
                RcError::RateLimited {
                    retry_after: None,
                    message: None,
                },
                status(502),
                api(503),
                cut_body(),
            ]
        };
        let lasting = || -> Vec<RcError> {
            vec![
                RcError::Unauthorized {
                    message: None,
                    code: None,
                },
                status(403),
                status(404),
                api(400),
                RcError::Protocol("unexpected".into()),
                RcError::Certificate {
                    host: None,
                    reason: "UnknownIssuer".into(),
                },
                RcError::Tls("handshake failure".into()),
            ]
        };
        let s = setup();
        let creds = Credentials::new("u1", "tok1");
        for e in transient() {
            s.begin(None);
            let pending = s.pending();
            s.decide_token("u1", "tok1");
            let what = format!("{e:?}");
            let expected = FfiError::from(&e);
            assert_eq!(
                s.token_user(pending, &creds, Box::new(Err(e))),
                Err(expected),
                "{what}"
            );
            assert_eq!(
                s.browser_shown(),
                Some(BrowserCompletion::DeepLink),
                "{what}"
            );
            // Released: the same link is taken again.
            assert_eq!(
                s.decide_token("u1", "tok1").pending,
                Some(pending),
                "{what}"
            );
        }
        for e in lasting() {
            s.begin(None);
            let pending = s.pending();
            s.decide_token("u1", "tok1");
            let what = format!("{e:?}");
            let expected = FfiError::from(&e);
            assert_eq!(
                s.token_user(pending, &creds, Box::new(Err(e))),
                Err(expected),
                "{what}"
            );
            assert_eq!(s.browser_shown(), None, "{what}");
            s.notices_until(&AccountNotice::BrowserLoginEnded);
            assert_eq!(s.decide_token("u1", "tok1").pending, None, "{what}");
            assert!(s.app.links.ids_of(&s.sid()).is_empty(), "{what}");
        }
    }

    /// A SAML link's login whose account lookup fails for good: the
    /// login is signed out once, by the lookup's end; nothing more when the
    /// browser login ends.
    #[test]
    fn failed_lookup_of_a_saml_login_revokes_it_once() {
        if crate::tests::proxied() {
            return;
        }
        let s = setup();
        s.begin(Some("saml"));
        let pending = s.pending();
        let link = rocketchat::auth::parse_deep_link(&s.saml_link("srv")).unwrap();
        let servers = vec![(s.sid(), ServerUrl::parse(&s.url).unwrap())];
        s.app.links.decide(&link, &servers, Instant::now());
        let creds = Credentials::new("u1", "tok1");
        s.app.links.claim_token(pending, &creds);
        let (reply, rx) = oneshot::channel();
        s.inject(BrowserDone::User {
            pending,
            fetch: UserFetch {
                credentials: creds.clone(),
                client: s.client(Some(&creds)),
                saml: Some("srv".into()),
                waiter: Some(reply),
            },
            result: Box::new(Err(RcError::Unauthorized {
                message: None,
                code: None,
            })),
        });
        assert!(matches!(answer(rx), Err(FfiError::Unauthorized { .. })));
        assert_eq!(s.browser_shown(), None);
        s.notices_until(&AccountNotice::BrowserLoginEnded);
        let heads = std::sync::Arc::new(Mutex::new(Vec::new()));
        let h = heads.clone();
        let listener = s.listener.try_clone().unwrap();
        listener.set_nonblocking(false).unwrap();
        std::thread::spawn(move || {
            while let Ok((mut stream, _)) = listener.accept() {
                let mut head = Vec::new();
                let mut buf = [0u8; 1024];
                while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                    match stream.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => head.extend_from_slice(&buf[..n]),
                    }
                }
                let body = r#"{"success":true}"#;
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                h.lock()
                    .unwrap()
                    .push(String::from_utf8_lossy(&head).into_owned());
            }
        });
        // Only the revokes: a poll request of the SAML login may come too.
        let logouts = || -> Vec<String> {
            heads
                .lock()
                .unwrap()
                .iter()
                .filter(|h| h.starts_with("POST /api/v1/logout "))
                .cloned()
                .collect()
        };
        let deadline = std::time::Instant::now() + WAIT;
        while logouts().is_empty() {
            assert!(
                std::time::Instant::now() < deadline,
                "the login was not revoked"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        // A second revoke would come at once, if at all.
        std::thread::sleep(Duration::from_millis(300));
        let logouts = logouts();
        assert_eq!(logouts.len(), 1, "{logouts:?}");
        assert!(
            logouts[0]
                .to_ascii_lowercase()
                .contains("x-auth-token: tok1")
        );
    }

    /// Removing a server drops every pending login of it, also one its
    /// actor does not own.
    #[test]
    fn remove_server_drops_pending_logins_no_actor_owns() {
        let s = setup();
        s.begin(None);
        // Replaces the actor's entry: the actor's end does not unlink it.
        s.app.links.insert(PendingLogin::new(
            s.sid(),
            ServerUrl::parse(&s.url).unwrap(),
            PendingKind::Browser,
        ));
        let (rk, sid) = (s._rk.clone(), s.sid().as_str().to_owned());
        on_runtime(async move { rk.remove_server(sid).await }).unwrap();
        assert!(s.app.links.ids_of(&s.sid()).is_empty());
    }

    /// What an observer got, states and notices in one order.
    enum Event {
        State(Box<AccountSnapshot>),
        Notice(AccountNotice),
    }

    struct Timeline(Mutex<Sender<Event>>);

    impl AccountObserver for Timeline {
        fn on_state(&self, state: AccountSnapshot) -> Result<(), FfiError> {
            let _ = self.0.lock().unwrap().send(Event::State(Box::new(state)));
            Ok(())
        }
        fn on_room_list(&self, _: RoomListSnapshot) -> Result<(), FfiError> {
            Ok(())
        }
        fn on_notice(&self, notice: AccountNotice) -> Result<(), FfiError> {
            let _ = self.0.lock().unwrap().send(Event::Notice(notice));
            Ok(())
        }
    }

    /// The actor panics with a browser login pending: `BrowserLoginEnded`
    /// comes after the `Failed` state, which shows no login.
    #[test]
    fn actor_panic_ends_the_browser_login_after_the_failed_state() {
        let s = setup();
        s.begin(None);
        let (tx, rx) = channel();
        s.account
            .set_observer(Some(Arc::new(Timeline(Mutex::new(tx)))));
        s.account.send(Cmd::Panic).unwrap();
        let mut failed = false;
        loop {
            match rx.recv_timeout(WAIT).expect("no BrowserLoginEnded") {
                Event::State(state) => {
                    if matches!(state.phase, AccountPhase::Failed { .. }) {
                        assert_eq!(state.login, None);
                        failed = true;
                    }
                }
                Event::Notice(AccountNotice::BrowserLoginEnded) => {
                    assert!(failed, "BrowserLoginEnded before the Failed state");
                    break;
                }
                Event::Notice(_) => {}
            }
        }
        assert!(s.app.links.ids_of(&s.sid()).is_empty());
    }

    /// A suspension stops the poll of the pending browser login and keeps
    /// the login; the resume starts the poll again. A login begun while
    /// suspended polls from the resume on.
    #[test]
    fn suspension_pauses_the_poll_and_resume_restarts_it() {
        let s = setup();
        s.begin(Some("saml"));
        assert_eq!(s.poll_runs(), Some(true));
        s.suspend();
        assert_eq!(s.poll_runs(), Some(false));
        assert_eq!(
            s.browser_shown(),
            Some(BrowserCompletion::DeepLinkOrPolling)
        );
        assert_eq!(s.app.links.ids_of(&s.sid()).len(), 1);
        s._rk.resume();
        assert_eq!(s.poll_runs(), Some(true));

        s.suspend();
        s.begin(Some("cas"));
        assert_eq!(s.poll_runs(), Some(false));
        s._rk.resume();
        assert_eq!(s.poll_runs(), Some(true));
        // A login that does not poll has nothing to start again.
        s.begin(None);
        assert_eq!(s.poll_runs(), None);
        assert!(s.notices.try_recv().is_err());
    }

    /// A pending login that expired while the app was suspended is not
    /// polled after the resume: it ends, and says why once. Seen red with
    /// `BrowserLoginEnded` alone.
    #[test]
    fn pending_login_expired_while_suspended_is_not_polled() {
        let s = setup();
        s.begin(Some("saml"));
        s.suspend();
        s.account.send(Cmd::Browser(BrowserCmd::ExpireNow)).unwrap();
        s._rk.resume();
        s.told_expired();
        assert_eq!(s.poll_runs(), None);
        assert_eq!(s.browser_shown(), None);
        assert!(s.app.links.ids_of(&s.sid()).is_empty());
        // Nothing more until the next browser login's end.
        s.cancelled_silently();
    }

    /// The expiry's timer comes before the poll's own limit (the process ran
    /// on while suspended, or the resume gave the poll more time): a polled
    /// login says why it ended, once; one that returns by a link does not.
    /// Seen red with `BrowserLoginEnded` alone.
    #[test]
    fn expiry_of_a_polled_login_is_told_once() {
        let s = setup();
        for (service, suspended) in [("saml", true), ("cas", true), ("cas", false)] {
            s.begin(Some(service));
            let pending = s.pending();
            if suspended {
                s.suspend();
            }
            s.inject(BrowserDone::Expired { pending });
            s.told_expired();
            assert_eq!(s.browser_shown(), None);
            // Late: the resume and the poll's own limit.
            if suspended {
                s._rk.resume();
            }
            s.inject(BrowserDone::Poll {
                pending,
                client: s.client(None),
                request: LoginRequest::Cas {
                    credential_token: "t".into(),
                },
                result: Box::new(Err(RcError::Timeout("browser login"))),
            });
            assert_eq!(s.poll_runs(), None);
            s.cancelled_silently();
        }

        s.begin(None);
        s.inject(BrowserDone::Expired {
            pending: s.pending(),
        });
        assert_eq!(
            s.notices_until(&AccountNotice::BrowserLoginEnded),
            [AccountNotice::BrowserLoginEnded]
        );
    }

    /// A SAML link's login runs (it hangs here) while the app is suspended
    /// and back: nothing is told while the browser login goes on. Its expiry
    /// ends the link's login too: the caller gets `Cancelled`, the failure
    /// is told once.
    #[test]
    fn a_saml_links_login_is_told_as_failed_only_at_its_expiry() {
        let s = setup();
        s.begin(Some("saml"));
        let linked = s.link(s.saml_link("server-made"));
        s.wait_busy();
        s.suspend();
        s._rk.resume();
        assert_eq!(s.poll_runs(), Some(true));
        assert!(s.account.state().login.is_some_and(|l| l.busy));
        assert!(s.notices.try_recv().is_err(), "told while it goes on");

        s.suspend();
        s.account.send(Cmd::Browser(BrowserCmd::ExpireNow)).unwrap();
        s._rk.resume();
        assert_eq!(linked.outcome(), Err(FfiError::Cancelled));
        s.told_expired();
        let screen = s.account.state().login.unwrap();
        assert_eq!(screen.browser, None);
        assert!(!screen.busy);
    }

    /// The account of a SAML link is being looked up while the app is
    /// suspended and back (its poll is over): nothing is told, and the
    /// lookup's answer becomes the confirmation.
    #[test]
    fn a_saml_links_lookup_goes_on_over_a_suspension() {
        let s = setup();
        s.begin(Some("saml"));
        let pending = s.pending();
        let link = rocketchat::auth::parse_deep_link(&s.saml_link("srv")).unwrap();
        let servers = vec![(s.sid(), ServerUrl::parse(&s.url).unwrap())];
        s.app.links.decide(&link, &servers, Instant::now());
        let creds = Credentials::new("u1", "tok1");
        s.app.links.claim_token(pending, &creds);
        s.account.send(Cmd::Browser(BrowserCmd::StopPoll)).unwrap();
        s.suspend();
        s._rk.resume();
        assert_eq!(s.poll_runs(), None);
        assert!(matches!(
            s.token_user(pending, &creds, user(json!({"_id": "u1"}))),
            Ok(LoginOutcome::ConfirmAccount { .. })
        ));
        s.account.cancel_login();
        assert_eq!(
            s.notices_until(&AccountNotice::BrowserLoginEnded),
            [AccountNotice::BrowserLoginEnded]
        );
    }

    /// While a SAML link's login runs (it hangs here), a failure of the
    /// poll, its time limit here, is ignored: the link's login is the way
    /// this browser login finishes now.
    #[test]
    fn poll_failure_while_a_saml_link_logs_in_is_ignored() {
        let s = setup();
        s.begin(Some("saml"));
        let pending = s.pending();
        let linked = s.link(s.saml_link("server-made"));
        s.wait_busy();
        s.inject(BrowserDone::Poll {
            pending,
            client: s.client(None),
            request: LoginRequest::Saml {
                credential_token: "t".into(),
            },
            result: Box::new(Err(RcError::Timeout("browser login"))),
        });
        // Over: the poll; still there: the browser login and the link's
        // login.
        assert_eq!(s.poll_runs(), None);
        assert_eq!(
            s.browser_shown(),
            Some(BrowserCompletion::DeepLinkOrPolling)
        );
        assert!(s.account.state().login.is_some_and(|l| l.busy));
        s.account.cancel_login();
        assert_eq!(linked.outcome(), Err(FfiError::Cancelled));
        // No `LoginFailed` before the cancel's end.
        assert_eq!(
            s.notices_until(&AccountNotice::BrowserLoginEnded),
            [AccountNotice::BrowserLoginEnded]
        );
    }

    /// The poll's two-factor challenge while a SAML link's login runs is
    /// the user's own login: the link's login ends (`Cancelled`) and the
    /// round repeats the poll's request.
    #[test]
    fn poll_challenge_while_a_saml_link_logs_in_starts_the_round() {
        let s = setup();
        s.begin(Some("saml"));
        let pending = s.pending();
        let linked = s.link(s.saml_link("server-made"));
        s.wait_busy();
        let challenge = rocketchat::TwoFactorChallenge {
            method: rocketchat::TwoFactorMethod::Email,
            available_methods: vec![rocketchat::TwoFactorMethod::Email],
            email_or_username: None,
            code_generated: Some(true),
            code_expires: None,
        };
        s.inject(BrowserDone::Poll {
            pending,
            client: s.client(None),
            request: LoginRequest::Saml {
                credential_token: "t".into(),
            },
            result: Box::new(Err(RcError::TwoFactorRequired(challenge))),
        });
        assert_eq!(linked.outcome(), Err(FfiError::Cancelled));
        let notices = s.notices_until(&AccountNotice::BrowserLoginEnded);
        assert!(
            matches!(
                &notices[..],
                [
                    AccountNotice::LoginProgress {
                        outcome: LoginOutcome::TwoFactorRequired { .. }
                    },
                    AccountNotice::BrowserLoginEnded
                ]
            ),
            "{notices:?}"
        );
        let screen = s.account.state().login.unwrap();
        assert!(screen.two_factor.is_some());
        assert_eq!(screen.browser, None);
        assert!(!screen.busy);
    }

    /// A legacy SAML return with the poll's own request waits for the poll
    /// (no login of its own, the screen busy); the pending login's expiry
    /// ends that wait with `Timeout`, as the poll's own limit does, and no
    /// notice tells it again.
    #[test]
    fn expiry_ends_a_saml_returns_wait_for_the_poll() {
        let s = setup();
        let token = saml_token(&s.begin(Some("saml")));
        let pending = s.pending();
        let linked = s.link(s.saml_link(&token));
        s.wait_busy();
        assert_eq!(
            s.browser_shown(),
            Some(BrowserCompletion::DeepLinkOrPolling)
        );
        assert_eq!(s.poll_runs(), Some(true));
        s.inject(BrowserDone::Expired { pending });
        assert_eq!(linked.outcome(), Err(timed_out()));
        assert_eq!(
            s.notices_until(&AccountNotice::BrowserLoginEnded),
            [AccountNotice::BrowserLoginEnded]
        );
        let screen = s.account.state().login.unwrap();
        assert_eq!(screen.browser, None);
        assert!(!screen.busy);
    }

    /// A legacy SAML return while the app is suspended (the poll paused,
    /// its last request maybe still at the server) sends the login itself;
    /// the paused poll's success that comes first answers it: one sign-in,
    /// shown `Suspended`.
    #[test]
    fn saml_return_while_suspended_takes_the_paused_polls_success() {
        let s = setup();
        let token = saml_token(&s.begin(Some("saml")));
        let pending = s.pending();
        s.suspend();
        let linked = s.link(s.saml_link(&token));
        // The link's own login is on its way (the server never answers).
        s.wait_busy();
        assert_eq!(s.browser_shown(), None);
        let credentials = Credentials::new("u1", "token-1");
        s.inject(BrowserDone::Poll {
            pending,
            client: s.client(Some(&credentials)),
            request: LoginRequest::Saml {
                credential_token: token,
            },
            result: Box::new(Ok(LoginResult {
                user_id: "u1".into(),
                auth_token: "token-1".into(),
                me: None,
            })),
        });
        assert_eq!(
            linked.outcome(),
            Ok(LinkOutcome::Login {
                server_id: s.sid().as_str().to_owned(),
                outcome: LoginOutcome::SignedIn
            })
        );
        assert_eq!(s.account.state().phase, AccountPhase::Suspended);
    }

    /// The host restarts the account while its panicked actor unwinds,
    /// before the supervisor ran: the old actor's `BrowserLoginEnded` is
    /// still raised, once, after the new actor's first state.
    #[test]
    fn restart_before_the_supervisor_still_ends_the_browser_login() {
        let s = setup();
        s.begin(None);
        let (tx, rx) = channel();
        s.account
            .set_observer(Some(Arc::new(Timeline(Mutex::new(tx)))));
        let (entered_tx, entered) = channel();
        let (release, release_rx) = channel();
        let (done_tx, done) = channel();
        *s.account.shared.supervisor_gate.lock().unwrap() = Some(crate::account::SupervisorGate {
            entered: entered_tx,
            release: release_rx,
            done: done_tx,
        });
        // States without a browser login after one showing it, browser
        // logins shown, and `BrowserLoginEnded` notices, in order. A state
        // slot delivers only its newest value: each "shown" is waited for
        // before the next state is published.
        let mut seen = Vec::new();
        let mut shown = None;
        let mut pump = |seen: &mut Vec<&str>, until: &dyn Fn(&[&str]) -> bool| {
            while !until(seen) {
                match rx.recv_timeout(WAIT).expect("no such event") {
                    Event::State(state) => {
                        let now = state.login.and_then(|l| l.browser).is_some();
                        if shown != Some(now) {
                            seen.push(if now { "shown" } else { "gone" });
                            shown = Some(now);
                        }
                    }
                    Event::Notice(AccountNotice::BrowserLoginEnded) => seen.push("ended"),
                    Event::Notice(_) => {}
                }
            }
        };
        pump(&mut seen, &|s| s.contains(&"shown"));
        s.account.send(Cmd::Panic).unwrap();
        entered.recv_timeout(WAIT).unwrap();
        s.account.reconnect();
        release.send(()).unwrap();
        done.recv_timeout(WAIT).unwrap();
        // The old actor's states and its notice are delivered before the
        // next login publishes, at any speed of the callback thread.
        pump(&mut seen, &|s| s.contains(&"ended"));
        // A second browser login and its end mark where the supervisor's
        // notices, if any, would be.
        s.begin(None);
        pump(&mut seen, &|s| {
            s.iter().filter(|e| **e == "shown").count() == 2
        });
        s.account.cancel_login();
        pump(&mut seen, &|s| {
            s.iter().filter(|e| **e == "ended").count() == 2
        });
        assert_eq!(seen, ["shown", "gone", "ended", "shown", "gone", "ended"]);
        assert!(s.app.links.ids_of(&s.sid()).is_empty());
    }

    /// A Token link's account arrives with no caller waiting (its answer
    /// becomes a notice): the state that shows the confirmation reaches the
    /// observer before `LoginProgress { ConfirmAccount }`.
    #[test]
    fn confirmation_state_precedes_its_notice() {
        let s = setup();
        s.begin(None);
        let pending = s.pending();
        s.decide_token("u1", "tok1");
        let (tx, rx) = channel();
        s.account
            .set_observer(Some(Arc::new(Timeline(Mutex::new(tx)))));
        // The re-sent state with the pending browser login: the slot is
        // idle once it was delivered.
        loop {
            match rx.recv_timeout(WAIT).expect("no state") {
                Event::State(st) if st.login.as_ref().is_some_and(|l| l.browser.is_some()) => break,
                _ => {}
            }
        }
        let creds = Credentials::new("u1", "tok1");
        s.inject(BrowserDone::User {
            pending,
            fetch: UserFetch {
                credentials: creds.clone(),
                client: s.client(Some(&creds)),
                saml: None,
                waiter: None,
            },
            result: user(json!({"_id": "u1", "username": "ann"})),
        });
        let mut shown = None;
        loop {
            match rx.recv_timeout(WAIT).expect("no notice") {
                Event::State(st) => shown = st.login.and_then(|l| l.confirmation),
                Event::Notice(AccountNotice::LoginProgress {
                    outcome: LoginOutcome::ConfirmAccount { confirmation },
                }) => {
                    assert_eq!(shown, Some(confirmation), "state after the notice");
                    break;
                }
                Event::Notice(n) => panic!("{n:?}"),
            }
        }
    }
}
