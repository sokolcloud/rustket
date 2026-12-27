//! The desktop's proxy setting: what is entered, the password kept for it, and what the process
//! is told (`rocketchat::proxy`). The card is in [`view`], the app's part in `app/proxy.rs`.
//!
//! The password is only in the secret store, with the address and the user name it was entered
//! for, and is used for these two alone. Nothing here shows it in `Debug`.

use std::fmt;
use std::sync::Arc;

use rocketchat::proxy::{Bypass, Choice, Entry, ProxyScheme, Rules, SignIn, parse_address};
use rustket_core::config::{
    MAX_PROXY_EXCEPTIONS, MAX_PROXY_EXCEPTIONS_TEXT, MAX_PROXY_PASSWORD, MAX_PROXY_USER, ProxyMode,
    ProxyPrefs,
};
use serde::{Deserialize, Serialize};

use crate::i18n::t;

mod paste;
mod show;
#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;
pub mod view;

/// The key of the password in the secret store.
pub const SECRET_KEY: &str = "rustket-proxy";
/// Longest user name and password over SOCKS5 (RFC 1929).
const SOCKS_MAX: usize = 255;
/// How many exceptions that cannot be read are named, and how much of each.
const NAMED: usize = 3;
const NAMED_CHARS: usize = 40;

#[derive(Clone, PartialEq)]
pub enum Message {
    Mode(ProxyMode),
    Address(String),
    Bypass(String),
    User(String),
    Password(String),
    Save,
    /// The saved password goes; the rest of the setting stays.
    DeletePassword,
}

/// Never what was typed: a sign-in can stand in the address too.
impl fmt::Debug for Message {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Mode(mode) => return write!(f, "Mode({mode:?})"),
            Self::Address(_) => "Address(..)",
            Self::Bypass(_) => "Bypass(..)",
            Self::User(_) => "User(..)",
            Self::Password(_) => "Password(..)",
            Self::Save => "Save",
            Self::DeletePassword => "DeletePassword",
        })
    }
}

/// The password as it lies in the secret store.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Secret {
    pub address: String,
    pub user: String,
    pub password: String,
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(..)")
    }
}

impl Secret {
    /// Stores it (blocking).
    pub fn store(&self, store: &dyn rustket_core::secrets::SecretStore) -> Result<(), String> {
        let text = serde_json::to_string(self).map_err(|e| e.to_string())?;
        store.set(SECRET_KEY, &text).map_err(|e| e.to_string())
    }

    /// It was entered for this proxy and this user name.
    fn is_for(&self, address: &str, user: &str) -> bool {
        self.address == address && self.user == user
    }
}

/// What is known about the password.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Saved {
    /// The secret store is not open yet.
    #[default]
    Unread,
    Nothing,
    /// The store did not give it out.
    Unreadable,
    Password(Secret),
}

impl Saved {
    /// Reads it from the store (blocking).
    pub fn read(store: &dyn rustket_core::secrets::SecretStore) -> Self {
        match store.get(SECRET_KEY) {
            Ok(None) if store.misses_keyring() => Self::Unreadable,
            Ok(None) => Self::Nothing,
            Ok(Some(text)) => serde_json::from_str(&text)
                .ok()
                .filter(|s: &Secret| s.password.len() <= MAX_PROXY_PASSWORD)
                .map_or(Self::Unreadable, Self::Password),
            Err(e) => {
                tracing::warn!(error = %e, "cannot read the proxy password");
                Self::Unreadable
            }
        }
    }

    pub(crate) fn secret(&self) -> Option<&Secret> {
        match self {
            Self::Password(secret) => Some(secret),
            _ => None,
        }
    }
}

/// What the process is told.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Order {
    /// `rocketchat::proxy::set`
    Set(Choice),
    /// `rocketchat::proxy::retry_sign_in`
    RetrySignIn,
}

/// Who carries an [`Order`] out.
pub type Process = Arc<dyn Fn(Order) + Send + Sync>;

/// The rules of this process.
pub fn process() -> Process {
    Arc::new(|order| match order {
        Order::Set(choice) => rocketchat::proxy::set(choice),
        Order::RetrySignIn => rocketchat::proxy::retry_sign_in(),
    })
}

/// What became of the password in the secret store.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Kept {
    /// The store has it.
    #[default]
    Stored,
    /// The store is still to take it.
    Waiting,
    /// The store did not take it: it lasts as long as this run.
    Refused,
}

/// The app's state of the setting.
#[derive(Default)]
pub struct Proxy {
    /// `None` without real desktop integration: tests and snapshots leave the process alone.
    pub process: Option<Process>,
    /// The choice in force.
    pub last: Option<Choice>,
    pub saved: Saved,
    /// Of the password in `saved`.
    pub kept: Kept,
}

/// The choice of `prefs`, with the password that was entered for just this proxy and user name.
/// Without it no sign-in is sent: the proxy then asks for one, and that is said.
pub fn choice(prefs: &ProxyPrefs, saved: &Saved) -> Choice {
    match prefs.mode {
        ProxyMode::System => Choice::System,
        ProxyMode::None => Choice::None,
        ProxyMode::Manual => Choice::Manual {
            address: prefs.address.clone(),
            bypass: prefs.bypass.clone(),
            sign_in: saved
                .secret()
                .filter(|s| !prefs.user.is_empty() && s.is_for(&prefs.address, &prefs.user))
                .map_or(SignIn::None, |s| SignIn::Basic {
                    user: s.user.clone(),
                    password: s.password.clone(),
                }),
        },
    }
}

/// Why what was entered is not saved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    NoAddress,
    /// `socks4://` and the like.
    Scheme,
    /// More than name and port: a page, or the address of a script.
    Path,
    Address,
    /// These exceptions cannot be read.
    Bypass(Vec<String>),
    /// More exceptions than count.
    TooMany,
    NoUser,
    NoPassword,
    /// Too long for this proxy, or a colon in the user name.
    SignIn,
}

/// The field a problem is shown at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Address,
    Bypass,
    User,
    Password,
}

impl Problem {
    pub fn field(&self) -> Field {
        match self {
            Self::NoAddress | Self::Scheme | Self::Path | Self::Address => Field::Address,
            Self::Bypass(_) | Self::TooMany => Field::Bypass,
            Self::NoUser | Self::SignIn => Field::User,
            Self::NoPassword => Field::Password,
        }
    }

    pub fn text(&self) -> String {
        match self {
            Self::NoAddress => t!("settings.proxy_no_address"),
            Self::Scheme => t!("settings.proxy_bad_scheme"),
            Self::Path => t!("settings.proxy_path"),
            Self::Address => t!("settings.proxy_bad_address"),
            Self::Bypass(list) => t!("settings.proxy_bad_bypass", list = list.join(", ")),
            Self::TooMany => t!("settings.proxy_too_many", most = MAX_PROXY_EXCEPTIONS),
            Self::NoUser => t!("settings.proxy_no_user"),
            Self::NoPassword => t!("settings.proxy_no_password"),
            Self::SignIn => t!("settings.proxy_bad_sign_in"),
        }
        .into_owned()
    }
}

/// What a click asks the app for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ask {
    /// "System" or "No proxy": in force at once, the fields stay as they were saved.
    Mode(ProxyMode),
    /// "Save" of a proxy that can be used; the password as [`Password`] says.
    Save(ProxyPrefs, Password),
    DeletePassword,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Password {
    /// The proxy gets no sign-in: a saved password goes.
    None,
    /// The saved one is for this proxy and user name.
    Kept,
    New(Secret),
}

/// The fields while they are edited.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Form {
    pub mode: ProxyMode,
    pub address: String,
    pub bypass: String,
    pub user: String,
    pub password: String,
    pub problem: Option<Problem>,
}

impl fmt::Debug for Form {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Form")
            .field("mode", &self.mode)
            .finish_non_exhaustive()
    }
}

impl Form {
    pub fn of(prefs: &ProxyPrefs) -> Self {
        Self {
            mode: prefs.mode,
            address: prefs.address.clone(),
            bypass: prefs.bypass.clone(),
            user: prefs.user.clone(),
            password: String::new(),
            problem: None,
        }
    }

    pub fn update(&mut self, m: Message, prefs: &ProxyPrefs, saved: &Saved) -> Option<Ask> {
        self.problem = None;
        match m {
            Message::Mode(mode) => {
                self.mode = mode;
                (mode != ProxyMode::Manual && mode != prefs.mode).then_some(Ask::Mode(mode))
            }
            Message::Address(s) => {
                self.address = s;
                None
            }
            Message::Bypass(s) => {
                self.bypass = s;
                None
            }
            Message::User(s) => {
                self.user = s;
                None
            }
            Message::Password(s) => {
                self.password = s;
                None
            }
            Message::DeletePassword => Some(Ask::DeletePassword),
            Message::Save if self.mode != ProxyMode::Manual => None,
            Message::Save => match self.check(saved) {
                Ok((prefs, password)) => Some(Ask::Save(prefs, password)),
                Err(problem) => {
                    self.problem = Some(problem);
                    None
                }
            },
        }
    }

    /// The address as it would be saved.
    fn canonical(&self) -> Option<String> {
        let mut proxy = parse_address(&self.address).ok()?;
        proxy.sign_in = SignIn::None;
        Some(proxy.to_string())
    }

    /// The saved password is for what stands in the fields now.
    fn keeps(&self, saved: &Saved) -> bool {
        saved.secret().is_some_and(|s| {
            self.canonical()
                .is_some_and(|address| s.is_for(&address, self.user.trim()))
        })
    }

    /// A sign-in in the address moves into the fields that are empty; else the fields count.
    fn split(&mut self) {
        let Ok(mut proxy) = parse_address(&self.address) else {
            return;
        };
        let SignIn::Basic { user, password } = std::mem::replace(&mut proxy.sign_in, SignIn::None)
        else {
            return;
        };
        self.address = proxy.to_string();
        if self.user.trim().is_empty() {
            self.user = user.clone();
        }
        if self.user == user && self.password.is_empty() {
            self.password = password;
        }
    }

    fn check(&mut self, saved: &Saved) -> Result<(ProxyPrefs, Password), Problem> {
        self.split();
        let proxy = parse_address(&self.address).map_err(|_| address_problem(&self.address))?;
        let address = proxy.to_string();
        self.bypass = ProxyPrefs::separated(&self.bypass);
        if self.bypass.len() > MAX_PROXY_EXCEPTIONS_TEXT
            || exceptions(&self.bypass).nth(MAX_PROXY_EXCEPTIONS).is_some()
        {
            return Err(Problem::TooMany);
        }
        let unread = unreadable(&self.bypass);
        if !unread.is_empty() {
            return Err(Problem::Bypass(unread));
        }
        let user = self.user.trim();
        let password = match (user.is_empty(), self.password.is_empty()) {
            (true, true) => Password::None,
            (true, false) => return Err(Problem::NoUser),
            (false, true) if self.keeps(saved) => Password::Kept,
            (false, true) => return Err(Problem::NoPassword),
            (false, false) => {
                let password = self.password.clone();
                let sendable = match proxy.scheme {
                    ProxyScheme::Socks5 => user.len() <= SOCKS_MAX && password.len() <= SOCKS_MAX,
                    ProxyScheme::Http | ProxyScheme::Https => {
                        !user.contains(':')
                            && user.len() <= MAX_PROXY_USER
                            && password.len() <= MAX_PROXY_PASSWORD
                    }
                };
                let sign_in = SignIn::Basic {
                    user: user.to_owned(),
                    password: password.clone(),
                };
                let rules = Rules::manual(&address, "", sign_in);
                if !sendable || matches!(rules.http(), Entry::Unusable) {
                    return Err(Problem::SignIn);
                }
                Password::New(Secret {
                    address: address.clone(),
                    user: user.to_owned(),
                    password,
                })
            }
        };
        let prefs = ProxyPrefs {
            mode: ProxyMode::Manual,
            address,
            bypass: self.bypass.trim().to_owned(),
            user: user.to_owned(),
        };
        Ok((prefs, password))
    }
}

/// What is wrong with an address that `parse_address` refuses.
fn address_problem(text: &str) -> Problem {
    let text = text.trim();
    if text.is_empty() {
        return Problem::NoAddress;
    }
    let rest = match text.split_once("://") {
        Some((scheme, _)) if parse_address(&format!("{scheme}://proxy.test")).is_err() => {
            return Problem::Scheme;
        }
        Some((_, rest)) => rest,
        None => text,
    };
    match rest.split_once(['/', '?', '#']) {
        // "http//proxy" and "http:/proxy" are a scheme written wrong.
        Some((server, _)) if is_scheme(server) => Problem::Address,
        Some((server, _)) if parse_address(server).is_ok() => Problem::Path,
        _ => Problem::Address,
    }
}

fn is_scheme(text: &str) -> bool {
    let text = text.trim_end_matches(':');
    ["http", "https", "socks", "socks5", "socks5h"]
        .iter()
        .any(|scheme| text.eq_ignore_ascii_case(scheme))
}

/// The entries of a list of exceptions, as `Bypass::parse` takes them.
fn exceptions(bypass: &str) -> impl Iterator<Item = &str> {
    bypass
        .split(|c: char| matches!(c, ',' | ';') || c.is_whitespace())
        .filter(|word| !word.is_empty())
}

/// The exceptions that would count for nothing, some of them, shortened.
fn unreadable(bypass: &str) -> Vec<String> {
    exceptions(bypass)
        .filter(|word| Bypass::parse(word) == Bypass::default())
        .take(NAMED)
        .map(|word| {
            let mut short: String = word.chars().take(NAMED_CHARS).collect();
            if short.len() < word.len() {
                short.push('…');
            }
            short
        })
        .collect()
}

/// Whether a password goes to this proxy as anybody on the way can read it.
fn sends_in_clear(address: &str) -> bool {
    match parse_address(address) {
        Ok(proxy) => proxy.scheme != ProxyScheme::Https,
        Err(_) => !address
            .trim()
            .get(..8)
            .is_some_and(|s| s.eq_ignore_ascii_case("https://")),
    }
}
