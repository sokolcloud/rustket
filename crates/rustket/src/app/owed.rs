//! Sign-outs the server has not confirmed. The token of one waits in the
//! secret store under a key of its own, the config names the key
//! (`AppConfig::owed_revocations`), and the server is told again: at the next
//! start, when a workspace connects, when the policy changes, and after a pause
//! that doubles from [`FIRST_PAUSE`] to [`LAST_PAUSE`].
//!
//! - It is written before the server is told and before the purge deletes the
//!   account's own token. Where the store did not take it, that token stays for
//!   the next start, until the server's word ([`Written`]). With secrets in
//!   memory alone nothing is written, and a sign-out that fails is told at once.
//! - It ends with the server's word: signed out, or not signed in any more
//!   (Rocket.Chat's own answer, no proxy's page). After [`KEPT`] the token is
//!   given up, and that is the only time the person is told.
//! - This run keeps what it wrote or read in memory and tries from there. The
//!   store is read once, at the first round, and again when the keyring comes
//!   back; what could not be read then is read only when a look says that this
//!   brings no question up (`App::may_ask_store`), and so are the entries of
//!   ended tokens deleted. An entry the store refused is not asked for again
//!   before the keyring comes back or the next start; only its age still counts.
//! - When "Never store secrets in a file" takes the file away, what waited in
//!   it is tried at once and then until the program ends. After that only the
//!   key is left: a start that can read the keyring finds nothing under it and
//!   drops it without a word; the person is told only if none can until it is
//!   given up.
//! - A saved token found for an account that signed out, or that was replaced
//!   while it could not be read, comes here too ([`App::owe_saved`]). So does
//!   that of a workspace the policy suspends, which is read only when the
//!   person signs out of it ([`App::end_left`]).
//! - The settings may be shared by several computers. A key names the
//!   installation that wrote it (`rustket_core::installation`), and only that
//!   one reads it, tells its server and drops it.
//! - The keys are none of an account's (`accounts::account_secret_keys`), so
//!   neither a new sign-in nor removing the workspace touches them.
//! - The request goes through the proxy in force. A workspace that is still
//!   there lends its certificate rule; for a removed one the exceptions stored
//!   with the token count as far as the policy allows any. A server the policy
//!   suspends is told nothing meanwhile.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use futures::FutureExt as _;
use futures::future::{BoxFuture, Shared};
use iced::Task;
use rocketchat::tls::Fingerprint;
use rocketchat::{Credentials, RestClient, ServerUrl, TlsContext};
use rustket_core::ServerId;
use rustket_core::accounts::is_signed_out;
use rustket_core::config::{PinnedCertificate, TokenKind};
use rustket_core::installation::{owed_name, owed_since};
use rustket_core::secrets::{SecretBackend, SecretStore, secret_key};
use rustket_ui::widget::BannerKind;
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;

use super::{App, LOGOUT_TIMEOUT};
use crate::i18n::t;
use crate::message::Message;
use crate::policy::servers;

/// First part of the keys: `rustket-revoke:<host>:<user>:<name>`, with the
/// `installation::owed_name`.
const KEY_PREFIX: &str = "rustket-revoke";
/// How long a token waits for its server.
pub(crate) const KEPT: Duration = Duration::from_secs(30 * 24 * 3600);
pub(crate) const FIRST_PAUSE: Duration = Duration::from_secs(60);
pub(crate) const LAST_PAUSE: Duration = Duration::from_secs(3600);
/// Longest wait for the store before the server is told: quitting leaves three
/// seconds for both.
const WRITE_LIMIT: Duration = Duration::from_millis(500);
/// Longest wait for the store to forget a token that ended.
const FORGET_LIMIT: Duration = Duration::from_secs(1);

/// What waits in the store. No `Debug`: it carries the token.
#[derive(Clone, Serialize, Deserialize)]
struct Entry {
    url: String,
    user_id: String,
    token: String,
    /// The certificate exceptions the account had.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pins: Vec<PinnedCertificate>,
}

/// A token to write down before its server is told.
pub(crate) struct Record {
    store: Arc<dyn SecretStore>,
    key: String,
    entry: Entry,
    /// Whether the store took it: a purge waits for the answer.
    written: oneshot::Sender<bool>,
    /// Whether the store may be asked to delete it again.
    may_ask: BoxFuture<'static, bool>,
}

/// A record on its way to the store, or one the store did not take.
struct Written {
    key: String,
    /// The account whose own token is the other copy, until it signs in again.
    account: Option<(ServerId, String)>,
    /// An error: the write ended without an answer.
    stored: Shared<oneshot::Receiver<bool>>,
    /// The token needs no copy any more.
    over: Arc<AtomicBool>,
}

/// How telling the server ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum End {
    /// The token is not valid any more; whether the store forgot it.
    Done(bool),
    /// It waits in the store for the next try.
    Waits,
    /// It could not be written down: nothing more is done.
    Lost(String),
}

/// What the store has under one of the keys.
#[derive(Clone)]
enum Stored {
    Found(Box<Entry>),
    Missing,
    /// Not asked for, or only the keyring that is away can have it.
    Unreadable,
    /// The store was asked and gave an error.
    Refused,
    Broken,
}

#[derive(Clone)]
pub struct Found(Vec<(String, Stored)>);

#[derive(Clone)]
pub enum Msg {
    /// A pause is over.
    Due(u64),
    Read(Found),
    /// A saved token is written down; the server was not told yet.
    Kept(String),
    /// The store can be asked to delete what is pending.
    Purge,
    /// Key, end, and whether a lost one is told.
    Ended(String, End, bool),
}

/// Neither tokens nor keys (they name the user).
impl std::fmt::Debug for Msg {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Due(stamp) => write!(f, "Due({stamp})"),
            Self::Read(found) => write!(f, "Read({})", found.0.len()),
            Self::Kept(_) => f.write_str("Kept"),
            Self::Purge => f.write_str("Purge"),
            Self::Ended(_, end, _) => write!(f, "Ended({end:?})"),
        }
    }
}

pub(crate) struct Owed {
    /// What this run wrote or read, by key.
    entries: HashMap<String, Entry>,
    /// The store was open a moment ago and was not read since.
    fresh: bool,
    /// Keys whose server is being told.
    busy: HashSet<String>,
    /// Keys the store refused ([`Stored::Refused`]) since it was last back.
    refused: HashSet<String>,
    /// The records a purge has to look at.
    writing: Vec<Written>,
    /// Zero until the first round of this run.
    pause: Duration,
    due: Option<u64>,
    tried: Option<Instant>,
}

impl Default for Owed {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
            fresh: true,
            busy: HashSet::new(),
            refused: HashSet::new(),
            writing: Vec::new(),
            pause: Duration::ZERO,
            due: None,
            tried: None,
        }
    }
}

impl Owed {
    /// Ends the running pause: a server may be reached again. A connection
    /// that comes and goes does not make it more than one try a minute.
    pub(super) fn soon(&mut self) {
        if self.tried.is_none_or(|at| at.elapsed() >= FIRST_PAUSE) {
            self.at_once();
        }
    }

    /// The keyring is back: what could not be read can be now.
    pub(super) fn store_is_back(&mut self) {
        self.fresh = true;
        self.refused.clear();
        self.at_once();
    }

    /// Ends the running pause.
    pub(super) fn at_once(&mut self) {
        self.pause = Duration::ZERO;
        self.due = None;
    }

    /// `uid` signed in to `sid`: the token of an earlier sign-in is not under
    /// the account's keys any more.
    pub(super) fn signed_in(&mut self, sid: &ServerId, uid: &str) {
        for w in &mut self.writing {
            w.account.take_if(|(s, u)| s == sid && u == uid);
        }
    }

    /// The token of `key` needs no copy any more; whether an account's own one
    /// was kept because the store did not take the record.
    fn let_go(&mut self, key: &str) -> bool {
        let Some(at) = self.writing.iter().position(|w| w.key == key) else {
            return false;
        };
        // Before the look at the answer: a purge does it the other way round.
        self.writing[at].over.store(true, Ordering::SeqCst);
        match self.writing[at].stored.peek() {
            // The purge that waits for the answer sees `over`.
            None => false,
            Some(stored) => {
                let kept = *stored != Ok(true);
                self.writing.remove(at);
                kept
            }
        }
    }
}

/// The host that `key` names.
fn host(key: &str) -> &str {
    let rest = key.strip_prefix(KEY_PREFIX).unwrap_or(key);
    let host = rest.rsplitn(3, ':').nth(2).unwrap_or(rest);
    host.trim_start_matches(':')
}

/// A clock that went back makes nothing older than it is.
fn is_over(key: &str, now: i64) -> bool {
    now.saturating_sub(owed_since(key)) >= KEPT.as_secs() as i64
}

/// The server's word on a sign-out: ended, or not valid any more.
pub(crate) fn ended(r: rocketchat::Result<()>) -> Result<(), String> {
    match r {
        Err(e) if !e.is_not_logged_in() => Err(e.to_string()),
        _ => Ok(()),
    }
}

/// Ends `credentials` on the server with themselves.
pub(crate) async fn tell(
    url: ServerUrl,
    tls: TlsContext,
    credentials: Credentials,
) -> Result<(), String> {
    let rest = RestClient::new(url, &tls).map_err(|e| e.to_string())?;
    rest.set_credentials(Some(credentials));
    match tokio::time::timeout(LOGOUT_TIMEOUT, rest.logout()).await {
        Ok(r) => ended(r),
        Err(_) => Err("timeout".into()),
    }
}

/// Runs a store call on a blocking thread; `None` when it takes longer than
/// `limit` (it goes on by itself).
async fn within<T: Send + 'static>(
    limit: Duration,
    op: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    let op = tokio::task::spawn_blocking(op);
    tokio::time::timeout(limit, op).await.ok()?.ok()
}

/// Deletes `key` if the store may be asked (`may_ask`).
async fn forget(
    may_ask: impl Future<Output = bool>,
    store: Arc<dyn SecretStore>,
    key: String,
) -> bool {
    let deleted = async {
        may_ask.await
            && within(FORGET_LIMIT, move || store.delete(&key).is_ok()).await == Some(true)
    };
    tokio::time::timeout(FORGET_LIMIT, deleted).await == Ok(true)
}

impl Record {
    /// Writes the token down, runs `request`, and forgets the token when the
    /// request ended it.
    pub(super) async fn settle(self, request: impl Future<Output = Result<(), String>>) -> End {
        let Self {
            store,
            key,
            entry,
            written,
            may_ask,
        } = self;
        let (st, k) = (store.clone(), key.clone());
        let write = within(WRITE_LIMIT, move || {
            let text = serde_json::to_string(&entry).map_err(|e| e.to_string())?;
            let r = st.set(&k, &text).map_err(|e| e.to_string());
            let _ = written.send(r.is_ok());
            r
        });
        let lost = match write.await {
            Some(Err(e)) => {
                tracing::warn!(error = %e, "cannot keep a sign-out for a later try");
                true
            }
            // A slow store may have it yet.
            _ => false,
        };
        match request.await {
            Ok(()) => End::Done(!lost && forget(may_ask, store, key).await),
            Err(e) if lost => End::Lost(e),
            Err(e) => {
                tracing::info!(error = %e, "the server is told of a sign-out later");
                End::Waits
            }
        }
    }
}

/// Writes `record` down; its server is told in the next round.
fn keep(record: Record) -> Task<Message> {
    let key = record.key.clone();
    let written = record.settle(async { Err("not told yet".into()) });
    Task::perform(written, move |_| Message::Owed(Msg::Kept(key.clone())))
}

impl App {
    /// Takes note that `credentials` of `sid` are to be ended on the server;
    /// `None` when nothing may be kept. The record is to be settled
    /// ([`Record::settle`]) and its end reported (`Msg::Ended`).
    pub(super) fn owe(&mut self, sid: &ServerId, credentials: &Credentials) -> Option<Record> {
        let lasts = self.secret_backend.is_some_and(|b| !b.is_memory());
        let store = self.secrets.clone().filter(|_| lasts)?;
        let (url, pins) = self.owed_place(sid)?;
        // Without an id another start could not tell whose it is.
        let installation = self.config.installation.clone()?;
        let entry = Entry {
            url,
            user_id: credentials.user_id.clone(),
            token: credentials.auth_token.clone(),
            pins,
        };
        let account = (sid.clone(), credentials.user_id.clone());
        Some(self.owe_entry(store, entry, &installation, Some(account)))
    }

    /// The saved `token` of an account that signed out or was replaced: it
    /// signs nobody in, and is ended like any other.
    pub(super) fn owe_saved(&mut self, sid: &ServerId, uid: &str, token: &str) -> Task<Message> {
        if self.is_owed(token) {
            return Task::none();
        }
        match self.owe(sid, &Credentials::new(uid, token)) {
            Some(record) => keep(record),
            None => Task::none(),
        }
    }

    /// Another read of the store found it before.
    fn is_owed(&self, token: &str) -> bool {
        self.owed.entries.values().any(|e| e.token == token)
    }

    /// [`Self::owe_saved`] for a token that was read because its account just
    /// signed out ([`App::read_token_left`]). Where nothing may be kept the
    /// server is told now, and the person if it cannot be.
    pub(super) fn end_left(&mut self, sid: &ServerId, uid: &str, token: &str) -> Task<Message> {
        if self.is_owed(token) {
            return Task::none();
        }
        let credentials = Credentials::new(uid, token);
        if let Some(record) = self.owe(sid, &credentials) {
            return keep(record);
        }
        let Some((url, pins)) = self.owed_place(sid) else {
            return Task::none();
        };
        let Ok(url) = ServerUrl::parse(&url) else {
            return Task::none();
        };
        if let Some(why) = servers::refusal(&self.policy, &url) {
            let title = t!("app.revoke_failed");
            return self.toast(BannerKind::Warning, title, Self::refusal_text(why));
        }
        match self.owed_tls(&url, &pins) {
            Some(tls) => self.end_token(sid, None, true, tell(url, tls, credentials)),
            None => Task::none(),
        }
    }

    fn owe_entry(
        &mut self,
        store: Arc<dyn SecretStore>,
        entry: Entry,
        installation: &str,
        account: Option<(ServerId, String)>,
    ) -> Record {
        let url = ServerUrl::parse(&entry.url).ok();
        let key = format!(
            "{KEY_PREFIX}:{}:{}:{}",
            url.map_or_else(String::new, |url| url.host()),
            entry.user_id,
            owed_name(chrono::Utc::now().timestamp(), installation)
        );
        if let Some(oldest) = self.config.owe_revocation(&key) {
            self.owed.entries.remove(&oldest);
            self.owed.refused.remove(&oldest);
            self.config.mark_secret_deletion(&oldest);
        }
        // On its way to the disk before the token is written down.
        let _ = self.save_config_unasked();
        let (written, wait) = oneshot::channel();
        self.owed.writing.push(Written {
            key: key.clone(),
            account,
            stored: wait.shared(),
            over: Arc::default(),
        });
        self.owed.busy.insert(key.clone());
        self.owed.entries.insert(key.clone(), entry.clone());
        Record {
            store,
            key,
            entry,
            written,
            may_ask: self.may_ask_store(true).boxed(),
        }
    }

    /// Whether the token of `uid`, who signed out of `sid`, is to be ended on
    /// its server and a later start can still do it.
    pub(super) fn may_end_later(&self, sid: &ServerId, uid: &str) -> bool {
        let kind = self.config.server(sid).and_then(|e| e.token_kind);
        kind == Some(TokenKind::Login) && is_signed_out(&self.config, sid, uid)
    }

    /// Waits until the store has answered every record; the keys of the
    /// accounts' own tokens that are the only copy, which a purge leaves.
    pub(super) fn owed_copies(&mut self) -> impl Future<Output = HashSet<String>> + Send + use<> {
        let mut writing = std::mem::take(&mut self.owed.writing);
        writing.retain(|w| match w.stored.peek() {
            Some(stored) => *stored != Ok(true) && !w.over.load(Ordering::SeqCst),
            None => true,
        });
        let waits = |w: &Written| {
            let account = w.account.as_ref();
            let key = account
                .filter(|(sid, uid)| self.may_end_later(sid, uid))
                .map(|(sid, uid)| secret_key(sid, uid));
            (w.stored.clone(), w.over.clone(), key)
        };
        let answers: Vec<_> = writing.iter().map(waits).collect();
        self.owed.writing = writing;
        async move {
            let mut own = HashSet::new();
            for (stored, over, key) in answers {
                if stored.await != Ok(true) && !over.load(Ordering::SeqCst) {
                    own.extend(key);
                }
            }
            own
        }
    }

    /// Tells the server of `sid` with `request`; `aloud`: a sign-out that
    /// fails and cannot wait is told.
    pub(super) fn end_token(
        &self,
        sid: &ServerId,
        record: Option<Record>,
        aloud: bool,
        request: impl Future<Output = Result<(), String>> + Send + 'static,
    ) -> Task<Message> {
        if let Some(record) = record {
            let key = record.key.clone();
            let settled = self.revocations.track(record.settle(request));
            return Task::perform(settled, move |end| {
                Message::Owed(Msg::Ended(key.clone(), end, aloud))
            });
        }
        let sid = sid.clone();
        Task::perform(self.revocations.track(request), move |r| {
            if aloud {
                Message::LoggedOut(sid.clone(), r)
            } else {
                Message::Noop
            }
        })
    }

    /// The address of `sid` and the certificate exceptions in effect there.
    fn owed_place(&self, sid: &ServerId) -> Option<(String, Vec<PinnedCertificate>)> {
        let (url, pins) = match self.servers.get(sid) {
            Some(s) => (&s.url, &s.pins),
            None => {
                let f = self.former.iter().find(|f| f.id == *sid)?;
                (&f.url, &f.pins)
            }
        };
        let pins = pins.iter().map(|(host, fingerprint)| PinnedCertificate {
            host: host.clone(),
            sha256: rocketchat::tls::fingerprint_hex(fingerprint),
        });
        Some((url.as_str().to_owned(), pins.collect()))
    }

    pub(super) fn on_owed(&mut self, m: Msg) -> Task<Message> {
        match m {
            Msg::Due(stamp) if self.owed.due == Some(stamp) => {
                self.owed.due = None;
                self.owed.pause = (self.owed.pause * 2).clamp(FIRST_PAUSE, LAST_PAUSE);
                self.owed_round()
            }
            Msg::Due(_) => Task::none(),
            Msg::Read(found) => {
                let told = found.0.into_iter().map(|(k, s)| self.on_owed_read(k, s));
                let told: Vec<_> = told.collect();
                Task::batch(told)
            }
            Msg::Kept(key) => {
                self.owed.busy.remove(&key);
                self.owed.at_once();
                Task::none()
            }
            Msg::Purge => self.purge_pending_secrets(),
            Msg::Ended(key, end, aloud) => self.on_owed_ended(key, end, aloud),
        }
    }

    /// After every update: a pause runs while something is owed.
    pub(super) fn owed_after_update(&mut self) -> Task<Message> {
        if !self.booted || !self.accounts_live() || self.owed.due.is_some() {
            return Task::none();
        }
        let owed = &self.config.owed_revocations;
        if !owed.iter().any(|key| self.config.owes(key)) {
            self.owed.pause = FIRST_PAUSE;
            return Task::none();
        }
        let idle = |key: &String| self.config.owes(key) && !self.owed.busy.contains(key);
        if !self.config.owed_revocations.iter().any(idle) {
            return Task::none();
        }
        let (pause, stamp) = (self.owed.pause, self.next_stamp());
        self.owed.due = Some(stamp);
        Task::perform(tokio::time::sleep(pause), move |()| {
            Message::Owed(Msg::Due(stamp))
        })
    }

    /// Tells the servers of everything owed again.
    fn owed_round(&mut self) -> Task<Message> {
        self.owed.tried = Some(Instant::now());
        let mut keys = self.config.owed_revocations.clone();
        keys.retain(|key| self.config.owes(key) && !self.owed.busy.contains(key));
        let now = chrono::Utc::now().timestamp();
        let (refused, keys): (Vec<_>, Vec<_>) = keys
            .into_iter()
            .partition(|key| self.owed.refused.contains(key));
        let over = refused.iter().filter(|key| is_over(key, now));
        let given_up: Vec<_> = over.map(|key| self.owed_given_up(key)).collect();
        let (known, unread): (Vec<_>, Vec<_>) = keys
            .into_iter()
            .partition(|key| self.owed.entries.contains_key(key));
        let read = self.read_owed(unread);
        let told = known.into_iter().map(|key| self.tell_owed(key));
        Task::batch(told.chain([read]).chain(given_up).collect::<Vec<_>>())
    }

    fn read_owed(&mut self, keys: Vec<String>) -> Task<Message> {
        let Some(store) = self.secrets.clone().filter(|_| !keys.is_empty()) else {
            return Task::none();
        };
        self.owed.busy.extend(keys.iter().cloned());
        let may_ask = self.may_ask_store(self.owed.fresh);
        self.owed.fresh = false;
        // Absent from memory says nothing: only a store that lasts had them.
        let lasts = self.secret_backend.is_some_and(|b| !b.is_memory());
        let unread = keys.clone();
        Task::perform(
            async move {
                let unread = || {
                    let unread = unread.into_iter();
                    unread.map(|k| (k, Stored::Unreadable)).collect()
                };
                if !may_ask.await {
                    return unread();
                }
                let read = move || {
                    // Asked first: the store may go back to the keyring now.
                    let lasts = lasts && !store.misses_keyring();
                    let stored = |key: &String| match store.get(key) {
                        Ok(Some(text)) => serde_json::from_str(&text)
                            .map_or(Stored::Broken, |e| Stored::Found(Box::new(e))),
                        Ok(None) if lasts => Stored::Missing,
                        Ok(None) => Stored::Unreadable,
                        Err(_) => Stored::Refused,
                    };
                    keys.iter().map(|k| (k.clone(), stored(k))).collect()
                };
                tokio::task::spawn_blocking(read)
                    .await
                    .unwrap_or_else(|_| unread())
            },
            |found| Message::Owed(Msg::Read(Found(found))),
        )
    }

    fn on_owed_read(&mut self, key: String, stored: Stored) -> Task<Message> {
        let now = chrono::Utc::now().timestamp();
        let entry = match stored {
            Stored::Missing => return self.owed_ends(&key, true),
            Stored::Broken => return self.owed_ends(&key, false),
            Stored::Unreadable | Stored::Refused if is_over(&key, now) => {
                return self.owed_given_up(&key);
            }
            Stored::Unreadable | Stored::Refused => {
                self.owed.busy.remove(&key);
                if matches!(stored, Stored::Refused) {
                    self.owed.refused.insert(key);
                }
                return Task::none();
            }
            Stored::Found(entry) => *entry,
        };
        // Written down while the clock was ahead: its time counts from now.
        let ahead = owed_since(&key) > now;
        if let Some(store) = self.secrets.clone().filter(|_| ahead)
            && let Some(installation) = self.config.installation.clone()
        {
            let kept = keep(self.owe_entry(store, entry, &installation, None));
            return Task::batch([kept, self.owed_ends(&key, false)]);
        }
        // The account's own copy of the token was found at this start too.
        if self.is_owed(&entry.token) {
            return self.owed_ends(&key, false);
        }
        self.owed.entries.insert(key.clone(), entry);
        self.tell_owed(key)
    }

    fn tell_owed(&mut self, key: String) -> Task<Message> {
        let Some(entry) = self.owed.entries.get(&key).cloned() else {
            return Task::none();
        };
        let Ok(url) = ServerUrl::parse(&entry.url) else {
            return self.owed_ends(&key, false);
        };
        // The same token signed in again (a link of the web session): it is not
        // to end now, and its next sign-out is one of its own.
        let used = self.servers.values().any(|s| {
            let creds = s.credentials.as_ref();
            creds.is_some_and(|c| c.auth_token == entry.token)
        });
        if used {
            return self.owed_ends(&key, false);
        }
        if is_over(&key, chrono::Utc::now().timestamp()) {
            return self.owed_given_up(&key);
        }
        self.owed.busy.insert(key.clone());
        let place = self.owed_tls(&url, &entry.pins);
        let (Some(tls), Some(store)) = (place, self.secrets.clone()) else {
            self.owed.busy.remove(&key);
            return Task::none();
        };
        let credentials = Credentials::new(entry.user_id, entry.token);
        let k = key.clone();
        let may_ask = self.may_ask_store(false);
        let told = async move {
            match tell(url, tls, credentials).await {
                Ok(()) => End::Done(forget(may_ask, store, k).await),
                Err(e) => {
                    tracing::debug!(error = %e, "a sign-out still waits for its server");
                    End::Waits
                }
            }
        };
        // Quitting waits only for what no later start can end.
        let told = if self.secret_backend.is_some_and(SecretBackend::is_memory) {
            self.revocations.track(told).boxed()
        } else {
            told.boxed()
        };
        Task::perform(told, move |end| {
            Message::Owed(Msg::Ended(key.clone(), end, false))
        })
    }

    /// Its time is over: the person is told, and it is owed no longer.
    fn owed_given_up(&mut self, key: &str) -> Task<Message> {
        let title = t!("app.revoke_failed");
        let body = t!("app.revoke_given_up", server = host(key));
        let told = self.toast(BannerKind::Warning, title, body);
        Task::batch([told, self.owed_ends(key, false)])
    }

    /// How the server `url` may be connected to now; `None`: not at all.
    fn owed_tls(&self, url: &ServerUrl, pins: &[PinnedCertificate]) -> Option<TlsContext> {
        if !servers::standing(&self.policy, url).is_allowed() {
            return None;
        }
        let configured = self
            .servers
            .values()
            .find(|s| s.url.as_str() == url.as_str());
        if let Some(s) = configured {
            return Some(s.tls.clone());
        }
        crate::session::tls_for(&self.owed_pins(url, pins))
            .inspect_err(|e| tracing::warn!(error = %e, "cannot build the TLS context"))
            .ok()
    }

    /// Of the exceptions a removed workspace had those the policy allows.
    fn owed_pins(&self, url: &ServerUrl, pins: &[PinnedCertificate]) -> Vec<(String, Fingerprint)> {
        if servers::pins_allowed(&self.policy, url) {
            rustket_core::session::parse_pins(pins)
        } else {
            Vec::new()
        }
    }

    fn on_owed_ended(&mut self, key: String, end: End, aloud: bool) -> Task<Message> {
        match end {
            End::Done(forgotten) => self.owed_ends(&key, forgotten),
            End::Waits => {
                self.owed.busy.remove(&key);
                self.owed.pause = self.owed.pause.max(FIRST_PAUSE);
                Task::none()
            }
            End::Lost(e) => {
                // The server was not told: the account's own token stays.
                let ends = self.owed_dropped(&key, false);
                if !aloud {
                    return ends;
                }
                let title = t!("app.revoke_failed");
                Task::batch([ends, self.toast(BannerKind::Warning, title, e)])
            }
        }
    }

    /// Nothing is owed under `key` any more; the store still has to forget it
    /// unless it did (`forgotten`), at the next start if it cannot be asked now.
    fn owed_ends(&mut self, key: &str, forgotten: bool) -> Task<Message> {
        let own_copy = self.owed.let_go(key);
        self.owed_dropped(key, forgotten && !own_copy)
    }

    /// As [`Self::owed_ends`], for a token that may still be valid.
    fn owed_dropped(&mut self, key: &str, forgotten: bool) -> Task<Message> {
        self.owed.busy.remove(key);
        self.owed.refused.remove(key);
        self.owed.entries.remove(key);
        self.config.owed_revocations.retain(|k| k != key);
        let purge = if forgotten {
            Task::none()
        } else {
            self.config.mark_secret_deletion(key);
            Task::perform(self.may_ask_store(false), |may| match may {
                true => Message::Owed(Msg::Purge),
                false => Message::Noop,
            })
        };
        Task::batch([self.save_config_unasked(), purge])
    }
}

#[cfg(test)]
#[path = "owed_tests.rs"]
mod tests;
