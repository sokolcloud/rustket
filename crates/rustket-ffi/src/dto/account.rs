//! Servers, login and account state.

use rocketchat::models::{LoginServiceConfig, LoginServiceKind as RcServiceKind, UserStatus};
use rustket_core::config::ServerEntry;
use rustket_core::login::{LoginMeta, ServerProbe, saml_returns_by_link};

use super::text::shown_label;
use crate::error::ErrorInfo;

/// A configured server and who is signed in there.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AccountInfo {
    pub server_id: String,
    /// The normalised server URL.
    pub url: String,
    /// The display name (usually the server's site name).
    pub name: String,
    pub username: Option<String>,
    /// The account is signed in (`AccountPhase.SignedIn`). False also while
    /// a saved account is still `Restoring` or `WaitingForSecrets`: choose
    /// the screen from the account's `state().phase`, not from this.
    pub signed_in: bool,
    /// The server's version once the account knows it: signed in, the
    /// version `/api/info` reports with the session once the first load
    /// brought it (the full version, `8.9.1`, where the server tells it to
    /// the user, otherwise `major.minor`, `8.9`), the login options' until
    /// then; signed out, the one of the login options' last fetch (usually
    /// `major.minor`). `None` before either is known (a restored account
    /// before its first load, a login screen whose options are not loaded).
    /// It is set before the account state of the same change is published:
    /// read `info()` again when a state arrives. A version that changes
    /// without a state (the options fetched again from an upgraded server
    /// whose login screen is the same) is not signalled; it shows with the
    /// next state.
    pub server_version: Option<String>,
}

impl AccountInfo {
    /// From the config entry; `signed_in` and `server_version` come from
    /// the account.
    pub(crate) fn from_entry(entry: &ServerEntry, signed_in: bool) -> Self {
        Self {
            server_id: entry.id.as_str().to_owned(),
            url: entry.url.clone(),
            name: shown_label(&entry.display_name).into_owned(),
            username: entry.username.clone(),
            signed_in,
            server_version: None,
        }
    }
}

/// What the add-server probe found.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ServerCandidateInfo {
    /// The normalised server URL.
    pub url: String,
    /// The server version as `/api/info` reports it without signing in:
    /// usually only `major.minor` (a Rocket.Chat 8.9.1 server says `8.9`), so
    /// do not expect a patch number. `None` when the server gives none.
    pub version: Option<String>,
    pub site_name: String,
    pub login: LoginOptions,
    /// Set when this server is configured already (adding it again fails with
    /// `ServerExists`).
    pub existing_server_id: Option<String>,
}

impl ServerCandidateInfo {
    pub(crate) fn new(probe: &ServerProbe, existing_server_id: Option<String>) -> Self {
        Self {
            url: probe.url.as_str().to_owned(),
            version: probe.info.best_version().map(str::to_owned),
            site_name: shown_label(&probe.meta.site_name).into_owned(),
            login: LoginOptions::from(&probe.meta),
            existing_server_id,
        }
    }
}

/// The ways to sign in that the server offers.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct LoginOptions {
    /// The user name and password form (`Accounts_ShowFormLogin`).
    pub form: bool,
    /// The form signs in through LDAP.
    pub ldap: bool,
    /// Browser login services, in the server's order.
    pub services: Vec<LoginService>,
}

impl From<&LoginMeta> for LoginOptions {
    fn from(meta: &LoginMeta) -> Self {
        let saml_by_link = saml_returns_by_link(meta);
        Self {
            form: meta.show_form,
            ldap: meta.ldap,
            services: meta
                .services
                .iter()
                .map(|s| LoginService::new(s, saml_by_link))
                .collect(),
        }
    }
}

/// A browser login button. `name` identifies the service: pass it to
/// `Account.begin_browser_login`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct LoginService {
    pub name: String,
    pub label: String,
    pub kind: LoginServiceKind,
    /// The server's CSS colours, as configured (`#rrggbb` usually).
    pub button_color: Option<String>,
    pub text_color: Option<String>,
    /// True only for a SAML service on a server older than 9.0 (or that reports no
    /// version) whose "Use Modern OAuth Flow" (`Accounts_OAuth_Use_Modern_Flow`) is off:
    /// such a server may not hand a SAML sign-in back to an app that signs in through the
    /// external browser. Rocket.Chat 8.9.1 does not (seen live); by its source, its last
    /// page signs the browser itself in to the web app instead. For older servers it is
    /// not known (they may finish by the facade's poll), so there the flag means "may not
    /// come back". The setting exists from Rocket.Chat 8.7, a SAML sign-in is handed back
    /// through it from 8.8 (by the server's changelog), and 9.0 is taken as having only
    /// that flow (from its OAuth change; not seen in SAML's code).
    ///
    /// What a host does, as the desktop app does: start the login as for any service.
    /// While it is pending and `LoginScreen.browser` is `DeepLinkOrPolling` (on a phone,
    /// typically once the authentication session has closed without a link: keep the
    /// login then, do not call `cancel_login`), show a hint that the browser may have
    /// signed in without the sign-in coming back to the app, with the action "Continue
    /// from browser": `begin_browser_login(None)`. It replaces the pending login (without
    /// `BrowserLoginEnded`) and returns the server's web app
    /// (`/home?loginClient=desktop`, completion `DeepLink`) to open in an authentication
    /// session as for any browser login. By the server's source the web app, signed in
    /// there by the SAML login, passes that session on as a Token link, which
    /// `Rustket.handle_url` answers with `ConfirmAccount`; this works only for an account
    /// whose address is the server's `Site_Url`, at the root of its host. If the continued
    /// login brings no link, it stays pending until `cancel_login` or its 15-minute
    /// expiry, which ends it with `BrowserLoginEnded` only: cancel it and offer the SAML
    /// login again. Only as a further remedy: the server's administrator can switch on
    /// "Use Modern OAuth Flow" (Rocket.Chat 8.8 or later), after which the login comes
    /// back by itself for an account whose address is the server's `Site_Url`, at the
    /// root of its host. Switching it on also moves every OAuth service of the server to
    /// its modern flow (HTTPS, an account address equal to `Site_Url` at the root of its
    /// host, and a custom service in `popup` style starts in the server's web app, see
    /// `Account.begin_browser_login`). A login nobody continues ends after the five
    /// minutes of polling with `LoginFailed` (`Timeout`).
    /// Not verified: "Continue from
    /// browser" in a mobile authentication session. It needs the SAML login's session and
    /// the continued one to share the browser's web-app session (on iOS neither may be
    /// ephemeral).
    ///
    /// False for every other service and for SAML with the modern flow (also on 8.7 with
    /// the setting on, where whether SAML comes back is not known). It follows the login
    /// options each time they are fetched; a fetch whose public settings the server
    /// answers with an error counts the setting as off.
    pub offer_browser_continue: bool,
}

impl LoginService {
    /// `saml_by_link`: [`saml_returns_by_link`] for the server's login meta.
    fn new(s: &LoginServiceConfig, saml_by_link: bool) -> Self {
        let color = |c: &Option<String>| {
            c.as_deref()
                .map(str::trim)
                .filter(|c| !c.is_empty())
                .map(str::to_owned)
        };
        let kind = match s.kind() {
            RcServiceKind::Saml => LoginServiceKind::Saml,
            RcServiceKind::Cas => LoginServiceKind::Cas,
            RcServiceKind::OAuth | RcServiceKind::CustomOAuth => LoginServiceKind::OAuth,
        };
        Self {
            name: s.service_name().to_owned(),
            label: shown_label(&s.button_label()).into_owned(),
            kind,
            button_color: color(&s.button_color),
            text_color: color(&s.button_label_color),
            offer_browser_continue: kind == LoginServiceKind::Saml && !saml_by_link,
        }
    }
}

/// How a browser login service signs in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum LoginServiceKind {
    OAuth,
    Saml,
    Cas,
}

/// The result of a login step that did not fail.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum LoginOutcome {
    SignedIn,
    /// Ask for a code and pass it to `Account.submit_two_factor_code`; the
    /// prompt is also in `LoginScreen.two_factor` until the round ends.
    TwoFactorRequired {
        prompt: TwoFactorPrompt,
    },
    /// A browser login came back with an account that may not be the
    /// user's: ask "sign in as …?" and pass the answer to
    /// `Account.confirm_account`. The account stays signed out until then.
    ConfirmAccount {
        confirmation: AccountConfirmation,
    },
}

/// A two-factor round in progress. It lasts until the account signs in, the
/// login is cancelled (`Account.cancel_login`) or replaced by a new
/// `login_password`; a wrong code or another failed answer keeps it. A new
/// challenge from the server replaces it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TwoFactorPrompt {
    /// The method the code answers. For `Email`, offer
    /// `Account.resend_email_code`.
    pub method: TwoFactorMethod,
    /// The methods the account has, as the server lists them.
    pub available: Vec<TwoFactorMethod>,
    /// Where an e-mailed code goes, as the server reports it (otherwise the
    /// user name typed).
    pub email_or_username: Option<String>,
    /// The server sent a new code: with the challenge, with the
    /// `TwoFactorInvalid` answer to a submitted code (Rocket.Chat mails one
    /// with a check when it holds no code for the user, its code expired
    /// more than five minutes ago, or the code took too many wrong answers),
    /// or after `Account.resend_email_code` succeeded.
    /// `false` for an e-mail code: no new mail was sent because the server
    /// still holds an unexpired code from an earlier attempt; the code of
    /// that earlier mail is the one to enter (or offer
    /// `Account.resend_email_code`). Other refusals of a code (another
    /// error, a `TwoFactorInvalid` that mailed nothing) leave it as it was.
    pub code_sent: bool,
    /// When an e-mailed code expires: a point in time, milliseconds since the
    /// Unix epoch (unlike the relative `retry_in_ms` of `Connection`).
    /// `None` when unknown, as after a resend or a refusal that mailed a new
    /// code without its expiry. Updated when a `TwoFactorInvalid` answer
    /// carries an expiry (not when a resend succeeded while that code was
    /// checked: the expiry may then be the replaced code's).
    pub expires_at_ms: Option<i64>,
}

/// How a two-factor code is obtained.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum TwoFactorMethod {
    /// An authenticator app.
    Totp,
    Email,
    /// The account password again (accounts without another method).
    Password,
}

/// An unknown method is asked for as an authenticator code, as on the desktop.
impl From<rocketchat::TwoFactorMethod> for TwoFactorMethod {
    fn from(m: rocketchat::TwoFactorMethod) -> Self {
        use rocketchat::TwoFactorMethod as M;
        match m {
            M::Email => Self::Email,
            M::Password => Self::Password,
            M::Totp | M::Unknown => Self::Totp,
        }
    }
}

/// An account a browser login returned with, waiting for the user's
/// confirmation: the link may come from someone else. It lasts as long as
/// its browser login (at most 15 minutes) and is answered once; while it
/// waits, `LoginScreen.confirmation` shows it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AccountConfirmation {
    /// Pass it to `Account.confirm_account`.
    pub id: u64,
    pub server_id: String,
    /// The account's user name, as the server reports it: on one line, at
    /// most 300 characters (a longer one ends with `…`).
    pub username: Option<String>,
    /// The account's display name: on one line, at most 300 characters (a
    /// longer one ends with `…`).
    pub name: Option<String>,
    /// Same-origin avatar URL; needs the account's credentials, which the
    /// account does not have yet, so it may not load before the sign-in.
    pub avatar_url: Option<String>,
}

/// How a browser login comes back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum BrowserCompletion {
    /// Through a `rocketchat://` link passed to `Rustket.handle_url`.
    DeepLink,
    /// The facade polls the server (CAS): keep the browser open until the
    /// notice `BrowserLoginEnded`, and pass any `rocketchat://` link on to
    /// `Rustket.handle_url` all the same.
    Polling,
    /// Either (SAML): the facade polls, and a `rocketchat://` link passed to
    /// `Rustket.handle_url` also finishes it. On Rocket.Chat 8.9.1 only the
    /// link can, and the server's web page opens it (by script) only with
    /// its setting `Accounts_OAuth_Use_Modern_Flow` on (see
    /// `Account.begin_browser_login`). `LoginService.offer_browser_continue`
    /// says beforehand when the server may not hand the login back: offer
    /// "Continue from browser" while such a login is pending.
    DeepLinkOrPolling,
}

/// What `Account.begin_browser_login` asks the host to open. Never log or
/// print this record: `url` embeds a credential token, and the text forms
/// the Kotlin and Swift bindings generate (`toString`, `description`)
/// include it. Its Rust `Debug` leaves the URL out.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct BrowserLoginRequest {
    /// Open it in an authentication session (`ASWebAuthenticationSession`,
    /// Auth Tab) or the browser. Do not log it.
    pub url: String,
    /// The scheme the login returns with: `rocketchat`. Pass the returning
    /// URL to `Rustket.handle_url`.
    pub callback_scheme: String,
    pub completion: BrowserCompletion,
}

impl std::fmt::Debug for BrowserLoginRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BrowserLoginRequest")
            .field("callback_scheme", &self.callback_scheme)
            .field("completion", &self.completion)
            .finish_non_exhaustive()
    }
}

/// What `Rustket.handle_url` did with a link.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum LinkOutcome {
    /// A browser login of `server_id` went on: signed in, or a two-factor
    /// prompt.
    Login {
        server_id: String,
        outcome: LoginOutcome,
    },
    /// Ask the user to confirm the account (`Account.confirm_account`).
    ConfirmAccount { confirmation: AccountConfirmation },
    /// The browser login of `server_id` was cancelled: a second account
    /// link came for it.
    LoginCancelled { server_id: String },
    /// The browser login of `server_id` reported an error; it is still
    /// pending. `reason` is untrusted text from the link (any web page can
    /// send one): one line, without bidi controls, cut after 120 characters
    /// (a cut one ends with `…`). Show it only quoted inside the app's own
    /// message ("The sign-in page reported: “…”"), never as the app's words.
    AuthError { server_id: String, reason: String },
    /// Open a room of a configured server: by id, by path (such as
    /// `channel/general` or `direct/bob`, maybe with `?msg=<id>`), or both.
    /// Both are identifiers from the link, as it gave them (any length, any
    /// characters): resolve them against the account's rooms and show the
    /// room's own name, never the values themselves.
    ///
    /// `message_id` is the message the path names (its `msg` parameter, at
    /// most 64 bytes; `None` without one): once the room is open, go on as
    /// for a message link (`Room.locate`, then `Room.reveal` on the right
    /// handle). It decides nothing about signing in.
    OpenRoom {
        server_id: String,
        rid: Option<String>,
        path: Option<String>,
        message_id: Option<String>,
    },
    /// A server that is not configured: offer to add it (the address comes
    /// from the link; probe it first).
    OfferAddServer { url: String },
    /// The link names configured server `server_id` under another scheme or
    /// port (`url`): warn, never add it.
    OtherOrigin { server_id: String, url: String },
    /// A link this version cannot handle (an invite).
    Unsupported,
    /// Nothing to do: not a link, or a login link nothing waits for.
    Ignored,
}

/// The state of one account, published whole on every change.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AccountSnapshot {
    /// Grows with every snapshot of this account.
    pub revision: u64,
    pub server_id: String,
    pub phase: AccountPhase,
    pub connection: Connection,
    pub sync: SyncStatus,
    pub me: Option<Me>,
    /// The login screen; set while the account is signed out, `Restoring`
    /// or `WaitingForSecrets`, not when `Failed`. Look at `phase` first.
    pub login: Option<LoginScreen>,
    /// What the signed-in user may start or browse; all false while signed
    /// out and until the server's permissions are loaded.
    pub abilities: Abilities,
    /// The account shows data saved on this device because the server's
    /// first load of this sign-in has not arrived: the room list (not
    /// `loaded`), the own user (status offline), settings and permissions
    /// as they were saved. `None` once that load is applied, and whenever
    /// nothing saved is shown (signed out, no saved data).
    #[uniffi(default)]
    pub saved_data: Option<SavedData>,
    /// The account's end-to-end encryption (`docs/mobile.md`, "End-to-end
    /// encryption"): `Off` while signed out.
    pub encryption: Encryption,
    /// The server's address is `http://` and not this device while
    /// encryption is not `Off`: the keys and the key backup travel over an
    /// unprotected connection. Warn; nothing is refused.
    #[uniffi(default = false)]
    pub insecure: bool,
    /// The registration of the device's push token with this server
    /// (`Rustket.set_push_token`).
    pub push: crate::dto::push::PushState,
    /// The account's unfinished uploads: being checked, waiting and
    /// running (not the failed ones). Changes when one starts or ends, not
    /// with its progress (`Account.uploads_summary`).
    #[uniffi(default = 0)]
    pub uploads_active: u32,
    /// Goes up when what `Account.kept_messages` names changes: a message
    /// comes or goes, its room went (`KeptMessage.room_gone`), or it failed or
    /// is tried again (`KeptMessage.failed`); also once that call can be
    /// answered after it said `Storage`. A host remembers the
    /// one it read before it asked, not after. Not for a change of
    /// `on_disk` alone, which only the disk knows. Never goes down in a
    /// process, also over a sign-out and a restart of the account.
    #[uniffi(default = 0)]
    pub kept_revision: u64,
}

/// The state of the account's end-to-end encryption keys. Every call on
/// them (`Account.encryption_unlock`, ...) answers after a state that shows
/// its outcome is published.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum Encryption {
    /// The server has encryption turned off, or the account is signed out.
    Off,
    /// The keys are being loaded, or the server's settings are not known
    /// yet; also while no session runs (suspended, offline, starting).
    Loading,
    /// The server holds a key backup: ask for the encryption passphrase
    /// (`Account.encryption_unlock`). `last_wrong`: the last one given was
    /// wrong.
    PassphraseNeeded {
        last_wrong: bool,
    },
    /// The keys were made on this device: show the generated passphrase
    /// (`Account.encryption_passphrase`) until the person confirms they
    /// saved it (`Account.encryption_passphrase_saved`). Encrypted rooms
    /// work meanwhile.
    PassphraseToSave,
    Ready,
    /// The server turned encryption off while this device holds the keys:
    /// messages already encrypted can still be read, nothing is encrypted.
    ReadOnly,
    /// The keys could not be loaded. `retrying`: another attempt is
    /// scheduled by itself, or runs. `Account.encryption_retry` tries again
    /// at once in both cases.
    Failed {
        failure: EncryptionFailure,
        retrying: bool,
    },
}

/// Why the keys could not be loaded ([`Encryption::Failed`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum EncryptionFailure {
    /// The server could not be reached.
    Network,
    /// The server answered with an error or an answer that cannot be used.
    Server,
    /// The secure storage of this device could not be read or written
    /// (not retried by itself: each attempt may ask the person again).
    Storage,
    /// The keys or the key backup could not be used.
    KeysUnusable,
    /// Anything else.
    Internal,
}

/// What [`AccountSnapshot::saved_data`] shows.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SavedData {
    /// When the shown data was last written (Unix ms); `None` when the
    /// saved data does not say.
    pub at_ms: Option<i64>,
}

/// What the signed-in user may do, from the server's permissions and the
/// user's roles (republished with the state whenever they change). Show a
/// button or a directory tab only when its ability is on: the calls it
/// starts refuse with `Refused { NotAllowed }` otherwise.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, uniffi::Record)]
pub struct Abilities {
    /// Create a public channel (`create-c`).
    pub create_channel: bool,
    /// Create a private group (`create-p`).
    pub create_private: bool,
    /// Start a direct message (`create-d`).
    pub create_direct: bool,
    /// Browse the directory's channels (`view-c-room`). Its teams need no
    /// permission.
    pub directory_rooms: bool,
    /// Browse the directory's people (`view-outside-room` and
    /// `view-d-room`).
    pub directory_people: bool,
    /// A new private group may be end-to-end encrypted (`NewRoom.encrypted`):
    /// `create_private` and encryption on on the server. Show the switch
    /// only then.
    #[uniffi(default = false)]
    pub create_encrypted: bool,
    /// The switch's initial value (the server's
    /// `E2E_Enabled_Default_PrivateRooms`, or `create_encrypted_forced`).
    #[uniffi(default = false)]
    pub create_encrypted_default: bool,
    /// Every new private group is encrypted (the server's
    /// `E2E_Force_Encryption_For_Private_Rooms`): show the switch on and
    /// unchangeable; `create_room` refuses a private group without it.
    #[uniffi(default = false)]
    pub create_encrypted_forced: bool,
}

impl Abilities {
    /// The abilities in `ws` (all false while its permissions are not
    /// loaded: a permission the workspace does not know is not granted).
    pub(crate) fn of(ws: &rustket_core::Workspace) -> Self {
        use rustket_core::permissions::{self as p, has_permission};
        let private = p::can_create_group(ws);
        let enc = rustket_core::create_room::private_encryption(ws);
        let enc_offered = private && enc.available;
        Self {
            create_encrypted: enc_offered,
            create_encrypted_default: enc_offered && enc.default_on,
            create_encrypted_forced: enc_offered && enc.forced,
            create_channel: p::can_create_channel(ws),
            create_private: private,
            create_direct: p::can_create_dm(ws),
            directory_rooms: has_permission(ws, p::ids::VIEW_C_ROOM, None),
            directory_people: has_permission(ws, VIEW_OUTSIDE_ROOM, None)
                && has_permission(ws, VIEW_D_ROOM, None),
        }
    }
}

/// The server's permissions behind the directory's people
/// (`browseChannels.ts`, `getUsers`).
const VIEW_OUTSIDE_ROOM: &str = "view-outside-room";
const VIEW_D_ROOM: &str = "view-d-room";

/// Where an account is in its life: signing in, signed in, failed.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum AccountPhase {
    /// A saved account is reading its stored token to sign in again. Show a
    /// progress screen rather than the login form (`login` is set but its
    /// options are not loaded); it becomes `SignedIn`, `SignedOut` (no token
    /// stored) or `WaitingForSecrets` by itself.
    Restoring,
    /// A token is stored but the secret store cannot be read yet (Android
    /// keystore busy or locked, iOS before the first unlock). The account
    /// reads the token again only when asked: call
    /// `Rustket.secrets_status()` when the device is unlocked or the app
    /// returns to the foreground, and offer a retry action (a busy keystore
    /// raises no event) that calls `Account.reconnect()` or
    /// `Rustket.secrets_status()`. Once the platform store is usable the
    /// account reads the token and becomes `SignedIn`, or `SignedOut` when
    /// no token is found. Signing in by hand also works:
    /// `Account.reload_login_options()`, then `login_password`.
    WaitingForSecrets,
    /// The login screen; `reason` when the server ended the session.
    SignedOut {
        reason: Option<SignedOutReason>,
    },
    SignedIn,
    /// Signed in while the app is in the background (`Rustket.suspend`):
    /// the session is closed until `Rustket.resume`, which makes it
    /// `SignedIn` again. Signing out works.
    Suspended,
    /// The account stopped after an internal error.
    Failed {
        error: ErrorInfo,
    },
}

/// Why the server ended a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SignedOutReason {
    /// The token expired or was revoked (a password change, a logout
    /// elsewhere).
    SessionExpired,
    /// An administrator or another device ended every session.
    ForceLogout,
    /// The server rejected the stored token.
    Rejected,
}

/// The live connection of a signed-in account (always `Offline` while
/// signed out).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum Connection {
    Offline,
    /// A connection is made without a loss or a failed try before it: a
    /// start, a sign-in, a return from the background, a live connection
    /// that is made anew (a network change). The tries after a loss are
    /// `Reconnecting`.
    Connecting,
    Online,
    /// The connection was lost, or could not be made: said from then until
    /// the account is online again, also while a try runs. Attempt number
    /// `attempt` follows after `retry_in_ms`, counted from when the snapshot
    /// was published; `None`: it is running, with `attempt` and `reason` as
    /// they were before it. `attempt` grows from try to try;
    /// `Account.reconnect` (between two tries) and a network change start a try that keeps the
    /// number, and are counted anew from 1 once it failed.
    /// `reason`: why the last attempt to start the session failed (for
    /// example `Server` with "WebSocket handshake answered with HTTP 404"
    /// when a proxy passes only REST); `None` while a running session
    /// reconnects, but where the server refuses every sign-in
    /// (`Unauthorized` with `AuthRejection::SignInsRefused`), which either
    /// kind of attempt says.
    Reconnecting {
        attempt: u32,
        retry_in_ms: Option<u64>,
        reason: Option<ErrorInfo>,
    },
    /// The session could not start; `Account.reconnect` tries again.
    Failed {
        error: ErrorInfo,
    },
}

/// Loading the rooms and settings of a signed-in account.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum SyncStatus {
    Idle,
    /// The initial load or a catch-up after a reconnect.
    Loading,
    /// The last sync failed with `error`; attempt `attempt` follows after
    /// `retry_in_ms`, counted from when the snapshot was published.
    Retrying {
        attempt: u32,
        retry_in_ms: u64,
        error: ErrorInfo,
    },
}

/// The signed-in user. Its `Debug` shows no name and no status text, only
/// their lengths.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct Me {
    pub user_id: String,
    pub username: Option<String>,
    /// The user's real name: on one line, at most 300 characters (a longer
    /// one ends with `…`).
    pub name: Option<String>,
    pub status: PresenceStatus,
    /// The user's avatar: a same-origin URL that needs the account's
    /// credentials, so load it with `Account.fetch_asset`.
    pub avatar_url: Option<String>,
    /// The own status text on one line, at most 300 characters (a longer
    /// one ends with `…`); `None` without one.
    #[uniffi(default)]
    pub status_text: Option<String>,
    /// When the server clears the status (Unix ms), only while that is
    /// ahead: set by `Account.set_status` and the others, or by another
    /// client. It goes with the next state after the server cleared it; a
    /// time already past at the device's clock means it has passed.
    #[uniffi(default)]
    pub status_expires_at_ms: Option<i64>,
    /// The status text is longer than this version keeps (`status_text` is
    /// cut): show it, but `set_status_text` with it unchanged sends nothing.
    #[uniffi(default)]
    pub status_text_cut: bool,
}

impl std::fmt::Debug for Me {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let chars = |s: &Option<String>| s.as_ref().map(|s| s.chars().count());
        f.debug_struct("Me")
            .field("user_id", &self.user_id)
            .field("username", &self.username)
            .field("name_chars", &chars(&self.name))
            .field("status", &self.status)
            .field("avatar_url", &self.avatar_url.is_some())
            .field("status_text_chars", &chars(&self.status_text))
            .field("status_expires_at_ms", &self.status_expires_at_ms)
            .field("status_text_cut", &self.status_text_cut)
            .finish()
    }
}

/// A user's presence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum PresenceStatus {
    Online,
    Away,
    Busy,
    Offline,
}

/// A status this version does not know is shown as offline.
impl From<UserStatus> for PresenceStatus {
    fn from(s: UserStatus) -> Self {
        match s {
            UserStatus::Online => Self::Online,
            UserStatus::Away => Self::Away,
            UserStatus::Busy => Self::Busy,
            UserStatus::Offline | UserStatus::Unknown => Self::Offline,
        }
    }
}

/// What the login screen of a signed-out account shows.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct LoginScreen {
    pub site_name: String,
    /// `None` while the options are first loaded, or after that failed
    /// (`options_error`), or, without an error, while the app is suspended
    /// and they were never fetched (the resume or
    /// `Account.reload_login_options` fetches them). They also stand
    /// while another fetch runs, and beside `options_error` when that one
    /// failed: an earlier fetch filled them (before a sign-out, or on a slow
    /// server to which the app returned meanwhile).
    pub options: Option<LoginOptions>,
    /// Why the last fetch failed; it stands until one succeeds. After a
    /// failure to reach the server (no connection, a time-out, a proxy or the
    /// web server in front that did not reach it: 502, 503, 504) the account
    /// fetches again by itself after 5, 10, 20, 40 and then every 60 seconds,
    /// not while suspended; any other failure waits for `resume`,
    /// a changed network, `Account.reconnect` or
    /// `Account.reload_login_options`, each of which also begins the pauses
    /// anew.
    pub options_error: Option<ErrorInfo>,
    /// A login request (a password or a two-factor code) is in flight.
    pub busy: bool,
    /// The two-factor round in progress: ask for a code and pass it to
    /// `Account.submit_two_factor_code`.
    pub two_factor: Option<TwoFactorPrompt>,
    /// A browser login is pending (`Account.begin_browser_login`), until it
    /// finishes, is cancelled or expires (15 minutes; a polled SAML or CAS
    /// login ends after 5 minutes of polling).
    pub browser: Option<BrowserCompletion>,
    /// The confirmation the pending browser login waits for: the same
    /// record (same `id`) as the `ConfirmAccount` answer or notice that
    /// brought it, shown before that answer arrives. Show "sign in as …?"
    /// from it and pass the answer to `Account.confirm_account`; it also
    /// survives a lost answer or notice. It goes when it is answered,
    /// replaced by a newer one, or its browser login ends (expiry, a second
    /// link, `cancel_login`, a new browser login, a sign-in by another
    /// path, the server's removal), or the account stops (after a panic no
    /// login screen shows; when the `Rustket` is released the last state may
    /// still show it, and `confirm_account` fails with `AccountStopped`).
    pub confirmation: Option<AccountConfirmation>,
    /// What the server's end of the last session dropped, `None` when that
    /// was nothing (or the person signed out). For a host that keeps what is
    /// unsent it may grow once, when the session ended while the saved data
    /// was still being read. Gone with the next sign-in and with the process.
    #[uniffi(default = None)]
    pub lost: Option<LostUnsent>,
}

/// Unsent texts that went with a session the server ended: numbers only.
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct LostUnsent {
    /// Messages on their way or failed.
    pub messages: u32,
    /// Rooms and threads with a draft.
    pub drafts: u32,
}

/// What a sign-out would delete now (`Account.unsent`): numbers only.
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct Unsent {
    /// Messages on their way or failed.
    pub messages: u32,
    /// Rooms and threads with a draft.
    pub drafts: u32,
    /// Uploads waiting, running or failed.
    pub files: u32,
}

/// What of a person's unsent work outlives the process
/// (`Rustket.set_keep_unsent`). What is false is not written, and what an
/// earlier process kept of it is deleted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, uniffi::Record)]
pub struct KeepUnsent {
    /// Messages on their way, waiting or failed.
    #[uniffi(default = false)]
    pub messages: bool,
    /// The drafts of rooms and threads (`Room.draft`). With `messages` a sent
    /// text turns from the one into the other in one step.
    #[uniffi(default = false)]
    pub drafts: bool,
    /// Which uploads were unfinished (`Account.take_cut_uploads`).
    #[uniffi(default = false)]
    pub uploads: bool,
    /// Written also while the app is suspended. False for a host the system
    /// ends for touching a file then (iOS): all of it is on the disk before
    /// `suspend` returns (inside its bound), and nothing of it is written,
    /// read or deleted until `resume`, which writes what changed meanwhile.
    /// The memory of encrypted rooms, no part of it, may still be written.
    #[uniffi(default = false)]
    pub while_suspended: bool,
}

impl KeepUnsent {
    /// Everything, also while suspended.
    pub const ALL: Self = Self {
        messages: true,
        drafts: true,
        uploads: true,
        while_suspended: true,
    };

    /// Whether anything is kept.
    pub(crate) fn any(self) -> bool {
        self.messages || self.drafts || self.uploads
    }
}

/// A message of the person's that the server has not confirmed
/// (`Account.kept_messages`): on its way, waiting or failed, or dropped with
/// its room; or one of the saved data that is over (`settled`).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct KeptMessage {
    pub rid: String,
    /// `Room.send`'s answer, `MessageRow.id`.
    pub id: String,
    /// It was written and is there after the end of the process now. False
    /// for one of an encrypted room, over the bounds, refused by the disk, or
    /// of a host that keeps no messages, or once `room_gone`.
    pub on_disk: bool,
    /// The room went (left, removed, deleted) before the server confirmed the
    /// message, and it is not sent any more. One that was on its way then may
    /// have arrived. The room's return changes nothing.
    #[uniffi(default = false)]
    pub room_gone: bool,
    /// The name the room had, one line of at most 300 characters. Only with
    /// `room_gone`; `None` when no name was known.
    #[uniffi(default = None)]
    pub room_name: Option<String>,
    /// This process read it from the saved data, and it does not wait any
    /// more: the server has it, or it was deleted or discarded. Without this
    /// such a message could not be told from one that was never saved.
    #[uniffi(default = false)]
    pub settled: bool,
    /// The thread it was written in, the id `open_thread` takes; also for one
    /// that goes to the room too (`SendOptions.also_to_room`). `None` for a
    /// message of the room itself.
    #[uniffi(default = None)]
    pub tmid: Option<String>,
    /// `Delivery::Failed`: it does not go out by itself. False for one on its
    /// way or waiting, and once `room_gone` or `settled`. For one whose row no
    /// open handle shows, as a reply whose thread went.
    #[uniffi(default = false)]
    pub failed: bool,
}

/// One-off events of an account, delivered in order and never coalesced.
/// `SignedOut`: the server ended the session; `state()` shows it by then.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum AccountNotice {
    SignedOut {
        reason: SignedOutReason,
    },
    /// A login with no waiting call moved on: a browser login, a poll, or a
    /// `login_password` or `submit_two_factor_code` whose caller stopped
    /// waiting.
    LoginProgress {
        outcome: LoginOutcome,
    },
    /// Like `LoginProgress`, for a login that failed. `Timeout` also when
    /// a polled browser login (SAML, CAS) runs out of time, by its poll's
    /// limit or its expiry; one that only a link finishes expires with
    /// `BrowserLoginEnded` alone.
    LoginFailed {
        error: ErrorInfo,
    },
    /// The browser login ended (finished, failed, cancelled, expired or
    /// replaced by a sign-in): close the authentication sheet. Not raised
    /// when a new `begin_browser_login` replaces it.
    BrowserLoginEnded,
    /// Reload avatars of this user or room. A room's picture is also the
    /// picture of its discussions (the server serves a discussion's avatar
    /// from its parent room, while its URL stays the same): `discussions`
    /// names the account's rooms that show `rid`'s picture, to reload too.
    /// An identifier longer than 255 bytes is `None` (no address carries
    /// one).
    AvatarChanged {
        username: Option<String>,
        user_id: Option<String>,
        rid: Option<String>,
        discussions: Vec<String>,
    },
    /// Signed in, but the token could not be stored: the next start asks to
    /// sign in again.
    TokenNotSaved {
        error: ErrorInfo,
    },
    /// Signed out, but the stored token could not be deleted yet; it is
    /// retried later.
    SecretsNotDeleted {
        error: ErrorInfo,
    },
    /// An upload of room `rid` (of its thread `tmid`) failed while no handle
    /// of that room or thread was open: it waits, `Failed`, in the uploads of
    /// the next handle opened on it (`Room.uploads`, `on_uploads`), for
    /// `retry_upload` or `discard_upload`. Raised once per failure.
    UploadFailed {
        rid: String,
        tmid: Option<String>,
    },
    /// The end of an earlier process cut uploads off: `take_cut_uploads`
    /// names them, once. Only for a host that keeps what is unsent
    /// (`Rustket.set_keep_unsent`).
    UploadsCut,
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn service(json: serde_json::Value) -> LoginServiceConfig {
        serde_json::from_value(json).unwrap()
    }

    /// `Me` (and the state that holds it) prints the lengths of the name
    /// and the status text, never the texts.
    #[test]
    fn me_debug_hides_the_status_text() {
        let me = Me {
            user_id: "u1".into(),
            username: Some("ann".into()),
            name: Some("Secret Name".into()),
            status: PresenceStatus::Away,
            avatar_url: Some("https://chat.example/avatar/ann".into()),
            status_text: Some("Secret text".into()),
            status_expires_at_ms: Some(1_000),
            status_text_cut: false,
        };
        let shown = format!("{me:?}");
        assert!(!shown.contains("Secret"), "{shown}");
        assert!(shown.contains("status_text_chars: Some(11)"), "{shown}");
        assert!(shown.contains("Away"), "{shown}");
    }

    #[test]
    fn services_map_kind_label_and_colors() {
        let saml = LoginService::new(
            &service(serde_json::json!({
                "service": "saml", "buttonLabelText": "\u{202E}SSO", "buttonColor": " #13679A ",
                "buttonLabelColor": ""
            })),
            true,
        );
        assert_eq!(
            saml,
            LoginService {
                name: "saml".into(),
                label: "SSO".into(),
                kind: LoginServiceKind::Saml,
                button_color: Some("#13679A".into()),
                text_color: None,
                offer_browser_continue: false,
            }
        );
        let custom = LoginService::new(
            &service(serde_json::json!({
                "service": "keycloak", "custom": true
            })),
            true,
        );
        assert_eq!(custom.kind, LoginServiceKind::OAuth);
        assert_eq!(custom.label, "Keycloak");
        let cas = LoginService::new(&service(serde_json::json!({"service": "cas"})), true);
        assert_eq!(cas.kind, LoginServiceKind::Cas);
    }

    /// Only a SAML service on a server without the modern flow gets the offer.
    #[test]
    fn offer_browser_continue_only_for_saml_without_the_modern_flow() {
        let services = vec![
            service(serde_json::json!({"service": "saml"})),
            service(serde_json::json!({"service": "cas"})),
            service(serde_json::json!({"service": "keycloak", "custom": true})),
            service(serde_json::json!({"name": "google", "clientId": "g"})),
        ];
        let flags = |modern_oauth: bool| {
            LoginOptions::from(&LoginMeta {
                modern_oauth,
                services: services.clone(),
                ..Default::default()
            })
            .services
            .into_iter()
            .map(|s| (s.name, s.offer_browser_continue))
            .collect::<Vec<_>>()
        };
        assert_eq!(
            flags(false),
            [
                ("saml".to_owned(), true),
                ("cas".to_owned(), false),
                ("keycloak".to_owned(), false),
                ("google".to_owned(), false),
            ]
        );
        assert!(flags(true).iter().all(|(_, flag)| !flag));
    }

    #[test]
    fn method_and_status_fallbacks() {
        assert_eq!(
            TwoFactorMethod::from(rocketchat::TwoFactorMethod::Unknown),
            TwoFactorMethod::Totp
        );
        assert_eq!(
            TwoFactorMethod::from(rocketchat::TwoFactorMethod::Email),
            TwoFactorMethod::Email
        );
        assert_eq!(
            PresenceStatus::from(UserStatus::Unknown),
            PresenceStatus::Offline
        );
        assert_eq!(PresenceStatus::from(UserStatus::Busy), PresenceStatus::Busy);
    }

    #[test]
    fn account_info_from_entry() {
        let mut entry = ServerEntry::new("https://chat.example.com", "\u{2066}Chat");
        entry.username = Some("ann".into());
        let info = AccountInfo::from_entry(&entry, false);
        assert_eq!(info.name, "Chat");
        assert_eq!(info.url, "https://chat.example.com");
        assert_eq!(info.server_id, entry.id.as_str());
        assert_eq!(info.username.as_deref(), Some("ann"));
        assert!(!info.signed_in);
    }
}
