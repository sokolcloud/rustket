# Mobile apps (iOS and Android)

Rustket is getting iOS and Android apps that share the Rust core of the
desktop client and draw their own native UI: SwiftUI on iOS, Jetpack Compose
on Android. No web view, no cross-platform UI toolkit. The core is reached
through one UniFFI facade crate. The desktop app's behaviour (`crates/rustket`,
`crates/rustket-ui`) does not change for it; code the apps need moves from
`crates/rustket` into `rustket-core` in separate desktop-first changes.

| Part | What it is |
|---|---|
| `crates/meteor-ddp`, `crates/rocketchat` | Protocol (DDP, REST, auth, TLS, E2E primitives), shared |
| `crates/rustket-core` | UI-agnostic state, secrets, cache; builds for Android and iOS |
| `crates/rustket-ffi` | UniFFI 0.33.0 facade (proc-macros only), library `librustket_ffi` (cdylib for Android, staticlib for iOS) |
| `crates/rustket-uniffi-bindgen` | Host tool that generates the Kotlin and Swift bindings from the built library |
| `crates/rustket-l10n` | Host tool that generates the apps' strings from the desktop's locale files (Localisation) |
| `mobile/android` | Gradle project, app `io.github.sokolcloud.rustket` ([README](../mobile/android/README.md)) |
| `mobile/ios` | XcodeGen spec and SwiftUI sources, app `io.github.sokolcloud.rustket` ([README](../mobile/ios/README.md)) |
| `.github/workflows/mobile.yml` | CI for both apps |
| `.github/workflows/android-release.yml` | Signed Android releases for GitHub and Google Play (Releasing for Android) |

Bindings: Kotlin package `io.github.sokolcloud.rustket.ffi` (file
`rustket_ffi.kt`), Swift module `RustketCore` (`RustketCore.swift`, plus the C
module `RustketCoreFFI`: `RustketCoreFFI.h` and its module map). Both are
generated at build time and never committed (`crates/rustket-ffi/uniffi.toml`).

## State

| Milestone | Content | State |
|---|---|---|
| M0 | Library builds; `hello` from Swift and Kotlin; CI | Done. Both apps build; CI runs on pushes (`ci.yml` on the desktop hosts, `mobile.yml` for Android and the iOS simulator). On devices: the Android debug build with all 13 instrumented tests on a Samsung phone (Android 17), and the 7 XCTest cases of the M0 and M1 state on an iPhone 12 Pro (iOS 27.2), keychain backend `platform`. |
| M1 | Core changes for mobile | Done. Secrets, directories and the User-Agent; the session runner, the session-event dispatcher, the sync driver, the server probe and deep-link rules, the browser-login helpers and the system message texts live in `rustket-core`. |
| M2 | Facade: server, login, rooms, messages | Done: adding and removing servers, password and two-factor login, browser login and `rocketchat://` links, restoring saved accounts, the room list, open rooms (history, live messages, sending, reading, assets), sign-out, suspend, resume and network changes (below), tested against mock servers and live against the dev server. Android uses the server, login, lifecycle and link parts, the room list and open rooms (M3); the iOS app calls none of it yet. Android has the Flow adapters for the screens (`AccountFlows`, `RoomFlows`). |
| M3 | Minimal UI | Android: the app's shell, adding a server, signing in (password, two-factor, browser login through a Custom Tab, account confirmation), the room list (sections, folding, search, avatars, how the list is shown, the connection strip), an account screen with sign-out and removing a server, and the room: its messages (rich text, system messages, attachments: pictures, files, quotes, cards, link previews; reactions with custom emoji, thread reply counts, delivery), replies with a quote, paging, reading under rule B with the unread bar, and the composer; message actions (the long-press menu: reply in thread, quote, reactions with the quick row and the picker, who reacted, copy text, copy link, edit, follow and unfollow the thread, delete); threads (a thread opened from its summary, from "Replied in a thread" at that reply, from the menu and from the thread list; its replies, paging and composer with "Also send to channel"; the bell; read by the facade's rule; the room's Threads button with its unread indicator and the thread list with its pills, search, follow bells and paging) ([README](../mobile/android/README.md), App structure, Threads). iOS: diagnostic screens only. |
| M4 | Offline cache | Planned. Suspend, resume and network changes are part of M2. |
| M5 | Push notifications | Designed (below), not implemented. |

### The facade today

Names below are the Rust ones; the bindings use camelCase. The generated
bindings carry the doc comments of every exported item, with the details of
each error; this section is how the pieces fit.

#### Objects, observers, records

| Object | What it is | From |
|---|---|---|
| `Rustket` | One per process: the config, the secret store, the accounts, the callback thread | its constructors |
| `ServerCandidate` | An opaque probe result (`info()`): the host cannot forge the login metadata an account starts with | `Rustket.probe_server` |
| `Account` | One configured server: its state, login, room list | `Rustket.account(id)` (the ids from `start` or `accounts()`), `add_server` |
| `Room` | One open handle of a room: its timeline, sending, reading, acting on a message | `Account.open_room` |

Foreign traits, implemented by the host: `AccountObserver` (`on_state`,
`on_room_list`, `on_notice`), `RoomObserver` (`on_timeline`, `on_closed`),
`HostSecretStore`, `LogSink`, and `ConnectionListener` (only for `ping`; an
account's connection is in its state). Everything else is a record or an
enum copied across: snapshots (`AccountSnapshot`, `RoomListSnapshot`,
`TimelineSnapshot`), outcomes (`LoginOutcome`, `LinkOutcome`), notices
(`AccountNotice`), errors.

Each account runs one actor task that owns its workspace, session, sync and
login state. `Account` and `Room` handles only send it commands and read the
latest published snapshots; they do not keep the `Rustket` alive. Dropping the
`Rustket` ends every actor (each closes its session) and the callback thread
once the queued callbacks have run; handles kept after that answer
`AccountStopped`.

Text the facade composes (previews, system messages, the typing line, and
section titles through `TextLabel`) is `LocalizedText { key, args }`: a key of the desktop
locale files (`crates/rustket/locales`) with named arguments as there
(`%{text}`, `%{author}`, …), an argument possibly itself a `LocalizedText`. A
plural group crosses as its base key plus a `Count` argument. Two keys are
mobile-only (`mobile.text`, `mobile.preview.named`). The apps resolve them
with the generated strings (Localisation). Names, previews and other
server-controlled single-line labels arrive without bidi controls; message
text keeps them, except a link's label and an image's alternative text,
which lose them (an override could make a label read as another address
than the one it opens) and are judged for the host hint without them.

Errors: `FfiError` (`Internal`, `InvalidArgument`, `Unsupported`,
`NotInitialized`, `InvalidUrl`, `Network`, `Timeout`, `Certificate { host }`,
`Tls`, `NotRocketChat`, `RateLimited { retry_after_ms }`,
`Unauthorized { rejection }` with `AuthRejection` `InvalidCredentials`,
`LoginBlocked`, `TwoFactorAttemptsExceeded` or `Other`, `TwoFactorInvalid`,
`Server`, `NoLoginInProgress`, `NotSignedIn`, `NotConnected`,
`UnknownServer`, `UnknownRoom`, `ServerExists { server_id }`,
`EncryptionRequired`, `MessageTooLong { max }`, `Cancelled`,
`AccountStopped`, `CleartextNotAllowed`, `Refused { refusal }`) and `HostSecretStoreError`
(`Unavailable`, `Failure`). Inside records the same error travels as
`ErrorInfo { kind, reason }`, `ErrorKind` being the variants without their
text. Text fields are always named `reason`. `rocketchat::Error` maps to
`FfiError` in `crates/rustket-ffi/src/error.rs`; every reason passes through
`rocketchat::session::log_safe` (control characters escaped, capped). An
unexpected foreign exception keeps only the first line of what the bindings
pass (Kotlin passes the whole stack trace). Refusals of an action (Refusals,
below) carry no text at all. `InvalidUrl` never echoes the
input: an address with `user:password@` gets a fixed reason, other parse
errors only the parser's text.

Functions: `hello`, `ffi_version`, `set_log_sink`.

`Rustket`, besides the calls of the sections below:

- Constructors: `with_host_secrets(dirs, secrets)`,
  `with_apple_keychain(dirs, access_group)` (`Unsupported` except on iOS),
  `with_memory_secrets(dirs)` (tests and previews). They check that the
  directories are absolute and start the runtime, the config writer and the
  callback thread; they create and open nothing.
- `dirs()`, `set_connection_listener(listener)`, `ping(delay_ms)` (a
  binding check that reports Connecting and Online).
- `secrets_status()`: opens the secret store on the first call (a probe
  write/read/delete), later calls retry the platform store while secrets are
  in memory. Once the platform store is usable, accounts in
  `WaitingForSecrets` read their token and the deletes that failed are
  retried. Call it at start, on return to the foreground and when protected
  data becomes available.
- `server_info(url)`: normalises user input and reads `/api/info`; a 404, an
  answer that is not JSON (a web page) or one without a version is
  `NotRocketChat`.
- `set_allow_cleartext(allow)`, `allows_cleartext()`: whether `http://`
  servers other than this device may be reached (Cleartext, below).

Android only, plain JNI: `NativeBridge.initTls(context)` (below). Until it
has succeeded, network calls return `NotInitialized`.

#### Start-up

1. Android: `NativeBridge.initTls(applicationContext)`; then `set_log_sink`.
   A debug build then calls `set_allow_cleartext(true)` (the dev server is
   plain HTTP), before `start`.
2. A constructor, then `start()`. It loads `<config_dir>/config.toml` (the
   desktop's `AppConfig` format; a missing file gives the defaults, an
   unparsable one is moved aside), opens the secret store, starts one
   account per configured server and returns `accounts()`. In the background
   it then deletes the tokens of accounts that signed out while the store
   could not delete them. Calling it again is harmless. Before it,
   `add_server`, `remove_server`, `handle_url` and `suspend` fail with
   `NotInitialized`, `accounts()` is empty, `account(id)` fails with
   `UnknownServer`, and `resume`, `network_changed`,
   `set_room_list_prefs` and `set_mark_read_on_open` do nothing.
3. A saved account (a server entry with a user whose token is not marked
   for deletion) starts `Restoring` and reads its token on a blocking
   thread. It becomes `SignedIn` (the session starts), `SignedOut` (no
   token stored) or `WaitingForSecrets` (the store cannot be read now:
   Android keystore busy, iOS before the first unlock, or secrets kept in
   memory because the platform store failed its probe, which may still hold
   the token). `AccountInfo.signed_in` is false until then: choose each
   account's screen from `state().phase`.
4. A waiting account reads its token again only when the store is asked
   for its status: `secrets_status()` (on unlock and on return to the
   foreground), `Account.reconnect()` behind a retry button (a busy keystore
   raises no event), or the token write of another account's login. Signing
   in by hand also works (`reload_login_options`, then a login) and wins
   over a token read later.

Config edits go to one writer thread (`rustket-config`) that coalesces them
and saves atomically (temp file and rename); `suspend` flushes it.

#### Adding and removing a server

- `probe_server(url)`: normalises user input, reads `/api/info`, the public
  login settings and the login services with the platform trust store and no
  pinned certificate. An address without a scheme is `https://` (the core's
  `ServerUrl::parse`), never tried over `http://`. `InvalidUrl` (never
  echoing the input), `Certificate { host }` (this version offers no way to
  trust it), `CleartextNotAllowed` (Cleartext, below), `NotRocketChat` or a
  transport error. Works before `start`, but only after
  it does `ServerCandidate.info().existing_server_id` see the configured
  servers.
- `add_server(candidate)`: writes the server entry and returns its
  `Account`, `SignedOut` with the probe's login options already in. One
  account per server URL: `ServerExists { server_id }` otherwise.
- `remove_server(server_id)`: see Signing out.

#### Cleartext

A release build talks to its servers over HTTPS only, except on the device
itself; a debug build allows `http://` (the dev server,
`http://10.0.2.2:3000` from the Android emulator). The platforms' cleartext
policies do not cover the core's sockets, so the facade decides:
`Rustket.set_allow_cleartext(allow)`, off by default and not saved (call it
after every construction, before `start`), and `allows_cleartext()`. With it
off nothing goes over `http://` to a host that is not loopback
(`localhost`, `127.0.0.0/8`, `::1`, an IPv4-mapped `127.x`; a name that
merely resolves to loopback does not count; `localhost.` is `localhost`,
since the address loses its trailing dot): `server_info`, `probe_server`,
`login_password`, `begin_browser_login` and `fetch_asset` fail with
`CleartextNotAllowed { reason }` (the reason never names the address),
and every REST client of an account and every session start refuse the
same way, before anything is sent
(`crates/rustket-ffi/src/cleartext.rs` lists the places). `https://` and
loopback are never affected. Redirects cannot leave HTTPS (API calls
follow same-origin redirects only, downloads refuse a downgrade), and while
the switch is off a download from a loopback `http://` server follows no
redirect to another origin (another host or port, a loopback one or an
HTTPS store included).

An account configured with such an address (only a debug build's data can
hold one) stays listed and removable. Signed out, its
`LoginScreen.options_error` is `CleartextNotAllowed`, `login_password` and
`begin_browser_login` fail with it and nothing is sent. Restored from its
token, it is `SignedIn` with `connection` `Failed { error }` of kind
`CleartextNotAllowed` and no session; it has no REST client either, so
`send`, `mark_read` and history pages fail with `NotConnected` and
`fetch_asset` with `CleartextNotAllowed`; `logout` signs out locally and,
when it would revoke the token, answers `CleartextNotAllowed` (nothing was
sent). A screen can say that the app connects only over HTTPS. Turned on
afterwards, `Account.reconnect()` connects it (or fetches its login
options).

Turned off while a session runs, that session goes on until it ends: its
own reconnects (`reconnect()` included), history pages, sends, retries and
read marks, a sign-out's revoke through it, and requests already sent
finish; so does the poll of a browser login already started, until it
ends. Nothing new starts: no asset, no login, no browser login, no revoke
without a session, and no new session (after a suspension, a restart, or
once the session has ended); a suspension and a refused session start
also drop the account's REST client (turned off during a suspension: at
the resume), so from then on the account sends nothing.

#### Account state

`AccountSnapshot { revision, server_id, phase, connection, sync, me, login }`
is published whole on every change; `Account.state()` returns the latest,
which exists from the moment the handle does. `revision` grows with every
snapshot of the account, also across a restart of its actor.

| `phase` | Meaning | Screen | The host may call |
|---|---|---|---|
| `Restoring` | A saved account reads its stored token | Progress, not the form (`login` is set, its options are not loaded) | Nothing is needed; `logout` forgets the account |
| `WaitingForSecrets` | The token is stored but unreadable now | A waiting screen with a retry action | `Rustket.secrets_status()`, `reconnect()`, `reload_login_options` and a login, `logout` |
| `SignedOut { reason }` | The login screen; `reason` (`SessionExpired`, `ForceLogout`, `Rejected`) when the server ended the session | The form from `login` (`LoginScreen`) | The login calls below |
| `SignedIn` | Signed in; `connection` and `sync` describe the session | The room list | `open_room`, `fetch_asset`, `reconnect`, `logout`, `set_room_filter` |
| `Suspended` | Signed in while the app is suspended: no session | As `SignedIn`, offline | The same; REST requests work, nothing connects until `Rustket.resume` |
| `Failed { error }` | The actor stopped after an internal failure | An error with a retry action | `reconnect()` restarts it (restored from the stored token when there is one); other calls fail with `AccountStopped` |

`connection` is `Offline` whenever the account is not signed in, and also
while it is signed in without a session: `Suspended`, or after the
session ended and before a new one starts.
Otherwise it is `Connecting`, `Online`, `Reconnecting { attempt,
retry_in_ms, reason }` or `Failed { error }` (the session could not start;
`reconnect()` tries again). `reason` says why the last attempt to start the
session failed: `Network` (unreachable), `Timeout`, `Server` (the server or
its proxy refused; a WebSocket handshake answered with an HTTP status reads
"WebSocket handshake answered with HTTP 404"), `RateLimited`, or `Internal`
for anything else; `None` while a running session reconnects. The desktop
shows it from the second attempt on, so that a one-off failure does not
flash an error; a screen can do the same, with the attempt count, the
countdown and the retry button as before. Choose the screen from `phase` and the
connection banner from `connection`.
`sync` is `Idle`, `Loading` (the initial load or a catch-up) or
`Retrying { attempt, retry_in_ms, error }`. Both `retry_in_ms` count from
when the snapshot was published. `me` is the signed-in user with presence
and avatar.

`Account.info()` (`AccountInfo`) is the configured server, its saved user and
`server_version`: once the account knows it, signed in the version
`/api/info` reports with the session once the first load brought it (the
full version, `8.9.1`, where the server tells it to the user, otherwise
`major.minor`, `8.9`) and the login options' until then, signed out the one
of the login options' last fetch or of the add-server probe (usually
`major.minor`); `None` before either (a restored account before its first
load). The actor sets it before it publishes the state of the same change,
so a host reads `info()` again when a state arrives. A version that changes
without a state (the options fetched again from an upgraded server whose
login screen stays the same) is not signalled; it shows with the next
state.

`reconnect()`, signed in: the live session reconnects now and catches up with
a delta sync, or a new session starts when there is none. Signed out or
waiting: the login options are fetched again when missing or failed.

`AccountNotice`, delivered in order: `SignedOut { reason }` (the
server ended the session), `LoginProgress { outcome }` and
`LoginFailed { error }` (a login with no waiting caller moved on: a poll, a
link, a call whose caller stopped waiting), `BrowserLoginEnded` (close the
authentication sheet), `AvatarChanged { username, user_id, rid, discussions }`
(reload those avatars: a user's, a room's, and the rows of `discussions`,
the account's discussions of that room and theirs, whose pictures the server
serves from the parent room while their URLs stay the same),
`TokenNotSaved` (signed in, but the next start asks to sign in again),
`SecretsNotDeleted` (signed out, the token's delete is retried later). A
notice goes to the observer that is set when the callback thread delivers
it, not when it is raised: one still queued when the observer is removed or
replaced is lost or reaches the new one, one raised while none is set
reaches an observer set before its turn, and `set_observer` re-sends the
state and the room list, never a notice. Keep one observer set for as long
as a login can report, read `state()` after setting an observer, and do not
rely on a notice alone where the state can tell: `LoginScreen.browser` shows
a pending browser login, `LoginScreen.confirmation` the confirmation it waits
for, `LoginScreen.two_factor` a prompt, `phase` a sign-out. Show the
confirmation dialog from `LoginScreen.confirmation` (the same record, same
`id`, as the `ConfirmAccount` answer or notice, published before either), so
a lost answer or notice loses nothing. A login's error, `TokenNotSaved`,
`SecretsNotDeleted` and `AvatarChanged` exist only as a call's answer or as
the notice.

#### Password login and two-factor

- A login needs the login options (`LoginScreen.options`): without them it
  fails with `NotConnected` and a fetch starts; `reload_login_options()`
  waits for them (it joins a fetch already running). A fetch that failed
  shows as `LoginScreen.options_error`.
- `login_password(user, password)` signs in through LDAP when the server's
  form uses it. It returns `SignedIn` or `TwoFactorRequired { prompt }`;
  wrong credentials are `Unauthorized { rejection }`, a server that slows
  logins down `RateLimited { retry_after_ms }`. The password stays in Rust
  and is forgotten when the login ends.
- The two-factor round lasts until the account signs in or the login is
  cancelled or replaced; `LoginScreen.two_factor` shows its prompt (`method`,
  `available`, `email_or_username`, `code_sent`, `expires_at_ms`). Answer it
  with `submit_two_factor_code(code)` (for the `Password` method, the account
  password). A wrong code is `TwoFactorInvalid` and the prompt stays, as with
  every error except `NoLoginInProgress`, `Cancelled` and `AccountStopped`;
  when the server mailed a new code with that answer, the prompt shows it
  (`code_sent`, and the new `expires_at_ms` or none), and a refusal that
  names its code's expiry updates `expires_at_ms`, before the answer comes.
  Too many wrong e-mailed codes is `Unauthorized` with
  `TwoFactorAttemptsExceeded`: the prompt stays, the code mailed before can
  no longer be counted on; offer `resend_email_code()` (otherwise the next
  code submitted makes the server mail a new one, and is refused unless it
  was the earlier code; with the server's default limit of five, that
  refusal is `TwoFactorInvalid` and the prompt shows the mail, but a server
  that allows a single wrong code answers `TwoFactorAttemptsExceeded`
  again, and the mail it sent does not show in the prompt). A new challenge
  replaces the prompt. A code is refused (`InvalidArgument`) while a request
  is in flight (`LoginScreen.busy`). For `Email`, `resend_email_code()` asks
  for a new code (allowed while a code is checked). For the prompt of a
  SAML link (`LinkOutcome.Login` with `TwoFactorRequired`), the answer to
  the code is `ConfirmAccount`, not `SignedIn`: handle it as the same
  outcome of `handle_url`.
- One login at a time per account: a newer `login_password`,
  `begin_browser_login`, a link that sends a login request (a legacy OAuth
  or SAML return, a SAML link), `cancel_login`, an accepted
  `confirm_account` or a sign-in from the stored token ends the login in
  progress; its caller gets `Cancelled`. `cancel_login()` also ends a
  pending browser login.
- A successful login records the user on the server entry (token kind
  `Login`), writes the token to the secret store on a blocking thread and
  starts the session. A failed write raises `TokenNotSaved`; the account
  stays signed in.

#### Browser login and links

- `begin_browser_login(service)`: `service` is the `name` of one of
  `LoginScreen.options.services` (`LoginServiceKind` `OAuth`, `Saml`,
  `Cas`), or `None` to sign in through the server's web app by any method it
  offers. It returns `BrowserLoginRequest { url, callback_scheme,
  completion }`. Open `url` in an authentication session with
  `callback_scheme` (`rocketchat`): `ASWebAuthenticationSession` on iOS, an
  Auth Tab or the browser on Android. Pass the URL it returns with, and any
  `rocketchat://` URL the app is opened with (the `VIEW` intent, the iOS URL
  scheme), to `Rustket.handle_url`. `url` may embed a credential token
  (OAuth, SAML, CAS): the Rust `Debug` leaves it out, but the
  `toString`/`description` the bindings generate include it.
- `completion`: `DeepLink` (OAuth and the web app: only a link finishes
  it), `Polling` (CAS: the facade polls; keep the browser open until
  `BrowserLoginEnded`), `DeepLinkOrPolling` (SAML: both; on 8.9.1 only the link finishes it, see
  below). The poll waits 2 s,
  growing by half up to 10 s, between requests. After 5 minutes of polling
  it gives up, and that ends the whole browser login (`LoginFailed` with
  `Timeout`, then `BrowserLoginEnded`) unless a SAML link's login is running
  then; a link that comes later is `Ignored`. A poll's outcome arrives as a
  notice, or as the answer of a legacy SAML return waiting for it. Every
  browser login expires 15 minutes after it started; a polled one usually
  ends earlier, as above.
- SAML on Rocket.Chat 8.9.1 stores the login under a token the server makes,
  so the poll cannot succeed (seen live, with the setting below off and on).
  The link comes only when the server has `Accounts_OAuth_Use_Modern_Flow`
  on (off by default): the server's web page at the end of the login then
  opens `rocketchat://auth?type=saml&...` by script, and the link completes
  the login after a confirmation (by the server's source the page is on
  `Site_Url` and the link names only its origin, so this holds only for an
  account whose address is that `Site_Url`, at the root of its host;
  otherwise the link is `Ignored`). Verified live: with the setting on, the
  page carries `loginClient=desktop` and the link built as its script builds
  it signs in after the confirmation; that the script opens it is known from
  the server's source. The server keeps that token for 60 seconds, so pass
  the link to `handle_url` at once; by the server's source a two-factor code
  for that login must come within the same minute (not tested live). With
  the setting off the page carries no `loginClient` and no link comes (seen
  live); by the server's source its script signs the browser into the web
  app instead. The SAML request's ID (the client's credential token) starts
  with `id-`, as the web client's does, so that it is a valid XML ID.
  `docs/protocol.md` ("SAML hand-off to the app (8.9.1+)") is the desktop
  app's record of the same hand-off; its dating to 8.9.1's security hotfix
  and its statement on 9.0 are not confirmed (below).
- `LoginService.offer_browser_continue` is true for a SAML service on a
  server older than 9.0 (or that reports no version) with the setting off:
  such a server may not hand the sign-in back. 8.9.1 does not (seen live);
  for older servers it is not known (`docs/protocol.md` dates the
  server-made token to 8.9.1's security hotfix, which the changelog does not
  confirm, so 8.8 and 8.9.0 may finish by the poll; `/api/info` reports only
  `major.minor`, so 8.9.0 is flagged like 8.9.1), and there the flag means
  "may not come back". By the server's changelog the setting exists from
  8.7 and a SAML sign-in is handed back through it from 8.8; that 9.0 has
  only that flow is inferred from its OAuth change (PR #42369), not seen in
  SAML's code. The flag is false for OAuth and CAS and for SAML with the
  modern flow (also on 8.7 with the setting on, where whether SAML comes
  back is not known). For a flagged service a host does what the desktop
  app does:
  1. It starts the login as for any service (`begin_browser_login` starts
     it, flagged or not).
  2. While the login is pending and `LoginScreen.browser` is
     `DeepLinkOrPolling` (on a phone, typically once the authentication
     session has closed without a link: it keeps the login then and does
     not call `cancel_login`), it shows a hint that the browser may have
     signed in without the sign-in coming back to the app, with the action
     "Continue from browser" (the desktop's texts: "Signed in, but the
     browser stayed on the site? This server does not pass SAML sign-ins to
     apps: continue with the browser session instead." and "Continue from
     browser"). The action is `begin_browser_login(None)`: it replaces the
     pending login (without `BrowserLoginEnded`) and returns the server's
     web app (`/home?loginClient=desktop`, completion `DeepLink`) to open in
     an authentication session as for any browser login. By the server's
     source the web app, signed in there by the SAML login, passes that
     session on as a Token link; `handle_url` answers `ConfirmAccount`. The
     web app does so on any page whose URL carries `loginClient=desktop` or
     `mobile` and no `resumeToken`, once it has a signed-in user and a login
     token in the browser's storage (`useShareSessionWithOtherClients`, run
     by the web app's layout), and it checks no setting. By the server's
     source it works only for an account whose address is the server's
     `Site_Url`, at the root of its host (the SAML login leaves its web-app
     session on `Site_Url`'s origin, and the link names only that origin).
  3. Only as a further remedy: the server's administrator can switch on
     "Use Modern OAuth Flow" (`Accounts_OAuth_Use_Modern_Flow`; the setting
     exists from Rocket.Chat 8.7, a SAML sign-in is handed back through it
     from 8.8, and 9.0 is taken to have only that flow), after which the
     login comes back by itself (for an account whose address is the
     server's `Site_Url`, at the root of its host). Switching it on also moves every OAuth
     service of the server to its modern flow (HTTPS, the `Site_Url`
     address, and no return for a custom service in `popup` style: Open
     items).
  4. A login nobody continues ends after the 5 minutes of polling with
     `LoginFailed` (`Timeout`).
  5. If the continued login brings no link (the authentication session
     closes without one; without the SAML login's web-app session the page
     shows the web app's own login), it stays pending until `cancel_login`
     or its 15-minute expiry, which ends it with `BrowserLoginEnded` only.
     The host cancels it and offers the SAML login again.

  Not verified: "Continue from browser" in a mobile authentication
  session. It needs that session to share the browser's web-app session
  with the session of the SAML login (so neither may be an ephemeral one on
  iOS); live, only its first request was played (`/home?loginClient=desktop`
  answers 200), not the web app's script. The field follows the login
  options each time they are fetched (after a sign-out, by
  `reload_login_options`), so an administrator's change shows on the next
  fetch; a fetch in which the public settings fail counts the setting as
  off.
- With `Accounts_OAuth_Use_Modern_Flow` on (and always from Rocket.Chat
  9.0, which removed the legacy flow: PR #42369, see `docs/protocol.md`) an
  OAuth login does not return by a redirect
  either: `url` is the server's `/oauth/<service>?loginClient=desktop`, and
  the login ends on the server's page `/home?loginCode=...&loginClient=...`,
  whose script redeems the one-time code (valid 60 seconds) for a new login
  token and opens `rocketchat://auth?host=...&token=...&userId=...`;
  `handle_url` asks for `ConfirmAccount`, and a refused link's token stays
  valid on the server. Verified live against Keycloak, with the test playing
  the script's redeem. The flow needs HTTPS (the server's OAuth session
  cookie is `Secure` in production mode, which the released server images
  run; behind a proxy, with `X-Forwarded-Proto: https`) and an account
  address equal to the server's `Site_Url`, at the root of its host (the
  identity provider returns to `Site_Url`, the flow's last page is `/home`
  on its origin, the link names only that origin, and `handle_url` compares
  the path too); by the server's source its OAuth session lasts 5 minutes.
  Otherwise the login ends on the server's login page, on a page outside a
  server under a sub-path, or with a link that is `Ignored`, and the login
  expires after 15 minutes. Known only from the server's
  source: a custom OAuth service in `popup` style cannot return at all
  (Open items), and a browser already signed in to the web app may open
  that browser session's own Token link instead (Open items).
- A pending browser login lives only in the process: when the system ends
  the app while the browser is in front, the return link after the cold
  start is `Ignored`; ask the user to sign in again.
- While pending, `LoginScreen.browser` shows it. It ends when the login
  finishes or fails (also when an account link's account cannot be looked
  up for good, below), on `cancel_login`, on a sign-in by any other path
  and when it expires, each time with `BrowserLoginEnded`. A new
  `begin_browser_login` replaces it without that notice. Errors:
  `InvalidArgument` (signed in, an unknown service, one that cannot start),
  `NotConnected` (the login options for a named service are not loaded yet;
  they are fetched).
- `handle_url(url)` takes only `rocketchat://` links (anything else is
  `Ignored`). A login link is honoured only for the browser login an account
  started and that the link matches (the core's deep-link rules,
  `rustket_core::deeplink::decide`; a Token link carries nothing that ties
  it to one login, so any Token link of that server reaches the
  confirmation while a login that returns by one is pending):

| `LinkOutcome` | Meaning | The host |
|---|---|---|
| `Login { server_id, outcome }` | A legacy OAuth or SAML return: signed in, or a two-factor prompt; or the two-factor prompt of a SAML link's login | Shows the account, or asks for the code (for a SAML link, its answer is `ConfirmAccount`) |
| `ConfirmAccount { confirmation }` | A Token link, or a SAML link with a token the server made, names an account that may not be the user's | Asks "sign in as …?", then `Account.confirm_account(id, accept)`; a SAML link's two-factor prompt may come first |
| `LoginCancelled { server_id }` | A second account link for one browser login: someone else may be sending links | The browser login ended |
| `AuthError { server_id, reason }` | The login page reported an error; the browser login goes on | Quotes `reason` (the sender's text: one line, cut after 120 characters) inside its own message |
| `OpenRoom { server_id, rid, path }` | A room of a configured server | Resolves the identifiers against the account's rooms; shows the room's own name |
| `OfferAddServer { url }` | A server that is not configured | Asks, then probes |
| `OtherOrigin { server_id, url }` | A configured host under another scheme or port | Warns; never adds it |
| `Unsupported` | An invite | |
| `Ignored` | Not a link, or a login link nothing waits for | |

- `handle_url` fails with `NotInitialized` before `start`, with the error of
  a link's login request or of its account's lookup, or with `Cancelled`
  when the browser login ended while the link's account was looked up. An
  account link (Token, or SAML with a server token) that failed for a
  transient reason (a network error, a timeout, `RateLimited`, a 5xx
  answer; for its account's lookup also an answer cut off while it was
  read) may be handled again while its browser login is pending (a SAML
  link only within the 60 seconds the server keeps its token); a legacy
  return is used by its first try. An account link whose account lookup
  fails for another reason (`Unauthorized`, another 4xx answer, a
  certificate or TLS error, an answer that is not the expected JSON), or
  names another user than the link (`Unauthorized`), ends its browser
  login: `state()` no longer shows it when the error arrives,
  `BrowserLoginEnded` follows, a login obtained for the lookup (a SAML
  link's) is signed out again, and a later link for that login is
  `Ignored`. A SAML link whose own login request is refused for a reason
  that is not transient keeps the browser login pending but unable to
  finish by a link (the same link is `Ignored`, another SAML link with a
  server token cancels it; the poll, and with it the login's own legacy
  SAML return, goes on): cancel it and start again. The call runs to
  completion; an outcome nobody waits for arrives as `LoginProgress` or
  `LoginFailed`.
- The confirmation exists because any web page can open a `rocketchat://`
  link carrying a token of someone else's account: the facade never signs
  in from such a link without the user's answer. Show the account
  (`username`, `name`, `avatar_url`, which may not load before the sign-in)
  for a moment before the accept button works. While it waits,
  `LoginScreen.confirmation` shows it; it goes from there when it is
  answered, replaced by a newer one or its browser login ends. A
  confirmation lasts as long as its browser login and is answered once:
  `accept` signs in (`SignedIn`); a refusal ends the browser login with
  `Cancelled` and `BrowserLoginEnded`, and a login obtained for it (a SAML
  link's) is revoked, the token a Token link carries is not;
  `NoLoginInProgress` for an unknown, answered or expired one. A
  password login's two-factor prompt and a link's confirmation (Token or
  SAML) can show at once (a password login keeps the pending browser login until it
  succeeds); a sign-in through either ends the other.

#### The room list

- Computed only while an `AccountObserver` is set; `room_list()` returns the
  latest, or without an observer the list as it was when the observer went.
  `RoomListSnapshot { revision, filter, loaded, sections }`; sections without
  rooms are left out.
- `loaded`: the list was computed after the account's first load of this
  sign-in was applied (after a login, and after a restore from a saved
  account, whose start always loads in full). Until then an empty list means
  "not loaded yet", not "no rooms"; choose between a progress indicator and
  "no rooms" by it alone. It stays true through reconnects, catch-ups and
  suspensions of the same sign-in, and is false when signed out and for a new
  sign-in until its load. A list shown from saved data before the first sync
  (an offline cache, M4) will not be `loaded`.
- Order at the end of a batch of the actor: the open rooms' timelines are
  published first, then the account state, then the room list, then the
  replies of the calls the batch answers. A few commands publish the state
  themselves before that (suspend, which also replies before the batch's
  timelines, a sign-in, a sign-out, a removal): their state comes before the
  timelines of the same batch. So a state can arrive before the list of the
  same change (the state that ends a load before the loaded list): never
  derive the list's state from the account state.
- `RoomSection.id` is stable (`unread`, `favorites`, `channels`, …,
  `group:<id>`, `flag:<color>`), `kind` is `None` for a user-defined group
  and a flag section, `title` a `TextLabel` (a key, such as
  `sidebar.flag.red` for a flag the user has not named, or the group's or
  flag's own name). `RoomRow.rid` is the row's
  stable key. No thread rows; favorites are shown.
- `RoomSection.folded` (`FoldedMark { count, variant, dot, rooms }`): what the
  section's header shows while the host folds it, computed by the core for
  the scheme in force; `None` when no room of it counts. Rocket.Chat scheme
  (`indicators::rc_collapsed`, Rocket.Chat's `useRoomList`): rooms that hide
  their unread state (`hideUnreadStatus`, which a row's `Indicator` does not
  tell) are skipped, the others' numbers summed, a room unread without a
  number adds one, the colour Rocket.Chat's for that sum; `dot` false.
  Rustket scheme (`room_list::collapsed_unread`): a dot (`dot` true, `count`
  0) of the strongest counted room's kind, muted rooms not counted. `rooms`
  is the number of rooms that count (under the Rustket scheme the desktop's
  "Unread: N" beside the dot; under the Rocket.Chat scheme a number of the
  facade's own, the desktop's tooltip there lists the counts instead).
- `RoomRow.name` is the display name, `RoomRow.room_name` the room's own name
  as the server has it: what a link's path names (`channel/<name>`,
  `group/<name>`; for a direct message the other user's user name,
  `direct/<username>`; a group direct message carries the server's `name`,
  its members' user names joined, which no path names: Rocket.Chat links it
  as `direct/<rid>`). Not for display. `LinkOutcome.OpenRoom { rid, path }`
  is matched as the desktop matches it, as far as a row tells: the row of
  `rid` when the list has it; otherwise the path's second segment,
  percent-decoded (`?msg=…` and further segments cut), against a row's `rid`
  (Rocket.Chat's own address of a direct message is `direct/<rid>`), then
  against `room_name` of any row, then against `name`. The desktop compares
  the room's full name (`fname`) last; a row's `name` is the full name only
  where the list shows full names (special characters allowed in room names,
  real names for direct messages), so a link naming a full name the list
  does not show is not found on the phone. Decide only once `loaded` is
  true (before, wait); no row then: the room is not in the account's list.
- `set_room_filter(filter)`: a case-insensitive name filter, kept across a
  restart of the actor.
- `Rustket.room_list_prefs()` and `set_room_list_prefs(prefs)`:
  `group_by_type`, `unread_on_top`, `sort`, `real_names`, stored in the
  shared `UiPrefs` fields of the config and applied to every account.
  Next to them, `mark_read_on_open()` and `set_mark_read_on_open(on)`: the
  rule for marking a room read (Rooms, below). With
  `unread_on_top` the room of the most recently opened visible handle stays
  in the Unread section after it is read.
- `Indicator` is one shape for both indicator schemes: `count` (0: no
  badge), `variant`
  (`Muted`, `Thread`, `Unread`, `GroupMention`, `Mention`; the badge's
  colour), `dot` (a dot without a number, Rustket scheme only),
  `highlighted` (draw the name bold), `marked` (the row counts as unread:
  unread-first order, totals). Read each field on its own: a badge only when
  `count > 0`, the bold name from `highlighted`, the unread look from
  `marked`. A row can be unread without a number: in groups and channels
  the server's default `Unread_Count` (`user_and_group_mentions_only`)
  counts only mentions, so a plain message there sets only the
  subscription's `alert`, and the Rocket.Chat scheme gives `count` 0 and no
  `variant`, but `highlighted` and `marked` true. The scheme is the config's
  `ui.indicator_scheme`, by default the Rocket.Chat one; the facade has no
  setter for it.

#### Rooms

- `Account.open_room(rid, observer)` returns a `Room`; its first timeline is
  published (`Room.snapshot()`) before the call returns and the first page
  of history follows. `NotSignedIn`, or `UnknownRoom` for a room the account
  does not have. Several handles may be open on one room, each with its own
  observer and visibility; the room is watched over the session while it
  has a handle.
- `TimelineSnapshot`: `epoch` changes when the timeline is replaced
  (reloaded, or the room closed and opened again): drop scroll anchors and
  per-row state then. `version` counts changes within an epoch, but the
  header, the typing line and names can change without it. `rows` are
  oldest first; `MessageRow.id` is the row key and stays the same from
  pending to sent; `MessageRow.revision` is a hash of the row's other
  fields: re-render a row when it changes (comparable only within one run of
  the app). Besides: `has_more_before`, `loading_before`,
  `first_page_loaded` (the room's first page of history is in; rows that
  arrived meanwhile, a live message or the user's own send, do not make the
  room loaded), `history_error`,
  `unread_divider_id` (draw the divider above that row; it stays where the
  user began to read while the room stays visible), `typing`, and the
  reading state (Marking read, below): `reading` and `first_unread_id`.
- `Room.draft()` and `Room.set_draft(text)`: the room's draft as the core
  keeps it (the desktop's drafts), whose `RoomRow.has_draft` the room list
  shows. `set_draft` only queues the change, in call order; every change of
  the text recomputes the room list, so call it when the user pauses typing
  (the desktop waits for a pause too), when the room is left and when the app
  goes to the background, and at once when the field is emptied (a send),
  not at every keystroke. White space only clears it; the draft stays when
  the room is closed. The core keeps drafts in memory only: they go with
  the process, a sign-out and a sign-in; a host that must keep them across
  a process death saves its own copy and sets it again.
- `RoomHeader.send` (`SendAvailability`): `Allowed`, or why the composer is
  disabled: `EncryptionRequired`, `NotJoined`, `Archived`, `Muted`,
  `ReadOnly`, `YouBlocked`, `BlockedByPartner`. `RoomHeader.can_react`:
  whether reaction chips may be tapped (a member, not muted, and in a
  read-only room only where reacting is allowed: the core's `can_react`).
- `MessageBody`: `Rich { text, text_cut }` (a flat `RichText`: blocks with a
  kind and a quote depth, spans with style flags and an optional link,
  mention, emoji or timestamp; links only `http`, `https`, `mailto`;
  `text_cut`: the text is only the beginning of the message's text (the
  core keeps at most 1 MiB of it, a row less: Sizes of a row): add a note
  under the body, and a copy of it holds only the beginning),
  `System { text }` (a `LocalizedText`), `Encrypted` (not decrypted, or an
  encrypted message whose envelope was too large to keep, however it is
  marked: a placeholder; such a row has no attachments), `Removed`.
  A text too large for the row is cut (Sizes of a row, below). System types
  hidden by the server's or the room's settings, `command` messages, and
  messages whose id is longer than 255 bytes are not in `rows`; a sender
  whose id is longer than that is shown by name with an empty
  `Author.user_id` (no profile, not the user's own). What the core's bounds
  dropped is said on the row: `more_attachments` counts the message's own
  attachments not in `attachments`, past the core's bounds (128 on a level,
  512 in all) or the row's own (32 rows, half its weight); a quote's nested
  attachments and link previews the row leaves out are not counted.
  `part_hidden` says a file, link preview or block was too large and is
  missing. Both are 0/false on a row that shows no text.
  `MessageRow.ephemeral`: the message exists
  only on this device (an ephemeral message of the server, such as its
  refusal of a send or a command's answer, from `rocket.cat`): offer no
  actions for it. `MessageRow.reactions` (`ReactionStub`): `key` is the
  server's own key (`:+1:`; aliases are keys of their own, so `:+1:` and
  `:thumbsup:` can both be there), to be passed back unchanged and never
  shown; `emoji` is what to show, `image_url` a custom emoji's picture
  (same-origin, `fetch_asset`). At most 50 are listed, the user's own
  first; `MessageRow.more_reactions` counts the others: show "+N" after
  the chips when it is not 0. `ReactionStub.count` is the server's count
  also when the core kept only the last users the server lists for a
  reaction (the newest), and `mine`
  is set only when the user is among those kept; `more_reactions` also
  counts reaction keys past the 256 the core keeps.
- `MessageRow.attachments` (`Attachment { depth, content }`), in the order
  the desktop shows them; nested ones (a quote's own quote or picture)
  follow their parent with `depth` 1 or 2, as the desktop nests at most
  three levels; at most 32 per message. Every address is absolute and
  carries no credentials and no user info; those of `Image`, `File` and a
  quote's avatar are this server's, the links of `Card` and `LinkPreview`
  may lead anywhere. `content` (`AttachmentContent`), and what a host
  shows:
  - `Image { url, full_url, width, height, mime, size, name, caption }`: an
    uploaded picture. `url` is the server's thumbnail (`image_url`, at most
    480×360 by default), `full_url` the original (`title_link` of an upload),
    both this server's file routes, loaded with `fetch_asset` (the original
    may exceed its 8 MiB). `width`/`height` are the size of `url`
    (`image_dimensions`) when the server gives it, sides 1 to 10000: draw a
    placeholder of that shape until the picture is loaded (the server's tiny
    inline preview is not in the snapshot: every publish copies every row).
    `mime` is the type of `url` (with a thumbnail, the original may be of
    another type: an SVG behind a PNG thumbnail). Decode by
    `Asset.content_type`, not by `mime`: never hand `image/svg+xml` to a
    decoder that renders it (the desktop never parses SVG), and bound the
    decode (the desktop caps at 10000 px a side). `size` is the original's
    bytes, `name` the file name, `caption` the uploader's description as rich
    text, only for an upload as on the desktop (`descriptionMd`, else
    `description`, else `image_alt`, where Rocket.Chat 8 keeps it, when the
    attachment has no description at all and it is not the file name).
  - `File { url, name, mime, size, media, caption }`: any other upload;
    `media` `Audio` (`audio_url`), `Video` (`video_url`) or `Other`
    (`title_link`). Show a file card (name, size, type) and `caption`, as
    for an image; opening, saving and playing need the download of a later
    slice. A file inside a quote has no `mime` unless the attachment gives
    one (`audio_type`, `video_type`): its record is the quoted message's,
    which the payload does not carry, and it never takes the type of the
    quoting message's own upload.
  - `Quote { author, avatar_url, ts_ms, text, message_id }`: a quoted
    message (a quote reply, a forward); `author` is empty when the server
    named nobody (draw no name). `message_id` is the quoted message's
    id when its link is a permalink of this server (its address or
    `Site_Url`). It names a message of this server in any room (a forward,
    or whatever a member put into a quote), possibly one the user cannot see
    or none: until a later call finds a message's room, a host scrolls to it
    only when it is a row of the open timeline. Its own attachments follow
    it one level deeper; its text leaves out its own quote links as a
    message's does.
  - `Card { title, link, author, text }`: an integration's card, or a
    picture or file of another server: what of it is plain (`link` only
    `http`, `https`, `mailto`, user info removed; `text` is `pretext` above
    `md` or `text`, as plain lines). Every field may be `None`: a card with
    nothing in it draws nothing itself (its nested attachments still show).
    Its pictures, colour and fields are not given (Open items).
  - `LinkPreview { url, title, description, site }`: the server's preview of
    a link in the text (`urls[].meta`), description at most 300 characters;
    a preview with only a picture is left out, and so is one whose link is
    not `http`, `https` or `mailto` (the desktop shows it, not clickable).
  - `Removed`: a removed file; show a placeholder (the desktop's
    `room_render.file_removed`).

  File names (`name`) are cleaned as the desktop names a saved file
  (`rustket_core::files::safe_file_name`: no separators, controls, leading
  dots or invisible formatting characters such as bidi overrides; at most
  200 characters), so they are safe to show and to name a downloaded file.
  Labels are on one line, without bidi controls, at most 300 characters,
  and never empty (`None` instead) except `Quote.author`.
  A caption's or a quote's text without an `md` tree (Rocket.Chat 8 keeps an
  image's caption in `image_alt`) is parsed as Rocket.Chat markdown
  (`rustket_core::markdown`, the desktop's parser), so its `**bold**` and
  spoilers show as on the desktop; a card's text is not.

  Sizes of a row. Every publish copies every row, and a text can be small on
  the wire and large as spans (a link's target goes into every span of its
  label, a timestamp shows its fallback, an inline picture without a label
  shows its address), so the facade bounds what it renders, in the bytes
  UniFFI writes for it (`rich::weight`, `attachment::attachment_weight`,
  checked against the real encoding in the tests):
  - one text (a message's body, or one attachment's text): at most 256 KiB.
    A message at the server's default limit (5000 characters) weighs about
    5 KiB as plain prose and 10 KiB with the usual markup; dense markup
    weighs more (single-unit emoji one after another: `⚡` × 4900 is 156 813
    bytes of text), and with real names on, mentions of users with long
    names (each shows up to 300 characters) can take it to the 256 KiB
    bound, so 256 KiB is the figure to plan for;
  - one row's body and attachments together: at most 512 KiB, charged in
    this order: the attachments without their texts (the message's own,
    nested ones, then link previews), together within half of the row's
    limit; then the body, from what is left (at least the other half); then
    the attachments' texts, in order;
  - one snapshot: every row may take 32 KiB, whatever the others hold, and
    the rows above that share 4 MiB, the newest rows first; so the rows'
    texts and attachments weigh at most `rows × 32 KiB + 4 MiB` in every
    publish. An ordinary message (a long text, a long quote, a few
    pictures) stays within its 32 KiB and is never cut.

  A text past its bound is cut at a character and ends with a span `…` (in
  the block where it was cut, or in a paragraph of its own); nothing of it
  follows, and a message's body then has `text_cut`. A text that gets no
  room at all is `None`. An attachment that does not fit in the half of the
  row's limit even without its text is left out with the ones after it, as
  past the 32nd (the message's own ones left out are counted in
  `more_attachments`): the body and
  the first attachments stay, so a message behind heavy rows keeps its
  picture and loses only text. A link target or an address longer than 8
  KiB, as the message gives it, is not taken: a link's label shows without a
  link, a link or an inline picture without a label shows the start of its
  target, unlinked, an attachment whose address is that long is shown as for
  an address of another server (a card, or no avatar), a card's link is
  `None`, a link preview with such an address is left out, and such a link
  is never taken for a quote's permalink. A link that is taken is handed out
  in its canonical form (`TextSpan.link`, `Card.link`), which
  percent-encoding can make longer than 8 KiB; it is charged to the row like
  any text. A user or channel mention whose name is longer than 255 bytes,
  and an emoji node with a value (Unicode, shortcode or text) longer than
  255 bytes, are plain text (`@name`, `#name`, the Unicode value or
  `:shortcode:`, whose closing colon is left out when it was cut), cut as
  any text, without a `MentionRef` or an `EmojiRef`. A timestamp's range
  fallback (offsets into the text in UTF-16 units) is read only when its
  text can pay for the whole node: what the text can still keep, less the
  node's own bytes (21 for a date without a link, plus a link inside a
  label) and 4 more, is what the range may encode; its end is first cut to
  its start plus that, the text is encoded up to that end once per text, and
  what that encodes beyond the text bytes the text already paid for as shown
  spans, or the slice when it is longer, is charged to the text and so to
  its row, shown or not. A range that needs more units encoded than that,
  one that splits a character, and one whose cut end lies past the end of
  the message's text, show the date (the value, cut, when it is not a date),
  and the text goes on. A range that starts no further than the text is
  already encoded and ends past what the text can keep (such as `[0,
  u64::MAX]`) is read up to its cut end; when the message's text reaches
  that end and the slice gives text that is not blank, the text is cut in
  its slice and ends with `…`. A message of the server's default size keeps
  its fallbacks at the 16 KiB a body always gets, also a text of three-byte
  characters with several timestamps.

  The other fields of a row, the header, the typing line and the room list
  are bounded where their records are built, besides the 32 KiB:
  - names (a row's author `name` and `username`, the header's and a room
    row's `name`, each name of the typing line, a preview's author, an
    attachment's title or author): one line, without bidi controls, at most
    300 characters, the last of them `…` when cut; a row's `username` is
    `None` when the server's is longer than 255 bytes (the core drops it);
  - a room's topic and each server text in a system message (the new topic,
    a room's new name): one line, at most 1000 characters;
  - ids: a message whose id is longer than 255 bytes is not in `rows` (an
    id cannot be cut, and a row carries it in every publish; the core
    refuses such a record), as a system message the settings hide, also for
    the reading rule (Marking read); a sender's id longer than that is
    dropped by the core, and the row shows the sender by name with an empty
    `Author.user_id`; an id longer than that passed to `message_shown`,
    `SendOptions.quoting`, `retry_send`, `discard` or a message action is
    an unknown id (`MessageGone` for the actions); an
    attachment's `fileId` longer than that names no file record;
  - reactions: at most 50 per row. Which ones are listed: the user's own
    first, then the others by key; the list handed out is sorted by key, so
    the user's own are not first in it. `more_reactions` counts the rest,
    and a reaction whose key is longer than 255 bytes is never listed (it
    counts there);
  - a mention's shown name (with real names on, the user's real name): one
    line of at most 300 characters, as other names;
  - addresses: an integration's own avatar longer than 8 KiB is ignored
    (the user's picture instead); a user name longer than 255 bytes is
    never put into an avatar address: a row's author gets the user id's
    picture, a room-list row and a direct message's header the room's, and
    the account's own records (`Me.avatar_url`, the confirmation's
    `avatar_url`) none (`None`); `RoomRow.room_name` is empty when the
    server's name is longer than 255 bytes (no link can name such a room).

  Work. Building a record does no work of (nodes) × (length of a string): a
  string a member can make long is length-tested or cut before it is
  copied, parsed or hashed, a node reads no more than its text can still
  keep (a timestamp's range fallback: as many UTF-16 units, up to three
  bytes each), a timestamp's range fallback is charged to its text and row
  for what it encodes beyond what the text already paid for, shown or not,
  and what a link's or a picture's label reads is charged to the text and
  row also when it is not shown (a blank label dropped for its target, the
  bidi controls taken out). What is still read whole, or read without its
  row being charged for it, once per publish (each linear in the message's
  own size):
  - the server's parsed tree itself (the protocol crate parses every
    message in full, and the facade checks the tree for unknown nodes);
  - tests whether a value is blank, and the trims around a value, which
    read at most its first 256 KiB at each end (a value whose first
    256 KiB are white space is blank): an uploader's description, a card's
    `pretext`, an image's alt text (`image_alt`, also compared with the
    title), a link's label and target, a timestamp's value, the plain text
    after a left-out quote link;
  - an inline picture's alt text (built whole, then cut);
  - a timestamp's value, parsed as a number of seconds (the protocol
    crate's `TimestampValue::date` reads the white space around a value
    and its leading zeros to their end);
  - a table row's cell node that passes what the text can keep (the
    protocol crate's `plain_text` appends it whole, at most the tree's
    1 MiB, once per text, then it is cut);
  - a direct message's partner for the header: when the room lists no user
    names, the subscription's name is split at its commas, and the
    partner's presence is looked up by the whole name (as the room list
    does);
  - a room's stored name (the core's `display_name` copies it before the
    label is cut);
  - a link preview's page data (the core's `link_preview::preview_data`
    copies the title, description, picture and site it picks before the
    label is cut; the server's own previews keep what they read of a page,
    which stops after the chunk that passes 250 000 bytes, for at most five
    links whose address does not contain the server's `Site_Url`, and a
    member can store their own `urls` through REST `chat.sendMessage` with
    `parseUrls: false`, bounded only by what the server stores for a
    message). Only the first 32 entries of `urls` are looked at, and only
    those whose page data has a title or a description that is not blank
    have their address parsed;
  - the user's own message on its way: its quote lines are looked for in its
    whole text;
  - the room list's previews (the core's `room_list::preview`, Open items).

  Threads. A room's row carries a `thread` summary whose `participants` are
  the first three followers with an id of at most 255 bytes (longer ones
  are skipped, not cut), each with its `/avatar/uid/` address; a `tshow`
  reply's `in_thread` is the parent's first 120 characters on one line,
  read from at most 2,048 characters of its text and made once per version
  of the parent, not per row. A thread handle's `ThreadInfo` has its
  `tmid` (at most 255 bytes: a longer one opens no thread), a `title` of at
  most 120 characters, and its `parent` built as a row of its own, with the
  512 KiB of one row and outside the 4 MiB the replies share. A thread
  list's row (`ThreadListRow`) is built once per version of its parent and
  kept without the message: its id (at most 255 bytes), the author as a
  row's (names of at most 300 characters; the name of the other real-names
  setting is kept beside it, as bounded, and picked at publish), the
  preview (a text of at most 400 characters read from at most 6,400 of the
  parent's text, other kinds the core's 120-character line), two followers
  (ids of at most 255 bytes, with their avatar addresses) and numbers: at
  most about 15 KiB, most of it an integration's avatar address of up to
  8 KiB. A list holds at most 500 rows, so a publish of a list copies at
  most about 7.5 MiB; it is made only when the list changed (a page, a
  parent's new copy, a follow, the unread marks, the real-names setting),
  and its unread marks come from one pass over the subscription's unread
  thread lists (at most 1,000 entries each) per room.
- `load_older()`: `true` once a page is loaded and published (pages that
  show nothing, such as thread replies, are skipped); `false` at the start
  of the room or while a page loads. A failure is returned and shown as
  `history_error`; calling again retries.
- `send(text, options)` sends as the desktop's composer does
  (`rustket_core::compose`, which the desktop's composer uses too) and
  returns the message id at once; the row is `Sending` in the timeline
  published before it returns, then `Sent` or `Failed { error }` under the
  same id. The text is trimmed and an unclosed code block closed. A text
  the desktop takes for a slash command (`/name …` after trimming) is never
  posted: `Refused { CommandNotSent }`, keep the text in the field (this
  version runs no commands; `//text`, `\/text` and a `/` after another line
  are plain text and go out as typed). `SendOptions.quoting` (ids of sent
  messages this room shows; duplicates count once) makes a quote reply: one
  `[ ](permalink)` line per quoted message goes before the text, the
  permalink built as the desktop builds it (`Site_Url` when it is an
  `http(s)` address, else the account's address; `channel/<name>`,
  `group/<name>`, `direct/<rid>`, `live/<rid>`), and the server turns it
  into a `Quote` attachment. The pending row shows the text without the link
  lines. The limit is checked on the whole text that goes out. Refused:
  `InvalidArgument` (empty, or a quoted id that is not a sent message shown
  in this room), `Refused { CommandNotSent }` (also with quotes),
  `Refused { RoomNotWritable }` (the room does not accept the user's
  messages: the header says why), `EncryptionRequired`,
  `MessageTooLong { max }` (UTF-16 units: the server's limit, or 349,525
  for a text over 1 MiB of UTF-8, which the core would cut). Not done
  here, unlike the desktop: running commands, mention groups, the
  confirmation before `@all`/`@here`. Sends use the account's REST client,
  not the session: they go out while the session reconnects or the app is
  suspended, and settle after the room is closed. `retry_send(id)` sends a
  `Failed` message again under the same id with the same whole text (the
  room checks apply first); `discard(id)` removes a `Failed` or `Sending`
  row (one on its way may still arrive).
- Acting on a message: `message_actions(id)` lists what the user may do
  with row `id` now, as `MessageAction` in menu order: `React`, `Quote`,
  `Reactions` (who reacted), `CopyLink`, `Edit`, `Delete`. A screen shows
  the list in the message's menu (long press) and nothing else; it asks
  again each time the menu opens, since the answer follows permissions,
  settings, the time limits and the room's state at the time of the call
  (the desktop's rules, `rustket_core::actions`, which the desktop's menu
  uses too; the facade drops the desktop's other entries). The list is
  empty for a row that takes no action (`Sending`, `Failed`, `ephemeral`, a
  system message, a removed one); `Refused { MessageGone }` when no row of
  the timeline has that id. `Edit` is not listed for a message the core
  kept only part of (its text over 1 MiB, a cut caption or a pruned
  payload): saving the kept part would replace the original. `text_cut`
  alone does not hide Edit: a text only the row cut is edited from its
  whole source where the checks below allow it. Each call below checks the
  message again when it is made, with the same check the list makes, so a
  menu left open can still be refused (with the kind that says why).
  Stricter than the
  desktop: `Quote` and `Edit` only where `send` would send (not in an
  encrypted room: the desktop edits there where unencrypted messages are
  allowed; `Quote` and `CopyLink` only where a link can be made), `Edit`
  only of a source the server's limit allows (the list reads no text: it
  counts the UTF-16 units of a source only when its length in bytes lies
  between the limit and three times the limit). An
  end-to-end encrypted message (`MessageBody::Encrypted`) lists at most
  `React`, `Reactions` and `Delete`; its link is not offered, as on the
  desktop.
  - `react(id, reaction, on)` sets (`on = true`) or removes the user's
    reaction. `reaction` is a key of the message's reactions
    (`ReactionStub.key`, `ReactionUsers.key`, passed back unchanged, also
    one behind "+N", reached through `who_reacted`), a Unicode emoji from
    the host's picker (`👍`, sent as the server's picker sends it:
    `:thumbsup:`) or the name of one of the server's emoji (`thumbsup`,
    `:party_parrot:`). The server refuses a key it does not know as an
    emoji, also to remove it (a deleted custom emoji, or a key a member
    stored with their message through REST, which can also show `mine` for
    a user who never reacted): `Refused { NotAllowed }`. It is idempotent:
    the server is asked with `shouldReact`, and setting a reaction the user
    has, or removing one they have not, changes nothing. The call answers
    once the server took it, with the timeline already published that
    shows the server's record read back after it (`chat.getMessage`; when
    that read fails, the facade applies the change to its copy and the
    stream's record replaces it). Why: the server answers only "done", and
    waiting for the stream would make the answer depend on the session (a
    hidden room, a lost stream, a reconnect); the read-back also holds when
    another device changed the reactions meanwhile. Meanwhile the chip
    keeps its state; a host may show it busy until the call answers.
    Refused, with nothing sent: `UnknownEmoji` (anything else),
    `NotAllowed` (a system message), `RoomNotWritable` (the room takes no
    reactions from the user: muted, read-only without "react when read
    only"), and `NotSent`/`MessageGone`.
  - `edit_source(id)` gives the text for the edit field: the text an edit
    replaces, as the server and the web take it: a file's caption (the
    first attachment's `description`) when the message has one, otherwise
    its `msg`, a quote reply's `[ ](link)` lines included (the desktop's
    edit field shows them too; the user may keep or remove them), after
    the check `Edit` is listed by: `Encrypted` for an
    encrypted message, `NotAllowed` without the permission (moderators may
    edit other people's messages where `edit-message` allows it),
    `MessageLocked` past the time limit, `RoomNotWritable`,
    `EncryptionRequired` in an encrypted room, `MessageTooLong { max }`
    for a source longer than the server's limit (or 256 KiB: then `max` is
    the smaller of the two), `NotAllowed` for a message the core kept only
    part of (as `edit` too), and `NotSent`/`MessageGone`. A message whose
    source is empty (a file without a caption, a message with only a
    client-made `md`) gives an empty field: an editor shows it empty; any
    text saved replaces what the row shows (the server parses it again, a
    client-made `md` is replaced); an empty one is `InvalidArgument`
    (offer delete).
  - `edit(id, text)` saves the text with the rules of `send`: trimmed, an
    unclosed code block closed, the limit checked. An empty text is
    `InvalidArgument` (offer to delete the message instead); an unchanged
    one (equal to the trimmed source) answers `Ok` at once with nothing
    sent; a slash command, also as the first line after a quote reply's
    links (blank lines between them included), is
    `Refused { CommandNotSent }` and never posted (the desktop posts it as
    the new text). Otherwise the call answers once the server
    saved it, with the edited row (`edited`) already in the timeline. A
    newer edit made elsewhere meanwhile is overwritten, as on the desktop.
  - `delete_message(id)` deletes the message (ask the user first): the
    call answers once the server deleted it, with the timeline already
    published that shows the row gone, or showing `MessageBody::Removed`
    where the server keeps a mark (its "show deleted" setting, and always
    for a thread parent), as the facade reads back from the server (a
    record read back without the server's `rm` mark is a read that raced
    the delete: the row goes).
    Refused: `NotAllowed` (no permission; a delete past the time limit is
    also `NotAllowed` when the server refuses it, `MessageLocked` when the
    facade knows it first), `RoomNotWritable` (read-only room),
    `NotSent`/`MessageGone`.
  - `message_link(id)` gives the message's link as the desktop copies it
    (the quote reply's permalink: `{Site_Url}/channel|group|direct|live/
    {name or id}?msg={id}`); the host puts it on the clipboard. A room
    name longer than 255 bytes is replaced by the room's id (the server
    resolves either); `NotAllowed` when no link can be made (a room id
    longer than 255 bytes, a link longer than 8 KiB), `Encrypted` for an
    encrypted message, `NotSent`/`MessageGone`.
  - `who_reacted(id)` gives `WhoReacted`: the reactions, the most given
    first (then by key), each with its `key`, `emoji`/`image_url` (as
    `ReactionStub`), `count`, `mine` and its first users (`Reactor`:
    `username`, `name` as the room shows names, `avatar_url`), for a
    dialog. Bounded: at most 50 reactions (`more_reactions` counts the
    rest, and reactions whose key is longer than 255 bytes), at most 50
    users each (`more_users` counts the rest, and user names longer than
    255 bytes); at most 200 user names of a reaction are looked at, and
    what the keys and names read is charged to 256 KiB, past which the
    rest is counted. The reactions behind a row's "+N" are included, as
    far as the bounds go. Empty for a message without reactions; a system
    message, whose row shows no reactions and whose list has no
    `Reactions`, still answers with any the server stored for it;
    `NotSent`/`MessageGone` as above.
  `Quote` is `send` with `SendOptions.quoting` (above). Copying the text is
  the host's (the row's text is in the snapshot). Reply in thread, forward,
  pin, star, follow, reminders, report and the other entries of the
  desktop's menu come in later slices.
- `set_visible(visible)`: the room is on screen with the app in the
  foreground; handles start hidden. Becoming visible moves the unread
  divider to what arrived while the room was hidden. A hidden room is never
  marked by itself. When a visible room is marked read depends on the rule,
  the shared config's `ui.mark_read_on_open` (the desktop's "mark read on
  open", off by default), read with `Rustket.mark_read_on_open()` and
  saved with `set_mark_read_on_open(on)` (for every account and open room
  at once; ignored before `start`):
  - On (rule A, "when the room is on screen"): the facade has no viewport,
    so a visible room counts as seen: it is marked read as messages arrive,
    after a reconnect when it is unread, and when it becomes visible if it
    was unread when its handle was opened or is unread now.
  - Off (rule B, "when the first unread was seen", the desktop's default):
    the same, but only once the room's first unread message was on screen,
    or the view passed over it, since the room last became visible. The
    first unread message is the oldest shown message from someone else
    after the last seen time (or after what a read mark sent from here
    covered, until the server's new last seen time arrives; a "mark
    unread" elsewhere moves it back to that message): the timeline's
    `first_unread_id` names it once it is loaded. The host reports each row
    as it becomes visible with `message_shown(message_id)` through a visible
    handle; the facade keeps the oldest and the newest row reported in the
    current viewing, and the first unread counts as seen when it lies
    between them, its own row included. So a list that opens at the bottom
    (Compose `reverseLayout`, a SwiftUI list scrolled to its end) and shows
    the newest rows leaves a room with more unread messages than one screen
    unread until the user scrolls up to the first one; a fast scroll that
    skips its row but reports rows on both sides of it counts. This is the
    desktop's rule: it keeps such a room unread until the first unread row
    has been in view. Unlike the desktop, which marks only while the view is
    at the bottom, the facade has no viewport: a list that opens at the
    divider, or jumps to it, is marked as soon as the first unread row is
    reported, the rows below the first screen included.

    The range starts over whenever it could bracket a first unread it
    never showed: when the room becomes visible again (reports of hidden
    handles never count), when the first unread moves to a message newer
    than every report (the room was read, here or elsewhere, and something
    new arrived, or the server moved the last seen time past the reports),
    across a suspension and a reconnect (rows on screen then count again
    only once reported again; those reported after a resume count with
    later ones), when a sync fills in a message at or below the newest
    report or replaces the timeline (rows reported after a reconnect,
    before its resync ended, may bracket messages that were missing then),
    and for a room opened again. The end of a sync that brings nothing at
    or below the newest report keeps it, and so do a first unread loaded by
    `load_older` and a newer one within the range because the first was
    deleted or hidden. A first unread the range covered is noted
    as seen (at the report, and when a read mark goes out) and stays seen
    across such a restart while it is the first unread (as the desktop's
    `seen_first_unread`), so a mark that failed offline, also one in flight
    across the restart, is tried again at the next change, the reconnect or
    the next show. Unlike the desktop, it is forgotten once the server's
    last seen time reaches it: a "mark unread" made elsewhere from that
    message waits for its row again. That needs the server's last seen
    time after the mark to reach the facade: if the subscription change of
    the mark is lost (a suspension or a reconnect right after it) and the
    next one already carries a "mark unread", the room can be marked
    without that row.

    A visible room whose subscription says unread (a count, or the alert
    without unread threads), with a last seen time and no `mark_read` since
    it, follows this table (`account/reading.rs` holds the same):

    | | When | Rule B |
    |---|---|---|
    | (a) | a catch-up that can still bring rows into the timeline is outstanding | waits |
    | (b) | unread messages may be older than the loaded page | waits; the host pages back |
    | (c) | a message from someone else newer than the last seen time is loaded and shown | the oldest such row is the first unread: marked once it lies in the range |
    | (d) | such messages are loaded, none is shown | marked, as under rule A |
    | (e) | no loaded row explains the unread state | waits three seconds, then asks the server: (c), (d) or marked |

    (a) A catch-up starts at a lost connection, a degraded stream, a
    resync, a new session and a suspension (a room opened meanwhile catches
    up too), and ends when a sync that started after it was applied (the
    full load counts for every room). Until then the timeline may lack
    messages that came during the gap, and a live message after it would
    otherwise be taken for the first unread. Rows reported meanwhile still
    count (unless the sync filled in messages among them, see above). An
    open room whose message sync failed, or whose first page was asked for
    before the sync started and that the sync could not cover, loads its
    timeline again, and waits under (b) until that page arrived.

    (b) As on the desktop, the host pages back with `load_older` as the
    user scrolls up while `reading` is `OlderMessages` (a page too many is
    harmless), and the range is judged once the first unread is loaded
    (rows reported before count with those reported after).

    (c) and (d): rows the timeline does not show (thread replies, hidden
    system messages, a deleted message) are never the first unread: the
    first shown unread row after them is, and when there is none the room
    is marked, as on the desktop: no room stays unread for rows the user
    cannot see. A room without a last seen time (nobody of this account has
    read it yet, such as a group just created by someone else) waits for
    nothing either.

    (e) The facade cannot tell whether the message is still on its way
    (Rocket.Chat sends the subscription change of a new message before the
    message itself, which it broadcasts after the URL preview parser) or
    there is nothing to load (the message was deleted, also before this
    client loaded it; the alert has another cause, such as the user's own
    rename of the room, a deleted thread reply or an unfollowed thread). It
    first waits three seconds from when the room saw this unread state
    unexplained while it could ask: the message normally arrives meanwhile
    and (c) or (d) takes over, so a visible room the user reads along asks
    nothing per message. One such wait runs per room; a new unread state
    restarts it, and it is dropped when the room is hidden, closed or
    signed out, at a catch-up after a reconnect or a suspension, or when
    the state is explained. When it ends with
    the state still current and unexplained, the room asks the server: its
    messages since the last seen time (`chat.syncMessages`, as a resync
    fetches them), asked after this unread state was seen, so that the
    message that caused it is in the answer unless it is gone. If the
    answer brings it, the table is read again with it loaded: usually (c),
    whose row has to be reported. If nothing explains the state, it counts
    as explained and the room is marked, as the desktop marks it (a
    decision: no row is left for the user to see): at once if the room can
    be marked then, otherwise at the next occasion while the subscription
    is still in that state (shown again, the end of a catch-up, its page
    loaded again, a later change). A failed question leaves the room
    waiting; it is asked again, after a new wait, at the next sync,
    reconnect or show, never in a loop. One question runs per open room at
    a time, none while (a) or (b) holds or a mark sent from here is on its
    way. The unread state is the last seen time, the count and the alert: a
    later one needs its own answer, while a subscription change that leaves
    them as they were (a favourite, notification preferences) asks nothing
    new.

    Once the first unread was seen, the room is marked as under rule A,
    and while it stays visible each new message is marked once its row is
    reported in turn (the desktop marks it once its row is on screen while
    the view is at the bottom). A report only marks when it ends the wait:
    a mark that failed is tried again at the next change or reconnect, as
    under rule A. Switching to rule A marks a visible room that waited;
    switching to rule B makes new messages wait.

    The timeline snapshot says what the room waits for, as this table sees
    it now (`TimelineSnapshot.reading`, `RoomReading`): `FirstUnread` (c),
    `OlderMessages` (b), `CatchingUp` (a), `AskingServer` (e, while the room
    waits for the message or the server's answer; also when the unread state
    changed after a mark sent from here before that mark's last seen time
    arrived, such as a "mark unread" elsewhere: nothing is asked then, the
    room waits for the next change or `mark_read`), or `NotWaiting` (read,
    or marked as soon as it is visible and a mark can go out; also under
    rule A, after `mark_read` until the last seen time changes, while a mark
    sent from here is on its way and the unread state is the one it was sent
    at, for a room unread only by its threads and for a room without a last
    seen time). `first_unread_id` is the row the
    table takes for the first unread when it is loaded and shown (and no
    unread message may be older than the page): it follows marks and new
    messages at once, unlike `unread_divider_id`. Both are part of the
    timeline and published with it, also for a hidden handle.

    The desktop shows its unread bar under (b), and under (c) while the
    first unread is above the view; it shows none under (e), none while the
    room's first page loads, and none while the first unread is below the
    view (its "jump to latest" counts it); it has no catch-up state: during
    (a) its bar stays as (b) and (c) say. A host's bar shows while the room
    is visible and `reading` is `OlderMessages`, or `FirstUnread` while the
    row of `first_unread_id` is neither on screen (the facade's `NotWaiting`
    follows its report one round trip later) nor below the rows on screen (a
    list scrolled up when new messages arrive: the host's way to the newest
    rows counts them instead); and never while the first page loads,
    `loading_before` and not `first_page_loaded` (the desktop's
    `loading_before && !loaded`: the facade says `OlderMessages` until that
    page is in, also for a room whose unread rows will all be on screen, and
    a live message or the user's own send during the load gives the room
    rows before it is loaded). After a failed first page (`history_error`,
    not loading) the bar shows, as on the desktop.
    Under `CatchingUp` and `AskingServer`, short waits as a rule (a catch-up
    ends once the reconnect's resync is in; a message's subscription change
    comes before the message), a bar that is not on screen yet shows only
    after a moment, so that a message that arrives does not flash it (the
    Android app waits a second under `CatchingUp` and four under
    `AskingServer`, past the three seconds before the facade asks, so that a
    message deleted before it arrived shows no bar); a bar already on screen
    stays (every lost connection and reconnect makes a room catch up). The
    bar always offers "mark read" (`mark_read`, below, which never waits).
    With a `first_unread_id`, or under `OlderMessages`, it can also offer
    "jump to first unread" (scroll to `first_unread_id`, paging back with
    `load_older` while the state is `OlderMessages`). The bar's count can
    come from the room list's `Indicator.count` (in channels and groups the
    server's default counts only mentions). A room unread only by its
    threads shows no bar (it waits for nothing): `mark_read(true)` clears
    its threads.

  `message_shown` is cheap, idempotent and safe for any id (one no longer
  in the timeline, a pending row or a hidden handle's report changes
  nothing): call it for every row as it becomes visible, in any order
  (Compose: the list's visible items, e.g. from
  `LazyListState.layoutInfo`; SwiftUI: `onAppear`), and again for the rows
  on screen right after `set_visible(true)`.
  `mark_read(include_threads)` marks now under either rule (under rule B
  the room then waits for nothing until its last seen time changes, also
  when the call fails: the bar goes, the room stays unread on the server
  and is marked by itself, while visible, at the next change or reconnect,
  as the desktop does); one request runs per room at a time, a call
  meanwhile waits for the next one.
- Avatar and custom-emoji URLs in snapshots are same-origin and
  carry no credentials. Load them with `Account.fetch_asset(url)`: this
  server's file and image routes only (`InvalidArgument` otherwise), the
  `rc_uid`, `rc_token`, `rc_rid` and `rc_room_type` parameters removed, at
  most 8 MiB (`Unsupported` above), 120 s in all (`Timeout`), `NotSignedIn`
  when signed out. The credentials are added in Rust and never reach the
  host. `Asset.content_type` comes without parameters and in lower case, so
  compare it exactly (`image/svg+xml`); it is absent when the server's value
  is invalid or longer than 127 bytes, and absent means unknown: decode only
  with a raster decoder that cannot render SVG, or show the file card. An
  empty avatar address (a room id longer than 255 bytes) is no picture: show
  the placeholder.
- Threads: `Account.open_thread(rid, message_id, observer)` returns a
  `Room` handle on the thread of `message_id` (the parent's id or a reply's:
  a reply opens its parent's thread). `Room.tmid()` is the thread's id
  (`None` on a room handle); `rid()` is the room's. The same list code shows
  it, with these differences: `rows` are the replies, oldest first, without
  the parent; `TimelineSnapshot.thread` (`ThreadInfo`, `None` on a room
  handle) carries the parent (draw it above the oldest reply, with the
  paging row between them while `has_more_before`), `parent_error`, the
  title, the reply count, the bell's state (`following`; `Unknown` when
  the core cut the thread's followers and the user is not in what it kept:
  draw the bell in neither state) and
  `also_send_default`; `unread_divider_id` and
  `first_unread_id` are `None` and `reading` is `NotWaiting` (no unread
  divider, no unread bar); `header` is the room's (its `unread_threads`
  holds the room's first 50 unread threads: `contains(tmid)` tells that
  this thread is one of them; an unread thread past the fiftieth is not in
  it); `typing` is the
  thread's typing line; `draft()` / `set_draft` are the thread's own draft.
  The thread's first snapshot is published before the call returns, and the
  first page (50 replies) follows; `load_older` pages back (and retries a
  failed parent). An id the facade holds (a row of an open room or thread)
  answers at once; another costs one `chat.getMessage` first (rate-limited
  by the server: 10 per 60 s), and a reply whose parent is not held a second
  one after the answer (the snapshot shows `parent: None` meanwhile; a
  parent of a system type the room hides stays `None` with no
  `parent_error`: show no spinner for it).
  Kotlin's cancellation leaves nothing open; Swift ignores
  `Task.cancel()`: a host that gave up calls `detach()` on the result. The
  room is watched while a thread of it is open, also with no room handle.
  `send` on a thread handle posts a reply; `SendOptions.also_to_room` also
  shows it in the room. `retry_send` and `discard` of a failed reply work
  from either handle. The message actions work on replies and on the
  parent (`ReplyInThread` is not offered on the parent inside its own
  thread). Refusals of the open: `NotSignedIn`, `UnknownRoom`,
  `Refused { ThreadsOff }`, `Refused { NotAllowed }` (omnichannel rooms or
  the server), `Refused { MessageGone }` (no such message here, an id or a
  `tmid` longer than 255 bytes), `Refused { NotSent }`, `Refused { Other }`,
  and the transport errors of the fetch (`RateLimited`, `Network`,
  `Timeout`, `Server`). `send`, `retry_send` and `load_older` on a thread
  handle with threads off are `Refused { ThreadsOff }`. A send is
  `Refused { MessageGone }` while the parent was deleted without replies
  (it left the room's rows) and nothing has shown since that it exists; the
  server's answer then either brings it back or ends the thread with
  `ThreadGone`. A parent removed with its replies kept (`Removed`, "Thread
  removed") still takes replies: keep the composer.
  The account ends a thread handle with `on_closed(ThreadGone)` when the
  server says the parent no longer exists (a parent of another room
  counts); a deleted parent alone does not end it (the parent row reads
  `Removed`, the title "Thread removed"). A failed parent fetch (a proxy's
  page, a 401, a rate limit) is `parent_error` and keeps the thread; the
  room's end ends its threads with `Gone`, a sign-out with `SignedOut`.
- A thread is marked read by the facade (`chat.readThread`) once its
  newest reply was on screen. Report a thread's rows as a room's: show the
  handle with `set_visible(true)` while the thread's screen is on screen
  (`false` when it leaves) and call `message_shown(id)` for each row laid
  out on screen, the parent included. The facade marks the thread when the
  room's subscription lists it as unread (its `tunread`, `tunreadUser` or
  `tunreadGroup`; `header.unread_threads` shows the first 50 of
  `tunread`), a handle of it is visible, its first page is loaded, the room
  is not catching up (after a reconnect or a resume, until its sync is
  applied), its newest reply the server sent (the parent when it has none)
  was reported in this viewing, and every reply the server announced is
  accounted for. Rocket.Chat lists a thread and moves the subscription's
  `lr` and the parent's `tlm` before it sends the reply, and sends a reply
  with links only after it fetched their previews (up to 10 s a link), so
  a later reply can arrive first. So a reply the facade holds never stands
  for one the server announced: after each reply announced to the user in
  a thread that is on screen and unread, the facade reads the thread's
  newest replies once before it marks (a question, one
  `chat.getThreadMessages`): at once when a newer reply from someone else
  has arrived, after 3 s otherwise, and never sooner than 3 s after the
  previous question's answer, so at most one question per thread per 3 s
  (the thread's pages are not counted). Opening an unread thread costs
  nothing more: its first page is that read. A reply a question's answer
  brings in below the newest row already reported (the one the preview
  held back) must be laid out and reported too before the thread is marked
  in this viewing; a new viewing no longer waits for it. Nothing else below
  the newest report is waited for: not what the thread's first page or a
  reconnect's sync brings in there (when a live reply was reported while
  that page or sync was on its way), nor a reply that arrives live there
  (lay them out as they come). A viewing starts over when the thread is
  shown again (no handle of it was visible), at a reconnect, a suspension
  and a reload of the thread: what was reported before counts no more, so
  report the rows on screen again. After a reconnect do it when the
  account's `sync` is `Idle` again (the viewing starts over when the
  catch-up starts, and a thread whose content did not change publishes no
  snapshot to wait for), besides after the next snapshot, as for a room.
  Reports of a hidden handle, of a pending, failed or ephemeral row and of
  an unknown id count nothing. Both reading rules (`mark_read_on_open`)
  read threads this way: a thread opened at an older reply stays unread
  until its newest reply is on screen (so while a host scrolls to a focused
  reply it reports no row, Changes for hosts item 5). A visible thread
  never makes its room visible and never marks the room's messages;
  marking a room's last unread thread clears the room's alert on the server
  (as on the desktop and the web). `mark_read(_)` on a thread handle marks
  the thread now, without waiting for the rule (the flag is ignored): one
  `chat.readThread` per thread at a time, the rule's and the calls' (a call
  while one runs waits for it and sends its own afterwards), answered when
  the server did. `mark_read` on a thread is `Ok` without a request when
  the room has no subscription, and `NotConnected` while the account has no
  connection. A failed automatic mark is tried again at a newer reply, when
  the thread is shown again and at a reconnect or the end of a sync, never
  at once. While a thread screen covers the room's screen, the room handle
  is not on screen: call `set_visible(false)` on it (and `true` again when
  the room's screen is back). A visible room handle keeps the room's
  reading rule running, and its new messages are marked read.
- Following: `Room.follow_thread(message_id, follow)` follows or unfollows
  the thread of `message_id` (a parent's id or a reply's, on a room or a
  thread handle; on a thread handle also the thread's own id while its
  parent is not loaded) with one `chat.followMessage` or
  `chat.unfollowMessage`, and answers once the server took it and every
  copy the facade holds shows it: the room's parent row, the thread's
  `ThreadInfo.following` and every open thread list's row (the server's
  own change, the user's id added to or taken out of the followers; no
  read-back). A parent whose followers the core cut (`Unknown`): a follow
  adds the user to what it kept (`Following`), an unfollow leaves it
  `Unknown`. Refusals: `NotSignedIn`, `UnknownRoom`, `Refused { ThreadsOff }`,
  `Refused { NotAllowed }` (omnichannel rooms, a system message, the
  server), `Refused { MessageGone }` (no such message here, a removed
  parent, an id or a `tmid` longer than 255 bytes), `Refused { NotSent }`,
  `NotConnected`, and the transport errors of the request (`RateLimited`,
  `Network`, `Timeout`, `Server`). The message actions list `Follow` or
  `Unfollow` by the thread's state.
- Thread lists: `Room.thread_list(filter, text, observer)` (`ThreadFilter`
  `All`, `Following` or `Unread`; `text` searches the parents' text, an
  empty one lists all; trimmed, over 1,000 characters `InvalidArgument`)
  returns a `ThreadList` of the room's threads, newest reply first, as
  `chat.getThreadsList` pages them (25 a page). Its first snapshot
  (`loading`, no rows) is published before the call returns and goes to
  `ThreadListObserver.on_threads`; the first page follows. `load_more()`
  asks for the next page and answers `true` once that page was read and
  published; it may have added no row (every thread of it left out or
  already listed), so a host that wants more rows calls again while
  `has_more`. It answers `false` without a request while a page is on its
  way or when the list is complete (`has_more` false, also at 500 rows),
  and `Refused { ThreadsOff }` without a request once the server turned
  threads off. A failed page is `error` (an `ErrorInfo`, never the server's
  text), the call answers that error, and `load_more` tries the page again
  (`NotConnected` while the account has no connection). `snapshot()` returns the last snapshot. Rows (`ThreadListRow`):
  the parent's id, author, time and preview (`RoomPreview`, up to 400
  characters, never with "you:" or the author), `replies`,
  `last_reply_ms`, the first two followers (`Participant`), `follower_count`,
  `following` and the unread mark (`unread`, from the room's subscription,
  as `ThreadSummary.unread`). Rows change while the list is open (a new
  reply, a follow, the subscription's unread threads) but are never added
  or reordered: a new search or filter is a new list. A list keeps its
  room watched (also with no room handle) and never makes it visible or
  marks it. `ThreadList.follow_thread(tmid, follow)` works as
  `Room.follow_thread` for an id the list shows (`MessageGone` for any
  other); a row of a removed parent is followed as any other (its thread
  keeps its replies), where a room or thread handle refuses a parent it
  holds as removed. A row opens with `Account.open_thread(rid, row.id)`,
  with no request before the answer while the list is open: detach the list
  only after `open_thread` has returned (or keep it open under the thread's
  screen); an open after the list was detached spends one `chat.getMessage`
  before it answers when no open room or thread holds the parent. A row
  follows a new name of its author only with the parent's next change (as
  the desktop's list). A list ends as a handle does (`detach()`,
  `on_closed(Gone)`, `on_closed(SignedOut)`); its calls then answer
  `UnknownRoom` (`load_more`, `follow_thread`), `detach` does nothing. Refusals of
  `thread_list`: `NotSignedIn`, `UnknownRoom`, `Refused { ThreadsOff }`,
  `Refused { NotAllowed }` (omnichannel rooms), `InvalidArgument`.
- Ending a handle: `detach()` (idempotent). No callback starts afterwards
  (one already running may finish), and the last handle of a room releases
  its server-side subscriptions;
  later calls answer `UnknownRoom` or do nothing. Kotlin's generated
  `close()` (or `use {}`) releases the object, which detaches it once no call
  on it is in flight: call `detach()` when callbacks must stop at once. In
  Swift always call `detach()`: an observer that refers to its `Room` keeps
  both alive. The account ends a handle with `on_closed(Gone)` (the room was
  deleted or the user left) or `on_closed(SignedOut)` (signed out, the
  server ended the session, or signed in again), its last call, at most
  once; not when the `Rustket` goes or the account fails.

#### Refusals

`FfiError::Refused { refusal }` (inside records `ErrorKind::Refused`): the
server or one of the facade's rules refused an action and nothing was done.
It carries no text: the server's sentence can repeat what the user typed (a
room name, a command's parameters), so the facade passes none, and a screen
puts its own sentence to the kind. Later versions add kinds; the bindings
come with the library, so a new kind breaks an exhaustive `when`/`switch`
when the host updates: give each its own sentence, with no `else` branch
that would hide one. `Refusal`, with the sentence each wants:

| Kind | When | Sentence |
|---|---|---|
| `NotAllowed` | a permission is missing or a server rule forbids it: `error-not-allowed`, `error-action-not-allowed`, `error-not-authorized`, `[error-unauthorized]`, an HTTP 403, an HTTP 401 that is not about the session | "You are not allowed to do this here." |
| `MessageLocked` | the edit time limit passed (`error-message-editing-blocked`); a delete past it is answered as `NotAllowed` (the server does not tell them apart) | "This message can no longer be changed." |
| `RoomNotWritable` | the room does not take the user's messages: refused by the facade from the room's state (also when the user is not a member), or by the server (read-only, archived, muted, blocked; the server answers a send of a non-member with `error-not-allowed`, which is `NotAllowed`) | the header's `send` reason, else "You cannot write in this room." |
| `CommandNotSent` | the text is a slash command (`send`, `retry_send`, `edit`) | "Commands cannot be sent from this app yet." (keep the text) |
| `MessageGone` | the message is not a row of this room (deleted meanwhile, never loaded, an id of another room), or the server no longer has it (`error-message-not-found`, `error-invalid-message`, "No message found") | "This message no longer exists." (refresh the menu) |
| `NotSent` | the message is not on the server yet: `Sending`, `Failed`, or `ephemeral` | "This message has not been sent." (offer retry or discard for a failed one) |
| `Encrypted` | the message is end-to-end encrypted and this version does not edit it or give its link | "Not available for encrypted messages." |
| `ThreadsOff` | threads are turned off on the server (`Threads_enabled`): `open_thread`, a reply, a thread page, `follow_thread`, `thread_list` | "Threads are turned off on this server." |
| `UnknownEmoji` | `react` with a reaction that is neither a key of the message nor an emoji of the server | "This emoji is not available on this server." |
| `Other` | any other refusal of the server (a code without a kind of its own) | "The server refused this." |

Where it applies: the errors of a send (`Delivery::Failed`), of a history
page (`history_error`, `load_older`), of `mark_read` and of the message
actions (`FfiError::of_action` in `error.rs`). An answer of the server with an error
body and a 4xx status there is `Refused`, never `Server` with its text, and
so is a 4xx answer that is not Rocket.Chat's (a proxy's or a firewall's
page, which may quote the request: `Refused { Other }`); a 5xx is `Server`
with a fixed reason naming the status. A DDP method error is `Refused` by
its code too (none of these actions uses DDP today). The log lines of
these failures name only the error's kind. A 401 is told apart
where its body tells it: "You must be logged in" (the session is gone) stays
`Unauthorized { Other }`; a 401 with another JSON error (`API.v1.unauthorized()`,
which Rocket.Chat answers for a missing permission, e.g. `rooms.hide` of a
room the user cannot see) is `Refused { NotAllowed }`. It cannot be told for
a 401 whose body is not JSON (a proxy's: stays as before) and for every
login call (a 401 there is always about the credentials; the login path
keeps its mapping). Errors that already say what they mean
(`EncryptionRequired`, `MessageTooLong`, `RateLimited`, the transport
errors) stay as they are.

#### Changes for hosts in the message slice (F1)

What a host adapts to after the slice that changed the message records and
the send call (the Android app on its branch is adapted in a slice of its
own):

1. `Room.send_text(text)` is gone: `Room.send(text, options)` with
   `SendOptions { quoting }` (`quoting` defaults to empty: Kotlin
   `send(text, SendOptions())`, Swift `send(text:options: SendOptions())`).
2. `FfiError` and `ErrorKind` have a new variant `Refused { refusal }`, with
   the new enum `Refusal` (`NotAllowed`, `MessageLocked`, `RoomNotWritable`,
   `CommandNotSent`, `Other`): exhaustive `when`/`switch` need a branch.
3. `send` and `retry_send` in a room that does not accept the user's
   messages: `Refused { RoomNotWritable }`, was `InvalidArgument` with a
   reason.
4. A slash command (`/leave`, also after leading white space or with quotes)
   is `Refused { CommandNotSent }` and not sent; it was posted as a message.
   `send` with a quoted id that is not a sent message shown in the room is
   `InvalidArgument`.
5. The text that goes out has an unclosed code block closed (it went out as
   typed), and the length limit counts that and the quote links.
6. A server's refusal of a send (`Delivery::Failed.error`), of a history
   page (`history_error` and the `load_older` error) and of `mark_read`: an
   error answer with a 4xx status is `Refused { refusal }` without a
   `reason` (was `Server` with the server's text), and so is a DDP method
   error (by its code); a 4xx answer whose body is not Rocket.Chat's is
   `Refused { Other }` (was `Internal` with the body's start, or
   `NotRocketChat` for a 404); a 5xx is `Server` with the reason "the
   server failed (HTTP <status>)" (was the server's text, or `Internal` with
   the body's start); a 401 with a JSON error that is not "You must be
   logged in" is `Refused { NotAllowed }` (was `Unauthorized {
   InvalidCredentials }` or `{ Other }`). A failed send without a record of
   its own shows `Internal` with the reason "sending failed", a failed
   history page without one "loading the page failed" (both were the
   server's text). The login calls are unchanged.
7. `MessageRow.attachments` is `Vec<Attachment>` (`depth`, `content:
   AttachmentContent`, with `FileMedia`); `AttachmentStub` is gone. A
   message with only a `file`/`files` record and no attachments has none
   (it had one stub per file). A caption or a quote's text without an `md`
   tree is parsed markdown, not raw text (`**bold**` arrives bold). A
   message's text and attachments are bounded in size (Rooms, Sizes of a
   row): a text past the bound ends with a `…` span, which the host draws
   as text (it may tell the user that the message was cut). Labels are
   never empty strings (`None`); `Quote.author` may be empty. In the
   Android app the attachment chips go: `MessageRow.kt` (`AttachmentChip(a.kind,
   a.title)` and its definition), `Timeline.kt` (`RowTexts.attachment`,
   `RowTexts.kindName`) and `RoomTimelineTest.kt` (their asserts).
8. `ReactionStub` has `key` (the server's key, pass it back unchanged) and
   `image_url` (a custom emoji's picture).
9. `MessageRow.ephemeral`, `RoomHeader.can_react` and
   `TimelineSnapshot.first_page_loaded` are new; the unread bar's "first page
   loads" rule reads `loading_before && !first_page_loaded` instead of
   `rows` empty and `loading_before`. Every other guess at the first page
   goes too (in the Android app: `RoomSession.kt` waiting for
   `!loadingBefore`, `RoomScreen.kt` checking `messages == 0 &&
   loadingBefore`, `Reading.kt`'s bar rule). The records that gained fields
   (`MessageRow`, `ReactionStub`, `RoomHeader`, `TimelineSnapshot`) break
   code that builds them positionally: previews, fakes and test doubles (in
   the Android app `RoomFixtures.kt`: `MessageRow`, `RoomHeader`,
   `TimelineSnapshot`). `LiveFlowTest.kt` takes `!loadingBefore &&
   !hasMoreBefore` for "the first page": it waits for `first_page_loaded`.
10. The pending row of a quote reply shows its text without the
    `[ ](permalink)` lines.
11. `Quote.message_id` may name a message of another room or one the user
    cannot see: scroll to it only when it is a row of the open timeline.
12. `MessageRow.more_reactions: u32` is new (positional constructions such
    as `RoomFixtures.kt` need it): when it is not 0, show "+N" after the
    reaction chips.
13. `reactions` holds at most 50, already sorted by key: do not sort or
    de-duplicate them again. The user's own are picked first, up to 50
    (the first by key when there are more), then the others by key;
    `more_reactions` counts the rest. Keys are at most 255 bytes.
14. A message whose id or sender's id is longer than 255 bytes is never a
    row: a quote whose `message_id` names one is not a row of the open
    timeline (its tap does nothing), and such a message does not keep a room
    unread.
15. Names (`Author.name`, `Author.username`, the header's and a room row's
    `name`, the typing line's names, `Me.name`, the confirmation's names,
    attachment titles and authors, a code block's language, a mention's
    shown name) are one line of at most 300 characters and may end in `…`;
    a topic and a system message's server text at most 1000 characters.
    `Author.username` is for display only: never build a mention, an
    address or a lookup from it (use `Author.user_id`).
16. `RoomRow.room_name` may be empty (a server name longer than 255 bytes):
    treat it as no name (no link, no `#name` built from it).
17. A message's attachments may be fewer than the server's: those past the
    32nd row or half of the row's limit are left out. The message's own
    ones left out are counted in `more_attachments` (since the bounded-input
    merge, below); a quote's nested ones and link previews are not. Show
    that count, not one taken from the server.
18. A link target longer than 8 KiB is not a link (its label shows as
    plain text, or the start of the target when the label is blank); an
    image or file whose address is that long is shown as for another
    server's address (a card or nothing); a card's `link` is `None`, and a
    link preview with such an address is absent.
19. A user or channel mention whose name is longer than 255 bytes, and an
    emoji node with a value longer than 255 bytes, arrive as plain text
    without `mention` or `emoji` (an emoji as its Unicode value or as
    `:shortcode:`, without the closing colon when it was cut). Every emoji
    the server registers is shorter (the longest name has 76 bytes).
20. Avatar addresses may fall back to the user id's or the room's picture;
    `Me.avatar_url` and the confirmation's `avatar_url` may be `None` for an
    overlong user name: the existing placeholder applies.
21. `AccountNotice::AvatarChanged` may carry `None` for any id that was too
    long (never for all of them: then there is no notice). Refresh only what
    it names.
22. `RoomRow.preview` is still always built by the core (Open items); the
    facade adds no new case where it is absent.
23. `Asset.content_type` has no parameters, is in lower case and is `None`
    when the server's value is invalid or longer than 127 bytes: compare it
    exactly (`image/svg+xml`), and treat `None` as unknown (decode only
    with a raster decoder that cannot render SVG, or show the file card).
24. `RoomRow.avatar_url` and `RoomHeader.avatar_url` are empty for a room
    id longer than 255 bytes: show the placeholder. A timestamp span's
    `text` may be the ISO date where the message names a range of its text
    further than the row can pay for: always format `timestamp_ms`.

#### Changes for hosts in the actions slice (F2)

What a host adapts to after the slice that added the message actions:

1. New `Room` calls: `message_actions`, `react`, `edit_source`, `edit`,
   `delete_message`, `message_link`, `who_reacted` (Rooms, Acting on a
   message). The message menu shows only what `message_actions` lists;
   `RoomHeader.can_react` stays the room-wide hint for showing reaction
   chips as tappable.
2. New records and enums: `MessageAction`, `WhoReacted`, `ReactionUsers`,
   `Reactor`.
3. `Refusal` has four new kinds: `MessageGone`, `NotSent`, `Encrypted`,
   `UnknownEmoji`; exhaustive `when`/`switch` need a branch each (Refusals).
   A server's "message not found" answer to any action is now
   `Refused { MessageGone }` (was `Refused { Other }`).
4. A reaction chip's tap calls `react(id, chip.key, !chip.mine)`; the
   picker passes the Unicode emoji (or a custom emoji's name) with `on =
   true`. The call answers after the chip changed in the timeline: no
   optimistic change in the host (the chip may show busy meanwhile). A
   reaction whose emoji the server no longer knows (a deleted custom
   emoji), also to remove it, is `Refused { NotAllowed }`, and so is a
   reaction on a system message.
5. The edit field starts with `edit_source`: a captioned file's caption,
   otherwise the message's text. An emptied edit field is
   `InvalidArgument`: offer delete. An edit that is a command is
   `Refused { CommandNotSent }`: keep the text in the field.
6. After `edit` and `delete_message` answer, the row already shows the new
   text or is gone (or `Removed`): no reload.
7. The quote reply's permalink (`SendOptions.quoting`) of a room whose name
   is longer than 255 bytes uses the room's id; a quoted id or a room id
   longer than 255 bytes is `InvalidArgument` as before.
8. A message whose id or sender's id is longer than 255 bytes stays out of
   `rows` and takes no action from the phone (Open items).

#### Changes for hosts in the threads slice (F4)

What a host adapts to after the slice that added threads (part 1: items 1
to 12; the read rule of item 9, the follow call and the thread list, items
13 to 15, came with part 2):

1. `MessageRow.thread_replies` is gone: `MessageRow.thread`
   (`ThreadSummary`: `replies`, `last_reply_ms`, `participants`,
   `following`, `unread`), `None` on rows that are no parent and inside a
   thread. Show "%{count} reply" (`room_timeline.replies`), "Last reply
   %{time}" (`room_timeline.last_reply`), up to three faces
   (`Participant.avatar_url` through `fetch_asset`) and the unread mark
   (`unread`: a `ThreadMark`; when `filled`, a filled mark in the colour of
   `variant` labelled `room_timeline.rc_thread_dot_mention` for `Mention`,
   `room_timeline.rc_thread_dot_all` for `GroupMention`,
   `room_timeline.rc_thread_dot_unread` otherwise; else a dot in that
   colour, no label). A tap opens `Account.open_thread(rid, row.id)`.
2. `MessageRow.tmid` and `MessageRow.in_thread`: a reply also sent to the
   room shows "Replied in a thread: %{text}" (`room_timeline.in_thread_of`)
   or "Replied in a thread" (`room_timeline.in_thread`, when `in_thread` is
   empty) above it; a tap opens `open_thread(rid, row.id)` and focuses the
   row (item 5). A row with `tmid` but no `in_thread` has no thread to open.
3. `RoomHeader.threads` (threads are on and the room is not omnichannel),
   `threads_unread` (an `Indicator`, drawn as in the room list) and
   `unread_threads` (the ids of the room's unread threads, the server's
   order, at most `MAX_UNREAD_THREADS` = 50, ids over 255 bytes skipped,
   empty when `threads` is false). Show the Threads button
   (`room_header.threads`) while `threads` is true: it opens the thread
   list (item 15).
4. New call `Account.open_thread(rid, message_id, observer) -> Room` and
   `Room.tmid()` (Rooms, Threads). Show `thread.parent` above the oldest
   reply, the title `thread.title` (a `LocalizedText`: `mobile.text`,
   `preview.encrypted`, `sidebar.thread_removed` or `room_panel.thread`),
   "%{count} reply" (`room_panel.thread_replies`) from `thread.replies`, no
   unread divider and no unread bar. An open whose id the facade does not
   hold waits for one `chat.getMessage`, up to the REST client's 60 s: show
   a progress the user can leave. Kotlin: cancelling the call leaves
   nothing open. Swift: `detach()` the result of a call the host gave up on.
5. Which id to pass, and focusing a reply: pass the thread's own id when
   you have it (`row.id` of a row with `thread`, a notification's `tmid`);
   for the "Replied in a thread" line pass `row.id` (held: nothing is
   fetched before the answer). When `room.tmid()` differs from the id
   passed, or a notification named a reply, focus that reply. Until its row
   is on screen, report no row with `message_shown` (Android:
   `RoomSession.beginJump` before the first layout, `endJump` with the rows
   where the list landed), so that the newest replies laid out first do not
   mark the thread read (item 9). Wait for `first_page_loaded`, call `load_older`
   while the row is not in `rows` and `has_more_before` is true, stop on an
   error (`RateLimited` included) and show the thread at its newest reply,
   as when the row is never found.
6. Opening refusals: `Refused { MessageGone }` ("This message no longer
   exists."), `Refused { ThreadsOff }` ("Threads are turned off on this
   server."), `Refused { NotAllowed }`, `Refused { NotSent }`,
   `Refused { Other }`, `UnknownRoom`, `NotSignedIn`, and the transport
   errors of the one `chat.getMessage` (`RateLimited` with its wait,
   `Network`, `Timeout`, `Server`).
7. `Refusal::ThreadsOff`, `RoomClosedReason::ThreadGone` ("This thread no
   longer exists.", close the screen) and `MessageAction::ReplyInThread`
   are new: exhaustive `when`/`switch` need a branch each. `FollowState`
   (`Following`, `NotFollowing`, `Unknown`: the core cut the thread's
   followers and the user is not among those it kept, see the bounded-input
   merge, item 5), `ThreadMark`, `ThreadSummary`, `Participant` and
   `ThreadInfo` are new.
8. `SendOptions.also_to_room` (default `false`): the checkbox "Also send to
   channel" (`room_panel.thread_also_send`) on a thread handle, offered
   when `header.send` allows sending. Leave it unchecked while
   `thread.also_send_default` is `None`; set it from the value the first
   time it is `Some` (unless the user changed the box meanwhile), and again
   after each `send` returns. On a room handle the flag is ignored.
9. On a thread handle `mark_read(_)` marks the thread now (the flag is
   ignored) and answers after the server; the thread is also marked by
   itself while visible once its newest reply was reported with
   `message_shown` and the facade has accounted for every reply the server
   announced (report rows of a thread as of a room, the parent included).
   After each reply the server announces in a visible unread thread, the
   facade reads the thread's newest replies once before it marks (a
   question: at most one `chat.getThreadMessages` per thread per 3 s beside
   the thread's pages; an unread thread opened needs none beyond its first
   page); a reply a question's answer brings in below the newest row
   already reported (one with links is sent after its preview is fetched,
   so a later reply can overtake it) must be laid out and reported before
   the thread is marked in that viewing.
   A host that called `mark_read` itself once the newest reply was laid out
   stops doing so (Android: `ThreadMarker`); the call still works, for an
   explicit "mark read", but it can mark such a reply unseen. A visible
   thread never marks the room's messages, but marking a room's last unread
   thread clears the room's alert on the server (as on the desktop and the
   web). While a thread screen covers the room's screen, the room handle is
   not on screen: call `set_visible(false)` on it (and `true` again when the
   room's screen is back). A visible room handle keeps the room's reading
   rule running, and its new messages are marked read.
10. `MessageAction::ReplyInThread`: `open_thread(rid, id)` and focus the
    composer.
11. Thread screen strings (desktop keys the app slice adds to the
    allowlist): "Thread" (`room_panel.thread`), "Loading older replies…"
    (`room_panel.thread_loading`), "Couldn't load replies." with "Retry"
    (`room_panel.thread_failed`, `room_panel.retry`), "Show older replies"
    (`room_panel.thread_older`), "Jump to latest"
    (`room_timeline.jump_to_latest`). A failed page is `history_error` as
    in a room; a failed parent (`thread.parent_error`): show it with
    "Retry", which calls `load_older`.
12. Where the phone differs from the desktop, on purpose: the thread's
    title is the parent's first line (Rocket.Chat's `makeThreadName`; the
    desktop's panel collapses the whole text to 80 characters); the "Replied
    in a thread" line opens the thread at that reply (the desktop opens it
    at the parent); a spoiler's text shows in `in_thread` and the title, as
    in the room list's preview, until the core has a masking helper; the
    thread is marked once its newest reply was reported, not "while the view
    is at the bottom" (the facade has no viewport), and not before a reply
    the server announced has arrived.
13. New call `Room.follow_thread(message_id, follow)` (and
    `ThreadList.follow_thread(tmid, follow)`): the bell in the thread's
    header while `thread.following` is `Some` ("Following" / "Not
    following", `room_panel.thread_following`,
    `room_panel.thread_not_following`) and in list rows; a parent row
    carries the state too (`ThreadSummary.following`) for a host that wants
    it there (the desktop and the Android app draw no bell under a parent;
    its menu has Follow and Unfollow).
    `Unknown` draws neither state and offers both actions; Follow then
    makes it `Following`, Unfollow leaves it `Unknown` (the user is not
    among the followers the core kept, so there is nothing to take out).
    The call answers after the new state is in the snapshots (the room's,
    the thread's and every open list's), with no optimistic change: on an
    error show "Couldn't change thread following"
    (`room_panel.thread_follow_failed`). A reply's id follows its thread.
    Refusals: `MessageGone` (an id the room does not hold as a parent or a
    reply, a parent a room or thread handle holds as removed, an id a list
    does not show; a list row of a removed parent is followed), `ThreadsOff`,
    `NotSent`, `NotAllowed` (a system message, an omnichannel room),
    `UnknownRoom` (a detached or ended handle or list), `NotSignedIn`,
    `NotConnected`, and the transport errors
    of the one request (`RateLimited` with its wait, `Network`, `Timeout`,
    `Server`).
14. `MessageAction` has `Follow` and `Unfollow` (listed by the state of the
    message's thread, also on a message with no replies yet, as on the
    desktop and the web; both for `Unknown`; none in an omnichannel room):
    exhaustive `when`/`switch` need branches. Each calls `follow_thread`.
15. New object `ThreadList` (`Room.thread_list(filter, text, observer)`,
    `ThreadListObserver`, `ThreadListSnapshot`, `ThreadListRow`,
    `ThreadFilter`): pills "All", "Following", "Unread" (`room_panel.all`,
    `room_panel.following`, `room_panel.unread`), the search field "Search
    threads" (`room_panel.search_threads`; a new search or filter is a new
    list: detach the old one, debounce typing about 350 ms; over 1,000
    characters `InvalidArgument`), rows with the author, the preview
    (`preview`, up to 400 characters, no "you:" or author prefix; show two
    lines), "Replies: %{count}" (`room_panel.replies`), "last %{time}"
    (`room_panel.last_reply`), up to two faces (`followers`, `Participant`s:
    `avatar_url` through `fetch_asset`) and "+N" or "%{count} follower"
    (`room_panel.followers`, from `follower_count`), the bell (`following`)
    and the unread mark (`unread`, drawn as `ThreadSummary.unread`); "No
    threads" (`room_panel.no_threads`) when `rows` is empty and not
    `loading`; "Couldn't load threads" (a new key of the app slice) with
    Retry (`load_more`) on `error`; `load_more` at the end while `has_more`
    (`true` means a page was read, maybe with no new row: call again while
    `has_more`). A row opens `Account.open_thread(rid, row.id)`, which
    fetches nothing before it answers while the list is open: detach the
    list after `open_thread` has returned, or keep it under the thread's
    screen. Rows change live (replies, the last reply, the
    followers, the mark) and are never added: a thread started after the
    list was opened shows in a new list. A list holds at most 500 rows.
    Detach it as a `Room` (`on_closed` with the room's reasons when the room
    goes, the user signs out or the account is removed).

The facade exports `room_panel.thread` and `sidebar.thread_removed`
(`mobile/locales/allowlist.txt`), the keys `ThreadInfo.title` emits.

#### Changes for hosts in the bounded-input merge

The core now passes every message, room, subscription, user and inquiry
record it reads through a size gate (`rocketchat::bound`): what is too large
is cut or dropped, and the record says so. What a host adapts to:

1. `MessageBody::Rich` carries `text_cut`: the row's text is only the
   beginning of the message's text (the core kept only its first MiB, or
   the row cut it: Sizes of a row); add a note under the body, and a copy
   of it holds only the beginning (desktop keys `room_render.text_cut` and,
   for the copy's confirmation, `room_timeline.copied_beginning`; the Android app
   posts that line also from Android 13 on, where the system's own
   confirmation does not say it).
2. `MessageRow.more_attachments` counts the message's own attachments not
   in `attachments`, past the core's bounds (128 on a level, 512 in all) or
   the row's own (32 rows, half its weight); a quote's nested attachments
   and link previews the row leaves out are not counted. `part_hidden`
   says a file, link preview or block was too large and is missing. Both
   are 0/false on a row that shows no text. Show a note
   after the attachments for each (`room_render.attachments_hidden`, a
   plural group with `count`, then `room_render.part_hidden`). Code that
   builds `MessageRow` or `MessageBody::Rich` positionally breaks (in the
   Android app `RoomFixtures.kt`, now with named arguments).
3. `MessageBody::Encrypted` also stands for an encrypted message whose
   envelope was too large to keep (a stub), however it is marked; such a
   row has no attachments.
4. `ReactionStub.count` and `ReactionUsers.count` are the server's counts
   also when the core kept only the newest users of a reaction; `mine` is
   set only when the user is among those kept (a tap on such a chip asks to
   add the reaction, which changes nothing).
   `MessageRow.more_reactions` and `WhoReacted.more_reactions` also count
   reaction keys past the 256 the core keeps.
5. `FollowState::Unknown` is produced when the core cut a thread's
   followers and the user is not in what it kept: draw the bell in neither
   state and offer both Follow and Unfollow.
6. `Author.user_id` is empty for a sender whose id is over 255 bytes (the
   row shows by name and opens no profile; `is_me` is false); such a
   message is now a row (it was left out). `Author.username` is `None` for
   a user name over 255 bytes (it was a cut label). A message whose own id
   is over 255 bytes is still never a row.
7. A message the core kept only part of (its text over 1 MiB, a cut
   caption or a pruned payload) lists no Edit, and `Room.edit_source` and `Room.edit` refuse it with
   `Refused { NotAllowed }`: saving the kept part would replace the
   original. There is no new `Refusal` kind and no new `FfiError` variant.
8. `Room.send` did not check the 1 MiB bound in that merge: a longer text
   was sent (where the server allows it) and came back cut, and then could
   not be edited on the phone. Since the change after it, `Room.send` and
   `Room.edit` refuse such a text with `MessageTooLong { max: 349525 }`.
9. `Room.open_thread` (and `Account.open_thread`) of a message whose
   record the core refuses (a reply whose `tmid` is over 255 bytes,
   fetched by id) answers `Server` with the fixed reason "the server sent a
   record that is too large to load"; an answer past the core's size bound
   is `Server` with "the server's response is too large to load". Both are
   English: show them as any `Server` reason.
10. `RoomHeader.threads_unread` and `unread_threads` count no `tunread` id
    over 255 bytes (the core drops them).

#### Signing out and removing a server

- `logout(everywhere)`: allowed while `SignedIn`, `Suspended`, `Restoring`
  and `WaitingForSecrets`; `NotSignedIn` otherwise. The local part happens
  at once: the session ends, the account's secret keys are marked for
  deletion in the config (`pending_secret_deletions`) and the saved user is
  forgotten, open rooms end with `on_closed(SignedOut)`, the state becomes
  `SignedOut` with no reason (no `SignedOut` notice) and the login options
  are fetched again. The token is revoked on the server when `everywhere` is
  true or it came from a login (otherwise, as for a personal access token,
  it is only forgotten),
  through the session or over REST without one, within 10 s; while
  `Restoring` or `WaitingForSecrets` it is unknown and nothing is revoked.
  The call returns `Ok` when the token was revoked, was already invalid or
  there was nothing to revoke, otherwise the error, which only means the
  server did not confirm. Either way `state()` shows `SignedOut` when it
  returns.
- A session the server ends (a token rejected at start or by a sync, a
  forced logout, an expiry) does the same local part without a revoke and
  raises the `SignedOut { reason }` notice.
- The purge deletes the marked keys from the secret store. When the store
  fails, the keys stay marked, the account whose keys remain gets
  `SecretsNotDeleted`, and the purge runs again at every `start` and whenever
  `secrets_status()` finds the platform store usable. A marked key is never
  used to restore an account.
- `remove_server(server_id)` signs the account out as `logout(false)` does
  (the revoke is not waited for), ends its actor, drops its pending browser
  login, deletes the server entry and purges. Its observer's last state is
  `SignedOut` (or `Failed` for a stopped account, which is not signed out
  on the server; its secrets are only deleted). A handle kept afterwards
  answers `AccountStopped`, `reconnect()` does nothing and `info()` has only
  the `server_id`. `UnknownServer` for an id that is not configured or is
  being removed. The server can be added again, under a new id.

## Decisions

### Identifiers and minimum versions

- Bundle id and applicationId `io.github.sokolcloud.rustket`, the same as the
  Mac app, so that iOS and macOS share one App Store record (universal
  purchase). URL scheme `rocketchat` on both platforms (Info.plist
  `CFBundleURLTypes`; an Android `VIEW` intent filter); the official app
  handles it too (open items).
- iOS 17.0 (`project.yml` deployment target, `IPHONEOS_DEPLOYMENT_TARGET`
  in `build-rust.sh`). Android minSdk 26, targetSdk 36, compileSdk 37.1
  (current AndroidX releases need it). Both minimums are the owner's choice;
  the technical floors are API 24 for the platform verifier's revocation
  checks and its `java_8_compatible` mode below API 28.
- NDK 27.0.12077973, the NDK installed locally when the port started
  (`build-rust.sh`, `ndkVersion`, CI). r27 does not align libraries to 16 KB
  by itself: the alignment Google Play requires for 64-bit ABIs comes from
  the `-z max-page-size` linker flags cargo-ndk 4.1.2 adds, and CI checks the
  LOAD segments. A build without cargo-ndk needs those flags or NDK r28+.
- App version: `[workspace.package] version` of the root `Cargo.toml`. Gradle
  reads it for `versionName`; on iOS `MARKETING_VERSION` in `project.yml`
  holds the same value by hand (CI fails when they differ) and can be
  overridden on the xcodebuild command line. Build numbers: on Android the
  Gradle property `rustket.buildNumber` of a release (Releasing for Android:
  `versionName` `<version>+<build>`, `versionCode` from both; version code 1
  without it), on iOS `CURRENT_PROJECT_VERSION`, 1 for now.

### TLS crypto: aws-lc-rs only

- The desktop already uses aws-lc-rs (`crates/rocketchat/src/tls.rs` sets the
  provider explicitly; reqwest gets a preconfigured rustls config). Keeping it
  means one tested provider and post-quantum key exchange on every platform.
- aws-lc-sys 0.47 needs only a C compiler and an archiver on the mobile
  targets: it uses its pregenerated bindings and the cc builder, no CMake, no
  libclang, no NASM. Both build scripts set `AWS_LC_SYS_CMAKE_BUILDER=0`, so a
  build that would need CMake fails instead of looking for it. The full
  Android build (aws-lc-sys, bundled SQLite) passed for all three ABIs.
- `ring` is in `Cargo.lock` (through quinn and rustls-webpki entries) but is
  never compiled for any target; choosing it would add a C build, not save one.

### Host directories

The core never looks up directories on mobile (`directories` and `keyring` are
desktop-only dependencies of `rustket-core`); the host passes `HostDirs`:

| | config_dir | data_dir | cache_dir |
|---|---|---|---|
| Android | `<filesDir>/config` | `<filesDir>/data` | `<noBackupFilesDir>/cache` |
| iOS | `<Application Support>/rustket` | `<Application Support>/rustket` | `<Caches>/rustket` |

Config holds `config.toml`, data the per-server cache databases, cache what
can be rebuilt. Config and data may later be shared with an app extension
(an App Group container on iOS); the cache stays private to the app. The apps
create the directories before the constructor. Android app backups are off
(`allowBackup="false"` and the backup rules), because the secret entries are
encrypted with a key that never leaves the device.

### Secrets

- The core keeps `keyring-core` entries behind `KeyringStore::with_store` and
  opens them with `open_report_with(store, None, FilePolicy::Forbidden)`: no
  directory, so no plaintext file, on mobile ever.
- **Android:** `KeystoreSecretStore` (Kotlin) implements `HostSecretStore`;
  the core wraps it as `HostStore::credential_store`. One AES-256-GCM key in
  the AndroidKeyStore (alias `rustket.secrets.v1`, StrongBox when the device
  has it, no user authentication); entries are Base64(IV‖ciphertext) in the
  private SharedPreferences file `rustket_secrets`, keyed by a hash of
  service and account, with service and account as associated data. An entry
  that fails its authentication check or a damaged entry is reported as
  `Failure` and removed.
  Key errors (lookup, `Cipher.init` for decrypt and encrypt) go through one
  pure function, `KeystoreErrors.classify` (unit-tested on the JVM): a
  `KeyPermanentlyInvalidatedException` from `Cipher.init`, or on API 33+ an
  `android.security.KeyStoreException` in the cause chain that is not
  transient with `ERROR_KEY_CORRUPTED` or `ERROR_KEY_DOES_NOT_EXIST`, means
  the key is permanently gone: every entry and then the key are deleted, the
  call reports `Failure`, and the next write creates a new key. Every other
  keystore error (a busy or restarting daemon, `IllegalBlockSizeException` at
  `doFinal`) is `Unavailable` and leaves the key and the entries alone, so a
  later retry can succeed. A lookup is never proof that the key is gone on
  API 26 to 30: keystore 1 returns no key also when its daemon cannot be
  reached, and generating deletes an existing key first. So `get` with no key
  reports `Unavailable` and removes nothing, and while entries exist a write
  repeats the lookup with a freshly loaded `KeyStore` and reports
  `Unavailable` instead of generating, until the key has been missing for 3
  such writes over at least 30 s in the process (`KeystoreErrors.mayGenerate`);
  then it generates a new key and the old entries are removed as they fail
  their authentication check. On API 31+ (keystore 2) no key means
  `KEY_NOT_FOUND`, and with no entries generating is always right. All
  instances share one lock and key cache (one alias, one file per process).
- **iOS:** `secrets::protected_keyring(access_group)` uses the Data
  Protection keychain (`apple-native-keyring-store`, `protected` feature),
  device-local, with the access policy `after-first-unlock-this-device-only`:
  a notification extension can read the token while the phone is locked, and
  items never migrate to another device. The policy applies when an item is
  created; changing it or the access group later needs a migration. The app
  passes no access group yet.
- **Fallback:** when the platform store fails its probe, secrets live in
  memory (`SecretsBackend::Memory`) and each later `secrets_status` retries
  the platform store (`SwitchableStore::retry_keyring`), moving the memory
  entries into it once it works. Concurrent calls share one open or retry
  job, which runs on a blocking thread; the facade's own state lock is never
  held while the host store is called. `retry_keyring` copies the memory
  entries without holding the `SwitchableStore` lock and switches under the
  write lock only when memory still holds exactly what was copied (otherwise
  it copies the difference again, at most 4 rounds). While in memory the
  `SwitchableStore` also records every deleted key, and the retry deletes
  those from the platform store before it switches: a platform-store entry
  from before the memory phase or left by a failed retry does not come back
  after the user signed out meanwhile. The record lives in the process: when
  the process ends before a retry succeeds, a platform-store entry deleted in
  memory comes back at the next start with a working store (a failed retry
  deletes what it can at once, best effort).

### TLS verification

- Certificates are checked by `rustls-platform-verifier` (the OS trust store)
  behind the core's pinning verifier, as on the desktop.
- **Android** needs a JVM and a `Context` before the first handshake (without
  them the first verification panics). UniFFI cannot pass either, so
  `crates/rustket-ffi/src/android.rs` exports the JNI method
  `Java_io_github_sokolcloud_rustket_NativeBridge_initTls` with
  `jni::jni_mangle`; `RustketApp` calls `NativeBridge.initTls(applicationContext)`
  once. A failure is thrown as a `RuntimeException`, which the app logs; the
  core then returns `NotInitialized` for network calls. The verifier keeps
  the JVM in a per-crate static, so the facade calls the init through
  rocketchat's Android-only re-export `rocketchat::rustls_platform_verifier`
  and has no dependency of its own on the crate: the init always reaches the
  copy rocketchat verifies with.
- Each certificate check attaches the runtime worker it runs on to the JVM
  for that check only (`attach_current_thread_for_scope`); no host callback
  may run on that thread in between (Facade rules).
- The verifier's Kotlin part is the AAR `org.rustls:rustls-platform-verifier`,
  served from a GitHub raw Maven URL. Gradle takes its version from the crate
  `rustls-platform-verifier-android` in `Cargo.lock` (`strictly`; the build
  fails when `Cargo.lock` holds more than one package of that name), limits that
  repository to the group `org.rustls`, and pins the AAR and POM by sha256 in
  `gradle/verification-metadata.xml`; the build fails on a missing or wrong
  checksum. R8 keeps `org.rustls.platformverifier.**` and the native method of
  `NativeBridge`.
- **iOS** needs no initialisation (SecTrust). The app target links
  `Security.framework`, `CoreFoundation.framework` and `libiconv.tbd`, because
  `#[link]` attributes do not travel with a static library; `build-rust.sh`
  prints the full list (`rustc --print native-static-libs`).

### Facade rules

- **One runtime.** A process-wide multi-thread tokio runtime (at most 4
  workers, `crates/rustket-ffi/src/runtime.rs`). Swift and Kotlin poll exported
  futures on their own executors, so every exported async fn spawns its work
  on it and awaits only a join handle or a reply. Kotlin drops the future
  when its coroutine is cancelled; Swift ignores `Task.cancel()`, so on iOS
  every call runs to the end.
- **Cancelling stops the wait, not the work.** `runtime::run` aborts its
  task when the future is dropped: used only for reads (`probe_server`,
  `server_info`, `ping`, `fetch_asset`, whose download stops) and for
  waiting on a reply. `runtime::run_detached` runs on: `start`,
  `secrets_status`, `suspend`, `remove_server`; `handle_url` spawns its
  own task and answers through a channel, with the same effect.
  Every `Account` and `Room` call sends a command to the account's actor and
  awaits only its reply, so a cancelled caller never stops a login, a send,
  a read mark or a sign-out halfway; a login outcome nobody waits for
  arrives as `LoginProgress` or `LoginFailed`.
- **One actor per account.** Commands to an account are handled one at a
  time, in the order they were sent. The actor never awaits inside a
  handler: requests run in spawned tasks that post their results back, so a
  slow server never holds up other calls on the account. Synchronous methods
  (`state`, `room_list`, `snapshot`, `set_observer`, `cancel_login`,
  `set_visible`, `message_shown`, `detach`, …) never wait for the actor and
  may be called from any thread, a callback included. Those that change
  something (`cancel_login`, `set_visible`, `message_shown`, `discard`,
  `set_room_filter`, and
  `reconnect` on a running account) only queue a command: their effect
  shows in a later snapshot, not when they return.
- **The answer follows the state.** Except for `AccountStopped`: when an
  `Account` login call (`login_password`, `submit_two_factor_code`,
  `resend_email_code`, `begin_browser_login`, `confirm_account`,
  `reload_login_options`), `logout` or `handle_url` returns, `state()`
  already shows its result (a login outcome, the signed-out state, a pending
  browser login); the room list and the `on_closed` of open rooms may follow
  a moment later. When `open_room` or a `Room` call returns,
  `Room.snapshot()`, `state()` and `room_list()` all show it (a `Sending`
  row, a loaded page); a read mark shows in the room list once the server's
  update arrives. When `remove_server` returns, the account's last state is
  published; when `suspend` returns, every signed-in account that took the
  command in time (2.7 s) shows `Suspended`.
- **Snapshots are whole; the newest wins.** `on_state`, `on_room_list` and
  `on_timeline` carry complete snapshots, coalesced per target: a slow
  observer gets only the newest and misses the ones in between. Notices and
  `on_closed` are never coalesced and queue behind the callbacks already
  queued: when one arrives, every snapshot published before it was raised
  has been delivered, or a newer one. A notice goes to the observer set
  when it is delivered; with none set then it is dropped (see Account
  state). Rows carry stable ids
  (`rid`, message `id`) for SwiftUI `ForEach` and Compose `key`.
- **Callback threads.** `AccountObserver` and `RoomObserver` are called on
  one Rust thread per `Rustket`, `rustket-cb`, one call at a time, never on
  the UI thread: hop to the main thread (Swift) or set a `StateFlow`
  (Kotlin). Such a callback may call into the facade, also to replace or
  remove an observer (on Android not yet known to be safe: Open items,
  nested callbacks), but should return quickly: every other observer
  waits behind it. An error it returns is logged at debug level and
  ignored; a panic is caught. The other foreign traits are called on other
  Rust threads, also never the UI thread: `ConnectionListener` on a
  runtime worker inside `ping`; `LogSink` on one Rust thread, `rustket-log`
  (see Logging); `HostSecretStore` on the core's keyring thread
  `rustket-keyring`, where it may block (a blocking thread of the runtime
  waits for it with a timeout; calling `secrets_status` from inside it
  waits for the probe timeout, see Open items). On Android (and in the
  Kotlin JVM tests) every callback reaches Kotlin through JNA, which
  attaches a native thread that is not attached for that one call, under a
  generated name that changes from call to call, and detaches it after
  the call. So thread-local state does not survive between callbacks, and
  the Java thread's name is not `rustket-cb` (the native thread's is).
- **No host callback inside a `jni` attachment.** JNA remembers per native
  thread that it once attached it, and from then on detaches that thread
  after every callback on it, even when someone else attached it since
  (read from JNA 5.19.1's `libjnidispatch`). The platform verifier attaches
  the runtime worker it runs on through the `jni` crate for each
  certificate check and the `jni` crate logs inside that attachment: a
  sink called there detached the worker under it, and its next JNI call
  aborted the app ("JNI calls without being attached", reproduced on the
  emulator at debug level). So the log sink runs on `rustket-log`, and no
  other foreign callback may run on a thread while a `jni` attachment is
  live (today none does: the verifier's checks call no host code).
- **Callbacks return `Result`.** Every method of a foreign-implemented trait
  (`AccountObserver`, `RoomObserver`, `ConnectionListener`, `LogSink`,
  `HostSecretStore`) returns a `Result`; with a unit return a throwing host
  implementation panics the Rust side.
- **No synchronous lock held across a callback.** Observers and listeners are cloned out
  of their mutex before they are called, and a replaced one is dropped after
  the lock is released (its deinit or finalizer may call back in).
  Synchronous locks guard only short sections: no `.await`, no logging (the
  sink itself runs on `rustket-log`; the rule keeps the sections short) and
  no host call inside them. The one async lock
  serialises a token write and the purge around their secret-store calls.
  The core's `retry_keyring` follows the same rule (Secrets, Fallback).
- **A login that succeeds is used or revoked.** A login superseded or
  cancelled while its request ran, a poll result that comes after its
  browser login ended, a login obtained for a confirmation nobody accepts,
  and a login that finishes after its account's actor ended are signed out
  on the server again. The token a Token link carries is not revoked when
  its confirmation is declined.
- **Nothing secret leaves Rust.** Passwords, two-factor codes, auth and
  credential tokens and login links never appear in a snapshot, an error
  text, a `Debug` output or a log line; asset downloads add the credentials
  in Rust. The one exception is `BrowserLoginRequest.url`, which the host
  must open: its Rust `Debug` omits it, the bindings' text forms do not.
- **DTOs live in `rustket-ffi`.** Records like `ServerInfo` and `HostDirs`
  are defined in the facade and converted there; `rustket-core` and
  `rocketchat` stay free of UniFFI.
- **Errors** carry a `reason` field (Kotlin exceptions cannot have a field
  named `message`) and never a secret value or token, nor user input echoed
  back (a server address may carry a password).
- **Tests on every desktop.** `rustket-ffi` is a workspace member, so its
  tests run in `ci.yml` on Windows, macOS and Linux: paths come from
  `std::env::temp_dir()`.

### Logging

`set_log_sink(sink, max_level)` installs the process-global tracing subscriber
once; the apps forward to logcat (`AndroidLogSink`) and os_log
(`LogForwarder`, debug and trace marked private). The sink is called on one
Rust thread, `rustket-log`, one line at a time, in the order the lines were
logged (Facade rules, No host callback inside a `jni` attachment): the code
that logs filters and formats the line and only queues it, never waiting for
the host. At most 1024 lines wait in the queue; while it is full newer lines
are dropped, and a later `Warn` line of target `rustket_ffi::logging` says how
many. A sink may block or be slow (that only delays and, past the queue,
drops other lines) and may fail. Lines still queued
when the process dies are lost, so the last lines before a native crash may
be missing (the platform's crash report keeps the abort message); logcat and
os_log show the time of delivery and `rustket-log`'s thread, not the thread
that logged. Debug builds pass `Debug`,
release builds `Info`, because decode errors of malformed server payloads may
quote payload values (message text, personal data), mostly at debug. The sink
never gets the DDP driver's (`meteor_ddp::driver`) lines below `Info`, which
quote whole protocol frames; the transport targets of
`rocketchat::LOG_FILTER_PINS` (HTTP, TLS, WebSocket) are capped at their
pinned level and never exceed `max_level`: they log credentials at trace. An
event the sink itself causes on `rustket-log` is dropped. Records of the `log`
crate (rustls, the platform verifier's certificate failures, the `jni` crate,
reqwest, tungstenite, keyring-core) reach the sink through `tracing_log::LogTracer`, installed by `set_log_sink`, with their
own target and the same filter. Every line has its addresses (`scheme://…`)
replaced by `<url>` before it is queued, whatever logged it (reqwest's errors
quote the request's URL, and the core logs server addresses); host names
without a scheme remain where a line names one (a certificate pin warning).
The reasons of network and internal errors (`ErrorInfo.reason`) are cleaned
the same way.

### Unsafe code

The workspace denies `unsafe_code`. The lint does not fire on the code UniFFI
generates (`setup_scaffolding!`, the export macros) nor on the
`#[unsafe(export_name)]` that `jni_mangle` emits in `android.rs`: the crate,
the Android build and Android clippy all pass under `deny` with no
`allow(unsafe_code)` and no hand-written `unsafe` block in `rustket-ffi`.

### Binding generator and the `mobile` profile

- `crates/rustket-uniffi-bindgen` is a separate host binary (`uniffi` with
  the `cli` feature), so clap, askama and goblin stay out of the mobile
  library. Both crates pin `uniffi = "=0.33.0"`: the generated bindings check
  the scaffolding contract of exactly that version.
- The generator reads the metadata from the built library (library mode). The
  Android script generates Kotlin from the host debug library, which gives the
  same output as an Android library; iOS generates Swift from the device
  static library.
- `[profile.mobile]` inherits `dist` (thin LTO, one codegen unit,
  `panic = "unwind"`, which UniFFI's panic catching relies on) and strips only
  debug info: the bindgen reads its metadata from the symbol table (ELF
  `.symtab`, Mach-O symbols), which `strip = "symbols"` would remove. Gradle
  and Xcode strip the rest when packaging.
- `crates/rustket-ffi/build.rs` links the Android library with
  `-Wl,--build-id=sha1` (the NDK's linker adds no GNU build ID by itself). A
  crash report names each frame's library by that ID, and Play matches it to
  the bundle's symbol files by the same ID. A build script rather than
  `RUSTFLAGS` in `build-rust.sh`: it holds however the library is built and
  rebuilds no dependency. Other targets get nothing from it.

## Build and test

Details, prerequisites and the app structure are in the platform READMEs.

**Android** (Linux or macOS; JDK 17, Android SDK, Rust Android targets,
cargo-ndk 4.1.2, NDK 27.0.12077973):

```sh
mobile/android/build-rust.sh      # librustket_ffi.so for arm64-v8a, armeabi-v7a, x86_64 (API 26),
                                  # the host library for JVM tests, the Kotlin bindings,
                                  # the third-party notices (python3)
cd mobile/android
./gradlew assembleDebug assembleRelease testDebugUnitTest lintDebug assembleDebugAndroidTest
./gradlew connectedDebugAndroidTest   # needs a device or emulator
```

Gradle runs `build-rust.sh` itself before `preBuild` unless
`-Prustket.skipRustBuild=true` is given, with `ANDROID_NDK_HOME` taken from
AGP (`sdk.dir` or `ANDROID_HOME`, and `ndkVersion`) when it is not set. JVM
unit tests load the host library through JNA; without it they skip
themselves, unless `rustket.requireHostLib` is true (the default when
`buildRust` runs; CI passes it), which fails the test task instead.
Instrumented tests cover the Keystore store, `initTls`, a TLS handshake with
a self-signed server on 127.0.0.1 that the platform verifier must reject
(offline; `TlsHandshakeLoopTest` repeats it many times, also from several
threads at once, in the app's process with its debug-level log sink), the
main activity's handling of a link and of a recreation, and, with
`-Pandroid.testInstrumentationRunnerArguments.rustket.liveServer=<url>`,
`serverInfo` against a server.

The JVM unit tests also drive the M2 API through the Kotlin bindings, against
a REST stub they start on 127.0.0.1 (it serves the fixtures of
`crates/rocketchat/tests/fixtures/`): probing, adding and removing servers,
the observers and their thread, a two-factor round, links, suspend and
resume, and a signed-in account's assets and logout. They exercise the two
adapters the screens will use, `AccountFlows` and `RoomFlows` (state, room
list and timeline as `StateFlow`s; notices kept until one collector takes
them). The stub speaks only HTTP, so no session connects: rooms are covered
by the opt-in live test, against the dev stack of `CLAUDE.md` only:

```sh
./gradlew testDebugUnitTest --tests '*LiveFlowTest' -Prustket.liveServer=http://localhost:3000
```

**iOS** (macOS with Xcode 26, Rust iOS targets, XcodeGen 2.49.0):

```sh
mobile/ios/build-rust.sh          # static libraries (device, arm64 simulator), Swift bindings,
                                  # build/RustketCoreFFI.xcframework
cd mobile/ios && xcodegen generate
xcodebuild -project Rustket.xcodeproj -scheme Rustket -configuration Debug \
  -destination "platform=iOS Simulator,id=<udid>" test
```

The XCTest suite covers the bindings, the secret stores and, for the M2 API,
a workspace without servers and an account of a REST stub the test runs
itself with Network.framework: an observer called from Rust, a wrong
password, removing the server. It needs no server, and compiles only on a
Mac or in CI.

**On Linux without a Mac**, the iOS code can only be type-checked, with the
fake C tools of `dev/cross` and `SDKROOT` set to an existing absolute path
(otherwise cc runs `xcrun`):

```sh
t=aarch64-apple-ios; tu=$(echo $t | tr - _)
env SDKROOT=$PWD/dev/cross CC_$tu=$PWD/dev/cross/fakecc CXX_$tu=$PWD/dev/cross/fakecc \
  AR_$tu=$PWD/dev/cross/fakear cargo clippy -p rustket-core -p rustket-ffi --lib --target $t -- -D warnings
```

**Facade tests** (`cargo test -p rustket-ffi`, any desktop host). Unit tests
sit next to the code (the 24 h rule and the debounce intervals of the
lifecycle, the actor's panic and restart, the rich-text model). The
integration tests in `crates/rustket-ffi/tests` drive the exported API
(and two Rust-only, hidden methods of `Account` that set rule B's
three-second wait before row (e) asks and move its clock: the tests run
with no wait unless they test it, and never sleep through it) against
`tests/support/mock_rc.rs`, a Rocket.Chat with REST and DDP on one
127.0.0.1 port (routes from the fixtures of `crates/rocketchat/tests`, a
request log, pushed stream events, killed sockets, a frozen reader):

| File | Covers |
|---|---|
| `account_flow.rs` | The probe, adding a server, password login, the session, the room list and its settings, observers (slow, failing, replaced), token storage, ended sessions, sync retries, superseded logins |
| `login_two_factor.rs` | The two-factor round (a refusal that mailed a new code, too many wrong codes), resending a code, cancelling, reloading the login options, no code in snapshots or logs |
| `restore.rs` | Restoring at start, a token missing or unreadable (`WaitingForSecrets`), a rejected token, a login racing a token read |
| `browser_login.rs` | OAuth, SAML, CAS and the web-app login, every `LinkOutcome`, confirmations (also as `LoginScreen.confirmation`), polls (also across a suspension), no link or token in snapshots or logs |
| `rooms.rs` | Opening, live messages, paging, sending, retry and discard, reading (rule A), room ends, two handles on a room, assets, what a resync's room sync asks from (messages written while the session was down or the app suspended, with a live message or an own send before the resync; a quiet reconnect asks from the last live message) |
| `reading.rs` | Rule B of reading: the wait for the first unread message (forty unread in a list that opens at the bottom, rows on both sides of it, unread older than the page until `load_older` brought it, a hidden or deleted first unread), reports (pending rows, hidden handles, older rows), when the range starts over (hiding, a changed first unread, a suspension, a reconnect, a resync that filled in messages within it or replaced the timeline, also on both sides of the newest report, a reconnect while a resume is caught up; not for a second handle, at the end of a resync that brought nothing into it, nor at the ready event after a resume), a mark in flight across a restart that fails, a failed mark tried again after an unrelated subscription change or before the earlier mark's last seen time came, a "mark unread" made elsewhere (also from a first unread seen before), new messages (also during a mark, and a subscription change that comes before its message, as Rocket.Chat sends it), the wait while the room catches up after a reconnect or a resume (also for a room opened meanwhile, a first page in flight across it, a catch-up started during a sync, a `load_older` page meanwhile, an import during the reload after a failed message sync), a failed message sync (the timeline loaded again), the question to the server about an unread state no loaded row explains (a message deleted before the room was opened, an unread count with nothing behind it, the user's own rename, the message the answer brings, a failed question asked again at the next sync and not before, a second unread state while a question runs, the room hidden meanwhile, none for a mark sent from here, the user's own messages explaining nothing, an unread count answered with nothing and marked later (its message deleted after the answer, answered while hidden, during a catch-up or with a replaced timeline), a failed question asked again when shown and for a later state, none while hidden, an answer filling in below the newest report, an old answer after a reopen, a favourite toggled meanwhile; the three-second wait before it, with the tests' clock: a message within it, its end, a second state, hiding the room, a favourite, a busy room the user reads along), a resume, an explicit mark, rooms without a last seen time or a shown unread message, an empty open room in the resync's room syncs, the rule switched while a room is open, rule A not waiting for a catch-up |
| `messages.rs` | What a row carries and how a message is sent: every attachment kind the dev server produced (`tests/fixtures/f1/`, over REST and over the room stream: images with and without a caption (its markdown parsed), a file, audio, video, quotes, a quote of a quote and of a picture, a link preview, a removed file; addresses absolute, of this server and without credentials, no inline preview), reaction keys and a custom emoji's picture, `can_react`, the ephemeral mark, `first_page_loaded` under an own send, slash commands never posted (also with quotes, before the room's rules), escaped slashes and closed code blocks, the limit on the final text, quote replies as the server gets them (one and two quotes, a channel and a direct message, with and without `Site_Url`, a `Site_Url` without a scheme ignored), quotes refused (an unknown id, another open room's message, a pending one, this room's system, removed, undecrypted and ephemeral rows), a failed quote reply retried with the same text, server refusals without text (send and history page, also in their log lines; the account stays signed in) |
| `host_fields.rs` | What the first Android screens had to guess: the list's `loaded` (a held load, a server without rooms, a reconnect, a sign-out), folded marks under both schemes (a room that hides its unread state), `room_name` (a channel and a direct message shown by their full names), `AccountInfo.server_version` (probe, the first load, session, sign-out), the reading state and `first_unread_id` (each row, a mark, a new message, a state changed after a mark, a room unread by its threads, rule A also hidden), drafts, `AvatarChanged.discussions` (also by a subscription's `prid`), the debug lines of automatic marks, no address in a network or history error |
| `threads.rs` | Threads (F4 part 1): opening by a parent, by a reply (the parent fetched after the answer) and by an unknown id (fetched before it), the refusals in their order (a 300-byte id or `tmid`, Rocket.Chat's bare 400, another room, `error-not-allowed`, a proxy's 403, a rate limit, a failed own message, an unknown room, threads off), the checks again after the fetch (threads turned off, the room removed, a sign-out), a cancelled open, the room kept open under a thread and after its last room handle, pages and their retry, parent fetch errors that keep the thread and the answers that end it, `load_older` retrying the parent, a live reply in the thread and the room row's summary, replies with and without `also_to_room` (and a quote of the parent), a failed reply retried from either handle and discarded, a deleted reply and a removed parent, L13b (an own parent kept when the delete's read-back fails), room ends and sign-outs ending threads, two handles on one thread, `mark_read` (one `chat.readThread` at a time), the read rule (each of rows (a) to (e), the state armed on a listing and re-armed on an `lr` move, accounted for only by a read sent after it: an ordinary reply costs one question and one mark, an unread thread opened costs only its first page (also with the parent's `tlm` ahead), a first page asked before the listing does not count, a reply with or before its listing and after a resume, a reply held back by the preview parser and overtaken by a later one, the own reply or live, the replies a question fills in below the report waiting for their report (each of two; not the user's own, one above the report, any with nothing reported; not settled by a hidden handle; dropped when deleted, when the thread is unlisted, at a suspension and at a new viewing), a first page below a live report not waited for, a `load_older` page no read, an answer before a re-arm, a pending reply's report, a parent's `tlm` ahead asked about once (also after the guard), the question: its spacing (a whole grace period, also after a failed one and after one its timer sent), at once when explained, one at a time, none while a mark is in flight, its grace period kept across re-arms, ended by its own timer, none while hidden or catching up, its answer kept to its thread, a failed one retried only at an occasion, the guard until the subscription changes, the retries of a failed mark, viewings that start over when shown again, at a reconnect and a suspension, reports of hidden handles, no room mark from a thread), the dev server's payloads (`tests/fixtures/f4/`), no reply text or name in logs (the rule's lines included) or errors |
| `thread_list.rs` | Following and the thread list (F4 part 2): `follow_thread` from a room, a thread and a list handle (one request, no read-back, the new state in every copy when it returns, also with the server's re-broadcast first; a reply's id; a removed parent, refused on a room or thread handle and followed from a list row whether the room holds its copy or not; an unlisted or over-long id, a rate limit; an open thread whose parent the room's page lacks shows the new state), a parent with its followers cut (`Unknown`: follow and unfollow), `Follow`/`Unfollow` in the message actions by state, the list's filters, search text, pages, end and its 500-row cap (a message of another room, a hidden type and a 300-byte id in an answer left out; a page that crosses 500 cut; a thread bumped between two pages listed once; a page that adds no row answered `true` with `has_more`; `load_more` with threads off refused before a request), rows kept live by parent changes, the subscription's marks and the real-names setting with no insertion, a listed thread opened with no request before the answer, the search text, a parent's text and its author's name never in a log line or an error (over 1,000 characters `InvalidArgument`), lists ended by detach, the room's end, a sign-out and a held page, the dev server's payloads (`tests/fixtures/f4b/`) |
| `cleartext.rs` | `http://` refused except loopback unless allowed: the probe, configured and restored accounts, the switch turned off during a session (the client dropped by a suspension or a refused start, a sign-out's revoke), a download's redirect |
| `lifecycle.rs` | Suspend, resume with a delta, re-watching, late results, network changes |
| `log_helper.rs` | The tests' log helper: a reading after the sink dropped lines fails and says so (a binary of its own: it drops lines on purpose) |
| `stuck_writer.rs` | Suspend and resume with a close that hangs behind a DDP writer blocked on a full socket (8 MiB frames: a binary of its own, so that they do not slow the others) |
| `signout.rs` | Logout and revoking, the purge with a failing store, removing a server |
| `mock_rc_session.rs` | The mock against a real `rocketchat` session |
| `log_sink.rs` | `set_log_sink` under the real global dispatcher |

They skip themselves when a proxy from the environment would carry their
requests to 127.0.0.1.

The live tests (`tests/live.rs`) drive the exported API against the dev
stack of `CLAUDE.md`, one `Rustket` per simulated device, with REST calls
only for set-up and checks (rooms are new, uniquely named and deleted
afterwards): password login and the room list, the e-mailed two-factor code
(read from Mailpit, `RUSTKET_TEST_MAILPIT`, which the probe test also uses
as a server that is not Rocket.Chat), a message between two users,
paging 60 messages, a suspension with a delta on resume, logout revoking the
token and `remove_server`, a restore at start, a wrong password, a visible
room marked read (rule A, and rule B after its first unread was reported),
a quote reply (the server's quote attachment names the quoted id; a command
refused) and an uploaded picture read back as an `Image` (made over REST)
in rooms named `f1-…`, a thread opened, paged (60 replies) and replied in
(also to the room), a thread opened by a reply's id, and a thread marked
read by call (the room header's `unread_threads` unlists it) in rooms named
`f4-…`, a thread marked read by the facade once its rows were reported, and
a reply with a link that stays unread until it was reported (skipped when
the server's `API_Embed` is off), a thread followed and unfollowed from
the room and from a thread list, and the thread list's filters and search
against what the server lists, in rooms named `t2-…`,
the probe, and an OAuth browser login through Keycloak
(`RUSTKET_TEST_KEYCLOAK`; that test skips itself when the server has no
`keycloak` service or Keycloak does not answer, also with
`RUSTKET_REQUIRE_LIVE`). A SAML browser login through Keycloak runs only
after `dev/setup-saml.sh` has switched SAML on (and skips itself
otherwise); switch it off again with `dev/setup-saml.sh --off`. The
Keycloak and SAML tests follow the server's
`Accounts_OAuth_Use_Modern_Flow` (off on the dev server):
`dev/setup-modern-flow.sh` switches it on and
`dev/setup-modern-flow.sh --off` restores it. Their browser sends
`X-Forwarded-Proto: https` to the Rocket.Chat server, since the server, in
production mode as the dev server runs, sets its OAuth session cookie only
for HTTPS. Without
`RUSTKET_TEST_SERVER` every test prints a SKIPPED line and passes; with
`RUSTKET_REQUIRE_LIVE` also set it fails instead:

```sh
RUSTKET_TEST_SERVER=http://localhost:3000 cargo test -p rustket-ffi --test live
```

**CI** (`.github/workflows/mobile.yml`, on pushes and pull requests that touch
the shared crates, `mobile/`, `Cargo.toml`/`Cargo.lock`, the workflow or the
Android release's scripts and workflow):

- `android` (ubuntu-24.04): installs NDK 27.0.12077973 if absent and
  cargo-ndk 4.1.2, validates the Gradle wrapper, runs the tests of the
  release scripts (`test_play_upload.py`, `android-signing-init-test.sh`
  with shellcheck), runs clippy for
  `aarch64-linux-android` with `-D warnings` (the Android-only code is
  compiled out of `ci.yml`), `build-rust.sh` with `--locked`, then Gradle
  with `skipRustBuild` and `requireHostLib`: `assembleDebug
  assembleRelease testDebugUnitTest lintDebug assembleDebugAndroidTest`.
  Checks 16 KB alignment of `librustket_ffi.so` in the debug APK
  (`zipalign -c -P 16`) and of the LOAD segments of the 64-bit libraries
  (`llvm-readelf`, 0x4000); proves the release signing path with a key made
  in the job (`bundleRelease`, `release-artifacts.sh check` with the
  checked-out commit, `git rev-parse HEAD`, as `EXPECT_REVISION`, `sign` and
  `verify`, then the same through Gradle's signing configuration); uploads
  the debug APK (14 days). The toolchain steps (Rust, rust-cache, JDK, the
  wrapper check, the NDK, cargo-ndk) are the composite action
  `.github/actions/android-toolchain`, shared with `android-release.yml`.
  Gradle's downloaded plugins and libraries (`~/.gradle/caches/modules-2`)
  are kept between runs of this job with `actions/cache`, saved when the job
  succeeds: without them every run asks Maven Central for all of them, which
  now and then answers 429 to the runners and fails the job before any test.
  Gradle's build cache is not kept (it would hand a run the task outputs of an
  earlier one), and the release workflow keeps nothing.
- `ios` (macos-26, Xcode 26.6 pinned as in `release.yml` and
  `app-store.yml`): checks that `MARKETING_VERSION` in `project.yml` equals
  the Cargo version; XcodeGen 2.49.0 from its release zip, verified by
  sha256; clippy for `aarch64-apple-ios` with `-D warnings`; `build-rust.sh`
  with `--locked`; `xcodegen generate`; `xcodebuild test` on the iPhone of
  the newest iOS runtime the pinned Xcode's simulator SDK supports. The Xcode
  pin moves together with the other workflows (docs/app-store.md, Xcode pin).
- Every step that can fail appends its output to one log; on failure the
  last step turns compiler errors (`path:line: error:`) and the
  cargo-oriented patterns of `.github/scripts/test-annotations.py` into
  annotations, readable without access to the job logs.
- Instrumented Android tests do not run in CI (no emulator).
- The workspace jobs of `ci.yml` build and test `rustket-ffi` on the desktop
  hosts like any other member.

## Releasing for Android

One build, two places: every Android release is one workflow run
(`.github/workflows/android-release.yml`) that builds, from one commit, a
signed universal APK for a GitHub release and a signed app bundle (AAB) for
Google Play, with one version and one certificate. A tester may install
either; since both carry the package `io.github.sokolcloud.rustket`, the same
signing certificate and comparable version codes, an installed copy takes an
update from either place when the update has a higher version code (that Play
offers its update to a copy installed from GitHub is still to be confirmed on
a device, with a tester on the internal testing list). Android releases are
independent of the desktop's `v*` releases, but both are made from one
branch: Android tags are made on `main`. Since `<version>` must equal the
workspace version, Android X.Y.Z can be tagged only between the desktop's
"Release X.Y.Z" commit and the next version bump.

### Versions and tags

- Tag `android-v<version>-<build>`, for example `android-v0.4.0-1`:
  `<version>` must be the `[workspace.package] version` of `Cargo.toml`
  (plain `MAJOR.MINOR.PATCH`), `<build>` a number from 1 to 99 without
  leading zeros. The next build of the same version is `-2`; a new version
  starts again at `-1`.
- `versionName` is `<version>+<build>` (`0.4.0+1`); `versionCode` is
  `major * 1_000_000 + minor * 10_000 + patch * 100 + build` (`40001`). Minor
  and patch must stay at or below 99 and the code at or below Play's limit
  2 100 000 000, so a later version or build always has a larger code. The
  Gradle property `rustket.buildNumber` carries the build number; the
  computation is `AppVersion` in `mobile/android/buildSrc` (unit tests run
  whenever buildSrc is rebuilt). Without the property a build is an ordinary
  one: the workspace version and version code 1.
- A version code is used once. Never delete and recreate a release or a tag
  to replace a build: tag the next build number.

### What a build records

A published APK or bundle says itself which build it is:

- Version name and code: the manifest (`aapt2 dump badging <apk>`).
- The commit: the manifest entry `<meta-data
  android:name="io.github.sokolcloud.rustket.revision">`, `git:<40 hex
  digits>`, from `GITHUB_SHA` (set in every workflow run; the workflows check
  out that commit). A build without it (a local one) records `unknown`; a
  `GITHUB_SHA` that is not 40 lower-case hex digits fails Gradle's
  configuration. The prefix keeps the value text: aapt2 would store an id
  such as `000…0123` as a number. Read it with `aapt2 dump xmltree --file
  AndroidManifest.xml <apk>`. The app shows it as the last line of the
  account screen (and on the debug diagnostics screen), `Rustket 0.5.0+1
  (fa70164)`, selectable; `BuildConfig.GIT_REVISION` holds it (empty without
  one). AGP's own `META-INF/version-control-info.textproto` is left out
  (`vcsInfo { include = false }` for release): AGP looks for `.git` at the
  Gradle root, `mobile/android`, finds none, and the file would only say
  `NO_SUPPORTED_VCS_FOUND`.
- The libraries: each `lib/<abi>/librustket_ffi.so` carries one GNU build ID
  (`readelf -n`, GNU or the NDK's `llvm-readelf`), and the bundle's
  `BUNDLE-METADATA/com.android.tools.build.debugsymbols/<abi>/librustket_ffi.so.sym`
  carries the same one, which is what lets Play match a crash report from
  that build to its symbols.

`release-artifacts.sh check` reads all three from both files and fails when
they disagree, when the revision entry directly under `<application>` is
missing or there twice or its value is not text of the form above (it reads
aapt2's dumps, which print strings unescaped, so it first refuses a manifest
that has a string with a line break), when a build ID is missing, when a
symbol file has no `.symtab` or another machine than its library, or when
the revision is not `EXPECT_REVISION`. The build job of
`android-release.yml` and `mobile.yml` pass the checked-out commit (`git
rev-parse HEAD` in the step), not the `GITHUB_SHA` Gradle read, so the check
also proves that the build recorded the tree it was built from; the sign
job, which checks the signed files again, passes the run's commit
(`github.sha`). It also refuses a debuggable APK or bundle.

### Third-party notices

The app carries the copyright notices and license texts of what it is made
of, as the desktop packages do (`THIRD-PARTY-NOTICES` from
`packaging/notices.py`): the asset `assets/THIRD-PARTY-NOTICES.txt` (in the
bundle `base/assets/THIRD-PARTY-NOTICES.txt`), shown by the account screen's
"Third-party notices" button on a screen of its own (a lazy list of blocks
cut at blank lines, read off the main thread; back returns to the account
screen).

- What it covers, in this order: a section of bundled entries, each title
  saying where the material is: the Rust standard library (statically linked
  into `librustket_ffi.so`), the emoji table and the BIP-39 word list
  (compiled into the library), the UniFFI Kotlin bindings (generated into the
  app's code from the templates of `uniffi_bindgen`, whose version the
  generator takes from the workspace's metadata) and the Material Icons path
  data in `ui/Icons.kt` (in the app's code); the Rust crates linked into the
  library (the normal dependencies of `rustket-ffi` for the Android targets,
  without the crates only procedural macros reach: `cargo tree -e
  normal,no-proc-macro` over `Cargo.lock`, then `cargo metadata`, with every
  license, copyright and notice file each crate ships, as for the desktop),
  followed by where the source code of each crate under MPL-2.0 is (its
  `repository` and crates.io; such a crate without a `repository` ends the
  run); the Android library families; the license texts.
- `packaging/licenses/rust-std.txt` is a copy of the Rust toolchain's notice
  for the standard library, assembled once from these sources (the generator
  only copies it): the parts "Short version for non-lawyers", "Longer
  version" and "In-tree files" of the toolchain's
  `share/doc/rust/COPYRIGHT-library.html` as plain text (it says which rustc
  shipped them), the crates the standard library is built with (licence and
  copyright lines, from the same file, the crates.io registry or upstream),
  the facts of `compiler_builtins`, and the licence texts it names that the
  generated file does not end with; its first lines say where each part comes
  from. The desktop's notices print the same file (`ASSETS` of the generator),
  so its table is the union over the targets a package is built for: Linux and
  macOS link the crates Android does, Windows fewer of them (its
  `windows_link` is the Rust project's own, `library/windows_link`).
  When a new toolchain changes the standard library's crates (the `.rlib`
  names under `lib/rustlib/<triple>/lib/` for the Android triples and the
  desktop's, other than the Rust project's own and other than `getopts` and
  `rustc_literal_escaper`, which only `test` and `proc_macro` use) or the
  notice in that HTML file, assemble it again the same way.
- The Android libraries come from the checked-in table
  `mobile/android/notices/libraries.txt`: one row per library family
  (Maven group or `group:artifact` prefix) with its license and copyright
  holder as the library's POM, its parent POM or the jar's manifest names
  them (or as the row's note says), and the notice files the row needs from
  the same directory (JNA's `META-INF/LICENSE`, the LICENSE file of the
  libffi sources in JNA for its `libjnidispatch.so`). JNA is dual-licensed
  and used under Apache-2.0. The `org.rustls` AAR is built from the crate
  `rustls-platform-verifier-android`, listed with the crates. The generated
  section is headed `Android library families (<n>)`: it counts rows, not
  modules.
- Every Gradle build runs `checkNoticesTable`, which compares the modules of
  `releaseRuntimeClasspath` with the table: a Maven module of the release
  runtime classpath that no row covers fails every build, as do a row that
  covers no module and a pattern with two rows (the generator refuses a
  repeated pattern too). Not checked, so their licence is read by hand: a new
  module inside a family the table already has, a local jar (`files(...)`)
  and a debug-only dependency.
- License texts come from `packaging/licenses` only (`Apache-2.0.txt`,
  `MPL-2.0.txt`, MIT in the script), never from the build machine, also for
  the crates that ship no license file (`jni`, `uniffi*`,
  `rustls-platform-verifier-android`). The final section prints the text of
  every licence id that a crate without a licence file, a table row or a
  bundled entry declares (the Rust standard library declares MIT and
  Apache-2.0, the UniFFI bindings MPL-2.0, the Material Icons Apache-2.0).
  The generator fails closed: a licence id without a text there ends the run
  naming the crate, row or entry that needs it; so do a crate with neither a
  licence file nor a licence expression and a missing notice file.
- `build-rust.sh` writes it after the Android libraries into
  `app/build/generated/notices/` (an assets directory of `main`) with
  `python3 -I packaging/notices.py --android <triples of $ABIS>`; python3 is
  required. `-o` writes a temporary file beside the output and replaces the
  output only when the whole text was written, so a failed run leaves no
  asset and no temporary file (`build-rust.sh` removes the directory first).
  Gradle's `checkNoticesAsset` fails a build (also with `skipRustBuild`) when
  the file is missing or empty. The output is deterministic: the same commit
  gives the same bytes.
- `release-artifacts.sh check` requires the asset in the APK and the bundle,
  byte-equal, with the generator's title, a Rust crates section with a count
  above zero, the `Android library families` section and the Apache License
  text, and prints `notices: <bytes> bytes, <n> Rust crates`.

### The key

- One RSA 4096 key (alias `rustket`, PKCS12 keystore, valid about 33 years)
  signs the GitHub APK and the bundle uploaded to Play, and is given to Play
  App Signing as the app signing key before the first roll-out, so the APKs
  Play delivers carry the same certificate as the GitHub APK. Play then also
  accepts uploads signed with it (no separate upload key).
- The owner creates it in his own terminal, outside any repository:
  `dev/android-signing-init.sh <new directory>` (for example
  `~/keys/rustket-android`). `keytool` asks for the password itself (twice,
  then once more to export the certificate); the script never sees it. The
  directory gets mode 700, the keystore `rustket-release.p12` and the
  certificate `rustket-release-cert.pem` mode 600. It refuses an existing key,
  a non-empty directory and a directory inside a git repository, and prints
  the certificate's SHA-256 fingerprint and the next steps.
  `dev/android-signing-init.sh --secret <directory>` writes the keystore as
  one line of base64 to `<directory>/keystore.b64` (mode 600) for the GitHub
  secret, without printing it. `dev/android-signing-init-test.sh` tests both
  with a throwaway key.
- Keep an encrypted copy of the directory away from the machine (the script
  prints a `gpg --symmetric` command) and the password in a password
  manager. A lost key cannot be replaced for GitHub installs: an APK signed
  with another key cannot update them (Play could rotate its key, GitHub
  users would have to uninstall).
- The key is never committed, never in a file of the repository, never on a
  command line or in a log. Locally, Gradle signs a release build when the
  environment has `RUSTKET_ANDROID_KEYSTORE` (path),
  `RUSTKET_ANDROID_KEYSTORE_PASSWORD`, `RUSTKET_ANDROID_KEY_ALIAS` and
  optionally `RUSTKET_ANDROID_KEY_PASSWORD` (default: the keystore's);
  some but not all of the first three fail the build; none leaves it
  unsigned (mobile/android/README.md).

### GitHub settings

In this order: the rulesets first, then the environments, the secrets last.
The `gh` commands name the repository (`-R sokolcloud/rustket`), since they
may be run from the key directory, which lies outside any repository.

A job with the signing key runs for every `android-v*` tag and every push to
`android-release-dry-run`, and the workflow file it runs comes from that
commit: whoever can push such a tag or that branch can change the workflow
and use the key (print the secret, or sign any code under a release's
version code). Hence:

- Settings → Rules → Rulesets → New ruleset → New tag ruleset, target
  "Include by pattern" `android-v*`, rules "Restrict creations", "Restrict
  updates", "Restrict deletions", bypass list: the owner only (Repository
  admin).
- New ruleset → New branch ruleset, target `android-release-dry-run`, the same
  three restrictions, bypass list: the owner only.

The environment rules keep every other branch, pull request and manual run on
another ref away from the key. Settings → Environments (an environment that a
run named before it was set up exists already, created by GitHub without any
rule: open it and check its rules rather than assume them):

- **`android-signing`**: Deployment branches and tags → Selected branches and
  tags → the tag rule `android-v*` and the branch rule
  `android-release-dry-run`. "Required reviewers": the owner, so that every
  job with the key (dry runs included) waits for his click (leave "Prevent
  self-review" off, or the owner's own tag would wait for somebody else;
  the unsigned build is kept seven days for that wait). Secrets:
  - `ANDROID_KEYSTORE_B64`: the content of `keystore.b64`
    (`gh secret set ANDROID_KEYSTORE_B64 -R sokolcloud/rustket --env android-signing < <dir>/keystore.b64`,
    then delete the file);
  - `ANDROID_KEYSTORE_PASSWORD`: the keystore password
    (`gh secret set ANDROID_KEYSTORE_PASSWORD -R sokolcloud/rustket --env android-signing`
    asks for it).
- **`google-play`**: Deployment branches and tags → the tag rule `android-v*`
  only (the dry-run branch never publishes, so it never reaches the Play
  key). Secret `PLAY_SERVICE_ACCOUNT_JSON`: the service account's JSON key
  (`gh secret set PLAY_SERVICE_ACCOUNT_JSON -R sokolcloud/rustket --env google-play < key.json`,
  then delete the file). Optionally a required reviewer, so that each upload
  to Play waits for a click.

Settings → Secrets and variables → Actions → Variables (repository):

- `ANDROID_SIGNING_CERT_SHA256`: the fingerprint the key script printed
  (colons optional;
  `gh variable set ANDROID_SIGNING_CERT_SHA256 -R sokolcloud/rustket --body "<fingerprint>"`).
  The sign job fails when the build's certificate is another one, so a wrong
  keystore in the secret cannot produce a release.
- `ANDROID_PLAY_RELEASE_STATUS` (optional): `draft` (default) or
  `completed`, the status of the release the workflow puts on Play's internal
  track. Set it to `completed` once the app is no longer a draft in Play
  (below).

### Google Play

The service account (once):

1. Google Cloud console, a project of the owner's: APIs & Services → Library →
   "Google Play Android Developer API" → Enable.
2. IAM & Admin → Service accounts → Create service account (no roles in the
   project), then its Keys → Add key → JSON. The downloaded file is the
   secret `PLAY_SERVICE_ACCOUNT_JSON`. (An organisation policy
   `iam.disableServiceAccountKeyCreation` blocks this step: lift it for
   this project, create the key and enforce it again; the policy stops
   only the creation of keys, a key that exists keeps working.)
3. Play Console → Users and permissions → Invite new users → the service
   account's e-mail → App permissions → add Rustket → "Release apps to testing
   tracks" and one app access permission, which the form requires: "View
   app information (read-only)", its default (the form then also ticks
   "View app quality information"). Account permissions: none. Granted
   permissions can take a while (hours) to reach the API.

The first release. A new app starts with a Google-generated app signing key,
and Play's API takes the first bundle of an app that was created in Play
Console. So the key is given to Play by hand **before the first tag**: a
bundle uploaded while the key was Google's cannot be rolled out afterwards
("An active app bundle was uploaded before you chose your app signing key"
on the release's preview page), and its build number is lost. That happened
to `android-v0.4.0-1` on 2026-12-03; the testers' first build is
`android-v0.4.0-2`, tagged after the key change.

1. Play Console → Rustket → Test and release → App integrity → App signing →
   "Change key" → "Export and upload a key from Java keystore". Download
   `pepk.jar` and the encryption public key offered there, bring both to the
   machine that holds the key directory, then run the PEPK command the key
   script printed (it asks for the keystore and the key password, both the
   same):

   ```sh
   java -jar pepk.jar --keystore=<dir>/rustket-release.p12 --alias=rustket \
     --output=<dir>/rustket-play-key.zip --include-cert \
     --rsa-aes-encryption --encryption-key-path=<encryption_public_key.pem>
   ```

   Upload `rustket-play-key.zip` in the same dialog (it is encrypted for
   Google, so it may be copied to the browser's machine) and press "Save".
   Do not keep "Let Google manage and protect your app signing key": Play
   would then sign with a key the GitHub APK does not have, and neither
   could update the other. While nothing is rolled out the dialog offers
   the full choice, and saving it replaces Google's key (also after the API
   has uploaded a draft, whose bundle is then refused as said above); what
   Play offers once a release is rolled out was not tried (its help speaks
   of a key upgrade only). If pepk refuses the PKCS12 file (it took it on
   2026-12-03), make a JKS copy inside the key directory, export from it
   and delete it:

   ```sh
   keytool -importkeystore -srckeystore <dir>/rustket-release.p12 -srcstoretype PKCS12 \
     -destkeystore <dir>/rustket-release.jks -deststoretype JKS
   java -jar pepk.jar --keystore=<dir>/rustket-release.jks --alias=rustket ...  # as above
   rm <dir>/rustket-release.jks
   ```

2. The same page afterwards: the app signing key certificate's SHA-256 (also
   the fingerprint in the Digital Asset Links JSON at its foot) is the key
   script's fingerprint, the repository variable
   `ANDROID_SIGNING_CERT_SHA256` (and the upload key certificate, if shown,
   the same). Only then go on.
3. Test and release → Testing → Internal testing → Testers: create an e-mail
   list with the testers.
4. Tag the first build (`git tag android-v0.4.0-1 && git push origin
   android-v0.4.0-1`). The workflow builds, signs, publishes the GitHub
   prerelease and uploads the bundle: the release appears under Internal
   testing → Releases as a draft named `0.4.0+1`. (Where Play does not know
   the package through the API, or the service account's permission is not
   in force yet, the play job ends with a warning that names the artifact
   `Rustket-0.4.0-1-android.aab`: download it from the run's summary page,
   Artifacts, and add it to a new release by hand; never the artifact of a
   dry run, those are named `…-dry-run`.)
5. Internal testing → "Preview and confirm the release": review it and roll
   it out to internal testing.
6. Internal testing → Testers → "Copy link" and send it to the testers: a
   tester has to open it and accept before Play offers the app, or an update
   of a copy installed from GitHub.

Later builds: tag `android-v<version>-<build>`; the play job uploads the
bundle to the internal track. Play accepts only releases with status `draft`
from the API while the app itself is a draft (never published on any track
after review, including the store listing and the app content forms); with
the default `draft` the release appears under Internal testing → Releases as
a draft, and the owner opens it, reviews it and presses "Roll out to
internal testing". Once the app has left draft state, set
`ANDROID_PLAY_RELEASE_STATUS` to `completed` and the workflow rolls each build
out to internal testers itself; a run with the status `completed` on a draft
app fails with Play's message ("Only releases with status draft may be
created on draft app") and the edit is discarded.

Automatic protection (Play Console → App integrity → Automatic protection,
a Play Integrity feature offered for apps that use Play App Signing) adds an
installer check to the APKs Play builds from the bundle: a copy of Play's
APK installed from elsewhere asks the user to get the app from Play. It does
not touch the GitHub APK, which the owner signs himself, and Play's own
installs keep working; it changes Play's APKs, though, so they are no longer
the same code as the GitHub build. Whether it stays on is the owner's
decision; Play may turn it on by default for new apps.

### The workflow

| Run | What happens |
| --- | --- |
| tag `android-v<version>-<build>` | build, sign, GitHub prerelease, Play internal track |
| push to `android-release-dry-run` | build and sign (with a warning and unsigned when the environment has no secrets); nothing is published |
| manual run from an `android-v*` tag | the same as the tag push when `publish` is ticked, else build and sign only; `play_status` overrides the variable |
| manual run on another ref | build only (input `build`, default 1); signing needs one of the refs above |

Jobs (ubuntu-24.04):

- `build` (no environment, no secret): the tag against the workspace version
  and the build number; the toolchain (composite action, no caches: a
  release starts from nothing, as `release.yml` does); the tests of the
  release scripts (`.github/scripts/test_play_upload.py`,
  `dev/android-signing-init-test.sh`); `build-rust.sh --locked`; Gradle
  `testDebugUnitTest lintDebug` (without the build number: the app's tests
  expect the ordinary version name), then `assembleRelease bundleRelease`
  with `rustket.buildNumber`; `mobile/android/release-artifacts.sh check` (the
  APK and the bundle carry the package, the version name and the version
  code expected (the workflow computes the code from the tag on its own, so a
  change to `AppVersion` that disagrees fails here), the checked-out commit
  as their revision, not debuggable, the same libraries with one build ID
  each and matching symbol files, the same third-party notices, 16 KB
  alignment and the
  bundle's 16 KB page-alignment setting). Artifact
  `android-unsigned` (7 days, longer than a wait for the signing
  environment's reviewer).
- `sign` (environment `android-signing`, tags and the dry-run branch only):
  runs no cargo, no Gradle and none of the app's code. Checks the secrets and
  the variable (a tag fails without them, the dry-run branch warns); checks
  the artifact's files and checksums; decodes the keystore into the runner's
  temporary directory (mode 600), signs the APK with `apksigner` (v2 and v3,
  after `zipalign -P 16`) and the bundle with `jarsigner` (SHA256withRSA),
  passwords only through the environment, then deletes the keystore (again
  in an `always()` step). `release-artifacts.sh verify`: valid signatures,
  one signer, v2 and v3, 16 KB alignment kept, the same certificate in both,
  equal to `ANDROID_SIGNING_CERT_SHA256`; then `check` again on the signed
  files. Artifacts (unarchived): `Rustket-<version>-<build>-android.apk`,
  `.aab` and `.sha256`, kept 30 days; a run that publishes nothing (a dry
  run) names them `Rustket-<version>-<build>-android-dry-run.*` and keeps
  them 3 days, so that they are not taken for a release. Signing
  here with the SDK tools rather than with Gradle keeps the key off the
  machine that ran the build scripts of the dependencies and the app's tests,
  as the desktop's signing jobs do.
- `github-release` (no environment; `contents: write`): refuses a tag that
  already has a release (a rerun of the whole workflow builds again and must
  not replace a published version code), creates the release "Rustket for
  Android `<version>+<build>`" with the APK and its checksum as a
  **prerelease** with `--latest=false`, then checks that it is a prerelease
  and that `releases/latest` does not name it.
- `play` (environment `google-play`, after the GitHub release):
  `.github/scripts/play_upload.py` (Python standard library; the token's RS256
  signature with `openssl`, the key on its stdin): a token for the service
  account, an edit, the bundle upload (Play must report the expected version
  code and the file's SHA-256), the internal track set to that version code
  with the status, commit; any failure after the edit was opened deletes it.
  Exit 3 (Play does not know the package: the first upload, or no access)
  ends the job with a warning naming the artifact to upload by hand while no
  other `android-v*` release exists, and fails it otherwise; exit 4 (the
  version code was used) and other failures fail the job; the GitHub release
  stays. At the very first tag the job may also fail with Play's 403 instead
  (the API not enabled for the project yet, or the service account's
  permission not yet in force, which can take hours): the next step is the
  same upload by hand, and the job is run again later to see the access work.
- `github-release` and `play` each run one at a time across all tags
  (concurrency groups), so two tags pushed together do not race in Play.
  GitHub keeps at most one run waiting per group: of three tags pushed at
  once, the middle one's job is cancelled and has to be re-run.

To try it: push any commit to `android-release-dry-run`
(`git push origin HEAD:android-release-dry-run`; a force push, `--force`, is
fine for this branch): the run builds and, after the owner approves the sign
job, signs and verifies; the signed files are the run's artifacts. The play
job and the upload script are not exercised there; the script's tests pin
their requests against a fake server.

### When a release run fails

- `build` or `sign` failed: nothing was published. If the cause was outside
  the commit (a secret, the variable, the runner), fix it and use "Re-run
  all jobs"; if the commit needs a change, tag the fixed commit with the next
  build number.
- `github-release` or `play` failed: use **"Re-run failed jobs"** only. It
  reuses the run's signed artifacts, so the GitHub APK and the Play bundle
  stay one build. Never "Re-run all jobs" once the release exists: it builds
  again and stops at `github-release`, which refuses a tag that has a
  release, and `play` is skipped.
- For a manual upload to Play, take the `.aab` artifact of the run attempt
  that created the GitHub release.
- If `gh release create` failed while uploading the files it may leave a
  **draft** release for the tag; `github-release` then refuses every re-run.
  Delete that draft (Releases → the draft → Delete) and re-run the failed
  jobs.

### The desktop updater and Android releases

The desktop app's self-updater (`crates/rustket/src/updater/github.rs`)
reads `releases/latest` (stable channel) or the 20 newest releases
(pre-releases on). An Android release must never be the repository's latest
release:

- As a prerelease (what the workflow creates) GitHub never returns it from
  `releases/latest`; in the list the updater skips its tag
  (`android-v…` is not a semantic version).
- If it were an ordinary release and became "latest" (for example after a
  hand edit that unticks "Set as a pre-release" and ticks "Set as the latest
  release"), every desktop app's update check would fail with "bad release"
  (its tag does not parse) until a desktop release is latest again. Do not
  edit Android releases that way; if it happened, mark the newest desktop
  release as latest.
- Pre-release users see only the 20 newest releases: 20 or more Android
  releases after the newest desktop release would hide it from them (the
  check then finds no update). A guard in the updater (only tags `v` +
  digit, or a longer list) is a separate decision.

## Push notifications (M5, designed)

Facts that constrain the design (Rocket.Chat 8.9.1 server code,
`apps/meteor/server/api/v1/push.ts`, `server/lib/notifications/push/`):

- **The official gateway** (`https://gateway.rocket.chat`) holds only
  Rocket.Chat's own APNs and Firebase credentials, so it delivers only to the
  official apps (closed source; near certain, not verified). Gateway mode, the
  default or a custom URL, needs cloud registration and the privacy terms;
  only the first URL of `Push_gateway` is used, and the choice between gateway
  and native is global for all tokens.
- **Native mode** takes an APNs certificate, key and passphrase only, not a
  `.p8` token key; sandbox or production is global (`Push_production`); the
  APNs topic is the token's `appName`. FCM uses the HTTP v1 API with a service
  account. Native FCM always adds a `notification {title, body}` block, so a
  backgrounded Android app gets the message shown by the system and its
  `FirebaseMessagingService` is not called: no decryption on Android without
  data-only messages.
- **`POST push.token`** takes `{type: 'apn'|'gcm', value, appName, id?,
  voipToken?}`. The token is bound to the hashed auth token of the session, so
  it is registered after every login and on every token rotation, and removed
  with `DELETE push.token {token}` before logout. `appName` must equal the
  bundle id on iOS (the APNs topic). The server keeps one document per
  `{token, appName}` and per auth token: one account per server per device.
  The client cannot read whether the server's pushes will reach it.
- **The payload** (`ejson`) carries `host`, `messageId`,
  `notificationType`, `rid`, `sender`, `senderName`, `type`, `name`,
  `messageType`, `tmid`, and for E2E rooms the ciphertext (`msg`,
  `content`). The title and text (truncated to 65 and 240 characters; the
  placeholder "Encrypted message" for E2E rooms) travel outside `ejson`:
  `aps.alert` on iOS, the FCM `notification` block on Android. `notId` is the
  APNs `thread-id` on iOS and a separate FCM data key on Android.
- **`push.get?id=`** is needed only in the id-only mode
  (`Push_request_content_from_server`, an enterprise setting); Community
  Edition always sends the content.
- **The room key** must come from `subscriptions.getOne?roomId=`: the cache
  strips room keys and the user's E2E keys from what it stores.

Two server-side options:

1. **Native mode with Rustket's credentials.** Works, but the server then
   serves only Rustket: official apps' tokens are rejected and deleted. Every
   admin would hold Rustket's APNs certificate (renewed yearly), and Android
   still gets no background decryption (the `notification` block). It suits
   organisations that build their own Rustket with their own identifiers,
   which must therefore be configurable at build time.
2. **A forwarding gateway** set as `Push_gateway`: it passes other apps'
   requests to the official gateway unchanged, routes Rustket's (APNs by
   topic; FCM by trying Rustket's Firebase project first or a token registry)
   and can send data-only FCM messages. It still needs cloud registration and
   sees titles, texts and E2E ciphertext of every workspace using it unless
   id-only mode is on.

Planned light entry point for the iOS notification service extension and the
Android FCM service: a small separate facade (`resolve_push(ejson, env)`,
reply and mark-read later) with REST only, no DDP, no sync and no cache
database. It reads the config to match the payload's `host` to a server,
reads the auth token and the E2E private key from the shared secret store
(the iOS keychain access group with the after-first-unlock policy; on Android
it initialises the secret store and `initTls` itself, since the service may
cold-start the process), fetches the room key, decrypts, and falls back to the
server's title and text on any error or near its deadline: on iOS the
notification content's title and body (`aps.alert`), on Android
`RemoteMessage.notification` (a data-only message from a forwarding gateway
has to carry them as data keys). Memory use in the
iOS extension has to be measured on a device.

## Localisation

The facade hands text over as keys with named arguments; the apps' strings
are generated from the desktop's locale files by the workspace crate
`crates/rustket-l10n`, a host tool that nothing shipped links (`rustket-ffi`
uses it only in a test).

**Inputs.**

- `crates/rustket/locales/*.yml`: the desktop's keys, each with en, ru, es,
  th and zh, read with the YAML parser rust-i18n uses (serde-saphyr). Another
  language the desktop may bundle in part is left out (the tool prints a
  note); a subdirectory or a `.yaml`, `.json` or `.toml` file, which rust-i18n
  would read too, fails the generator.
- `mobile/locales/*.yml`: mobile-only strings, same format, every key
  prefixed `mobile.` (and only those). They live outside the desktop's
  directory because its loader reads that one recursively. A desktop key is
  reused when its wording fits a phone (the SAML "Continue from browser" pair
  is `login.saml_browser_hint` and `login.saml_browser_continue`).
- `mobile/locales/allowlist.txt`: what is exported. One entry per line, `#`
  comments: an exact key, a plural base (`typing.and_others` for its
  `_one`/`_few`/`_many` keys), or `component.*` for every key under
  `component.` (plural groups as groups, `_fmt` date formats only when listed
  exactly). A base counts as a plural group when its `_one` or `_few` key
  exists; a lone `_many` key (`typing.typing_many`) is an ordinary key, and a
  form of a group (`typing.and_others_one`) cannot be listed by itself. The
  list holds every key the facade can emit: the rustket-ffi test
  `emitted_keys_exist_in_desktop_locales` (which takes the room-list sections,
  flags included, from the core's own order) fails for a key that is not
  exported or whose exported text uses a placeholder the facade does not
  pass. Desktop wording that makes no sense on a phone (windows, keyboard
  shortcuts, "click") stays out.

**Android output** (checked in, generated):
`mobile/android/app/src/main/res/values{,-ru,-es,-th,-zh}/l10n.xml` (English
is the default `values/`) and the table
`mobile/android/app/src/main/kotlin/io/github/sokolcloud/rustket/l10n/L10nTable.kt`.

- The resource name is the key with every character other than an ASCII
  letter, digit or `_` replaced by `_` (`preview.system.discussion-created`
  is `preview_system_discussion_created`); two keys with one name fail the
  generator, as does a name the app defines by hand (`res/values*/*.xml`
  other than `l10n.xml`) or `l10n_language`, the string through which each
  file names its language.
- `%{name}` becomes a positional argument. The order is the placeholder names
  sorted, the same in every language whatever a translation's word order:
  `preview.author` (`%{author}: %{text}`) is `%1$s: %2$s`. In a plural group
  the argument `count` is `%N$d`, the others `%N$s`; outside plural groups
  every argument is `%N$s`. A plural group whose form no `%{count}` selects
  (the desktop's relative times use `%{n}`) fails the generator.
- Plural groups become `<plurals>` with the CLDR categories Android selects
  for integers. Android selects them with the rules of the configuration's
  locale, so the resolver reads the strings through resources configured for
  the language of the file it resolves to (`l10n_language`): on a device whose
  language is not generated the English default is selected and formatted
  with English rules, as on the desktop. With that, the desktop's variants
  map so that every count gives the desktop's sentence:

  | Language | Desktop rule | Android items |
  |---|---|---|
  | en | `_one` for 1, `_many` otherwise | one ← `_one`, other ← `_many` |
  | es | as en | one ← `_one`, many ← `_many` (CLDR: whole millions), other ← `_many` |
  | ru | `_one` (1, 21, …), `_few` (2–4, 22–24, …), `_many` (the rest, 11–14) | one, few, many as named; other ← `_many` (fractions only) |
  | th, zh | always `_many` | other ← `_many` |

- A text comes out of `Resources` exactly as the desktop shows it: `\`,
  `'` and `"` are escaped, a leading `@` or `?` too, `&`, `<` and `>` are
  entities, line breaks and tabs `\n` and `\t`, other white space and
  control characters `\uXXXX`, and a space that aapt2 would trim or collapse
  (at either end or after another white-space character) `\u0020`. A literal
  `%` is `%%`; the app therefore always formats, also a text without
  arguments.
- The generator fails, naming the key, file or allowlist line, when an
  exported key lacks a language (or its text is empty or holds U+0000), its
  placeholders differ between languages, a plural group lacks a variant a
  language needs or `%{count}`, two keys share a resource name (or take a
  reserved one), a key is both a key and a plural base, or the allowlist
  names something that does not exist or a form of a plural group.

**Regenerate** after changing a locale file, a mobile-only file or the
allowlist, from the repository root, and commit the result:

```sh
cargo run -p rustket-l10n            # writes the files
cargo run -p rustket-l10n -- --check # fails if they are not up to date
```

The test `crates/rustket-l10n/tests/generated.rs` fails with that command
when the checked-in files differ from the generator's output (line ends
normalised, so a CRLF checkout passes).

**Resolving a text on Android** (`io.github.sokolcloud.rustket.l10n`):
`textResolver(context)` gives a `TextResolver` over `ResourcesStringSource`,
in the language of the generated file the context resolves to (see the plural
forms above); a screen keeps one per configuration.
`resolve(LocalizedText)` looks the key up in `L10nTable`, takes the arguments
by name in the table's order, resolves a nested `LocalizedText` first,
passes a `Count` as a number (it chooses the plural form; outside `Int` it
keeps its category), and inserts text as an argument only, so a `%` in a room
name or a preview comes out literally. `resolve(TextLabel)` returns a
`Verbatim` label as it is. An unknown key comes out as the key itself and a
missing argument as empty text (a missing count as 0), each logged once at
debug level by key and argument name, never with argument values. The
resolver's logic depends only on the `StringSource` interface; the JVM tests
run it with fakes and against the generated files (`TextResolverTest`,
`GeneratedStringsTest`).

The lookup through Android's resources (`ResourcesStringSource`, and the
language `textResolver(context)` picks) is checked by the instrumented test
`L10nResourcesTest`, which passed on an API 34 emulator. A device whose language list starts with a language the
app has no strings for gets English even when a later language of the list
is one of the five (for example Ukrainian, then Russian): the app declares
no locale filter, and the libraries it links carry translations that make
the first language count as supported. Traditional Chinese devices get
English: only `values-zh` (Simplified) is generated.

**Still planned:** the Apple output (`Localizable.xcstrings`, `zh` as
`zh-Hans`, the same allowlist and argument order) and a Swift resolver.

## Lifecycle

The session runner, the session-event dispatcher and the sync driver live in
`rustket-core`; each account's
actor drives them as the desktop app does.

| When | The host calls |
|---|---|
| The app goes to the background (iOS `applicationDidEnterBackground`, inside a background task; Android process-lifecycle `onStop`) | `Rustket.suspend()`, after `Room.set_visible(false)` for rooms on screen |
| The app returns to the foreground | `Rustket.resume()`, `Rustket.secrets_status()`, then `Room.set_visible(true)` for the room on screen |
| The platform's reachability callback | `Rustket.network_changed(online)` |

A visible room means one on screen with the app in the foreground. A host
that hides its rooms on the way out must show the one on screen again after
`resume`: otherwise it stays hidden, is never marked read by itself and its
unread divider does not move. A host that does not hide it lets the room count as
seen while the app is in the background, up to the suspension (under rule
A; under rule B only rows it reports count). Under rule B, report the rows
on screen again after `set_visible(true)` (`Room.message_shown`).

- **Suspend.** The app's flag is set first, then every account: its timers
  stop (sync retry, a deferred network action), the poll of a pending
  browser login pauses, room watches go, the runner is dropped and the
  session closes in the background within 2 s (a close can otherwise block
  on a full socket for the 60 s write timeout). A signed-in account becomes
  `Suspended` (connection `Offline`, sync `Idle`); other accounts keep their
  phase. The call waits up to 1 s for the config to reach the disk, and
  goes on regardless. It returns within about 3 s whatever the network does
  and runs to completion;
  `NotInitialized` before `start`; again while suspended it changes nothing.
- **While suspended** no account has, starts or restarts a session: a
  login, a token read or `reconnect()` that completes meanwhile leaves the
  account `Suspended`, and an account created or restarted meanwhile starts
  suspended. Requests already running finish and new REST requests are
  allowed (sending, history, read marks, assets); `logout` revokes over
  REST. Results of a sync of the closed session are dropped; history pages,
  sends and read marks still apply.
- **Resume.** Returns at once. Each signed-in account starts a new session
  (a closed DDP client cannot reconnect) once its old session has closed,
  never two at once. When it is ready, the account catches up with a delta
  sync since the last sync instead of the full load, unless nothing was
  loaded yet or the app was suspended for 24 h or more (measured on the wall
  clock, since the monotonic clock stops while the device sleeps); open
  rooms are brought up to date, watched again, their failed first pages
  reloaded, and a room visible again (or never hidden) is marked read when
  it is unread (under rule B once nothing is left to wait for: Rooms,
  above). Without a `suspend` before it, every live session reconnects now:
  after a freeze the old socket may be silently dead while still reported
  as connected. Does nothing before `start`.
- **Network changes.** An offline report is ignored (the sessions notice by
  themselves), except that it drops a report still waiting for the end of
  the app's 2-second interval. Otherwise each signed-in account runs a
  waiting sync retry now, reconnects its live
  session and restarts a connection attempt waiting in its backoff. The app
  acts at most once in 2 s and each account at most once in 10 s, since each
  reconnect resets the session's backoff; a report inside such an interval
  is acted on once at its end, so a handover from Wi-Fi to cellular is never
  lost. Ignored while suspended, and a suspension drops what was waiting.
- **A pending browser login across a suspension.** The poll stops between
  its requests (a login that a request already sent obtains is used or
  revoked); the pending login stays, with its 15-minute expiry, and its
  links are handled as at any time (a sign-in from one leaves the account
  `Suspended` until `resume`). `resume` starts the poll again with 5 more
  minutes of polling, or ends the login (`BrowserLoginEnded`) when it
  expired meanwhile.
  A browser login started while suspended polls from the resume on.
- **Cold start.** `start` restores each saved account from its stored token
  and runs the full initial load: `last_sync` is not persisted.

## Open items and unverified points

- Third-party notices: the iOS app has none yet. Nothing checks that
  `packaging/licenses/rust-std.txt` matches the toolchain of a build, of the
  Android app or of a desktop package (it says which rustc shipped the notice
  it copies; CI installs the current stable). On Android:
  - JSpecify's holder: its POM names only a developer.
  - Which icons of `ui/Icons.kt` are Material's path data was judged by
    their shapes (no upstream file offline to compare with).
  - The notices are shown as generated, hard-wrapped at 78 columns, so lines
    break unevenly on a phone.
  - A selection in the notices covers only the blocks on screen (Compose's
    lazy list).

- Threads (F4): the iOS app uses none of it yet. A thread list shows no thread
  started after it was opened and keeps the order of its pages (Rocket.Chat
  lists by the last reply); a new list shows them. The read rule has two windows no
  client closes: a reply the server saves after a `chat.readThread` was
  sent and before the server ran it is unlisted with the mark unseen (the
  server keeps no position per thread; the desktop has the same window);
  and in a room where a thread the user follows gets a reply more often
  than one question's round trip, without end, a visible thread waits (each
  `lr` move needs a question sent after it; the cost stays at one
  question per thread per 3 s). Two more cases are left as they are. What
  a thread's first page or a reconnect's sync brings in below a live reply
  reported while it was on its way is not waited for: the thread is marked
  before those rows were laid out (a room's range starts over in the
  sync's case; a thread's does not). And a thread the subscription lists
  only for a highlight word (the user does not follow it, so later replies
  move no `lr`) learns of a reply by the parent's `tlm` alone: a later
  reply that overtakes one held back by its preview closes that gap, and
  the thread is marked at its report. A host learns that a reconnect
  started a new viewing only from the account's `sync` (and the next
  snapshot): the snapshots carry no mark of a viewing, so after a catch-up
  so short that the host never saw `sync` leave `Idle`, a thread whose
  content did not change is reported again only at its next snapshot, or
  when it is shown again. The core keeps the newest 1,000 entries of
  each of the subscription's unread thread lists (`tunread`, `tunreadUser`,
  `tunreadGroup`): in a room with more unread threads than that, an older
  one shows no mark in a list or a row and is never marked by the rule
  (reading it leaves it unread on the server and the web; `mark_read` on
  its handle works); the desktop does the same. The live test with a link
  (`live_thread_reply_with_a_link`) did not exercise the preview delay on
  the dev server (the reply reached the thread within 100 ms); the mock
  tests do.

- Sizes of a row (above), two points left open and one decided:
  - A message whose id is longer than 255 bytes is not shown, so a member
    can post a message that the web shows and the phone does not (to
    moderators too); the core refuses such a record, so the desktop does not
    show it either. Decided with the message actions (F2): such a message
    stays out of `rows` and takes no action from the phone; a moderator
    removes it from the web. A row that takes no actions would carry an id
    the facade refuses everywhere else. A message whose sender's id is that
    long is a row since the bounded-input merge (the core drops the id: the
    row shows the sender by name, with an empty `Author.user_id`).
  - The room list's preview is made by the core (`room_list::preview`, the
    desktop's too), which flattens the room's whole last message before it
    keeps 120 characters of it: a message of up to the 1 MiB of text the
    core keeps costs that pass for
    its room at every computation of the room list. The facade cannot skip
    it without a core change (`room_list::compute` builds every row's
    preview; there is no option to leave it out or to bound it). The
    timeline header no longer builds it. Bounding it is a desktop-first
    change in the core.
  - Every publish rebuilds every row, so heavy messages below the bounds
    still cost a pass each time. The remedy is planned where the data
    enters (the protocol crate and the core, desktop first), not in the
    facade.

  Values only a server's administrator sets (the site name, login service
  labels and colours, custom emoji names) are not bounded.
- Nested callbacks on Android: a callback that runs on a Rust thread JNA
  attached for it (`rustket-cb`, `rustket-keyring`, a runtime worker) and
  makes Rust call another foreign callback on the same thread before it
  returns (replacing an observer from inside a callback drops the old one
  there, so its `uniffiFree` runs nested) lets the inner call detach the
  thread under the outer Kotlin frames (the JNA behaviour of Facade rules).
  What ART does then is not checked on a device; the app does none of this
  today.

- Not run on a device yet: the R8-minified release build (checked
  statically in the dex) and the facade's M2 API. The Android app calls its
  server, login, link and lifecycle parts, the room list (with
  `fetch_asset` for avatars) and open rooms, run so far on an API 34
  emulator against the dev server only (no HTTPS server, no SAML or CAS
  login). The
  legacy PKCS12 of the Android TLS test (3DES, SHA-1 MAC) was chosen for
  Android's PKCS12 loader; that it loads on API 26 is not verified (the
  device runs Android 17).
- Keychain on the simulator: the test for `withAppleKeychain` only prints the
  backend it gets in an unsigned (ad hoc signed) simulator host; on a device
  it is `platform`.
- The `server_info` tests (Rust and Kotlin) and the facade's integration
  tests use servers on 127.0.0.1 and skip themselves only when a proxy set
  through environment variables would carry those requests (`HTTP_PROXY`,
  `ALL_PROXY` and the like, with `NO_PROXY` lacking 127.0.0.1). reqwest also
  uses the macOS and Windows system proxy, which they do not check: on a
  developer machine with a system-wide proxy they fail instead of skipping.
- Cleartext: decided (Cleartext, above): the facade refuses `http://`
  except loopback unless the host allows it. Android's cleartext policy
  still does not apply to the core's sockets (the manifest has no
  `usesCleartextTraffic`; the platform verifier AAR's network security
  config is the one that applies to Java code), so the switch is the only
  guard; the Android app turns it on only in its debug build
  (`setAllowCleartext(BuildConfig.DEBUG)` at start), so a release build
  refuses `http://10.0.2.2:3000` with `mobile.add_server.https_only`.
- Certificates: an untrusted certificate is `Certificate { host }`; mobile
  offers no way to trust one (the presented chain is dropped), so a server
  with a private CA works only when the device trusts that CA. Whether the
  Android platform verifier honours user-installed CAs is not verified.
- The shared `rocketchat://` scheme: the server hard-codes
  `rocketchat://auth` for browser-login returns, so neither an app-specific
  scheme nor a Universal Link / App Link is possible. With the official
  Rocket.Chat app installed, a return outside an authentication session
  (the browser fallback, a link opened elsewhere) may reach either app (iOS
  picks a handler, Android shows a chooser or uses a default), and its
  credential token with it. The facade limits what a stray or forged link
  can do: a login link counts only for a matching pending browser login of
  that account (the core's deep-link rules), a link carrying an account's
  token needs the user's confirmation, and a second such link cancels the
  login. That a token may reach the other app stays a risk. That
  `ASWebAuthenticationSession` and the Auth Tab keep the return inside the
  session is not verified on a device.
- Marking read: both rules are implemented (Rooms, above); rule B is
  checked against the mock server and live, and on an API 34 emulator with
  the Android app's Compose list reporting its rows (not on a device, not
  with SwiftUI yet). The desktop's rule is implemented again
  in `rustket-ffi` (`account/reading.rs`), not shared with
  `crates/rustket`. Open points of rule B:
  - The core's catch-up time (`Timeline::last_updated_at`, `docs/protocol.md`,
    History) counts a new session's `Ready` as "streams whole", but the open
    rooms' watches (their `deleteMessage` streams) are subscribed only after
    it (`rooms::on_reconnect`, beside `resync_on_ready`; on the desktop the
    full load races `watch_task`). A deletion made between the server's read
    of the resume's room sync or first page and the watch's `ready` is in
    neither: a window of a few hundred ms. Not handled.
  - A `Degraded` whose down timeline stream is removed rather than restored
    is followed by no `Resync` (the session counts only a restoration), so
    the core's "events may be missing" stays set and every open room stays
    held until the next `Resync` of any kind (at the latest the next
    reconnect or resume). The desktop reaches it by
    ordinary room switching against a server with the DDP rate limiter
    (`docs/protocol.md`, Rate limiting): a room watch is seven
    `stream-notify-room` subs and a connection may make 40 per 40 s, so
    the sixth room opened within 40 s gets its last subs refused
    (`messagesImported` among them, a timeline stream); the user then leaves
    that room before the retry, its watch is dropped, `Degraded([])`
    follows and no `Resync`. From then on every room opened stays held,
    its first page does not end the hold, and its live messages no longer
    move its time. The cost, at the next reconnect: each open room's room
    sync asks from the time the room was opened or last caught up instead
    of from its last live message, so the answers are larger (every change
    the client already has since then; `chat.syncMessages` has no limit).
    No hole, and one request per room as before. Two ways to close it, not
    done: (a) in the core, remember the timeline streams of the last
    `Degraded`; when a new one lists none of them, all were
    `stream-notify-room:<rid>/…` of rooms with no open timeline (removed,
    not restored) and nothing else is missing, take a whole sign and have
    the dispatcher ask for one resync (`Followup::Resync`), whose room
    syncs end the holds; (b) in the session, count the removal of a visible
    Down stream like a restoration, so the monitor sends
    `Resync { StreamsRestored, complete: true }`, which reverses the
    contract `failed_watch_room_reports_nothing` pins on purpose.
  - Rows that enter a timeline outside a sync keep the range: messages an
    import brings (`messagesImported`, the timeline reloaded) and rows
    unhidden by a setting or the room's hidden system message types. Such
    a row can become a first unread inside the range, and count as seen,
    only when every reported row newer than the last seen time is the
    user's own or hidden. Rare; not handled. The same holds for a live
    message that arrives before its subscription change with a time below
    the newest report (the user's own reply was reported first, the
    other's message broadcast late after its URL preview): it counts as
    passed over and the room is marked without its row. With Rocket.Chat's
    usual order (the subscription change first) the question of row (e)
    brings it and the range starts over, so this needs the message first;
    not handled.
  - A mark reads everything the server holds at that moment
    (`subscriptions.read` moves the last seen time to the server's now), so
    when the subscription change of a new message arrives before the
    message and another loaded unread row explains the state, reporting the
    first unread also reads the message not yet arrived, which the user
    never saw. The desktop behaves the same. Waiting while the unread count
    exceeds the loaded unread rows from others would cover counted rooms
    (direct messages, mentions); not done. Likewise the mark after an
    empty answer of row (e) reads a message stored after the answer was
    made. The three-second wait of row (e) widens this window by one case:
    a message whose broadcast is slow (the server waits for its URL
    preview) followed within the wait by a faster one from someone else;
    reporting the faster one at the bottom marks the room and with it the
    slow message, which was never on screen.
  - Every automatic mark logs a debug line (target
    `rustket_ffi::account::rooms`, "automatic mark") with what asked for it
    (`cause`: open, shown, report, change, sync, reconnect, answer, again,
    rule switched), the rule, the table's row that let it through and the
    positions it judged by (the first unread's id and time, the oldest and
    newest row reported in this viewing with their ids, the first unread
    noted as seen, `ls`, what a mark sent from here covers); an explicit
    mark ("explicit mark"), each change of a handle's visibility ("handle
    visibility") and, at trace level, every reported row ("row reported")
    have theirs. Ids and times only. A walk on the emulator (S12, its
    report) saw only marks the table allows; a room read on the server by
    the same user elsewhere (a message posted from another client marks
    the room read there) changes `ls` with no such line.
  - Every automatic thread mark ("automatic thread mark") and every
    question of the thread rule ("thread question") logs a debug line
    (target `rustket_ffi::account::rooms::threads`) with the table's row,
    the thread's id, `held`, the newest row reported in this viewing, N,
    the parent's `tlm` and the number of replies brought in below that
    report not reported yet (never their ids); a question's answer logs the
    same number; a failed question or mark logs its kind, and at
    trace level every reported thread row ("thread row reported"). Ids and
    times only.
  - Row (e) costs one `chat.syncMessages` per unread state that stays
    unexplained for three seconds while the room is visible: a deleted
    message, an alert with another cause, a message slower than that.
    Without the wait it would be one per incoming message in a room the
    user reads along (Rocket.Chat sends the subscription change before the
    message), next to the mark, against Rocket.Chat's default REST limit of
    ten calls a minute per route and client address. A question that failed
    is asked again only at the next sync, reconnect or show: a room whose
    questions keep failing (the endpoint refused for that room, also by
    that limit) waits until `mark_read`. The places where a failed question
    is asked again overlap (a reconnect starts a new viewing and ends with
    a sync), so the facade tests pin them as a group and a unit test the
    sync alone. A room closed while its question runs and opened again
    asks its own question (after the wait) while the old one may still
    run; the old answer is dropped.
  - The catch-up's starts overlap by design (a reconnect has a connection
    event and a resync; a resume the suspension, a connecting event and a
    ready session); the tests pin the groups, not every start. A session
    that never syncs again keeps open rooms waiting until the next
    session's sync, and a sync task that is lost (a panic) leaves the sync
    driver busy, so no sync ends a catch-up (a weakness of the driver).
- A cold start runs the full initial load (`last_sync` is not persisted);
  how long the server keeps the deletion records a delta after a long
  suspension relies on is not verified (the facade loads in full after
  24 h).
- `retry_send` sends the same message id again; how the server answers a
  duplicate id when the first send did arrive is not verified.
- Browser logins: OAuth (legacy and modern flow) and SAML (modern flow on
  and off) run against Keycloak in the live tests (SAML after
  `dev/setup-saml.sh`, the modern flow after `dev/setup-modern-flow.sh`; the
  dev server has both off). The browser is played over HTTP and sends
  `X-Forwarded-Proto: https`. In the legacy OAuth flow the server sends the
  link; otherwise the test builds the link the web app's script opens with
  the setting on (after `loginCode.redeem` for OAuth, from the
  `/saml/<token>` page for SAML), and for SAML with the setting off a link
  the server would not send. Not verified live: the web app's scripts
  themselves and its own sign-in ("sign in with browser", "Continue from
  browser"), popup-style custom OAuth, an address other than `Site_Url`,
  OAuth and SAML two-factor, the legacy SAML return (a link with the
  client's own token), CAS (mock server only).
- SAML cannot finish by itself on a Rocket.Chat 8.9.1 server with
  `Accounts_OAuth_Use_Modern_Flow` off (Browser login, above). Decided: the
  facade flags the service there (`LoginService.offer_browser_continue`),
  still starts it, and the host offers "Continue from browser" while it is
  pending, as the desktop app does. Open: what servers before 8.9.1 do with
  the poll (their source is not at hand; `docs/protocol.md` says the poll
  works before 8.9.1's security hotfix, which the changelog does not
  confirm), so from which version the poll stopped working; whether an 8.7
  server with the setting on (not flagged) hands SAML back; whether a
  mobile authentication session sees the web-app session the SAML login
  left in the browser.
- Popup-style custom OAuth in the modern flow (known from the server's
  source): the facade opens `/oauth/<service>?loginClient=desktop` for
  every OAuth service, but for a custom service whose login style is
  `popup` (the server's default for a new one) the server ends the login on
  a page that posts the result to `window.opener`, which an authentication
  session does not have: no link comes, the login expires after 15
  minutes, and each attempt of a user without two-factor leaves a login
  token on the server.
  On 9.0 this is the only OAuth flow. Not handled yet.
- The modern OAuth flow needs an account whose address is the server's
  `Site_Url`, at the root of its host (the server's OAuth callback and its
  last page are built on `Site_Url`, the last page on its origin only, its
  session cookie is set for the host the login started on, and the link
  names only the web page's origin, which `handle_url` compares strictly,
  path included) and a server reached over HTTPS (the session cookie is
  `Secure` in production mode, which the released server images run; seen
  live: over plain HTTP the login ends on `/login`). Otherwise the login
  ends on the server's login page or its link is `Ignored`, and the login
  expires after 15 minutes. The same address limit holds for SAML's own
  link with the setting on (its `/saml/<token>` page is on `Site_Url`, and
  the link names only that page's origin) and for "Continue from browser".
  The Site_Url part is known from the server's source only (the
  dev server's `Site_Url` is the address the tests use).
- A second Token link (known from the server's source): the web app runs
  the hook that passes its session on (`useShareSessionWithOtherClients`)
  on every page, also on the modern OAuth flow's last page. When the
  authentication session's browser already holds a signed-in web app of
  that server, that hook may open a Token link with the browser session's
  account while the page still redeems the code: the confirmation then
  shows that account, and the redeemed token stays valid and unused. An
  ephemeral authentication session avoids it, but "Continue from browser"
  needs a shared one; which a host uses for which service is not decided.
- A refused confirmation of a Token link leaves the link's token valid on
  the server (seen live): the facade does not hold it, and in the modern
  flow it is the user's own fresh login. Only a login the facade obtained
  for a confirmation (a SAML link's) is revoked.
- Not in the records yet: the server's `Message_GroupingPeriod` (the
  Android app groups messages with Rocket.Chat's default, 300 s), whether
  the server counts every message of a room in `unread` (the app's unread bar
  gives a number only for direct conversations), the display format of a
  message timestamp (only the point in time, `TextSpan.timestamp_ms`), and
  the desktop's own texts of omnichannel system messages (the facade shows
  the core's texts for them).
- Attachments, what the desktop shows and the records do not (yet):
  pictures of other hosts (an integration card's `image_url` or
  `thumb_url`, a link preview's image; the desktop fetches them anonymously
  through its download guard, which would tell those hosts the device's
  address), a card's colour bar and fields, a collapsed attachment
  (`collapsed`), the markup of a card's `text` and `pretext` without a tree
  (the desktop's mrkdwn subset with `<url|label>` links; the facade shows
  plain lines; captions are parsed with the core's markdown parser, which
  the desktop uses for quotes, not with its mrkdwn), and a file
  of a message without attachments (`file`/`files` only: the desktop shows
  none either). The desktop bounds no text that comes as an `md` tree
  (`blocks_for(md)`); the facade does (Sizes of a row). Downloading,
  opening and sending files are later slices.
- Open questions, with the default the code implements: a way to trust a
  certificate (none); one account per server (yes: `ServerExists`); the
  browser-login return (the shared scheme, with the confirmation above); a
  full load after a long suspension (24 h); an encrypted room whose server
  allows unencrypted messages (refused like any encrypted room:
  `EncryptionRequired`); the room-list settings offered
  (group by type, unread on top, sort, real names; the Rocket.Chat
  indicator scheme by default, no setter); when to suspend (every move to
  the background, no grace period in the facade).
- A server whose WebSocket endpoint answers with an error (for example a
  404 from a proxy that passes only REST) leaves a signed-in account's
  `connection` alternating between `Connecting` and `Reconnecting` for
  ever: the core's session runner gives up only on a rejected token, a
  certificate, TLS or URL error (`rustket_core::session::runner`), and
  retries anything else with a back-off growing to 60 s. `connection` never
  becomes `Failed` and the room list stays empty (the initial load needs a
  session); `Reconnecting.reason` says why (`Server`, "WebSocket handshake
  answered with HTTP 404"), so a screen can show it next to the attempt
  count and the next retry (`retry_in_ms`). The reconnects of a session
  that was up once carry no reason (the DDP client reports only a text).
- `server_info` and `probe_server` use the default REST timeout (60 s per
  call); mobile may want a shorter probe.
- A host store that calls back into `secrets_status` from inside a store
  method waits until the core's probe timeout (20 s).
- `initTls` keeps the `Context` it gets for the life of the process: pass the
  application context.
- Keystore key errors: on API 33+ a key blob the TEE rejects
  (`KM_ERROR_INVALID_KEY_BLOB`) maps to `ERROR_KEYMINT_FAILURE`, not
  `ERROR_KEY_CORRUPTED` (AOSP `KeyStoreException.java`), so it stays
  `Unavailable` and the core stays on memory-only secrets; `isTransientFailure`
  is false also for errors that may pass, so it alone is not a reason to drop
  the key. An invalidated key at lookup arrives as a bare
  `UnrecoverableKeyException` and is treated as transient (the key needs no
  user authentication, so the keystore should not invalidate it). Below
  API 33 only `KeyPermanentlyInvalidatedException` is recognised. The
  instrumented tests do not reach these paths.
- iOS app version: `MARKETING_VERSION` in `project.yml` is kept by hand; CI
  only checks it against the Cargo version.
