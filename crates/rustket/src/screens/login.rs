//! Login for one server: form (password / LDAP), 2FA dialog, login services
//! (OAuth legacy/modern, SAML, CAS), "sign in with browser", personal access
//! token. Strings: `locales/login.yml`.

use std::time::{Duration, Instant};

use crate::i18n::t;
use iced::advanced::widget::operation::{Focusable, Outcome, focusable};
use iced::advanced::widget::{Id, Operation};
use iced::widget::{button, column, container, row, rule};
use iced::{Alignment, Background, Border, Color, Element, Length, Rectangle, Task, Theme};
use rocketchat::auth::{TwoFactorCode, browser_login_url};
use rocketchat::models::{LoginServiceConfig, ServerInfo, User};
use rocketchat::rest::{LdapLogin, LoginRequest, LoginResult};
use rocketchat::tls::Fingerprint;
use rocketchat::{
    Credentials, Error as RcError, RestClient, ServerUrl, TlsContext, TwoFactorMethod,
};
use rustket_core::ServerId;
use rustket_core::cleartext::insecure_url;
use rustket_ui::icon::Icon;
use rustket_ui::style;
use rustket_ui::theme::{
    SPACE_1, SPACE_2, SPACE_3, SPACE_4, TEXT_BODY, TEXT_CAPTION, font_medium, radius_md, tokens,
};
use rustket_ui::widget::{
    BannerKind, above, banner, dialog, ghost_button, primary_button, secondary_button, spinner,
    text, text_field,
};

use crate::app::revocations::Revocations;
use crate::deeplink::{PendingKind, PendingLogin};
use crate::error::{Failure, Res};
use rustket_core::config::TokenKind;
use rustket_core::login::StartError;
use rustket_core::login::is_unreached;
pub use rustket_core::login::{LoginMeta, POLL_LIMIT, ServerProbe, fetch_meta};
use tokio::sync::{oneshot, watch};

/// What the enterprise policy lets the screen offer (docs/policy.md
/// section 9.4): it shapes the client only, the server still accepts every
/// method.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignInRules {
    /// `AllowPasswordLogin`: the form (password or LDAP) and its messages.
    pub password: bool,
    /// `AllowTokenLogin`: the personal access token entry and its messages.
    pub token: bool,
    /// `OrganizationName`, named in the notice line.
    pub organization: Option<String>,
}

impl Default for SignInRules {
    fn default() -> Self {
        Self {
            password: true,
            token: true,
            organization: None,
        }
    }
}

impl SignInRules {
    pub fn of(policy: &rustket_core::policy::Policy) -> Self {
        Self {
            password: policy.allow_password_login(),
            token: policy.allow_token_login(),
            organization: policy.organization_name().map(str::to_owned),
        }
    }

    /// "Some sign-in methods are turned off by …".
    fn notice(&self) -> String {
        match &self.organization {
            Some(name) => t!("login.methods_off_by", name = name).into_owned(),
            None => t!("login.methods_off").into_owned(),
        }
    }
}

/// Whether `request` sends a password (the form's request).
fn sends_password(request: &LoginRequest) -> bool {
    matches!(
        request,
        LoginRequest::Password { .. } | LoginRequest::Ldap(_)
    )
}

#[derive(Debug, Clone)]
pub enum ProbeError {
    /// Untrusted certificate; `chain` is what the server presented (leaf first).
    Certificate {
        host: String,
        chain: Vec<rocketchat::CertificateInfo>,
    },
    Other(Failure),
}

impl ProbeError {
    pub fn user_text(&self) -> String {
        match self {
            ProbeError::Certificate { host, .. } => {
                t!("errors.certificate", host = host).into_owned()
            }
            ProbeError::Other(f) => f.user_text(),
        }
    }
}

impl From<rustket_core::login::ProbeError> for ProbeError {
    fn from(e: rustket_core::login::ProbeError) -> Self {
        match e {
            rustket_core::login::ProbeError::Certificate { host, chain } => {
                ProbeError::Certificate { host, chain }
            }
            rustket_core::login::ProbeError::Other(e) => ProbeError::Other(Failure(e)),
        }
    }
}

/// Checks a server for the add-server screen.
pub async fn probe(
    url: ServerUrl,
    pins: Vec<(String, Fingerprint)>,
) -> Result<ServerProbe, ProbeError> {
    rustket_core::login::probe(url, pins)
        .await
        .map_err(ProbeError::from)
}

/// Widget ids of the sign-in form and the 2FA code field.
pub const USER_ID: &str = "login-user";
pub const PASSWORD_ID: &str = "login-password";
pub const CODE_ID: &str = "login-2fa";

#[derive(Clone)]
pub enum Message {
    MetaLoaded(Res<(ServerInfo, LoginMeta)>),
    RetryMeta,
    /// The pause after a lost connection or a rate limit is over
    /// ([`Login::shown`] asks).
    MetaPauseOver,
    User(String),
    Password(String),
    /// Enter in the user field: sign in, or move to an empty password field.
    SubmitUser,
    Submit,
    LoginDone(Res<LoginResult>),
    /// Result of a login started by an unauthenticated link
    /// ([`Login::complete_unconfirmed`]).
    LinkLoginDone(Res<LoginResult>),
    Code(String),
    SubmitCode,
    ResendCode,
    CodeResent(Res<()>),
    CancelCode,
    Service(usize),
    BrowserLogin,
    OpenAgain,
    CancelPending,
    /// The question before a sign-in over plain http has been shown for
    /// some time (its stamp): it may be answered with [`Self::HttpGoOn`].
    HttpArm(u64),
    /// The answers to it.
    HttpGoOn,
    HttpCancel,
    Paste(String),
    SubmitPaste,
    RegisterHandler,
    ShowToken(bool),
    PatUserId(String),
    PatToken(String),
    SubmitPat,
    PatChecked(Credentials, Res<User>),
}

impl std::fmt::Debug for Message {
    /// Variant names only: passwords, codes, tokens and pasted links never
    /// reach logs.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = match self {
            Self::MetaLoaded(r) => return write!(f, "MetaLoaded(ok={})", r.is_ok()),
            Self::RetryMeta => "RetryMeta",
            Self::MetaPauseOver => "MetaPauseOver",
            Self::User(u) => return write!(f, "User({u:?})"),
            Self::Password(_) => "Password(<redacted>)",
            Self::SubmitUser => "SubmitUser",
            Self::Submit => "Submit",
            Self::LoginDone(r) => return write!(f, "LoginDone(ok={})", r.is_ok()),
            Self::LinkLoginDone(r) => return write!(f, "LinkLoginDone(ok={})", r.is_ok()),
            Self::Code(_) => "Code(<redacted>)",
            Self::SubmitCode => "SubmitCode",
            Self::ResendCode => "ResendCode",
            Self::CodeResent(_) => "CodeResent",
            Self::CancelCode => "CancelCode",
            Self::Service(i) => return write!(f, "Service({i})"),
            Self::BrowserLogin => "BrowserLogin",
            Self::OpenAgain => "OpenAgain",
            Self::CancelPending => "CancelPending",
            Self::HttpArm(_) => "HttpArm",
            Self::HttpGoOn => "HttpGoOn",
            Self::HttpCancel => "HttpCancel",
            Self::Paste(_) => "Paste(<redacted>)",
            Self::SubmitPaste => "SubmitPaste",
            Self::RegisterHandler => "RegisterHandler",
            Self::ShowToken(b) => return write!(f, "ShowToken({b})"),
            Self::PatUserId(u) => return write!(f, "PatUserId({u:?})"),
            Self::PatToken(_) => "PatToken(<redacted>)",
            Self::SubmitPat => "SubmitPat",
            Self::PatChecked(c, r) => {
                return write!(f, "PatChecked({}, ok={})", c.user_id, r.is_ok());
            }
        };
        f.write_str(name)
    }
}

/// Requests to the app.
#[derive(Debug, Clone)]
pub enum Out {
    None,
    LoggedIn(Box<LoginResult>, TokenKind),
    /// A login started by an unauthenticated link succeeded: the account has
    /// to be confirmed by the user before it is used.
    Unconfirmed(Box<LoginResult>),
    OpenUrl(String),
    /// A pasted `rocketchat://auth` link: route it like a received deep link.
    DeepLink(String),
    RegisterHandler,
}

#[derive(Debug, Clone)]
pub struct TwoFactor {
    pub request: LoginRequest,
    pub method: TwoFactorMethod,
    pub email_or_username: Option<String>,
    pub code: String,
    pub busy: bool,
    pub error: Option<String>,
    pub resent: bool,
    /// The challenged login was started by an unauthenticated link: its
    /// result needs the account confirmation.
    pub unconfirmed: bool,
}

/// The running poll of a pending login. Dropped, it stops the poll between two
/// requests; a login that the last request makes is signed out again.
#[derive(Debug)]
pub struct Poll {
    request: LoginRequest,
    /// Gets the login that a stopped poll made nevertheless. Dropped before
    /// `stop` (the order of the fields): a poll that finds itself stopped
    /// never hands its login to somebody who is about to go.
    late: oneshot::Receiver<LoginResult>,
    /// `true`: the server is not to be contacted any more, a late login stays.
    stop: watch::Sender<bool>,
}

impl Poll {
    /// Stops the poll and waits for the login its last request may bring.
    async fn finish(self) -> Option<LoginResult> {
        let Self { late, stop, .. } = self;
        drop(stop);
        late.await.ok()
    }
}

#[derive(Debug)]
pub struct Pending {
    pub login: PendingLogin,
    pub label: String,
    pub url: String,
    pub paste: String,
    pub poll: Option<Poll>,
    /// The browser shows the server's own page, where the button of this
    /// service is pressed once more (`popup` style in the modern flow).
    pub press_again: bool,
    pub error: Option<String>,
}

/// Untrusted text (e.g. from a deep link) for display: control and bidi
/// characters removed, one line, at most `max` characters, quoted.
pub fn quote_untrusted(s: &str, max: usize) -> String {
    let clean = rustket_ui::widget::shown_text(s);
    let mut out: String = clean
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(max)
        .collect();
    if clean.chars().count() > max {
        out.push('…');
    }
    format!("“{}”", out.trim())
}

/// The question before the first secret goes out over plain http.
struct HttpQuestion {
    /// What waits for the answer.
    step: Message,
    /// Whether a yes counts already ([`Login::http_question_shown`]).
    armed: bool,
    /// Identifies this showing; 0 while it is not on screen.
    stamp: u64,
}

pub struct Login {
    pub server_id: ServerId,
    pub server: ServerUrl,
    tls: TlsContext,
    rest: RestClient,
    pub meta: Option<LoginMeta>,
    pub meta_error: Option<String>,
    /// The screen has asked for the options again by itself after a rate
    /// limit; it does so once.
    meta_asked_again: bool,
    /// The request for the options, or the pause before the next one; ends
    /// when another takes its place or the screen goes.
    meta_task: Option<iced::task::Handle>,
    /// How often in a row the server was not reached since the person asked.
    meta_unreached: u32,
    /// The pause ([`Message::MetaPauseOver`]) is over: the next request goes out by
    /// itself once the screen is shown and no sign-in runs.
    meta_due: bool,
    /// The form gets the cursor once it is shown: it was asked for and has not
    /// come yet.
    focus_due: bool,
    pub reason: Option<String>,
    pub user: String,
    pub password: String,
    pub busy: bool,
    pub error: Option<String>,
    pub two_factor: Option<TwoFactor>,
    pub pending: Option<Pending>,
    pub token_mode: bool,
    pub pat_user_id: String,
    pub pat_token: String,
    /// Shown in the pending view: whether `rocketchat://` already opens Rustket.
    pub handler_registered: bool,
    /// The sign-in methods the policy allows ([`Self::set_rules`]).
    rules: SignInRules,
    /// The user (or the policy) agreed to send secrets to this server over
    /// plain http ([`Self::set_http_confirmed`]); without, each way in asks
    /// first. Says nothing about a server that is not [`insecure_url`].
    http_confirmed: bool,
    http_question: Option<HttpQuestion>,
    /// Counts the sign-out of a login that a stopped poll made.
    revocations: Revocations,
    last_request: Option<LoginRequest>,
    /// The request of [`Self::complete_unconfirmed`], for its 2FA round.
    link_request: Option<LoginRequest>,
}

impl Login {
    /// Creates the screen; returns a task loading the server's login meta when
    /// `meta` is not known yet.
    pub fn new(
        server_id: ServerId,
        server: ServerUrl,
        tls: TlsContext,
        meta: Option<LoginMeta>,
        reason: Option<String>,
    ) -> Result<(Self, Task<Message>), rocketchat::Error> {
        let rest = RestClient::new(server.clone(), &tls)?;
        let asks = meta.is_none();
        let mut login = Self {
            server_id,
            server,
            tls,
            rest,
            meta,
            meta_error: None,
            meta_asked_again: false,
            meta_task: None,
            meta_unreached: 0,
            meta_due: false,
            focus_due: asks,
            reason,
            user: String::new(),
            password: String::new(),
            busy: false,
            error: None,
            two_factor: None,
            pending: None,
            token_mode: false,
            pat_user_id: String::new(),
            pat_token: String::new(),
            handler_registered: false,
            rules: SignInRules::default(),
            http_confirmed: false,
            http_question: None,
            revocations: Revocations::default(),
            last_request: None,
            link_request: None,
        };
        let task = if asks { login.ask_meta() } else { Task::none() };
        Ok((login, task))
    }

    /// Asks the server for its options.
    fn ask_meta(&mut self) -> Task<Message> {
        self.meta_due = false;
        self.run_meta(meta_task(self.rest.clone()))
    }

    /// `task` in the place of the request or pause before it.
    fn run_meta(&mut self, task: Task<Message>) -> Task<Message> {
        let (task, handle) = task.abortable();
        self.meta_task = Some(handle.abort_on_drop());
        task
    }

    /// The screen is what the person sees; `free`: nothing is over it. Asks
    /// for the options again when the pause after a lost connection is over,
    /// and puts the cursor into a form that came by itself. Meant to run
    /// after every update.
    pub fn shown(&mut self, free: bool) -> Task<Message> {
        let signs_in = self.busy
            || self.pending.is_some()
            || self.two_factor.is_some()
            || self.http_question.is_some();
        if signs_in {
            return Task::none();
        }
        if self.meta_due {
            return self.ask_meta();
        }
        let form = self.rules.password && self.meta.as_ref().is_some_and(|m| m.show_form);
        if !(self.focus_due && free && form) || self.token_mode {
            return Task::none();
        }
        self.focus_due = false;
        let field = if self.user.is_empty() {
            USER_ID
        } else {
            PASSWORD_ID
        };
        iced::advanced::widget::operate(FocusIfNone {
            field: field.into(),
            taken: false,
        })
    }

    /// The screen came while the person may have been typing elsewhere: the
    /// form takes no cursor by itself, so that a message does not end up in it.
    /// "Retry" and a click do.
    pub fn leave_cursor(&mut self) {
        self.focus_due = false;
    }

    /// Uses `tls` from the next request on (the certificate rule of the
    /// policy changed); requests already running keep theirs.
    pub fn set_tls(&mut self, tls: TlsContext) -> Result<(), rocketchat::Error> {
        self.rest = RestClient::new(self.server.clone(), &tls)?;
        self.tls = tls;
        Ok(())
    }

    /// The TLS context of the screen's requests.
    #[cfg(test)]
    pub(crate) fn tls(&self) -> &TlsContext {
        &self.tls
    }

    /// The sign-in methods the policy allows.
    pub fn rules(&self) -> &SignInRules {
        &self.rules
    }

    /// The policy removes something this screen would show: the token
    /// entry, or a form the server offers (or may offer: its settings are
    /// not loaded yet).
    fn policy_hides_something(&self) -> bool {
        !self.rules.token
            || (!self.rules.password && self.meta.as_ref().is_none_or(|m| m.show_form))
    }

    /// Applies the policy's sign-in rules at once (they are view state): a
    /// method turned off leaves the screen, a typed password or token is
    /// dropped, and a code dialog of a password sign-in closes. A request
    /// already sent finishes.
    pub fn set_rules(&mut self, rules: SignInRules) {
        self.http_question = None;
        if !rules.password {
            self.password.clear();
            if self
                .two_factor
                .as_ref()
                .is_some_and(|tf| !tf.unconfirmed && sends_password(&tf.request))
            {
                self.two_factor = None;
                self.busy = false;
            }
        }
        if !rules.token {
            self.token_mode = false;
            self.pat_token.clear();
        }
        self.rules = rules;
    }

    /// Where the sign-out of a login that comes too late is counted.
    pub(crate) fn set_revocations(&mut self, revocations: &Revocations) {
        self.revocations = revocations.clone();
    }

    pub fn http_confirmed(&self) -> bool {
        self.http_confirmed
    }

    /// Whether secrets may go to this server over plain http without a
    /// question. Taken back, a browser login under way ends: its token would
    /// come over the same connection.
    pub fn set_http_confirmed(&mut self, confirmed: bool) {
        if self.http_confirmed && !confirmed && insecure_url(&self.server) {
            self.cancel_pending();
        }
        self.http_confirmed = confirmed;
        self.http_question = None;
    }

    /// Whether `step`, which sends a secret or asks for one to be sent back,
    /// has to wait for the user's answer about plain http; the question then
    /// shows. Nothing else changes.
    fn http_asks(&mut self, step: Message) -> bool {
        let ask = insecure_url(&self.server) && !self.http_confirmed;
        if ask {
            self.http_question = Some(HttpQuestion {
                step,
                armed: false,
                stamp: 0,
            });
        }
        ask
    }

    /// The question about plain http is on screen: `true` when it was not
    /// before. It can be answered with yes from [`Message::HttpArm`] with
    /// this `stamp` on, so a click or key meant for what it covers cannot.
    pub fn http_question_shown(&mut self, stamp: u64) -> bool {
        match self.http_question.as_mut() {
            Some(q) if q.stamp == 0 => {
                q.stamp = stamp;
                true
            }
            _ => false,
        }
    }

    /// The question, if any, is covered or out of sight.
    pub fn http_question_hidden(&mut self) {
        if let Some(q) = self.http_question.as_mut() {
            q.armed = false;
            q.stamp = 0;
        }
    }

    #[cfg(test)]
    pub(crate) fn http_stamp(&self) -> Option<u64> {
        self.http_question.as_ref().map(|q| q.stamp)
    }

    pub fn pending_login(&self) -> Option<&PendingLogin> {
        self.pending.as_ref().map(|p| &p.login)
    }

    pub fn cancel_pending(&mut self) {
        self.pending = None;
    }

    /// [`Self::cancel_pending`] for a server nothing may be sent to any more.
    pub fn suspend(&mut self) {
        if let Some(poll) = self.pending.take().and_then(|p| p.poll) {
            let _ = poll.stop.send(true);
        }
    }

    /// Finishes a pending login with credentials from a matched deep link.
    pub fn complete_with(&mut self, request: LoginRequest) -> Task<Message> {
        // The server takes a SAML credential once: a request of the poll that
        // is on its way with it may bring the login that the link is for.
        let poll = self
            .pending
            .as_mut()
            .and_then(|p| p.poll.take())
            .filter(|p| same_credential(&p.request, &request));
        self.cancel_pending();
        self.run_login_from(request, None, false, poll)
    }

    /// Logs in with credentials from an unauthenticated link (a SAML token the
    /// app did not generate). The result, also after a 2FA round, comes back
    /// as [`Out::Unconfirmed`], never as [`Out::LoggedIn`]. The pending login
    /// stays: the confirmation is bound to it.
    pub fn complete_unconfirmed(&mut self, request: LoginRequest) -> Task<Message> {
        if let Some(p) = self.pending.as_mut() {
            p.poll = None;
        }
        self.two_factor = None;
        self.run_login_from(request, None, true, None)
    }

    /// An `error` deep link for this server while a browser login is pending:
    /// shown as a notice; the pending login stays (the link is unauthenticated,
    /// any web page can send one).
    pub fn show_link_error(&mut self, error: &str) {
        let text = t!("login.link_error", error = quote_untrusted(error, 120)).into_owned();
        match self.pending.as_mut() {
            Some(p) => p.error = Some(text),
            None => self.error = Some(text),
        }
    }

    /// Marks the pending login as having received its one SAML link with a
    /// server-generated token.
    pub fn claim_saml(&mut self, credential_token: &str) {
        if let Some(p) = self.pending.as_mut() {
            p.login.saml_claim = Some(credential_token.to_owned());
        }
    }

    pub fn saml_claim_matches(&self, credential_token: &str, now: Instant) -> bool {
        self.pending.as_ref().is_some_and(|p| {
            !p.login.is_expired(now) && p.login.saml_claim.as_deref() == Some(credential_token)
        })
    }

    /// Marks the pending login as having received its one Token link.
    pub fn claim_token(&mut self, credentials: &Credentials) {
        if let Some(p) = self.pending.as_mut() {
            p.login.token_claim = Some(credentials.clone());
        }
    }

    /// Releases the claim of `credentials` (its lookup failed transiently), so
    /// the same link can be delivered again.
    pub fn release_token(&mut self, credentials: &Credentials) {
        if let Some(p) = self.pending.as_mut()
            && p.login.token_claim.as_ref() == Some(credentials)
        {
            p.login.token_claim = None;
        }
    }

    /// The live pending login that accepted exactly `credentials`: from a
    /// Token link, or from the login with a link-supplied SAML token.
    pub fn token_claim_matches(&self, credentials: &Credentials, now: Instant) -> bool {
        self.pending.as_ref().is_some_and(|p| {
            let saml_link =
                matches!(p.login.kind, PendingKind::Saml { .. }) && p.login.saml_claim.is_some();
            (p.login.kind.expects_token() || saml_link)
                && !p.login.is_expired(now)
                && p.login.token_claim.as_ref() == Some(credentials)
        })
    }

    fn run_login(&mut self, request: LoginRequest, code: Option<TwoFactorCode>) -> Task<Message> {
        self.run_login_from(request, code, false, None)
    }

    /// `link`: the request comes from an unauthenticated link; its result is
    /// reported as [`Message::LinkLoginDone`]. `poll`: a poll of the same
    /// request, which goes first.
    fn run_login_from(
        &mut self,
        request: LoginRequest,
        code: Option<TwoFactorCode>,
        link: bool,
        poll: Option<Poll>,
    ) -> Task<Message> {
        self.busy = true;
        self.error = None;
        let rest = self.rest.clone();
        if let Some(tf) = self.two_factor.as_mut() {
            tf.busy = true;
            tf.error = None;
        }
        // Remember the request for a possible 2FA round.
        if link {
            self.link_request = Some(request.clone());
        } else {
            self.last_request = Some(request.clone());
        }
        Task::perform(
            async move {
                if let Some(poll) = poll
                    && let Some(done) = poll.finish().await
                {
                    return Ok(done);
                }
                rest.login(&request, code.as_ref())
                    .await
                    .map_err(Failure::from)
            },
            move |r| {
                if link {
                    Message::LinkLoginDone(r)
                } else {
                    Message::LoginDone(r)
                }
            },
        )
    }

    /// A login call finished; `link`: it was started by an unauthenticated
    /// link, so success is [`Out::Unconfirmed`] and the pending login stays.
    fn login_done(&mut self, result: Res<LoginResult>, link: bool) -> (Task<Message>, Out) {
        self.busy = false;
        match result {
            Ok(r) => {
                self.two_factor = None;
                if link {
                    return (Task::none(), Out::Unconfirmed(Box::new(r)));
                }
                self.cancel_pending();
                self.password.clear();
                (Task::none(), Out::LoggedIn(Box::new(r), TokenKind::Login))
            }
            Err(f) => match f.error() {
                RcError::TwoFactorRequired(ch) => {
                    let request = if link {
                        self.link_request.clone()
                    } else {
                        self.cancel_pending();
                        self.last_request.clone()
                    };
                    let request = request.unwrap_or_else(|| self.form_request());
                    // The policy turned the form off while the password was
                    // on its way: no code dialog that could not be sent, and
                    // no error line (the notice line already says why).
                    if !link && !self.rules.password && sends_password(&request) {
                        self.two_factor = None;
                        self.last_request = None;
                        self.error = None;
                        return (Task::none(), Out::None);
                    }
                    self.two_factor = Some(TwoFactor {
                        request,
                        method: match &ch.method {
                            TwoFactorMethod::Unknown => TwoFactorMethod::Totp,
                            m => m.clone(),
                        },
                        email_or_username: ch.email_or_username.clone().or_else(|| {
                            Some(self.user.trim().to_owned()).filter(|u| !u.is_empty())
                        }),
                        code: String::new(),
                        busy: false,
                        error: None,
                        resent: false,
                        unconfirmed: link,
                    });
                    (iced::widget::operation::focus(CODE_ID), Out::None)
                }
                RcError::TwoFactorInvalid(_) if self.two_factor.is_some() => {
                    if let Some(tf) = self.two_factor.as_mut() {
                        tf.busy = false;
                        tf.error = Some(f.user_text());
                    }
                    (iced::widget::operation::focus(CODE_ID), Out::None)
                }
                _ => {
                    if let Some(tf) = self.two_factor.as_mut() {
                        tf.busy = false;
                        tf.error = Some(f.user_text());
                        return (iced::widget::operation::focus(CODE_ID), Out::None);
                    } else if let Some(p) = self.pending.as_mut() {
                        // Its poll goes on: the failure may be the form's.
                        p.error = Some(f.user_text());
                    } else {
                        self.error = Some(f.user_text());
                    }
                    (Task::none(), Out::None)
                }
            },
        }
    }

    fn form_request(&self) -> LoginRequest {
        let ldap = self.meta.as_ref().is_some_and(|m| m.ldap);
        if ldap {
            LoginRequest::Ldap(LdapLogin {
                username: self.user.trim().to_owned(),
                password: self.password.clone(),
            })
        } else {
            LoginRequest::Password {
                user: self.user.trim().to_owned(),
                password: self.password.clone(),
            }
        }
    }

    fn start_pending(&mut self, kind: PendingKind, label: String, url: String) -> Out {
        self.cancel_pending();
        self.error = None;
        self.pending = Some(Pending {
            login: PendingLogin::new(self.server_id.clone(), self.server.clone(), kind),
            label,
            url: url.clone(),
            paste: String::new(),
            poll: None,
            press_again: false,
            error: None,
        });
        Out::OpenUrl(url)
    }

    fn start_poll(&mut self, request: LoginRequest) -> Task<Message> {
        // A 2FA challenge from the poll must retry this request, not the form.
        self.last_request = Some(request.clone());
        let (stop, stopped) = watch::channel(false);
        let (late_tx, late) = oneshot::channel();
        let poll = poll_login(
            self.server.clone(),
            self.tls.clone(),
            self.rest.clone(),
            request.clone(),
            stopped,
            late_tx,
            self.revocations.clone(),
        );
        if let Some(p) = self.pending.as_mut() {
            p.poll = Some(Poll {
                request,
                late,
                stop,
            });
        }
        Task::future(poll).then(|done| match done {
            Some(r) => Task::done(Message::LoginDone(r)),
            None => Task::none(),
        })
    }

    pub fn update(&mut self, msg: Message) -> (Task<Message>, Out) {
        let none = (Task::none(), Out::None);
        match msg {
            Message::MetaLoaded(Ok((_, meta))) => {
                self.meta = Some(meta);
                self.meta_error = None;
                self.meta_task = None;
                self.meta_due = false;
            }
            Message::MetaLoaded(Err(e)) => {
                self.meta_error = Some(e.user_text());
                self.meta_task = None;
                self.meta_due = false;
                if is_unreached(e.error()) {
                    self.meta_unreached = self.meta_unreached.saturating_add(1);
                    let wait = unreached_wait(self.meta_unreached);
                    let pause =
                        Task::perform(async move { tokio::time::sleep(wait).await }, |()| {
                            Message::MetaPauseOver
                        });
                    return (self.run_meta(pause), Out::None);
                }
                if let RcError::RateLimited {
                    retry_after: Some(wait),
                    ..
                } = e.error()
                    && !self.meta_asked_again
                {
                    self.meta_asked_again = true;
                    let wait = options_wait(*wait);
                    let task = Task::perform(async move { tokio::time::sleep(wait).await }, |()| {
                        Message::MetaPauseOver
                    });
                    return (self.run_meta(task), Out::None);
                }
            }
            Message::MetaPauseOver => self.meta_due = self.meta_error.is_some(),
            // The options are there or on their way already.
            Message::RetryMeta if self.meta_error.is_none() => {}
            Message::RetryMeta => {
                self.meta_error = None;
                self.meta_unreached = 0;
                self.focus_due = true;
                return (self.ask_meta(), Out::None);
            }
            Message::User(s) => self.user = s,
            // The policy turned the form off: nothing takes or submits a
            // password.
            Message::Password(s) => {
                if self.rules.password {
                    self.password = s;
                }
            }
            Message::SubmitUser | Message::Submit if !self.rules.password => return none,
            Message::SubmitCode
                if !self.rules.password
                    && self
                        .two_factor
                        .as_ref()
                        .is_some_and(|tf| sends_password(&tf.request)) =>
            {
                return none;
            }
            // The token login is off: no entry, no check, no sign-in.
            Message::ShowToken(true)
            | Message::PatUserId(_)
            | Message::PatToken(_)
            | Message::SubmitPat
                if !self.rules.token =>
            {
                return none;
            }
            Message::PatChecked(..) if !self.rules.token => {
                self.busy = false;
                return none;
            }
            Message::SubmitUser if self.password.is_empty() && !self.user.trim().is_empty() => {
                return (iced::widget::operation::focus(PASSWORD_ID), Out::None);
            }
            Message::SubmitUser => return self.update(Message::Submit),
            Message::Submit => {
                if self.busy || self.user.trim().is_empty() || self.password.is_empty() {
                    return none;
                }
                if self.http_asks(Message::Submit) {
                    return none;
                }
                self.two_factor = None;
                let req = self.form_request();
                return (self.run_login(req, None), Out::None);
            }
            Message::LoginDone(result) => return self.login_done(result, false),
            Message::LinkLoginDone(result) => return self.login_done(result, true),
            Message::Code(s) => {
                if let Some(tf) = self.two_factor.as_mut() {
                    tf.code = s;
                }
            }
            Message::SubmitCode => {
                let Some(tf) = self.two_factor.as_ref() else {
                    return none;
                };
                if tf.busy || tf.code.trim().is_empty() {
                    return none;
                }
                let (req, link) = (tf.request.clone(), tf.unconfirmed);
                let code = match &tf.method {
                    TwoFactorMethod::Password => TwoFactorCode::password(&tf.code),
                    m => TwoFactorCode::new(&tf.code, m.clone()),
                };
                if self.http_asks(Message::SubmitCode) {
                    return none;
                }
                return (self.run_login_from(req, Some(code), link, None), Out::None);
            }
            Message::ResendCode => {
                let Some(who) = self
                    .two_factor
                    .as_ref()
                    .and_then(|tf| tf.email_or_username.clone())
                else {
                    return none;
                };
                let rest = self.rest.clone();
                return (
                    Task::perform(
                        async move { rest.send_email_2fa_code(&who).await.map_err(Failure::from) },
                        Message::CodeResent,
                    ),
                    Out::None,
                );
            }
            Message::CodeResent(r) => {
                if let Some(tf) = self.two_factor.as_mut() {
                    match r {
                        Ok(()) => tf.resent = true,
                        Err(e) => tf.error = Some(e.user_text()),
                    }
                    // The resend button took the focus from the code field.
                    return (iced::widget::operation::focus(CODE_ID), Out::None);
                }
            }
            Message::CancelCode => {
                // The pending login of a link-supplied token has nothing
                // left to wait for.
                if self.two_factor.as_ref().is_some_and(|tf| tf.unconfirmed) {
                    self.cancel_pending();
                }
                self.two_factor = None;
                self.busy = false;
            }
            Message::Service(i) => {
                let Some(service) = self.meta.as_ref().and_then(|m| m.services.get(i)).cloned()
                else {
                    return none;
                };
                if self.http_asks(Message::Service(i)) {
                    return none;
                }
                return self.start_service(&service);
            }
            Message::BrowserLogin => {
                if self.http_asks(Message::BrowserLogin) {
                    return none;
                }
                let url = browser_login_url(&self.server);
                let out =
                    self.start_pending(PendingKind::Browser, t!("login.browser").into_owned(), url);
                return (Task::none(), out);
            }
            Message::OpenAgain => {
                if let Some(p) = &self.pending {
                    return (Task::none(), Out::OpenUrl(p.url.clone()));
                }
            }
            Message::CancelPending => self.cancel_pending(),
            Message::HttpArm(stamp) => {
                if let Some(q) = self.http_question.as_mut()
                    && q.stamp == stamp
                    && stamp != 0
                {
                    q.armed = true;
                }
            }
            Message::HttpGoOn => {
                if let Some(q) = self.http_question.take_if(|q| q.armed) {
                    self.http_confirmed = true;
                    return self.update(q.step);
                }
            }
            Message::HttpCancel => {
                self.http_question = None;
                if self.two_factor.is_some() {
                    // The code dialog comes back in place of the question.
                    return (iced::widget::operation::focus(CODE_ID), Out::None);
                }
            }
            Message::Paste(s) => {
                if let Some(p) = self.pending.as_mut() {
                    p.paste = s;
                    p.error = None;
                }
            }
            Message::SubmitPaste => {
                if let Some(p) = self.pending.as_mut() {
                    let link = p.paste.trim().to_owned();
                    if rocketchat::auth::parse_deep_link(&link).is_none() {
                        p.error = Some(t!("login.paste_invalid").into_owned());
                        return none;
                    }
                    p.paste.clear();
                    return (Task::none(), Out::DeepLink(link));
                }
            }
            Message::RegisterHandler => return (Task::none(), Out::RegisterHandler),
            Message::ShowToken(on) => {
                self.token_mode = on;
                self.error = None;
            }
            Message::PatUserId(s) => self.pat_user_id = s,
            Message::PatToken(s) => self.pat_token = s,
            Message::SubmitPat => {
                let creds = Credentials::new(self.pat_user_id.trim(), self.pat_token.trim());
                if creds.user_id.is_empty() || creds.auth_token.is_empty() || self.busy {
                    return none;
                }
                if self.http_asks(Message::SubmitPat) {
                    return none;
                }
                self.busy = true;
                self.error = None;
                let tls = self.tls.clone();
                let server = self.server.clone();
                let c = creds.clone();
                return (
                    Task::perform(
                        async move {
                            let rest = RestClient::new(server, &tls)?;
                            rest.set_credentials(Some(c));
                            rest.me().await
                        },
                        move |r| Message::PatChecked(creds.clone(), r.map_err(Failure::from)),
                    ),
                    Out::None,
                );
            }
            Message::PatChecked(creds, r) => {
                self.busy = false;
                match r {
                    Ok(me) if me.id == creds.user_id => {
                        self.pat_token.clear();
                        return (
                            Task::none(),
                            Out::LoggedIn(
                                Box::new(LoginResult {
                                    user_id: creds.user_id,
                                    auth_token: creds.auth_token,
                                    me: Some(me),
                                }),
                                TokenKind::Pat,
                            ),
                        );
                    }
                    Ok(_) => self.error = Some(t!("login.pat_mismatch").into_owned()),
                    Err(e) => self.error = Some(e.user_text()),
                }
            }
        }
        none
    }

    fn start_service(&mut self, service: &LoginServiceConfig) -> (Task<Message>, Out) {
        let label = service.button_label();
        let Some(meta) = self.meta.as_ref() else {
            return (Task::none(), Out::None);
        };
        match rustket_core::login::start_service(&self.server, meta, service) {
            Ok(start) => {
                let press_again = start.kind == PendingKind::Browser;
                let out = self.start_pending(start.kind, label, start.url);
                if let Some(p) = self.pending.as_mut() {
                    p.press_again = press_again;
                }
                let poll = match start.poll {
                    Some(request) => self.start_poll(request),
                    None => Task::none(),
                };
                (poll, out)
            }
            Err(StartError::Unavailable) => {
                self.error = Some(t!("login.service_unavailable").into_owned());
                (Task::none(), Out::None)
            }
            Err(StartError::Rc(e)) => {
                self.error = Some(crate::error::user_text(&e));
                (Task::none(), Out::None)
            }
        }
    }

    pub fn view(&self) -> Element<'_, Message> {
        let title = match &self.meta {
            Some(m) => t!("login.title", site = m.site_name).into_owned(),
            None => t!("login.title_generic").into_owned(),
        };
        let mut body = column![].spacing(SPACE_4);
        if let Some(reason) = &self.reason {
            body = body.push(banner(BannerKind::Warning, reason.clone(), None));
        }
        let insecure = insecure_url(&self.server);
        if insecure {
            body = body.push(banner(BannerKind::Warning, t!("login.http_warning"), None));
        }
        let notice = self.policy_hides_something().then(|| {
            row![
                rustket_ui::icon::sized(Icon::Lock, TEXT_CAPTION).style(style::text_secondary),
                text(self.rules.notice())
                    .size(TEXT_CAPTION)
                    .style(style::text_secondary)
                    .wrapping(rustket_ui::widget::text::Wrapping::WordOrGlyph),
            ]
            .spacing(SPACE_1)
            .align_y(Alignment::Center)
            .into()
        });
        let mut ways = column![].spacing(SPACE_4);
        if let Some(p) = &self.pending {
            ways = ways.push(self.pending_view(p));
        } else if self.token_mode && self.rules.token {
            // Before the state of the options: it needs none of them.
            ways = ways.push(self.token_view());
        } else if let Some(err) = &self.meta_error {
            ways = ways.push(banner(
                BannerKind::Error,
                err.clone(),
                Some((t!("login.retry").into_owned(), Message::RetryMeta)),
            ));
            // No form: whether it would sign in through LDAP is not known.
            let rest = self.ways_without_options(column![].spacing(SPACE_3));
            ways = ways.push(above(self.error_banner(), SPACE_3, rest));
        } else if self.meta.is_none() {
            ways = ways.push(
                container(spinner(24.0))
                    .center_x(Length::Fill)
                    .padding(SPACE_4),
            );
        } else {
            ways = ways.push(self.form_view());
        }
        // The notice can go when the options come, with a field in use below.
        body = body.push(above(notice, SPACE_4, ways));
        let address = if insecure {
            self.server.as_str().to_owned()
        } else {
            self.server.host()
        };
        super::card(title, Some(address), body.into())
    }

    fn form_view(&self) -> Element<'_, Message> {
        let Some(meta) = &self.meta else {
            return column![].into();
        };
        let mut col = column![].spacing(SPACE_3);
        // The policy hides the form whatever the server's setting says.
        let show_form = meta.show_form && self.rules.password;
        if show_form {
            let (user_label, user_ph) = if meta.ldap {
                (t!("login.ldap_user"), t!("login.ldap_user_placeholder"))
            } else {
                (t!("login.user"), t!("login.user_placeholder"))
            };
            let can_submit = !self.user.trim().is_empty() && !self.password.is_empty();
            col = col
                .push(
                    text_field(user_label, &self.user, Message::User)
                        .placeholder(user_ph)
                        .id(USER_ID)
                        .on_submit(Message::SubmitUser),
                )
                .push(
                    text_field(t!("login.password"), &self.password, Message::Password)
                        .password(true)
                        .id(PASSWORD_ID)
                        .on_submit(Message::Submit),
                )
                .push(
                    primary_button(t!("login.sign_in"), can_submit.then_some(Message::Submit))
                        .loading(self.busy && self.two_factor.is_none())
                        .width(Length::Fill),
                );
        }
        if !meta.services.is_empty() {
            if show_form {
                col = col.push(or_divider());
            }
            for (i, s) in meta.services.iter().enumerate() {
                col = col.push(service_button(s, Message::Service(i)));
            }
        }
        if show_form && meta.services.is_empty() {
            col = col.push(or_divider());
        }
        let col = self.ways_without_options(col);
        // A failed sign-in must not shift the fields (and move the focus).
        above(self.error_banner(), SPACE_3, col).into()
    }

    /// `col` with the ways in that need none of the server's options.
    fn ways_without_options<'a>(
        &self,
        col: iced::widget::Column<'a, Message>,
    ) -> iced::widget::Column<'a, Message> {
        // Always offered: with neither the form nor a service it is the
        // way in.
        let col = col.push(
            secondary_button(t!("login.browser"), Some(Message::BrowserLogin))
                .icon(Icon::Globe)
                .width(Length::Fill),
        );
        if !self.rules.token {
            return col;
        }
        col.push(
            ghost_button(t!("login.use_token"), Some(Message::ShowToken(true)))
                .icon(Icon::Key)
                .width(Length::Fill),
        )
    }

    fn error_banner(&self) -> Option<Element<'_, Message>> {
        self.error
            .as_ref()
            .map(|err| banner(BannerKind::Error, err.clone(), None))
    }

    fn token_view(&self) -> Element<'_, Message> {
        let can = !self.pat_user_id.trim().is_empty() && !self.pat_token.trim().is_empty();
        let help = text(t!("login.token_help"))
            .size(TEXT_CAPTION)
            .style(style::text_secondary);
        let fields = column![]
            .spacing(SPACE_3)
            .push(
                text_field(
                    t!("login.token_user_id"),
                    &self.pat_user_id,
                    Message::PatUserId,
                )
                .on_submit(Message::SubmitPat),
            )
            .push(
                text_field(t!("login.token"), &self.pat_token, Message::PatToken)
                    .password(true)
                    .on_submit(Message::SubmitPat),
            )
            .push(
                primary_button(t!("login.sign_in"), can.then_some(Message::SubmitPat))
                    .loading(self.busy)
                    .width(Length::Fill),
            )
            .push(
                ghost_button(t!("login.back"), Some(Message::ShowToken(false))).width(Length::Fill),
            );
        column![help, above(self.error_banner(), SPACE_3, fields)]
            .spacing(SPACE_3)
            .into()
    }

    fn pending_view<'a>(&'a self, p: &'a Pending) -> Element<'a, Message> {
        let polling = matches!(
            p.login.kind,
            PendingKind::Saml { .. } | PendingKind::Cas { .. }
        );
        let col = column![
            row![
                spinner(18.0),
                text(t!("login.pending_title", service = p.label))
                    .size(TEXT_BODY + 1.0)
                    .font(font_medium())
            ]
            .spacing(SPACE_2)
            .align_y(Alignment::Center),
            text(if polling {
                t!("login.pending_polling")
            } else if p.press_again {
                t!("login.pending_press_again", service = p.label)
            } else {
                t!("login.pending_help")
            })
            .size(TEXT_BODY)
            .style(style::text_secondary),
        ]
        .spacing(SPACE_3);
        let mut rest = column![].spacing(SPACE_3).push(
            row![
                secondary_button(t!("login.open_again"), Some(Message::OpenAgain))
                    .icon(Icon::ExternalLink)
                    .width(Length::Fill),
                ghost_button(t!("login.cancel"), Some(Message::CancelPending)),
            ]
            .spacing(SPACE_2),
        );
        // Without the modern flow, Rocket.Chat 8.9.1+ signs the browser in
        // with a SAML token it generated and never hands it to the app; the
        // browser session can still be passed on through "sign in with browser".
        let saml_handoff = self.meta.as_ref().is_some_and(|m| m.modern_oauth);
        if matches!(p.login.kind, PendingKind::Saml { .. }) && !saml_handoff {
            rest = rest.push(banner(
                BannerKind::Info,
                t!("login.saml_browser_hint"),
                Some((
                    t!("login.saml_browser_continue").into_owned(),
                    Message::BrowserLogin,
                )),
            ));
        }
        if !polling {
            rest = rest.push(rule::horizontal(1)).push(
                text_field(t!("login.paste_label"), &p.paste, Message::Paste)
                    .placeholder("rocketchat://auth?…")
                    .help(t!("login.paste_help"))
                    .on_submit(Message::SubmitPaste),
            );
            rest = rest.push(
                secondary_button(
                    t!("login.paste_submit"),
                    (!p.paste.trim().is_empty()).then_some(Message::SubmitPaste),
                )
                .width(Length::Fill),
            );
            if !self.handler_registered && !crate::url_handler::MANAGED_BY_BUNDLE {
                rest = rest.push(banner(
                    BannerKind::Info,
                    t!("login.handler_hint"),
                    Some((
                        t!("login.register_handler").into_owned(),
                        Message::RegisterHandler,
                    )),
                ));
            }
        }
        let error = p
            .error
            .as_ref()
            .map(|err| banner(BannerKind::Error, err.clone(), None));
        col.push(above(error, SPACE_3, rest)).into()
    }

    /// The message that closes [`Self::overlay`] (Escape, the backdrop).
    pub fn dismiss_overlay(&self) -> Message {
        if self.http_question.is_some() {
            Message::HttpCancel
        } else {
            Message::CancelCode
        }
    }

    /// The question before the first secret goes out over plain http.
    fn http_dialog(&self, armed: bool) -> Element<'_, Message> {
        let question = t!("login.http_question", server = self.server.as_str());
        let answers = http_answers(
            t!("login.cancel").into_owned(),
            t!("login.http_go_on").into_owned(),
            armed,
        );
        dialog(
            t!("login.title_generic"),
            column![
                banner(BannerKind::Warning, t!("login.http_warning"), None),
                text(question)
                    .size(TEXT_BODY)
                    .wrapping(rustket_ui::widget::text::Wrapping::WordOrGlyph),
                container(answers).align_right(Length::Fill),
            ]
            .spacing(SPACE_3),
            Vec::new(),
            Some(Message::HttpCancel),
        )
    }

    /// The question about plain http, or the 2FA dialog.
    pub fn overlay(&self) -> Option<Element<'_, Message>> {
        if let Some(q) = &self.http_question {
            return Some(self.http_dialog(q.armed));
        }
        let tf = self.two_factor.as_ref()?;
        let (help, label) = match tf.method {
            TwoFactorMethod::Email => (
                t!(
                    "login.tfa_email_help",
                    who = tf.email_or_username.clone().unwrap_or_default()
                ),
                t!("login.tfa_code"),
            ),
            TwoFactorMethod::Password => (t!("login.tfa_password_help"), t!("login.password")),
            _ => (t!("login.tfa_totp_help"), t!("login.tfa_code")),
        };
        let mut body =
            column![text(help).size(TEXT_BODY).style(style::text_secondary)].spacing(SPACE_3);
        body = body.push(
            text_field(label, &tf.code, Message::Code)
                .password(tf.method == TwoFactorMethod::Password)
                .placeholder(if tf.method == TwoFactorMethod::Password {
                    String::new()
                } else {
                    "123456".to_owned()
                })
                .id(CODE_ID)
                .error(tf.error.clone())
                .on_submit(Message::SubmitCode),
        );
        if tf.method == TwoFactorMethod::Email {
            body = body.push(
                row![
                    ghost_button(t!("login.tfa_resend"), Some(Message::ResendCode))
                        .icon(Icon::RefreshCw),
                    text(if tf.resent {
                        t!("login.tfa_resent").into_owned()
                    } else {
                        String::new()
                    })
                    .size(TEXT_CAPTION)
                    .style(style::text_success),
                ]
                .spacing(SPACE_2)
                .align_y(Alignment::Center),
            );
        }
        Some(dialog(
            t!("login.tfa_title"),
            body,
            vec![
                secondary_button(t!("login.cancel"), Some(Message::CancelCode)).into(),
                primary_button(
                    t!("login.tfa_verify"),
                    (!tf.code.trim().is_empty()).then_some(Message::SubmitCode),
                )
                .loading(tf.busy)
                .into(),
            ],
            Some(Message::CancelCode),
        ))
    }
}

/// The buttons of the question about plain http: one below the other where
/// both do not fit (a large interface scale).
fn http_answers<'a>(cancel: String, go_on: String, armed: bool) -> Element<'a, Message> {
    row![
        secondary_button(cancel, Some(Message::HttpCancel)),
        secondary_button(go_on, armed.then_some(Message::HttpGoOn)),
    ]
    .spacing(SPACE_2)
    .wrap()
    .into()
}

/// How long to wait before asking for the options again, after a rate limit
/// said to last `limit`. It is counted from the server's clock to this
/// computer's: some seconds are added for a clock that is ahead, and one that
/// is behind makes it no longer than the server's default window (60 s,
/// `API_Enable_Rate_Limiter_Limit_Time_Default`).
fn options_wait(limit: Duration) -> Duration {
    limit.min(Duration::from_secs(60)) + Duration::from_secs(5)
}

/// How long to wait before asking for the options again by itself after the
/// server was not reached `failures` times in a row: 5 s, doubling, at most a
/// minute.
fn unreached_wait(failures: u32) -> Duration {
    rustket_core::inbox::load::retry_delay(failures).min(Duration::from_secs(60))
}

/// Gives the cursor to `field`, unless something has it.
struct FocusIfNone {
    field: Id,
    taken: bool,
}

impl<T: 'static> Operation<T> for FocusIfNone {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<T>)) {
        operate(self);
    }

    fn focusable(&mut self, _: Option<&Id>, _: Rectangle, state: &mut dyn Focusable) {
        self.taken |= state.is_focused();
    }

    fn finish(&self) -> Outcome<T> {
        if self.taken {
            return Outcome::None;
        }
        Outcome::Chain(Box::new(focusable::focus(self.field.clone())))
    }
}

fn meta_task(rest: RestClient) -> Task<Message> {
    Task::perform(
        async move { fetch_meta(&rest).await.map_err(Failure::from) },
        Message::MetaLoaded,
    )
}

/// Whether both log in with the same one-time credential.
fn same_credential(a: &LoginRequest, b: &LoginRequest) -> bool {
    use LoginRequest::{Cas, Saml};
    match (a, b) {
        (
            Saml {
                credential_token: a,
            },
            Saml {
                credential_token: b,
            },
        )
        | (
            Cas {
                credential_token: a,
            },
            Cas {
                credential_token: b,
            },
        ) => a == b,
        _ => false,
    }
}

/// Polls a SAML/CAS login until it succeeds, needs 2FA, or [`POLL_LIMIT`] passes.
/// The result of the poll; `None` when it was stopped. A login made by the
/// request that was then on its way goes to `late`, or is signed out again
/// when nobody waits there.
async fn poll_login(
    server: ServerUrl,
    tls: TlsContext,
    rest: RestClient,
    request: LoginRequest,
    stop: watch::Receiver<bool>,
    late: oneshot::Sender<LoginResult>,
    revocations: Revocations,
) -> Option<Res<LoginResult>> {
    let result =
        rustket_core::login::poll_login_until_stopped(&rest, &request, stop.clone()).await?;
    match result {
        Ok(r) if stop.has_changed().is_err() => {
            if let Err(r) = late.send(r)
                && !*stop.borrow()
            {
                let sign_out = sign_out_unused(server, tls, r.credentials());
                revocations.track(sign_out).await;
            }
            None
        }
        r => Some(r.map_err(Failure::from)),
    }
}

/// Signs a login out on the server that the app obtained and nobody will use.
/// Quiet: there is nothing for the user to do when it fails.
pub async fn sign_out_unused(server: ServerUrl, tls: TlsContext, credentials: Credentials) {
    match revoke(server, tls, credentials).await {
        Ok(()) => tracing::debug!("signed an unused login out"),
        Err(e) => tracing::debug!(error = %e, "an unused login was not signed out"),
    }
}

/// Ends `credentials` on the server with themselves; tokens the server does
/// not know (any more) are ended. A gateway's 401 says nothing of the token.
pub async fn revoke(
    server: ServerUrl,
    tls: TlsContext,
    credentials: Credentials,
) -> rocketchat::Result<()> {
    let rest = RestClient::new(server, &tls)?;
    rest.set_credentials(Some(credentials));
    match tokio::time::timeout(crate::app::LOGOUT_TIMEOUT, rest.logout()).await {
        Ok(Err(e)) if e.is_not_logged_in() => Ok(()),
        Ok(r) => r,
        Err(_) => Err(RcError::Timeout("logout")),
    }
}

fn or_divider<'a>() -> Element<'a, Message> {
    row![
        rule::horizontal(1),
        text(t!("login.or"))
            .size(TEXT_CAPTION)
            .style(style::text_hint),
        rule::horizontal(1),
    ]
    .spacing(SPACE_2)
    .align_y(Alignment::Center)
    .into()
}

/// `#rgb` / `#rrggbb` → colour.
pub fn parse_color(s: &str) -> Option<Color> {
    let h = s.trim().strip_prefix('#')?;
    if !h.is_ascii() {
        return None;
    }
    let expand = |c: char| u8::from_str_radix(&format!("{c}{c}"), 16).ok();
    match h.len() {
        3 => {
            let mut it = h.chars();
            Some(Color::from_rgb8(
                expand(it.next()?)?,
                expand(it.next()?)?,
                expand(it.next()?)?,
            ))
        }
        6 => Some(Color::from_rgb8(
            u8::from_str_radix(&h[0..2], 16).ok()?,
            u8::from_str_radix(&h[2..4], 16).ok()?,
            u8::from_str_radix(&h[4..6], 16).ok()?,
        )),
        _ => None,
    }
}

fn service_button<'a>(s: &LoginServiceConfig, msg: Message) -> Element<'a, Message> {
    let bg = s.button_color.as_deref().and_then(parse_color);
    let fg = s.button_label_color.as_deref().and_then(parse_color);
    let label = t!("login.continue_with", service = s.button_label()).into_owned();
    button(
        container(text(label).size(TEXT_BODY).font(font_medium()))
            .center_x(Length::Fill)
            .center_y(Length::Fill),
    )
    .width(Length::Fill)
    .height(36)
    .padding([0.0, SPACE_1])
    .style(move |theme: &Theme, status| {
        let t = tokens(theme);
        let base = bg.unwrap_or(t.surface_raised);
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        let bgc = if hovered {
            Color { a: 0.88, ..base }
        } else {
            base
        };
        button::Style {
            background: Some(Background::Color(bgc)),
            text_color: fg.unwrap_or(t.text_primary),
            border: Border {
                radius: radius_md().into(),
                width: if bg.is_some() { 0.0 } else { 1.0 },
                color: t.border_strong,
            },
            ..button::Style::default()
        }
    })
    .on_press(msg)
    .into()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn colours() {
        assert_eq!(parse_color("#FFFFFF"), Some(Color::WHITE));
        assert_eq!(parse_color("#000"), Some(Color::BLACK));
        assert_eq!(parse_color("1d74f5"), None);
        assert_eq!(parse_color("#12"), None);
    }

    /// Review #14: no panic on multibyte input.
    #[test]
    fn colour_with_multibyte_chars() {
        assert_eq!(parse_color("#aééa"), None);
        assert_eq!(parse_color("#ééé"), None);
    }

    fn login_with(services: Vec<LoginServiceConfig>) -> Login {
        let server = ServerUrl::parse("http://localhost:3000").unwrap();
        let tls = rocketchat::TlsConfig::new().build().unwrap();
        let meta = LoginMeta {
            site_name: "x".into(),
            show_form: true,
            services,
            ..Default::default()
        };
        Login::new(ServerId("s".into()), server, tls, Some(meta), None)
            .unwrap()
            .0
    }

    /// A login screen with typed secrets, for the server `url`, with each
    /// step that sends one or has one sent back.
    fn ways_in(url: &str, ldap: bool) -> (Login, Vec<Message>) {
        let service = |name: &str| LoginServiceConfig {
            service: Some(name.into()),
            client_id: Some("C".into()),
            ..Default::default()
        };
        let tls = rocketchat::TlsConfig::new().build().unwrap();
        let meta = LoginMeta {
            site_name: "x".into(),
            show_form: true,
            ldap,
            services: vec![service("saml"), service("github")],
            ..Default::default()
        };
        let server = ServerUrl::parse(url).unwrap();
        let mut l = Login::new(ServerId("s".into()), server, tls, Some(meta), None)
            .unwrap()
            .0;
        l.user = "alice".into();
        l.password = "secret".into();
        l.pat_user_id = "U1".into();
        l.pat_token = "T1".into();
        let steps = vec![
            Message::Submit,
            Message::SubmitUser,
            Message::SubmitPat,
            Message::Service(0),
            Message::Service(1),
            Message::BrowserLogin,
        ];
        (l, steps)
    }

    /// The answer yes, to a question that has been on screen long enough.
    fn go_on(l: &mut Login) -> (Task<Message>, Out) {
        assert!(l.http_question_shown(7));
        let _ = l.update(Message::HttpArm(7));
        l.update(Message::HttpGoOn)
    }

    /// Whether anything of a sign-in is under way.
    fn under_way(l: &Login, task: &Task<Message>, out: &Out) -> bool {
        l.busy || l.pending.is_some() || task.units() > 0 || !matches!(out, Out::None)
    }

    /// On plain http every way in waits for one answer, which leaves what was
    /// typed in place; after a yes the step goes on and nothing asks again.
    #[tokio::test]
    async fn http_waits_for_the_confirmation() {
        const URL: &str = "http://chat.example.org:3000";
        for ldap in [false, true] {
            for i in 0..ways_in(URL, ldap).1.len() {
                let (mut l, steps) = ways_in(URL, ldap);
                let step = || steps[i].clone();
                for _ in 0..2 {
                    let (task, out) = l.update(step());
                    assert!(!under_way(&l, &task, &out), "{:?} went on", step());
                    let t = crate::tree_probe::texts(l.overlay().expect("the question"));
                    assert!(t.iter().any(|t| t.contains(URL)), "{t:?}");
                    assert!(has(&t, &t!("login.http_warning")), "{t:?}");
                    assert!(matches!(l.dismiss_overlay(), Message::HttpCancel));
                    let (task, out) = l.update(l.dismiss_overlay());
                    assert!(!under_way(&l, &task, &out), "{:?}", step());
                    assert!(l.overlay().is_none() && !l.http_confirmed());
                    let typed = [&l.user, &l.password, &l.pat_user_id, &l.pat_token];
                    assert_eq!(typed, ["alice", "secret", "U1", "T1"]);
                    // A late answer to a question that is gone.
                    let (task, out) = l.update(Message::HttpGoOn);
                    assert!(!under_way(&l, &task, &out) && !l.http_confirmed());
                }
                let _ = l.update(step());
                let (task, out) = go_on(&mut l);
                assert!(under_way(&l, &task, &out), "{:?} did not go on", step());
                assert!(l.http_confirmed() && l.overlay().is_none());
                l.busy = false;
                l.cancel_pending();
                for next in &steps {
                    let (task, out) = l.update(next.clone());
                    assert!(under_way(&l, &task, &out), "{next:?} asked again");
                    l.busy = false;
                    l.cancel_pending();
                }
            }
        }
    }

    /// A two-factor code waits as well when the agreement was taken back, and
    /// the browser login under way ends.
    #[tokio::test]
    async fn an_agreement_taken_back_asks_again() {
        use crate::tree_probe::focus_after;
        let (mut l, _) = ways_in("http://chat.example.org", false);
        l.set_http_confirmed(true);
        let _ = l.update(Message::BrowserLogin);
        assert!(l.pending.is_some());
        let _ = l.update(two_factor_challenge());
        let _ = l.update(Message::Code("123456".into()));
        let _ = l.update(Message::BrowserLogin);
        l.set_http_confirmed(false);
        assert!(l.pending.is_none());
        let (task, out) = l.update(Message::SubmitCode);
        assert!(!under_way(&l, &task, &out));
        let (task, _) = l.update(l.dismiss_overlay());
        assert_eq!(
            focus_after(l.overlay().unwrap(), None, task),
            [Some(iced::advanced::widget::Id::new(CODE_ID))]
        );
        assert_eq!(l.two_factor.as_ref().unwrap().code, "123456");
        let _ = l.update(Message::SubmitCode);
        let (task, _) = go_on(&mut l);
        assert!(l.busy && task.units() > 0);
    }

    /// A yes counts only once the question has been on screen for a while, by
    /// the stamp of this showing; Cancel counts at once.
    #[tokio::test]
    async fn the_question_is_armed_by_its_own_stamp() {
        let (mut l, _) = ways_in("http://chat.example.org", false);
        let waits = |l: &mut Login| {
            let (task, out) = l.update(Message::HttpGoOn);
            assert!(!under_way(l, &task, &out) && !l.http_confirmed());
            assert!(matches!(l.dismiss_overlay(), Message::HttpCancel));
            let click = |label: &str| {
                crate::tree_probe::click_text(l.overlay().unwrap(), label).expect("the button")
            };
            assert!(click(&t!("login.http_go_on")).is_empty());
            assert!(matches!(
                click(&t!("login.cancel"))[..],
                [Message::HttpCancel]
            ));
        };
        let _ = l.update(Message::Submit);
        // Not on screen yet: no stamp is right.
        let _ = l.update(Message::HttpArm(0));
        waits(&mut l);
        assert!(l.http_question_shown(3) && !l.http_question_shown(4));
        let _ = l.update(Message::HttpArm(4));
        waits(&mut l);
        // Asked anew: the count of the first question arms nothing.
        let _ = l.update(Message::HttpCancel);
        let _ = l.update(Message::Submit);
        assert!(l.http_question_shown(5));
        let _ = l.update(Message::HttpArm(3));
        waits(&mut l);
        // Covered while armed.
        let _ = l.update(Message::HttpArm(5));
        l.http_question_hidden();
        waits(&mut l);
        let _ = l.update(Message::HttpArm(5));
        waits(&mut l);
        assert!(l.http_question_shown(6));
        let _ = l.update(Message::HttpArm(6));
        let clicked =
            crate::tree_probe::click_text(l.overlay().unwrap(), &t!("login.http_go_on")).unwrap();
        assert!(matches!(clicked[..], [Message::HttpGoOn]));
        let _ = l.update(Message::HttpGoOn);
        assert!(l.busy && l.http_confirmed());
    }

    /// The answers of every language stay in the dialog in a window 300 wide.
    #[test]
    fn the_answers_fit_a_narrow_dialog() {
        use rustket_ui::theme::SPACE_6;
        for locale in ["en", "ru", "es", "th", "zh"] {
            let answers = http_answers(
                t!("login.cancel", locale = locale).into_owned(),
                t!("login.http_go_on", locale = locale).into_owned(),
                true,
            );
            let o = crate::tree_probe::overflow(answers, 300.0 - 2.0 * SPACE_6, 200.0);
            assert!(o.overdrawn.is_empty(), "{locale}: {:?}", o.overdrawn);
            assert_eq!(o.ink_beyond, 0, "{locale}");
        }
    }

    /// This device and https servers: no warning, no question, no scheme.
    #[tokio::test]
    async fn loopback_is_silent() {
        for url in [
            "http://localhost:3000",
            "http://127.0.0.1:3000",
            "http://[::1]:3000",
            "https://chat.example.org",
        ] {
            let (l, steps) = ways_in(url, false);
            let t = texts(&l);
            assert!(!has(&t, &t!("login.http_warning")), "{url}: {t:?}");
            assert!(t.contains(&l.server.host()), "{url}: {t:?}");
            for step in steps {
                let (mut l, _) = ways_in(url, false);
                let (task, out) = l.update(step.clone());
                assert!(under_way(&l, &task, &out), "{url}: {step:?} waited");
                assert!(l.overlay().is_none());
            }
        }
    }

    /// The card of a server on plain http names its whole address and warns,
    /// with and without the agreement.
    #[test]
    fn the_card_says_http() {
        for url in [
            "http://chat.example.org:3000/sub",
            "http://localhost.example.org",
        ] {
            let (mut l, _) = ways_in(url, false);
            for confirmed in [false, true] {
                l.set_http_confirmed(confirmed);
                let t = texts(&l);
                assert!(has(&t, &t!("login.http_warning")), "{t:?}");
                assert!(t.iter().any(|t| t == url), "{t:?}");
            }
        }
    }

    /// A long address shows whole, on the card and in the question, in the
    /// narrowest window and at a large interface scale.
    #[test]
    fn a_long_http_address_is_not_cut() {
        let url = format!("http://chat.example.com.{}.example.net", "a".repeat(60));
        let (mut l, _) = ways_in(&url, false);
        let _ = l.update(Message::Submit);
        for width in [240.0, 480.0, 700.0] {
            for view in [l.view(), l.overlay().unwrap()] {
                let o = crate::tree_probe::overflow(view, width, 700.0);
                let cut: Vec<_> = o.overdrawn.iter().filter(|t| t.contains("chat.")).collect();
                assert!(cut.is_empty(), "at {width}: {cut:?}");
            }
        }
    }

    /// The help of a pending login names the button to press again on the
    /// server's page only when that page is where the service led to.
    #[tokio::test]
    async fn only_a_popup_service_asks_for_its_button_again() {
        let help = |service: Option<LoginServiceConfig>, modern: bool| {
            let mut l = login_with(service.into_iter().collect());
            if let Some(m) = l.meta.as_mut() {
                m.modern_oauth = modern;
            }
            let start = if l.meta.as_ref().is_some_and(|m| m.services.is_empty()) {
                Message::BrowserLogin
            } else {
                Message::Service(0)
            };
            let (_, out) = l.update(start);
            assert!(matches!(out, Out::OpenUrl(_)));
            let texts = crate::tree_probe::texts(l.view());
            let again = t!("login.pending_press_again", service = "My “ID”").into_owned();
            let plain = t!("login.pending_help").into_owned();
            (texts.contains(&again), texts.contains(&plain))
        };
        let service = |style: &str| {
            Some(LoginServiceConfig {
                service: Some("keycloak".into()),
                custom: Some(true),
                button_label_text: Some("My “ID”".into()),
                login_style: Some(style.into()),
                server_url: Some("https://id.example".into()),
                authorize_path: Some("/auth".into()),
                client_id: Some("rc".into()),
                ..Default::default()
            })
        };
        assert_eq!(help(service("popup"), true), (true, false));
        assert_eq!(help(service("redirect"), true), (false, true));
        assert_eq!(help(service("popup"), false), (false, true));
        assert_eq!(help(None, true), (false, true));
        for lang in ["en", "ru", "es", "th", "zh"] {
            let s = t!("login.pending_press_again", locale = lang, service = "KC");
            assert!(
                s.contains("KC") && s.contains("rocketchat://"),
                "{lang}: {s}"
            );
        }
    }

    /// A browser login given up while its poll is on the way: the login the
    /// server makes nevertheless is signed out again and signs nobody in.
    #[tokio::test]
    async fn a_login_of_a_cancelled_poll_is_signed_out() {
        let mut server = crate::login_mock::LoginMock::start().await;
        let tls = rocketchat::TlsConfig::new().build().unwrap();
        let meta = LoginMeta {
            site_name: "x".into(),
            show_form: true,
            services: vec![LoginServiceConfig {
                service: Some("saml".into()),
                ..Default::default()
            }],
            ..Default::default()
        };
        let mut l = Login::new(
            ServerId("s".into()),
            server.url.clone(),
            tls,
            Some(meta),
            None,
        )
        .unwrap()
        .0;
        let (poll, _) = l.update(Message::Service(0));
        let poll = crate::login_mock::run(poll);
        assert_eq!(server.next().await.0, "login");
        let _ = l.update(Message::CancelPending);
        server.answers.add_permits(1);
        assert_eq!(
            server.next().await,
            ("logout".into(), "U1".into(), "T1".into())
        );
        assert!(poll.await.unwrap().is_empty(), "no login is reported");
        server.nothing_more().await;
    }

    /// A SAML login that polls a server of its own.
    async fn polling() -> (
        Login,
        crate::login_mock::LoginMock,
        tokio::task::JoinHandle<Vec<Message>>,
    ) {
        let server = crate::login_mock::LoginMock::start().await;
        let tls = rocketchat::TlsConfig::new().build().unwrap();
        let mut l = login_with(vec![LoginServiceConfig {
            service: Some("saml".into()),
            ..Default::default()
        }]);
        l.server = server.url.clone();
        l.set_tls(tls).unwrap();
        l.user = "alice".into();
        l.password = "wrong".into();
        // The form's request is on its way when the service is chosen.
        let _form = l.update(Message::Submit);
        assert!(l.busy);
        let (poll, _) = l.update(Message::Service(0));
        (l, server, crate::login_mock::run(poll))
    }

    async fn ended(task: tokio::task::JoinHandle<Vec<Message>>) -> Vec<Message> {
        tokio::time::timeout(Duration::from_secs(60), task)
            .await
            .expect("the login ends")
            .unwrap()
    }

    /// The form's failure is not the end of the browser login beside it:
    /// neither of a poll that waits nor of one whose request is on its way.
    #[tokio::test]
    async fn a_failed_form_leaves_the_poll_alone() {
        for on_its_way in [false, true] {
            let (mut l, mut server, poll) = polling().await;
            if on_its_way {
                assert_eq!(server.next().await.0, "login");
            }
            let failed = Failure::from(RcError::Timeout("login"));
            let _ = l.update(Message::LoginDone(Err(failed)));
            assert!(l.pending.as_ref().is_some_and(|p| p.error.is_some()));
            server.answers.add_permits(1);
            let got = ended(poll).await;
            assert!(
                matches!(got.as_slice(), [Message::LoginDone(Ok(_))]),
                "on its way: {on_its_way}: {got:?}"
            );
            if !on_its_way {
                assert_eq!(server.next().await.0, "login");
            }
            server.nothing_more().await;
        }
    }

    /// A link with the poll's own credential comes while the poll's request is
    /// on its way: that request's login is the link's, not signed out and not
    /// asked for twice. A poll that only waits leaves the request to the link.
    #[tokio::test]
    async fn a_link_takes_over_the_login_of_the_poll() {
        for on_its_way in [true, false] {
            let (mut l, mut server, poll) = polling().await;
            if on_its_way {
                assert_eq!(server.next().await.0, "login");
            }
            let request = l.last_request.clone().unwrap();
            assert!(matches!(request, LoginRequest::Saml { .. }));
            let link = crate::login_mock::run(l.complete_with(request));
            if !on_its_way {
                assert_eq!(server.next().await.0, "login");
            }
            server.answers.add_permits(1);
            let got = ended(link).await;
            assert!(
                matches!(got.as_slice(), [Message::LoginDone(Ok(r))] if r.auth_token == "T1"),
                "on its way: {on_its_way}: {got:?}"
            );
            assert!(ended(poll).await.is_empty());
            server.nothing_more().await;
        }
    }

    /// A 2FA challenge from a SAML poll retries the SAML request.
    #[tokio::test]
    async fn saml_poll_two_factor_uses_saml_request() {
        let mut l = login_with(vec![LoginServiceConfig {
            service: Some("saml".into()),
            ..Default::default()
        }]);
        let (_poll, out) = l.update(Message::Service(0));
        assert!(matches!(out, Out::OpenUrl(_)));
        let challenge = rocketchat::TwoFactorChallenge::from_details(Some(
            &serde_json::json!({"method": "totp"}),
        ));
        let _ = l.update(Message::LoginDone(Err(Failure::from(
            RcError::TwoFactorRequired(challenge),
        ))));
        let tf = l.two_factor.as_ref().expect("2fa dialog");
        assert!(matches!(tf.request, LoginRequest::Saml { .. }));
    }

    fn totp_required() -> Res<LoginResult> {
        let challenge = rocketchat::TwoFactorChallenge::from_details(Some(
            &serde_json::json!({"method": "totp"}),
        ));
        Err(Failure::from(RcError::TwoFactorRequired(challenge)))
    }

    fn login_result(uid: &str, token: &str) -> LoginResult {
        LoginResult {
            user_id: uid.into(),
            auth_token: token.into(),
            me: None,
        }
    }

    /// F13: a login with a link-supplied SAML token never ends in
    /// `Out::LoggedIn`, also after its 2FA round, and keeps the pending login
    /// its confirmation is bound to.
    #[tokio::test]
    async fn link_login_stays_unconfirmed_after_two_factor() {
        let mut l = login_with(vec![LoginServiceConfig {
            service: Some("saml".into()),
            ..Default::default()
        }]);
        let _ = l.update(Message::Service(0));
        l.claim_saml("ATTACKER");
        let _ = l.complete_unconfirmed(LoginRequest::Saml {
            credential_token: "ATTACKER".into(),
        });
        assert!(l.pending.as_ref().is_some_and(|p| p.poll.is_none()));
        let (_, out) = l.update(Message::LinkLoginDone(totp_required()));
        assert!(matches!(out, Out::None));
        let tf = l.two_factor.as_ref().expect("2fa dialog");
        assert!(tf.unconfirmed);
        let LoginRequest::Saml { credential_token } = &tf.request else {
            panic!("the 2FA round retries the SAML request");
        };
        assert_eq!(credential_token, "ATTACKER");
        assert!(l.pending.is_some(), "the pending login stays");
        let _ = l.update(Message::Code("123456".into()));
        let _ = l.update(Message::SubmitCode);
        let (_, out) = l.update(Message::LinkLoginDone(Ok(login_result("EVE", "T"))));
        assert!(matches!(out, Out::Unconfirmed(_)), "{out:?}");
        assert!(l.two_factor.is_none());
        let creds = Credentials::new("EVE", "T");
        assert!(!l.token_claim_matches(&creds, Instant::now()));
        l.claim_token(&creds);
        assert!(l.token_claim_matches(&creds, Instant::now()));
        assert!(!l.token_claim_matches(&Credentials::new("EVE", "T2"), Instant::now()));
    }

    /// The 2FA round of a regular login is not affected.
    #[tokio::test]
    async fn regular_two_factor_logs_in() {
        let mut l = login_with(vec![]);
        l.user = "alice".into();
        l.password = "pw".into();
        let _ = l.update(Message::Submit);
        let _ = l.update(Message::LoginDone(totp_required()));
        assert!(l.two_factor.as_ref().is_some_and(|tf| !tf.unconfirmed));
        let (_, out) = l.update(Message::LoginDone(Ok(login_result("U", "T"))));
        assert!(matches!(out, Out::LoggedIn(_, TokenKind::Login)));
    }

    /// A SAML login without an accepted link holds no token claim.
    #[tokio::test]
    async fn saml_pending_without_link_matches_no_token() {
        let mut l = login_with(vec![LoginServiceConfig {
            service: Some("saml".into()),
            ..Default::default()
        }]);
        let _ = l.update(Message::Service(0));
        let creds = Credentials::new("EVE", "T");
        l.claim_token(&creds);
        assert!(!l.token_claim_matches(&creds, Instant::now()));
    }

    /// Cancelling the 2FA dialog of a link login ends its pending login.
    #[tokio::test]
    async fn cancelling_link_two_factor_cancels_pending() {
        let mut l = login_with(vec![LoginServiceConfig {
            service: Some("saml".into()),
            ..Default::default()
        }]);
        let _ = l.update(Message::Service(0));
        l.claim_saml("ATTACKER");
        let _ = l.complete_unconfirmed(LoginRequest::Saml {
            credential_token: "ATTACKER".into(),
        });
        let _ = l.update(Message::LinkLoginDone(totp_required()));
        let _ = l.update(Message::CancelCode);
        assert!(l.pending.is_none() && l.two_factor.is_none());
    }

    /// Review #6: an error link shows a quoted notice and keeps the login.
    #[tokio::test]
    async fn link_error_keeps_pending_login() {
        let mut l = login_with(vec![]);
        let _ = l.update(Message::BrowserLogin);
        l.show_link_error("Session expired.\u{202e} Visit https://evil.example\nnow");
        let p = l.pending.as_ref().expect("still pending");
        let e = p.error.clone().unwrap();
        assert!(e.starts_with("The browser reported"), "{e}");
        assert!(!e.contains('\u{202e}') && !e.contains('\n'), "{e:?}");
        assert!(e.contains('“'));
    }

    /// The error banner used to be inserted before the fields: a failed
    /// sign-in moved the password field's state (focus, cursor) to the user
    /// field and rebuilt the password field.
    #[test]
    fn failed_sign_in_keeps_the_fields_state() {
        use crate::tree_probe::{assert_kept, text_input_tag};
        use iced::advanced::widget::Tree;
        let mut l = login_with(vec![]);
        let mut tree = Tree::new(l.view().as_widget());
        let _ = l.update(Message::LoginDone(Err(Failure::from(RcError::Timeout(
            "x",
        )))));
        assert!(l.error.is_some());
        assert_kept(&mut tree, &l.view(), text_input_tag(), "error shown");
    }

    fn rules(password: bool, token: bool, organization: Option<&str>) -> SignInRules {
        SignInRules {
            password,
            token,
            organization: organization.map(str::to_owned),
        }
    }

    fn texts(l: &Login) -> Vec<String> {
        crate::tree_probe::texts(l.view())
    }

    fn has(texts: &[String], needle: &str) -> bool {
        texts.iter().any(|t| t == needle)
    }

    const NOTICE: &str = "Some sign-in methods are turned off by your organization";

    /// The policy's defaults change nothing: form, browser, token, no notice.
    #[test]
    fn default_rules_offer_every_method() {
        rust_i18n::set_locale("en");
        let l = login_with(vec![]);
        let t = texts(&l);
        for needle in [
            "Password",
            "Sign in",
            "Sign in with browser",
            "Use a personal access token",
        ] {
            assert!(has(&t, needle), "{needle}: {t:?}");
        }
        assert!(!has(&t, NOTICE));
    }

    /// `AllowPasswordLogin = false`: no form (LDAP included) whatever the
    /// server says, its messages are refused; the browser sign-in stays.
    #[test]
    fn password_off_hides_the_form_and_refuses_it() {
        rust_i18n::set_locale("en");
        for ldap in [false, true] {
            let mut l = login_with(vec![]);
            if let Some(m) = l.meta.as_mut() {
                m.ldap = ldap;
            }
            let _ = l.update(Message::User("alice".into()));
            let _ = l.update(Message::Password("secret".into()));
            l.set_rules(rules(false, true, None));
            assert!(l.password.is_empty(), "a typed password stays");
            let t = texts(&l);
            for gone in ["Password", "Sign in", "Username or email", "LDAP username"] {
                assert!(!has(&t, gone), "{gone}: {t:?}");
            }
            assert!(has(&t, "Sign in with browser"), "{t:?}");
            assert!(has(&t, "Use a personal access token"));
            assert!(has(&t, NOTICE), "{t:?}");
            let _ = l.update(Message::Password("secret".into()));
            assert!(l.password.is_empty(), "the field takes input");
            for m in [Message::Submit, Message::SubmitUser] {
                // Filled fields: only the policy's guard stops the sign-in.
                l.user = "alice".into();
                l.password = "secret".into();
                let (task, out) = l.update(m);
                assert_eq!(task.units(), 0);
                assert!(matches!(out, Out::None));
                assert!(!l.busy);
            }
        }
    }

    /// A code challenge for a password sent before the policy turned the
    /// form off opens no dialog that could not be submitted.
    #[test]
    fn password_off_drops_a_late_code_challenge() {
        rust_i18n::set_locale("en");
        let mut l = login_with(vec![]);
        let _ = l.update(Message::User("carol".into()));
        let _ = l.update(Message::Password("pw".into()));
        let _ = l.update(Message::Submit);
        assert!(l.busy);
        l.set_rules(rules(false, true, None));
        let (task, out) = l.update(two_factor_challenge());
        assert_eq!(task.units(), 0);
        assert!(matches!(out, Out::None));
        assert!(l.two_factor.is_none() && !l.busy);
        // The notice line says it once; the error line stays empty.
        assert_eq!(l.error, None);
        let t = texts(&l);
        assert_eq!(t.iter().filter(|t| *t == NOTICE).count(), 1, "{t:?}");
    }

    /// The notice names only what the policy removed: a password key alone
    /// on a server whose own setting hides the form shows nothing.
    #[test]
    fn notice_only_when_something_is_removed() {
        rust_i18n::set_locale("en");
        for (show_form, password, token, notice) in [
            (true, false, true, true),
            (false, false, true, false),
            (false, true, false, true),
            (false, false, false, true),
            (true, true, true, false),
        ] {
            let mut l = login_with(vec![]);
            if let Some(m) = l.meta.as_mut() {
                m.show_form = show_form;
            }
            l.set_rules(rules(password, token, None));
            assert_eq!(
                has(&texts(&l), NOTICE),
                notice,
                "{show_form} {password} {token}"
            );
        }
    }

    /// A server without a single sign-on service and without its own form
    /// still offers the browser sign-in when the policy hides the form.
    #[test]
    fn browser_sign_in_stays_without_form_or_services() {
        rust_i18n::set_locale("en");
        for show_form in [true, false] {
            let mut l = login_with(vec![]);
            if let Some(m) = l.meta.as_mut() {
                m.show_form = show_form;
            }
            l.set_rules(rules(false, false, None));
            let t = texts(&l);
            assert!(has(&t, "Sign in with browser"), "{show_form}: {t:?}");
            assert!(!has(&t, "Use a personal access token"));
            let (_task, out) = l.update(Message::BrowserLogin);
            assert!(matches!(out, Out::OpenUrl(_)));
        }
    }

    /// A screen whose options did not load, for `e`.
    fn login_without_options(e: RcError) -> (Login, Task<Message>) {
        let server = ServerUrl::parse("http://localhost:3000").unwrap();
        let tls = rocketchat::TlsConfig::new().build().unwrap();
        let mut l = Login::new(ServerId("s".into()), server, tls, None, None)
            .unwrap()
            .0;
        let (task, _) = l.update(Message::MetaLoaded(Err(Failure::from(e))));
        (l, task)
    }

    fn rate_limited(retry_after: Option<Duration>) -> RcError {
        RcError::RateLimited {
            retry_after,
            message: None,
        }
    }

    /// Without the server's options the error stays with "Retry", and the
    /// ways in that need none of them are offered below it, by the policy's
    /// rules; never the form, which could be an LDAP one.
    #[test]
    fn without_options_browser_and_token_stay() {
        rust_i18n::set_locale("en");
        for e in [RcError::Timeout("x"), rate_limited(None)] {
            let (mut l, _) = login_without_options(e);
            let t = texts(&l);
            let at = |needle: &str| {
                t.iter()
                    .position(|t| t == needle)
                    .unwrap_or_else(|| panic!("{needle}: {t:?}"))
            };
            assert!(at(l.meta_error.as_deref().unwrap()) < at("Sign in with browser"));
            assert!(at("Retry") < at("Sign in with browser"));
            assert!(at("Sign in with browser") < at("Use a personal access token"));
            for gone in ["Password", "Username or email"] {
                assert!(!has(&t, gone), "{gone}: {t:?}");
            }

            // The token entry opens, also while the options are asked again.
            let _ = l.update(Message::ShowToken(true));
            assert!(has(&texts(&l), "User ID"), "{:?}", texts(&l));
            let (task, _) = l.update(Message::RetryMeta);
            assert_eq!(task.units(), 1);
            assert!(has(&texts(&l), "User ID"));
            let _ = l.update(Message::MetaLoaded(Err(Failure::from(RcError::Timeout(
                "x",
            )))));
            let _ = l.update(Message::ShowToken(false));
            assert!(has(&texts(&l), "Retry"));

            l.set_rules(rules(true, false, None));
            let t = texts(&l);
            assert!(has(&t, "Sign in with browser"));
            assert!(!has(&t, "Use a personal access token"), "{t:?}");

            let (_, out) = l.update(Message::BrowserLogin);
            assert!(matches!(out, Out::OpenUrl(_)));
            assert!(l.pending.is_some());
            assert!(!has(&texts(&l), "Retry"));
        }
    }

    /// The options arriving, or the rules changing the notice, must not
    /// rebuild the field in use of an open token entry or browser sign-in.
    #[test]
    fn arriving_options_keep_the_fields_state() {
        use crate::tree_probe::{assert_kept, text_input_tag};
        use iced::advanced::widget::Tree;
        rust_i18n::set_locale("en");
        for open in [Message::ShowToken(true), Message::BrowserLogin] {
            for (password, show_form) in
                [(false, false), (false, true), (true, false), (true, true)]
            {
                let (mut l, _) = login_without_options(rate_limited(None));
                l.set_rules(rules(password, true, None));
                let _ = l.update(open.clone());
                let mut tree = Tree::new(l.view().as_widget());
                let step = format!("password {password}, form {show_form}, {open:?}");
                assert_eq!(has(&texts(&l), NOTICE), !password, "{step}");
                let info = Default::default();
                let meta = LoginMeta {
                    show_form,
                    ..Default::default()
                };
                let _ = l.update(Message::MetaLoaded(Ok((info, meta))));
                assert_eq!(has(&texts(&l), NOTICE), !password && show_form, "{step}");
                assert_kept(&mut tree, &l.view(), text_input_tag(), &step);
            }
        }
    }

    /// The wait after a rate limit allows for a clock that is off, either way.
    #[test]
    fn the_wait_for_the_options_is_bounded() {
        let s = Duration::from_secs;
        assert_eq!(options_wait(s(0)), s(5));
        assert_eq!(options_wait(s(35)), s(40));
        assert_eq!(options_wait(s(360)), s(65));
        assert_eq!(options_wait(Duration::MAX), s(65));
    }

    /// After a rate limit with a known end the screen asks again by itself,
    /// once; not when the options came or are asked for already.
    #[tokio::test(start_paused = true)]
    async fn a_known_rate_limit_is_waited_out_once() {
        use iced::futures::StreamExt as _;
        assert_eq!(login_without_options(rate_limited(None)).1.units(), 0);
        let limited = || rate_limited(Some(Duration::from_millis(1)));
        let (mut l, task) = login_without_options(limited());
        let mut stream = iced_runtime::task::into_stream(task).expect("a wait");
        let asked = tokio::time::Instant::now();
        assert!(matches!(
            stream.next().await,
            Some(iced_runtime::Action::Output(Message::MetaPauseOver))
        ));
        assert!(asked.elapsed() >= Duration::from_secs(5));
        let _ = l.update(Message::MetaPauseOver);
        assert_eq!(l.shown(true).units(), 1, "asks again");
        assert_eq!(l.shown(true).units(), 0, "asked already");
        let (task, _) = l.update(Message::MetaLoaded(Err(Failure::from(limited()))));
        assert_eq!(task.units(), 0, "a second wait");
        assert!(l.meta_error.is_some());
    }

    fn unreached() -> Message {
        Message::MetaLoaded(Err(Failure::from(RcError::Timeout("x"))))
    }

    fn answered(show_form: bool) -> Message {
        let meta = LoginMeta {
            show_form,
            ..Default::default()
        };
        Message::MetaLoaded(Ok((ServerInfo::default(), meta)))
    }

    /// A server that was not reached is asked again by itself after growing
    /// pauses, and what the screen shows stands still until it answers; "Retry"
    /// asks at once and begins the pauses anew.
    #[tokio::test(start_paused = true)]
    async fn an_unreached_server_is_asked_again() {
        use iced::futures::StreamExt as _;
        rust_i18n::set_locale("en");
        let (mut l, mut task) = login_without_options(RcError::Timeout("x"));
        let before = texts(&l);
        for secs in [5, 10, 20, 40, 60, 60, 5] {
            assert_eq!(l.shown(true).units(), 0, "the pause lasts");
            let from = tokio::time::Instant::now();
            let mut pause = iced_runtime::task::into_stream(task).expect("a pause");
            let Some(iced_runtime::Action::Output(over)) = pause.next().await else {
                panic!("nothing after the pause");
            };
            let took = from.elapsed();
            assert!(took >= Duration::from_secs(secs), "{took:?}, not {secs}");
            assert!(took < Duration::from_secs(secs + 1), "{took:?}, not {secs}");
            assert_eq!(l.update(over).0.units(), 0);
            assert_eq!(l.shown(true).units(), 1, "asks");
            assert_eq!(l.shown(true).units(), 0, "asked already");
            assert_eq!(texts(&l), before);
            if secs == 60 && l.meta_unreached == 6 {
                assert_eq!(l.update(Message::RetryMeta).0.units(), 1);
                assert!(l.meta_error.is_none());
            }
            task = l.update(unreached()).0;
            assert_eq!(texts(&l), before);
        }
        let _ = l.update(answered(true));
        assert!(l.meta.is_some() && l.meta_error.is_none() && l.meta_task.is_none());
    }

    /// Any other failure stands until "Retry".
    #[test]
    fn a_failure_that_is_no_lost_connection_is_not_asked_again() {
        use rocketchat::proxy::ProxyFailure;
        for e in [
            RcError::Certificate {
                host: None,
                reason: "expired".into(),
            },
            RcError::Proxy(ProxyFailure::SignIn { refused: true }),
            RcError::from_response(404, None, b"text"),
        ] {
            let (mut l, task) = login_without_options(e);
            assert_eq!((task.units(), l.shown(true).units()), (0, 0));
            assert!(l.meta_error.is_some());
            assert_eq!(l.update(Message::RetryMeta).0.units(), 1);
        }
    }

    /// A pause or a request ends with the screen, and when "Retry" takes its
    /// place.
    #[tokio::test(start_paused = true)]
    async fn a_pause_ends_with_the_screen() {
        use iced::futures::StreamExt as _;
        for retry in [false, true] {
            let (mut l, task) = login_without_options(RcError::Timeout("x"));
            let mut pause = iced_runtime::task::into_stream(task).expect("a pause");
            let _asks = retry.then(|| l.update(Message::RetryMeta));
            let _l = retry.then_some(l);
            assert!(pause.next().await.is_none(), "retry: {retry}");
        }
    }

    /// While a sign-in runs nothing is asked; after it the page goes on.
    #[test]
    fn a_sign_in_holds_the_next_try() {
        let (mut l, _) = login_without_options(RcError::Timeout("x"));
        l.http_confirmed = true;
        let _ = l.update(Message::BrowserLogin);
        let _ = l.update(Message::MetaPauseOver);
        assert!(l.pending.is_some());
        assert_eq!(l.shown(true).units(), 0);
        let _ = l.update(Message::CancelPending);
        assert_eq!(l.shown(true).units(), 1);
    }

    /// The form that comes gets the cursor in its first empty field, once, and
    /// takes it from nothing that has it.
    #[test]
    fn the_form_that_comes_has_the_cursor() {
        use crate::tree_probe::focus_after;
        let id = |s| [Some(Id::new(s))];
        for (user, had, expected) in [
            ("", None, USER_ID),
            ("alice", None, PASSWORD_ID),
            ("", Some(PASSWORD_ID), PASSWORD_ID),
        ] {
            let (mut l, _) = login_without_options(RcError::Timeout("x"));
            l.user = user.into();
            let _ = l.update(answered(true));
            assert_eq!(l.shown(false).units(), 0, "something is over it");
            let task = l.shown(true);
            assert_eq!(focus_after(l.view(), had, task), id(expected));
            assert_eq!(l.shown(true).units(), 0, "once");
        }

        // It came while the person may have been typing: only "Retry" asks for
        // the cursor.
        for retry in [false, true] {
            let (mut l, _) = login_without_options(RcError::Timeout("x"));
            l.leave_cursor();
            if retry {
                let _ = l.update(Message::RetryMeta);
            }
            let _ = l.update(answered(true));
            assert_eq!(l.shown(true).units(), usize::from(retry));
        }

        // Behind the token entry, which keeps the cursor.
        let (mut l, _) = login_without_options(RcError::Timeout("x"));
        let _ = l.update(Message::ShowToken(true));
        let _ = l.update(answered(true));
        assert_eq!(l.shown(true).units(), 0);
        let _ = l.update(Message::ShowToken(false));
        let task = l.shown(true);
        assert_eq!(focus_after(l.view(), None, task), id(USER_ID));

        let (mut l, _) = login_without_options(RcError::Timeout("x"));
        let _ = l.update(answered(false));
        assert_eq!(l.shown(true).units(), 0, "no form");
    }

    /// `AllowTokenLogin = false`: no token entry, its messages refused, an
    /// open token view closes at once.
    #[test]
    fn token_off_hides_the_entry_and_refuses_it() {
        rust_i18n::set_locale("en");
        let mut l = login_with(vec![]);
        let _ = l.update(Message::ShowToken(true));
        let _ = l.update(Message::PatToken("tok".into()));
        assert!(l.token_mode);
        l.set_rules(rules(true, false, Some("Acme")));
        assert!(!l.token_mode && l.pat_token.is_empty());
        let t = texts(&l);
        assert!(!has(&t, "Use a personal access token"), "{t:?}");
        assert!(has(&t, "Password"));
        assert!(
            has(&t, "Some sign-in methods are turned off by Acme"),
            "{t:?}"
        );
        let _ = l.update(Message::ShowToken(true));
        assert!(!l.token_mode);
        let _ = l.update(Message::PatUserId("U1".into()));
        let _ = l.update(Message::PatToken("tok".into()));
        assert!(l.pat_user_id.is_empty() && l.pat_token.is_empty());
        l.pat_user_id = "U1".into();
        l.pat_token = "tok".into();
        let (task, _) = l.update(Message::SubmitPat);
        assert_eq!(task.units(), 0);
        assert!(!l.busy);
        // A check sent before the change does not sign in.
        let me = User {
            id: "U1".into(),
            ..Default::default()
        };
        let (_, out) = l.update(Message::PatChecked(Credentials::new("U1", "tok"), Ok(me)));
        assert!(matches!(out, Out::None));
    }

    /// The code dialog of a password sign-in closes when the policy turns
    /// the form off, and a code for it is refused; a SAML sign-in's stays.
    #[test]
    fn password_off_closes_the_code_dialog_of_a_password_sign_in() {
        let mut l = login_with(vec![]);
        let _ = l.update(Message::User("carol".into()));
        let _ = l.update(Message::Password("pw".into()));
        let _ = l.update(Message::Submit);
        let _ = l.update(two_factor_challenge());
        assert!(l.two_factor.is_some());
        l.set_rules(rules(false, true, None));
        assert!(l.two_factor.is_none());

        let mut l = login_with(vec![]);
        let _ = l.update(Message::User("carol".into()));
        let _ = l.update(Message::Password("pw".into()));
        let _ = l.update(Message::Submit);
        let _ = l.update(two_factor_challenge());
        // The dialog survives a direct rules change only through a SAML
        // request; force the case where it is still open.
        l.rules = rules(false, true, None);
        let _ = l.update(Message::Code("123456".into()));
        let (task, _) = l.update(Message::SubmitCode);
        assert_eq!(task.units(), 0, "a code for a password sign-in");

        let mut l = login_with(vec![LoginServiceConfig {
            service: Some("saml".into()),
            ..Default::default()
        }]);
        let _ = l.update(Message::Service(0));
        let _ = l.update(two_factor_challenge());
        l.set_rules(rules(false, true, None));
        assert!(l.two_factor.is_some(), "a SAML sign-in's code dialog");
    }

    fn two_factor_challenge() -> Message {
        let ch = rocketchat::TwoFactorChallenge::from_details(Some(
            &serde_json::json!({"method": "email", "emailOrUsername": "carol"}),
        ));
        Message::LoginDone(Err(Failure::from(RcError::TwoFactorRequired(ch))))
    }

    /// The 2FA dialog focuses its code field (the modal swallows keys that
    /// reach no input), also after a wrong code or a resend.
    #[test]
    fn two_factor_dialog_focuses_the_code_field() {
        use crate::tree_probe::focus_after;
        let code = Some(iced::advanced::widget::Id::new(CODE_ID));
        let mut l = login_with(vec![]);
        l.user = "carol".into();
        let (task, _) = l.update(two_factor_challenge());
        assert_eq!(
            focus_after(l.overlay().unwrap(), None, task),
            std::slice::from_ref(&code)
        );
        let ch = rocketchat::TwoFactorChallenge::from_details(None);
        let (task, _) = l.update(Message::LoginDone(Err(Failure::from(
            RcError::TwoFactorInvalid(ch),
        ))));
        assert_eq!(
            focus_after(l.overlay().unwrap(), None, task),
            std::slice::from_ref(&code)
        );
        let (task, _) = l.update(Message::CodeResent(Ok(())));
        assert_eq!(focus_after(l.overlay().unwrap(), None, task), [code]);
    }

    /// Enter in the user field moves to an empty password field; with a
    /// password it signs in.
    #[test]
    fn enter_in_user_field_moves_to_password() {
        use crate::tree_probe::focus_after;
        let mut l = login_with(vec![]);
        l.user = "alice".into();
        let (task, _) = l.update(Message::SubmitUser);
        assert_eq!(
            focus_after(l.view(), Some(USER_ID), task),
            [Some(iced::advanced::widget::Id::new(PASSWORD_ID))]
        );
        assert!(!l.busy);
        l.password = "pw".into();
        let _ = l.update(Message::SubmitUser);
        assert!(l.busy, "Enter with a password signs in");
    }

    /// The app answers an unhandled Tab with `focus_cycle`: user -> password,
    /// and Tab from the last field wraps instead of dropping focus.
    #[test]
    fn tab_moves_from_user_to_password() {
        use crate::tree_probe::focus_after;
        use iced::advanced::widget::Id;
        use rustket_ui::widget::focus_cycle;
        let l = login_with(vec![]);
        assert_eq!(
            focus_after(l.view(), Some(USER_ID), focus_cycle(true)),
            [Some(Id::new(PASSWORD_ID))]
        );
        let after_password = focus_after(l.view(), Some(PASSWORD_ID), focus_cycle(true));
        assert_eq!(after_password.len(), 1, "focus kept: {after_password:?}");
        assert_ne!(after_password, [Some(Id::new(PASSWORD_ID))]);
        assert_eq!(
            focus_after(l.view(), Some(USER_ID), focus_cycle(false)).len(),
            1,
            "Shift+Tab from the first field wraps"
        );
    }

    #[test]
    fn debug_redacts_secrets() {
        for m in [
            Message::Password("hunter2".into()),
            Message::PatToken("PAT-SECRET".into()),
            Message::Code("123456".into()),
            Message::Paste("rocketchat://auth?host=x&userId=u&token=PASTED-SECRET".into()),
            Message::PatChecked(
                Credentials::new("u", "PAT-SECRET"),
                Err(Failure::from(RcError::Timeout("x"))),
            ),
        ] {
            let s = format!("{m:?}");
            for secret in ["hunter2", "PAT-SECRET", "123456", "PASTED-SECRET"] {
                assert!(!s.contains(secret), "{s}");
            }
        }
    }

    #[test]
    fn untrusted_quoting() {
        assert_eq!(quote_untrusted("ok", 10), "“ok”");
        assert_eq!(quote_untrusted("abcdef", 3), "“abc…”");
        assert_eq!(quote_untrusted("a\nb", 10), "“a b”");
    }
}
