//! The wait for a keyring that was locked, or not there yet, when Rustket
//! started: whose saved sign-in could not be read waits for it
//! (`ServerState::keyring_wait`), and so does the proxy's password.
//!
//! Reading a locked keyring may bring its unlock prompt up. So Rustket by
//! itself only looks whether it is locked ([`Access::look`], which never
//! prompts): when its window gets the focus and after a pause that doubles from
//! [`FIRST_PAUSE`] to [`LAST_PAUSE`]. It reads once the look says that the
//! keyring is unlocked, and after a try that failed all the same (an access
//! refused in the keyring's own dialog) not before the look has said something
//! else in between; a refusal at the start's own read counts too. A try that
//! only took too long says nothing about the next. "Try again" always asks, and
//! may prompt; it looks first only to know whether a failure is a refusal.
//!
//! A saved token that nobody waits for any more, because the person signed in
//! anew, signed out or removed the workspace meanwhile, is read all the same
//! and ended on its server (`app::owed`). So is one of an account that had
//! signed out before the start, and one that was never read because the policy
//! suspends its server ([`App::read_token_left`]). A keyring that refuses to
//! give such a token out at every start keeps it: it has no end of its own.
//!
//! A deletion counts as done only when the keyring was open before it and after
//! it. One that was not is waited for here too (`App::purge_task`), and its
//! entries are not asked for again before a look says that the keyring is open.
//!
//! Quitting does not cut a store call short: while a dialog of the keyring is
//! unanswered the process outlives its window, until the call has its answer or
//! reaches its time limit (`secrets::KEYRING_TIMEOUT`).

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use iced::Task;
use rocketchat::Credentials;
use rustket_core::ServerId;
use rustket_core::accounts::{
    SavedToken, SavedTokens, account_secret_keys, has_saved_sign_in, is_signed_out, read_token,
    read_tokens,
};
use rustket_core::config::TokenKind;
use rustket_core::secrets::{Returned, SecretBackend, SecretError, secret_key};
use rustket_ui::widget::BannerKind;

use super::{App, SecretsMode};
use crate::desktop::keyring::{Access, Look, System};
use crate::i18n::t;
use crate::message::Message;
use crate::proxy::Saved;

/// Most keyrings are unlocked soon after the session begins, and coming back to
/// the window looks at once; a keyring that stays locked is not worth more
/// than one look in five minutes.
pub(crate) const FIRST_PAUSE: Duration = Duration::from_secs(10);
pub(crate) const LAST_PAUSE: Duration = Duration::from_secs(300);
/// Least time between two looks of a window that gets the focus again and again.
const FOCUS_PAUSE: Duration = Duration::from_secs(2);

#[derive(Clone)]
pub enum Msg {
    /// A pause is over.
    Due(u64),
    Looked(Look),
    /// The person's "Try again".
    TryAgain,
    /// "Sign in anew".
    SignIn(ServerId),
    /// A try ended; what the look just before it said, if one was taken.
    Tried(Option<Look>, Box<Result<Read, Failure>>),
    /// The saved token of this user could not be read (`App::start_server`).
    Unread(ServerId, String),
    /// The open keyring had no token of these users at the start.
    Missing(Vec<(ServerId, String)>),
    /// The saved token of this user, whose workspace was signed out of while
    /// it was not read ([`App::read_token_left`]).
    LeftRead(ServerId, String, SavedToken),
}

/// Never what was read.
impl std::fmt::Debug for Msg {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Due(stamp) => write!(f, "Due({stamp})"),
            Self::Looked(look) => write!(f, "Looked({look:?})"),
            Self::TryAgain => f.write_str("TryAgain"),
            Self::SignIn(sid) => write!(f, "SignIn({sid})"),
            Self::Tried(_, r) => write!(f, "Tried(ok: {})", r.is_ok()),
            Self::Unread(sid, _) => write!(f, "Unread({sid})"),
            Self::Missing(of) => write!(f, "Missing({})", of.len()),
            Self::LeftRead(sid, ..) => write!(f, "LeftRead({sid})"),
        }
    }
}

/// Why a try gave nothing.
#[derive(Clone)]
pub struct Failure {
    text: String,
    timed_out: bool,
}

/// A saved token that could not be read. No `Debug`: it may carry the token.
struct Unread {
    uid: String,
    /// It is to be ended on the server when nobody uses it any more
    /// (`App::logout`).
    ends: bool,
    /// Read since, while the login page was open.
    token: Option<String>,
}

/// What the keyring gave out.
#[derive(Clone)]
pub struct Read {
    returned: Returned,
    /// The user each token was read for.
    wanted: Vec<(ServerId, String)>,
    saved: SavedTokens,
    proxy: Option<Saved>,
}

pub(crate) struct Wait {
    /// The accounts whose saved token could not be read, until they sign in.
    unread: BTreeMap<ServerId, Unread>,
    /// Those of them that signed out, signed in anew or were removed: only
    /// their servers are still to be told.
    left: Vec<(ServerId, String)>,
    /// The same, while the store in use is asked for them, whatever it is.
    reading: Vec<(ServerId, String)>,
    /// `None` without a system keyring (tests, snapshots).
    pub(crate) access: Option<Arc<dyn Access>>,
    /// The proxy's password could not be read.
    pub(crate) proxy_waits: bool,
    /// Keys whose deletion the locked keyring did not do, or was not asked for.
    missed: Vec<String>,
    pause: Duration,
    /// The running pause; `None`: none runs.
    due: Option<u64>,
    looking: bool,
    looked: Option<Instant>,
    /// The last look said that the keyring is unlocked.
    unlocked: bool,
    trying: bool,
    /// A try of the unlocked keyring ended without everything read, and no look
    /// has shown it locked or away since.
    refused: bool,
    /// The last try ended so: the page says it.
    failed: bool,
}

/// How the page of a waiting account stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shown {
    pub trying: bool,
    pub failed: bool,
    /// Rustket looks by itself.
    pub looks: bool,
}

impl Wait {
    pub(crate) fn new(mode: SecretsMode) -> Self {
        Self {
            access: match mode {
                SecretsMode::System => Some(Arc::new(System)),
                SecretsMode::Memory => None,
            },
            unread: BTreeMap::new(),
            left: Vec::new(),
            reading: Vec::new(),
            proxy_waits: false,
            missed: Vec::new(),
            pause: FIRST_PAUSE,
            due: None,
            looking: false,
            looked: None,
            unlocked: false,
            trying: false,
            refused: false,
            failed: false,
        }
    }

    pub(crate) fn shown(&self) -> Shown {
        Shown {
            trying: self.trying,
            failed: self.failed,
            looks: self.looks(),
        }
    }

    /// `sid` signed in with its saved token.
    pub(super) fn signed_in(&mut self, sid: &ServerId) {
        self.unread.remove(sid);
    }

    /// The start's own read of the unlocked keyring was refused.
    pub(super) fn refused_at_start(&mut self, refused: bool) {
        self.refused = refused;
    }

    /// The outcome of the last purge.
    pub(super) fn missed_deletions(&mut self, missed: Vec<String>) {
        self.missed = missed;
    }

    pub(super) fn missed(&self) -> &[String] {
        &self.missed
    }

    /// The keys of the tokens whose servers are still to be told.
    pub(super) fn left_keys(&self) -> impl Iterator<Item = String> + '_ {
        self.left.iter().map(|(sid, uid)| secret_key(sid, uid))
    }

    /// The keys of the tokens just being read: no store deletes them before.
    pub(super) fn reading_keys(&self) -> impl Iterator<Item = String> + '_ {
        self.reading.iter().map(|(sid, uid)| secret_key(sid, uid))
    }

    /// Whether the saved token of `sid` waits for the keyring.
    pub(super) fn has_unread(&self, sid: &ServerId) -> bool {
        self.unread.contains_key(sid)
    }

    fn looks(&self) -> bool {
        self.access.as_ref().is_some_and(|a| a.looks())
    }
}

impl App {
    /// The accounts of `unreadable` that did not sign out.
    pub(super) fn with_saved_sign_in(&self, mut unreadable: Vec<ServerId>) -> Vec<ServerId> {
        unreadable.retain(|sid| {
            let uid = self.config.server(sid).and_then(|e| e.user_id.as_deref());
            uid.is_some_and(|uid| has_saved_sign_in(&self.config, sid, uid))
        });
        unreadable
    }

    /// The saved sign-in of `sid` waits; its page says so.
    pub(super) fn wait_for_keyring(&mut self, sid: &ServerId) {
        if let Some(entry) = self.config.server(sid)
            && let Some(uid) = entry.user_id.clone()
        {
            let unread = Unread {
                uid,
                ends: entry.token_kind == Some(TokenKind::Login),
                token: None,
            };
            self.keyring.unread.insert(sid.clone(), unread);
        }
        if let Some(s) = self.servers.get_mut(sid) {
            s.restoring = false;
            s.keyring_wait = true;
        }
    }

    /// The saved token of `sid` that could not be read is not used any more:
    /// its server is told, once it can be read.
    pub(super) fn leave_saved_token(&mut self, sid: &ServerId) -> Task<Message> {
        match self.keyring.unread.remove(sid).filter(|u| u.ends) {
            Some(Unread {
                uid,
                token: Some(token),
                ..
            }) => self.owe_saved(sid, &uid, &token),
            Some(u) => {
                self.keyring.left.push((sid.clone(), u.uid));
                Task::none()
            }
            None => Task::none(),
        }
    }

    /// `uid` signs out of `sid`, whose saved token nobody has read: the policy
    /// suspends the workspace, or it is just being read. It is read now, or
    /// once the keyring opens, and its server is told.
    pub(super) fn read_token_left(&mut self, sid: &ServerId, uid: String) -> Task<Message> {
        let of = (sid.clone(), uid);
        // One in `left` is another: that of an earlier sign-in.
        let known = self.keyring.reading.contains(&of);
        let Some(store) = self.secrets.clone().filter(|_| !known) else {
            return Task::none();
        };
        self.keyring.reading.push(of.clone());
        let may_ask = self.may_ask_store(true);
        Task::perform(
            async move {
                let (sid, uid) = of;
                if !may_ask.await {
                    return (sid, uid, SavedToken::Unreadable { timed_out: false });
                }
                let (server, user) = (sid.clone(), uid.clone());
                let read = move || read_token(store.as_ref(), &server, &user);
                let read = tokio::task::spawn_blocking(read).await;
                let failed = SavedToken::Unreadable { timed_out: false };
                (sid, uid, read.unwrap_or(failed))
            },
            |(sid, uid, token)| Message::Keyring(Msg::LeftRead(sid, uid, token)),
        )
    }

    fn on_left_read(&mut self, sid: ServerId, uid: String, token: SavedToken) -> Task<Message> {
        let of = (sid, uid);
        self.keyring.reading.retain(|r| *r != of);
        let ended = match token {
            SavedToken::Found(token) => self.end_left(&of.0, &of.1, &token),
            SavedToken::Missing => Task::none(),
            SavedToken::Unreadable { .. } => {
                if !self.keyring.left.contains(&of) {
                    self.keyring.left.push(of);
                }
                Task::none()
            }
        };
        Task::batch([ended, self.purge_pending_secrets()])
    }

    /// The start's reads of the store: `tokens`, without those it could not
    /// give. A keyring that gave none at all may just have been cancelled; a
    /// look tells.
    pub(super) fn keyring_answered_at_start(
        &mut self,
        tokens: Vec<(ServerId, bool)>,
    ) -> Task<Message> {
        let open = tokens.iter().any(|(_, found)| *found);
        let (found, missing): (Vec<_>, Vec<_>) = tokens.into_iter().partition(|(_, f)| *f);
        let found = found
            .iter()
            .map(|(sid, _)| self.keyring_answered(sid, true));
        let told = Task::batch(found.collect::<Vec<_>>());
        let of = |(sid, _): (ServerId, bool)| {
            let uid = self.config.server(&sid)?.user_id.clone()?;
            Some((sid, uid))
        };
        let missing: Vec<_> = missing.into_iter().filter_map(of).collect();
        if missing.is_empty() || self.secret_backend != Some(SecretBackend::Keyring) {
            return told;
        }
        let looked = Task::perform(self.may_ask_store(open), move |open| match open {
            true => Message::Keyring(Msg::Missing(missing.clone())),
            false => Message::Noop,
        });
        Task::batch([told, looked])
    }

    /// The store was asked for the token of the account of `sid`. That an open
    /// keyring has none is noted: a start with a locked one then has nothing to
    /// wait for.
    pub(super) fn keyring_answered(&mut self, sid: &ServerId, found: bool) -> Task<Message> {
        let changed = if found {
            self.config.token_found(sid)
        } else {
            let uid = self.config.server(sid).and_then(|e| e.user_id.clone());
            let keyring = self.secret_backend == Some(SecretBackend::Keyring);
            let Some(uid) = uid.filter(|_| keyring) else {
                return Task::none();
            };
            if is_signed_out(&self.config, sid, &uid) || self.config.installation.is_none() {
                return Task::none();
            }
            let now = chrono::Utc::now().timestamp();
            self.config.note_no_token(sid, &uid, now)
        };
        if changed {
            self.save_config_unasked()
        } else {
            Task::none()
        }
    }

    /// The saved token of `uid`, who signed out of `sid`, could not be read: its
    /// server is told once it can be.
    pub(super) fn leave_signed_out(&mut self, sid: &ServerId, uid: String) {
        let of = (sid.clone(), uid);
        if self.may_end_later(sid, &of.1) && !self.keyring.left.contains(&of) {
            for key in account_secret_keys(sid, &of.1) {
                self.config.mark_secret_deletion(&key);
            }
            self.keyring.left.push(of);
        }
    }

    /// Whether the store can be asked now without a question to the person;
    /// `open`: what holds where no look can say it.
    pub(super) fn may_ask_store(
        &self,
        open: bool,
    ) -> impl Future<Output = bool> + Send + 'static + use<> {
        let asks = self.secret_backend == Some(SecretBackend::Keyring);
        let access = self.keyring.access.clone().filter(|_| asks);
        async move {
            let look = match access {
                Some(access) if access.looks() => access.look().await,
                Some(_) => Look::CannotTell,
                None => Look::Open,
            };
            match look {
                Look::Open | Look::Unlocked => true,
                Look::Locked | Look::Away => false,
                Look::CannotTell => open,
            }
        }
    }

    fn proxy_password_waits(&self) -> bool {
        self.keyring.proxy_waits && self.proxy.saved == Saved::Unreadable
    }

    fn deletions_wait(&self) -> bool {
        let mut missed = self.keyring.missed.iter();
        missed.any(|key| self.config.is_secret_deletion_pending(key))
    }

    fn keyring_waits(&self) -> bool {
        self.proxy_password_waits()
            || !self.keyring.left.is_empty()
            || self.deletions_wait()
            || self.servers.values().any(|s| s.keyring_wait)
    }

    pub(super) fn on_keyring(&mut self, m: Msg) -> Task<Message> {
        match m {
            Msg::Due(stamp) if self.keyring.due == Some(stamp) => {
                self.keyring.due = None;
                self.keyring.pause = (self.keyring.pause * 2).min(LAST_PAUSE);
                self.look_at_keyring()
            }
            Msg::Due(_) => Task::none(),
            Msg::Looked(look) => self.on_keyring_looked(look),
            Msg::TryAgain => self.try_keyring(true),
            Msg::SignIn(sid) => {
                if self.servers.get(&sid).is_some_and(|s| s.keyring_wait) {
                    self.show_login(&sid, None)
                } else {
                    Task::none()
                }
            }
            Msg::Tried(look, r) => {
                if let Some(look) = look {
                    self.keyring.unlocked = look == Look::Unlocked;
                }
                self.on_keyring_tried(*r)
            }
            Msg::Unread(sid, uid) => self.on_token_unread(&sid, &uid),
            Msg::LeftRead(sid, uid, token) => self.on_left_read(sid, uid, token),
            Msg::Missing(of) => {
                let mut noted = Vec::new();
                for (sid, uid) in of {
                    // Not of somebody who signed in since.
                    let user = self.config.server(&sid).and_then(|e| e.user_id.as_ref());
                    let out = self
                        .servers
                        .get(&sid)
                        .is_some_and(|s| s.credentials.is_none());
                    if out && user == Some(&uid) {
                        noted.push(self.keyring_answered(&sid, false));
                    }
                }
                Task::batch(noted)
            }
        }
    }

    /// After every update: a pause runs while something waits.
    pub(super) fn keyring_after_update(&mut self) -> Task<Message> {
        if !self.keyring_waits() {
            self.keyring.due = None;
            self.keyring.pause = FIRST_PAUSE;
            return Task::none();
        }
        let k = &self.keyring;
        if !k.looks() || k.due.is_some() || k.looking || k.trying {
            return Task::none();
        }
        let (pause, stamp) = (k.pause, self.next_stamp());
        self.keyring.due = Some(stamp);
        Task::perform(tokio::time::sleep(pause), move |()| {
            Message::Keyring(Msg::Due(stamp))
        })
    }

    pub(super) fn look_at_keyring_on_focus(&mut self) -> Task<Message> {
        let early = |at: Instant| at.elapsed() < FOCUS_PAUSE;
        if self.keyring.looked.is_some_and(early) {
            return Task::none();
        }
        self.look_at_keyring()
    }

    fn look_at_keyring(&mut self) -> Task<Message> {
        let waits = self.keyring_waits() && !self.keyring.looking && !self.keyring.trying;
        let Some(access) = self.keyring.access.clone().filter(|a| waits && a.looks()) else {
            return Task::none();
        };
        self.keyring.looking = true;
        self.keyring.looked = Some(Instant::now());
        Task::perform(async move { access.look().await }, |look| {
            Message::Keyring(Msg::Looked(look))
        })
    }

    fn on_keyring_looked(&mut self, look: Look) -> Task<Message> {
        self.keyring.looking = false;
        self.keyring.unlocked = look == Look::Unlocked;
        match look {
            Look::Open => self.try_keyring(false),
            Look::Unlocked if !self.keyring.refused => self.try_keyring(false),
            Look::Locked | Look::Away => {
                self.keyring.refused = false;
                Task::none()
            }
            Look::Unlocked | Look::CannotTell => Task::none(),
        }
    }

    /// Goes back to the keyring and reads what waits for it, whatever a look
    /// says that comes first (`look`).
    fn try_keyring(&mut self, look: bool) -> Task<Message> {
        if self.keyring.trying || self.secrets_switching || !self.keyring_waits() {
            return Task::none();
        }
        let (Some(store), Some(access)) = (self.secret_switch.clone(), self.keyring.access.clone())
        else {
            return Task::none();
        };
        let unread = self.keyring.unread.iter();
        let unread = unread.map(|(sid, u)| (sid.clone(), u.uid.clone()));
        let wanted: Vec<_> = unread.chain(self.keyring.left.iter().cloned()).collect();
        let proxy = self.proxy_password_waits();
        self.keyring.trying = true;
        self.keyring.failed = false;
        Task::perform(
            async move {
                let look = match look && access.looks() {
                    true => Some(access.look().await),
                    false => None,
                };
                let read = tokio::task::spawn_blocking(move || {
                    let keyring = access.open()?;
                    // First: a keyring whose dialog was cancelled may say that
                    // there is no entry.
                    keyring.probe_store()?;
                    // Before a newer token takes the place of one.
                    let saved = read_tokens(&keyring, wanted.clone());
                    Ok(Read {
                        returned: store.return_to_keyring(keyring)?,
                        saved,
                        wanted,
                        proxy: proxy.then(|| Saved::read(&store)),
                    })
                })
                .await
                .unwrap_or_else(|e| Err(SecretError::Keyring(e.to_string())))
                .map_err(|e| Failure {
                    timed_out: matches!(e, SecretError::Timeout),
                    text: e.to_string(),
                });
                (look, read)
            },
            |(look, r)| Message::Keyring(Msg::Tried(look, Box::new(r))),
        )
    }

    fn on_keyring_tried(&mut self, r: Result<Read, Failure>) -> Task<Message> {
        self.keyring.trying = false;
        let read = match r {
            Ok(read) => read,
            Err(e) => {
                tracing::warn!(error = %e.text, "the keyring still cannot be used");
                self.keyring.refused = self.keyring.unlocked && !e.timed_out;
                self.keyring.failed = true;
                return Task::none();
            }
        };
        self.secret_backend = Some(SecretBackend::Keyring);
        let proxy_unread = read.proxy == Some(Saved::Unreadable);
        let failed = !read.saved.unreadable.is_empty() || proxy_unread;
        self.keyring.refused = failed && self.keyring.unlocked && !read.saved.timed_out;
        self.keyring.failed = failed;
        self.keyring.proxy_waits = proxy_unread;
        // Tokens that wait for their servers lie there too.
        self.owed.store_is_back();
        let mut tasks = self.keyring_is_back(read.returned);
        // Before anything connects.
        if let Some(saved) = read.proxy {
            self.proxy_password_late(saved);
        }
        tasks.push(self.proxy_password_moved());
        let (mut back, mut left) = (Vec::new(), Vec::new());
        for ((sid, uid), (_, token)) in read.wanted.into_iter().zip(read.saved.tokens) {
            if read.saved.unreadable.contains(&sid) {
                continue;
            }
            let of = (sid, uid);
            let waited = self.keyring.left.len();
            self.keyring.left.retain(|l| *l != of);
            if self.keyring.left.len() < waited {
                left.extend(token.map(|token| (of.0, of.1, token)));
            } else {
                back.push((of.0, of.1, token));
            }
        }
        // Before the purge, which waits until they are written down.
        for (sid, uid, token) in left {
            tasks.push(self.owe_saved(&sid, &uid, &token));
        }
        // Signed out meanwhile: their secrets go from the keyring too.
        tasks.push(self.purge_pending_secrets());
        for (sid, uid, token) in back {
            tasks.push(self.keyring_answered(&sid, token.is_some()));
            if token.is_none() {
                self.keyring.unread.remove(&sid);
            } else if let Some(u) = self.keyring.unread.get_mut(&sid) {
                u.token.clone_from(&token);
            }
            let waits = self.servers.get_mut(&sid).filter(|s| s.keyring_wait);
            if let Some(s) = waits {
                s.keyring_wait = false;
                s.restoring = true;
                let creds = token.map(|token| Credentials::new(uid.clone(), token));
                tasks.push(self.on_server_token(sid, uid, creds));
            }
        }
        for s in self.servers.values_mut() {
            crate::e2e::read_keys_again(s);
        }
        Task::batch(tasks)
    }

    /// The notices about the keyring that was away go; what moved out of the
    /// plaintext file is told as at the start.
    fn keyring_is_back(&mut self, returned: Returned) -> Vec<Task<Message>> {
        self.secrets_file_warning_deferred = false;
        let titles = [
            t!("app.secrets_file_title"),
            t!("settings.secrets_keychain_title"),
        ];
        let bodies = [t!("app.keyring_unreachable"), t!("settings.secrets_memory")];
        self.toasts.retain(|toast| {
            !titles.iter().any(|t| *t == toast.title) && !bodies.iter().any(|b| *b == toast.body)
        });
        let mut told = Vec::new();
        if returned.moved > returned.left {
            let count = returned.moved - returned.left;
            told.push(t!("app.keyring_migrated", count = count).into_owned());
        }
        if returned.left > 0 {
            told.push(t!("app.plaintext_left", count = returned.left).into_owned());
        }
        told.into_iter()
            .map(|text| self.toast(BannerKind::Warning, t!("app.secrets_notice"), text))
            .collect()
    }

    /// `Msg::Unread`: as `on_server_token`, for a token the store did not give out.
    fn on_token_unread(&mut self, sid: &ServerId, uid: &str) -> Task<Message> {
        let saved = has_saved_sign_in(&self.config, sid, uid);
        if self.is_suspended(sid) {
            return Task::none();
        }
        match self.servers.get(sid) {
            Some(s) if s.restoring && s.credentials.is_none() && s.login.is_none() => {}
            _ => return Task::none(),
        }
        if saved {
            self.wait_for_keyring(sid);
            Task::none()
        } else {
            self.leave_signed_out(sid, uid.to_owned());
            self.show_login(sid, None)
        }
    }
}

#[cfg(test)]
#[path = "keyring_tests.rs"]
pub(in crate::app) mod tests;
