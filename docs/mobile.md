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
| `crates/rustket-mock-rc` | The facade tests' mock Rocket.Chat as a program, for tests that are not Rust (Build and test) |
| `mobile/android` | Gradle project, app `io.github.sokolcloud.rustket` ([README](../mobile/android/README.md)) |
| `mobile/ios` | XcodeGen spec and SwiftUI sources, app `io.github.sokolcloud.rustket`, and the Swift package `RustketKit`, the app without its views ([README](../mobile/ios/README.md)) |
| `.github/workflows/mobile.yml` | CI for the Android app |
| `.github/workflows/ios.yml` | CI for the iOS app: `RustketKit` on Linux, the app in the simulator of a Mac |
| `dev/ios-ci.sh`, `dev/ios_sheet.py` | Fetch the pictures of a CI run; contact sheets of them (Build and test) |
| `.github/workflows/android-release.yml` | Signed Android releases for GitHub and Google Play (Releasing for Android) |
| `.github/workflows/ios-release.yml` | The iPhone app for TestFlight (Releasing for iOS) |

Bindings: Kotlin package `io.github.sokolcloud.rustket.ffi` (file
`rustket_ffi.kt`), Swift module `RustketCore` (`RustketCore.swift`, plus the C
module `RustketCoreFFI`: `RustketCoreFFI.h` and its module map). Both are
generated at build time and never committed (`crates/rustket-ffi/uniffi.toml`).

## State

| Milestone | Content | State |
|---|---|---|
| M0 | Library builds; `hello` from Swift and Kotlin; CI | Done. Both apps build; CI runs on pushes (`ci.yml` on the desktop hosts, `mobile.yml` for Android, `ios.yml` for the iOS simulator). On devices: the Android debug build with all 13 instrumented tests on a Samsung phone (Android 17), and the 7 XCTest cases of the M0 and M1 state on an iPhone 12 Pro (iOS 27.2), keychain backend `platform`. |
| M1 | Core changes for mobile | Done. Secrets, directories and the User-Agent; the session runner, the session-event dispatcher, the sync driver, the server probe and deep-link rules, the browser-login helpers and the system message texts live in `rustket-core`. |
| M2 | Facade: server, login, rooms, messages | Done: adding and removing servers, password and two-factor login, browser login and `rocketchat://` links, restoring saved accounts, the room list, open rooms (history, live messages, sending, reading, assets), sign-out, suspend, resume and network changes (below), tested against mock servers and live against the dev server. Android uses the server, login, lifecycle and link parts, the room list and open rooms (M3); the iOS app uses the start and the server part. Android has the Flow adapters for the screens (`AccountFlows`, `RoomFlows`). |
| M3 | Minimal UI | Android: the app's shell, adding a server, signing in (password, two-factor, browser login through an Auth Tab or a Custom Tab, account confirmation), the room list (sections, folding, search, avatars, how the list is shown, the connection strip), an account screen with sign-out and removing a server, and the room: its messages (rich text, system messages, attachments: pictures, files, quotes, cards, link previews; reactions with custom emoji, thread reply counts, delivery), replies with a quote, paging, reading under rule B with the unread bar, and the composer; message actions (the long-press menu: reply in thread, quote, reactions with the quick row and the picker, who reacted, copy text, select text on a page of its own, copy link, edit, follow and unfollow the thread, delete, report the message or its author; on a user's card "Report user" and blocking the partner of a direct message; the rows of ignored and blocked authors collapsed to one line); threads (a thread opened from its summary, from "Replied in a thread" at that reply, from the menu and from the thread list; its replies, paging and composer with "Also send to channel"; the bell; read by the facade's rule; the room's Threads button with its unread indicator and the thread list with its pills, search, follow bells and paging); pictures and files (`Account.download`: a picture full screen with zoom, a file opened, saved or shared through the app's provider, a sound played in its card, a video on its own screen; photos, the camera's pictures and files sent from the composer's attach button through a "Send files" sheet, with the uploads strip above the composer); a text or files that another app shares, put into a room picked for them; end-to-end encryption: reading and writing text (the banner above the room list, the passphrase sheet, the save screen of a generated passphrase, the room's key mark and body, the rows' lock and placeholders, the composer's line and its mark per `RoomEncryption.sending`, no attach button in encrypted rooms, the warning before a sign-out or a removal) ([README](../mobile/android/README.md), App structure, Threads, Pictures and files, Shared from other apps, End-to-end encryption, Reports and blocks). iOS: the terms of use and adding a server. |
| M4 | Offline cache | Done for Android. The facade saves each signed-in account's state, room list and recent messages on the device, shows the state and the room list at a cold start before the server answers (`AccountSnapshot.saved_data`), shows a room's or a thread's saved messages until its first page arrives (`TimelineSnapshot.saved_rows`), writes what is shown at a suspension, and deletes the saved data at every sign-out, at another user's sign-in and at the removal of the server (Offline cache, below). The Android app shows the saved room list and the saved messages with a strip that says so, and nothing is marked read from them (`mobile/android/README.md`, Saved data). A message written without a connection is kept and goes out by itself (What is unsent, below). Not built: saved pictures, the thread list's data, search in saved messages, encryption of the saved data, a connection line on a room that shows live rows (Open items). iOS: nothing yet. Suspend, resume and network changes are part of M2. |
| M5 | Push notifications | Client side in Rust built: the device's token registered by every signed-in account (`set_push_token`, `AccountSnapshot.push`) and an incoming push read for display (`push_note`, `push_note_apple`); Android gets the token from Firebase, shows and opens the notifications and has "Reply" and "Mark as read" in them (Push notifications, below). Not built: the iOS app's code, id-only text, decryption. |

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
| `Room` | One open handle of a room (or of a thread): its timeline, sending, reading, acting on a message | `Account.open_room`, `Account.open_target`, `Account.open_thread` |

Foreign traits, implemented by the host: `AccountObserver` (`on_state`,
`on_room_list`, `on_notice`), `RoomObserver` (`on_timeline`, `on_closed`,
`on_uploads`),
`TransferListener` (`on_progress`, the progress of one `Account.download`),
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
with the generated strings (Localisation). Names, previews and every span of
a text (a message's, an attachment's, code too) arrive without the controls that
turn the direction of what follows them (U+202A to U+202E, U+2066 to U+2069),
without other control characters but tabs, and with a line break for every other
paragraph separator: one rule, the desktop's too (`rustket_core::shown_text`).
The marks U+200E, U+200F and U+061C stay in what people write; the first letter
of a line sets the direction of the whole line, and each mark counts as one, so
names, titles, labels and the text of a link arrive without them
(`shown_label`). A link's label is judged in this form for the
host named beside it (Rooms, below).

Errors: `FfiError` (`Internal`, `InvalidArgument`, `Unsupported`,
`NotInitialized`, `InvalidUrl`, `Network`, `Timeout`, `Certificate { host }`,
`Tls`, `NotRocketChat`, `RateLimited { retry_after_ms }`,
`Unauthorized { rejection }` with `AuthRejection` `InvalidCredentials`,
`LoginBlocked`, `TwoFactorAttemptsExceeded`, `SignInsRefused` or `Other`, `TwoFactorInvalid`,
`Server`, `NoLoginInProgress`, `NotSignedIn`, `NotConnected`,
`UnknownServer`, `UnknownRoom`, `ServerExists { server_id }`,
`EncryptionRequired`, `MessageTooLong { max }`, `Cancelled`,
`AccountStopped`, `CleartextNotAllowed`, `Refused { refusal }`,
`Storage { failure }` with `StorageFailure` `Full`, `Denied` or `Other`) and `HostSecretStoreError`
(`Unavailable`, `Failure`). Inside records the same error travels as
`ErrorInfo { kind, reason }`, `ErrorKind` being the variants without their
text; `FfiError.info()` makes one, `ErrorInfo.text()` is its sentence
(`ErrorInfo.unsent_text()` that of a message or file that was not sent: its row
stays when the server is back, so what passes is said as it was) and
`worth_telling()` is false for a cancel (Sentences of errors and of the
connection, under Localisation). `transient()` is true for a failure that may pass by itself:
`Network`, `Timeout`, `Server`, `RateLimited`; an account link that failed so
in `handle_url` can be opened again. Text fields are always named `reason`. `rocketchat::Error` maps to
`FfiError` in `crates/rustket-ffi/src/error.rs`; every reason passes through
`rocketchat::session::log_safe` (control characters escaped, capped). An
unexpected foreign exception keeps only the first line of what the bindings
pass (Kotlin passes the whole stack trace). Refusals of an action (Refusals,
below) carry no text at all. `InvalidUrl` never echoes the
input: an address with `user:password@` gets a fixed reason, other parse
errors only the parser's text.

Functions: `hello`, `ffi_version`, `set_log_sink`, `link_room` (The room list,
below).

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
- `set_keep_unsent(KeepUnsent)`: whether unsent messages, drafts and the names
  of unfinished uploads outlive the process, each by itself, and whether they
  are written while the app is suspended (What is unsent).
- `new_message_id()`, a plain function: an id for `SendOptions.id`.
- `set_allow_cleartext(allow)`, `allows_cleartext()`: whether `http://`
  servers other than this device may be reached (Cleartext, below).

Android only, plain JNI: `NativeBridge.initTls(context)` (below). Until it
has succeeded, network calls return `NotInitialized`.

#### Start-up

1. Android: `NativeBridge.initTls(applicationContext)`; then `set_log_sink`.
   A debug build then calls `set_allow_cleartext(true)` (the dev server is
   plain HTTP), before `start`. Android also calls `begin_suspended()` before
   `start`, since its process may be started for a push with no activity
   (Lifecycle, below). iOS calls `clean_first_start()` before `start`, since
   the keychain may outlive a deleted app (Secrets, below).
2. A constructor, then `start()`. It loads `<config_dir>/config.toml` (the
   desktop's `AppConfig` format; a missing file gives the defaults, an
   unparsable one is moved aside), opens the secret store, starts one
   account per configured server and returns `accounts()`. In the background
   it then deletes the tokens of accounts that signed out while the store
   could not delete them. Calling it again is harmless. Before it,
   `add_server`, `remove_server`, `handle_url` and `suspend` fail with
   `NotInitialized`, `accounts()` is empty, `account(id)` fails with
   `UnknownServer`, and `resume` (but for undoing `begin_suspended`),
   `network_changed`,
   `set_room_list_prefs`, `set_mark_read_on_open` and `set_app_settings` do
   nothing. `app_settings()` already answers (App settings, below).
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
and saves atomically (temp file and rename); `suspend` flushes it. The memory
of encrypted rooms has a writer thread of its own (`rooms_kept`, Writing into
encrypted rooms), flushed after it within the same bound.

#### App settings

`Rustket.app_settings()` and `set_app_settings(settings)`: the app's own
theme, language, clock and notifications, in the `ui` table of the app's
config file (the desktop's format; the phone has its own file).
`AppSettings { theme, language, clock, notifications }`:

- `ThemeMode { System, Light, Dark }`: `ui.theme` (the desktop's light/dark
  setting).
- `AppLanguage { System, English, Russian, Spanish, Thai, Chinese }`:
  `ui.language` with the desktop's codes `system`, `en`, `ru`, `es`, `th`,
  `zh`. Any other stored value (an external locale of the desktop, `de`)
  reads as `System`.
- `ClockMode { Device, H24, H12 }`: `Device` (the default) follows the
  device's 12/24-hour switch, while `ui.clock_follows_device` is true (the
  default, written to the file only when false, read only by the facade: the
  desktop ignores it); otherwise `H24` or `H12` from `ui.clock_24h`, the
  desktop's own 24-hour setting. Choosing `Device` leaves `clock_24h` as it
  is.
- `notifications`: whether the app shows notifications of new messages
  (push), `ui.desktop_notifications`, the desktop's own switch (true by
  default). The host acts on it (Push notifications, below); the core does
  not.

`set_app_settings` writes only the settings that differ from what
`app_settings()` reads, so a stored language the phone does not offer stays
until the user picks another one, and a call that changes nothing writes
nothing. (An unknown `ui.theme` value is another matter: the core reads it as
`system` and writes `system` back at any save of the config, the desktop's
too.) It goes through the config writer like every config edit (`suspend`
flushes it), changes no snapshot and wakes no account; the host applies the
values itself. Ignored before `start`.

`app_settings()` may be called before `start`, so that the first frame
already has the right theme and language: while the config is not loaded it
reads `<config_dir>/config.toml` once with the core's parser (at most 4 MiB;
a missing, longer, unreadable or broken file gives the defaults, never an
error) and keeps the four values until `start` has loaded the config, which
answers from then on. That read is a small synchronous file read on the
calling thread, made once per `Rustket`: calling it on the main thread at
application start is fine. It creates no file and no directory, moves no
broken file aside (`start` does that) and logs nothing of the file.

#### Terms of use

The person accepts the app's terms before anything else, as on the desktop
(one version for all apps: `rustket_core::legal::TERMS_VERSION`, stored as the
config's `accepted_terms`). The facade only answers and records; the gate is
the host's:

- `Rustket.terms_pending()`: true until the terms of this build are accepted
  (never accepted, or an older version: a raised version asks again). Also
  before `start`, from the same early read of the config file as
  `app_settings()` (a missing, unreadable or broken file reads as pending).
- `Rustket.accept_terms()` (async): records the acceptance through the config
  writer and returns once the file is saved; `terms_pending()` is false after
  it. A save that fails or does not finish within 10 s leaves the terms
  pending and gives `Storage` (say so and let the person try again).
  `NotInitialized` before `start`. A stored newer version stays. No snapshot
  changes.
- `legal_links()` (a plain function): `LegalLinks { privacy, terms, support }`,
  the public pages, the desktop's addresses.

The host's duty, which the facade does not enforce (no call refuses because
of the terms): while `terms_pending()` it shows the terms first and, until
`accept_terms()` has returned, calls no `resume`, no sign-in, no
`add_server` and no `handle_url`, and hands nothing that comes from outside
the app (a link, a notification's tap, a share) to the facade: it drops it
(a link can carry a credential). Android keeps the core suspended
(`begin_suspended()`, no `resume`) until the acceptance, so a signed-in
account of an earlier version neither connects nor shows the person online
(`mobile/android/README.md`, Terms of use), and it starts the push token's
flow (Firebase) and asks for the notification permission only after it. A
saved server without a signed-in user is not contacted until then either (its
login options wait for the resume: Lifecycle, below). The iOS app shows them
too, before anything else.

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
`LoginScreen.options_error` is `CleartextNotAllowed` (once the app is not
suspended), `login_password` and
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

`AccountSnapshot { revision, server_id, phase, connection, sync, me, login, abilities, saved_data, encryption, insecure, push, uploads_active, kept_revision }`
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
`reconnect()` tries again). A row of tries is one state: from a loss or a
first failed try until the account is online again it is `Reconnecting`.
While a try runs `retry_in_ms` is `None`, and `attempt` and `reason` are
those from before it. A "retry now" (`reconnect()`, between two tries) and a network change do
not end the row: their try keeps the number, and `attempt` is 1 again once
it failed. A suspension, the session's end (`Failed`, `Offline`) and a
sign-out do. `Connecting` is only a connection made without a loss or a
failed try before it: a start, a sign-in, the return from a suspension, a
retry after `Failed`, or a live connection made anew after a network change.
The core's own `ConnectionState`, which the desktop shows, still says
`Connecting` at every try. `reason` says why the last attempt to start the
session failed: `Network` (unreachable), `Timeout`, `Server` (the server or
its proxy refused; a WebSocket handshake answered with an HTTP status reads
"WebSocket handshake answered with HTTP 404"), `RateLimited`, or `Internal`
for anything else; `None` while a running session reconnects. One reason is
given in both cases: `Unauthorized { SignInsRefused }`, the server refuses
every sign-in over the live connection (`error-invalid-login-attempt`; it cannot
tell the caller's address, `docs/protocol.md`). Only its administrator can
cure that; the token stays, the attempts go on, and the reason is gone with the
first that succeeds. The desktop shows a reason from the second attempt on, so
that a one-off failure does not flash an error, and `SignInsRefused` from the
first; a screen can do the same, with the attempt count, the
countdown and the retry button as before. Choose the screen from `phase` and the
connection banner from `connection`. `Connection.line`, `SyncStatus.line` and
`SignedOutReason.text()` give the sentences by these rules (Sentences of errors
and of the connection, under Localisation).
`sync` is `Idle`, `Loading` (the initial load or a catch-up) or
`Retrying { attempt, retry_in_ms, error }`. It speaks of the rooms and
messages: settings, permissions, roles, custom emoji and statuses that failed
or were late are asked again later without a word here, and those known before
stay in use until then (`docs/protocol.md`, Sync). Both `retry_in_ms` count from
when the snapshot was published. `me` is the signed-in user with presence
and avatar, and the own status (Own status, below): `status_text` (on one
line, at most 300 characters, `None` without one), `status_expires_at_ms`
(when the server clears the status, only while that is ahead: it goes with
the next state after the server cleared it, so a time already past at the
device's clock means it has passed) and `status_text_cut` (the text is
longer than this version keeps: shown cut, never sent back). The three
change with the stream, a sync and the own writes. `Me`'s `Debug` prints
the lengths of the name and the status text, never the texts.

`saved_data` is set while the account shows data saved on this device
because the server's first load of this sign-in has not arrived: the room
list (not `loaded`), the own user (status offline), the settings and the
permissions as they were saved. `SavedData.at_ms` is when that data was
last written (Unix ms), `None` when the saved data does not say. It turns
`None` once the first load is applied, and is `None` whenever nothing saved
is shown (signed out, nothing saved, a cache that could not be opened). A
host shows a line such as "Showing saved data" while it is set (Offline
cache, below).

`encryption` is the state of the account's end-to-end encryption keys and
`insecure` warns that they travel over plain `http://` (End-to-end
encryption, below). `push` is the registration of the device's push token
with the server (Push notifications, below).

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
a delta sync, or a new session starts when there is none. While a try runs
(`Connecting`, or `Reconnecting` without `retry_in_ms`) it does nothing: a
second try beside or in place of the first would keep a slow server out of
reach of somebody who taps again and again. A try that hangs ends by its own
limits: 20 s for the connection up to the DDP handshake, 40 s without a sign of
life after it, 60 s for the answer to the sign-in (a new session also asks
`me`, 60 s, then subscribes, 30 s and at most 35 s in all, and beside that reads
its settings, 60 s). A suspension and a sign-out end it at once; a network change
starts it anew, a live connection's try and a new session's alike. Signed out or
waiting: the login options are fetched again when missing or failed (after a
lost connection also by themselves: Password login, below).

`AccountNotice`, delivered in order: `SignedOut { reason }` (the
server ended the session), `LoginProgress { outcome }` and
`LoginFailed { error }` (a login with no waiting caller moved on: a poll, a
link, a call whose caller stopped waiting), `BrowserLoginEnded` (close the
authentication sheet), `AvatarChanged { username, user_id, rid, discussions }`
(also raised by `set_avatar` and `reset_avatar` for the own user; reload those avatars: a user's, a room's, and the rows of `discussions`,
the account's discussions of that room and theirs, whose pictures the server
serves from the parent room while their URLs stay the same),
`TokenNotSaved` (signed in, but the next start asks to sign in again),
`SecretsNotDeleted` (signed out, the token's delete is retried later),
`UploadFailed { rid, tmid }` (an upload failed while no handle of its room
or thread was open: Sending files). `SignedOut` and `BrowserLoginEnded` are
raised only after the state that shows them is published: `state()` read
inside the callback is at least that new. A
notice goes to the observer that is set when the callback thread delivers
it, not when it is raised: one still queued when the observer is removed or
replaced is lost or reaches the new one, one raised while none is set
reaches an observer set before its turn, and `set_observer` re-sends the
state and the room list, never a notice. Keep one observer set for as long
as a login can report, read `state()` after setting an observer, and do not
rely on a notice alone where the state can tell: `LoginScreen.browser` shows
a pending browser login, `LoginScreen.confirmation` the confirmation it waits
for, `LoginScreen.two_factor` a prompt, `phase` a sign-out (and
`LoginScreen.lost` what unsent went with it). Show the
confirmation dialog from `LoginScreen.confirmation` (the same record, same
`id`, as the `ConfirmAccount` answer or notice, published before either), so
a lost answer or notice loses nothing. A login's error, `TokenNotSaved`,
`SecretsNotDeleted` and `AvatarChanged` exist only as a call's answer or as
the notice.

#### Password login and two-factor

- A login needs the login options (`LoginScreen.options`): without them it
  fails with `NotConnected` and a fetch starts; `reload_login_options()`
  waits for them (it joins a fetch already running, except one the account
  began by itself, which may hang). A fetch that failed
  shows as `LoginScreen.options_error`, beside the options of an earlier
  fetch when there are some, until one succeeds. After one that did not reach
  the server (no connection, a time-out, a proxy or the web server in front
  that did not reach it: 502, 503, 504) the account fetches again by itself
  after 5, 10, 20, 40 and then every 60 seconds, not while suspended; a
  success, a resume, a changed network, `reconnect()` and
  `reload_login_options()` begin the pauses anew. Any other failure waits for
  one of the last four. A fetch reads
  `/api/info`, then the public settings and the login services; it fails when the network kept the answer
  to any of them away (no connection, one that broke while the answer was
  read, a time-out) or the server limits the rate. When the server does
  answer for the settings or the services, but with an error (also
  one whose body breaks off) or something unreadable, the defaults stand in (the password form, no LDAP, no
  services), so that a server with a broken endpoint stays usable with a
  password. `probe_server` fetches the same way and fails on the same errors
  (`server_info` reads only `/api/info`). Within a fetch nothing is repeated,
  so a server that closes its connections right after an answer without announcing it
  (no `Connection: close`) can fail nearly every fetch: a known limit.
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
  stays signed in. A `suspend` right after the sign-in waits for the write
  (Lifecycle).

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
  ends earlier, as above. When a polled one (`Polling`, `DeepLinkOrPolling`)
  does reach its expiry (a suspension paused its poll, or a SAML link's
  login or confirmation was left open), it ends as by the poll's limit:
  `LoginFailed` with `Timeout`, then `BrowserLoginEnded`. A `DeepLink` one
  expires with `BrowserLoginEnded` alone: a host that wants to say why
  tells it from the state.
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
     address, and a custom service in `popup` style starts in the web app,
     below).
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
  fetch; a fetch whose public settings the server answers with an error
  counts the setting as off.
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
  source: a browser already signed in to the web app may open that browser
  session's own Token link instead (Open items).
- A custom OAuth service in `popup` style (the server's default for a new
  one) in the modern flow: its `/oauth/<service>` ends on a page that posts
  to `window.opener`, which an authentication session does not have. So
  `begin_browser_login` returns the server's web app for it, as for `None`
  (`/home?loginClient=desktop`, completion `DeepLink`; decided in the
  core's `login::start_service`): the user presses the service's button
  there, the pop-up posts the login to that page, and the page opens a
  Token link (`ConfirmAccount`). A web app that is already signed in in
  that browser hands over its own session at once, without the button. The
  address limits above hold here too. By the server's source
  (`docs/protocol.md`, Login services), and run live on the desktop, which
  takes the same way, against the dev server on 2026-12-24 (services in
  `popup` and in `redirect` style, the modern flow on and off, cancelling,
  a second attempt, signing out and in again); not run live on a phone.
- A pending browser login lives only in the process: when the system ends
  the app while the browser is in front, the return link after the cold
  start is `Ignored`; ask the user to sign in again.
- While pending, `LoginScreen.browser` shows it. It ends when the login
  finishes or fails (also when an account link's account cannot be looked
  up for good, below), on `cancel_login`, on a sign-in by any other path
  and when it expires, each time with `BrowserLoginEnded` (after
  `LoginFailed` when a polled one expires, above). A new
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
| `OpenRoom { server_id, rid, path, message_id }` | A room of a configured server; `message_id` is the message its path names (`msg`, at most 64 bytes) | Resolves the identifiers against the account's rooms; shows the room's own name; with a `message_id` goes on with `Room.locate` and `Room.reveal` |
| `OfferAddServer { url }` | A server that is not configured | Asks, then probes |
| `OtherOrigin { server_id, url }` | A configured host under another scheme or port | Warns; never adds it |
| `Unsupported` | An invite | |
| `Ignored` | Not a link, a login link nothing waits for, or a server's address over 8 KiB | |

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
  `RoomListSnapshot { revision, filter, loaded, sections, unread_total,
  caught_up }`;
  sections without rooms are left out.
- A list equal to the last one is not published and its `revision` stays: a
  call that changed nothing returns without a new list, so never wait for a
  higher `revision` after a call. Without a filter, people's statuses alone
  cost no new computation: the partners' statuses in the list the actor keeps
  are read again, and the list is published when one of them (`dm_status`)
  changed. With a filter a status computes the list anew (the filter also
  finds a partner by the name that comes with a status). A new observer gets
  the list as it is, a restarted actor publishes its own first list.
- `unread_total`: the unread messages of all rooms together, as the desktop's
  badge counts them (`rc_workspace_signal`), whatever the filter shows. Rooms
  without a number, threads, rooms whose counter the user hid, archived and
  closed rooms and service rooms add nothing. It means nothing while `loaded`
  is false. The server's own number in a push (`badge`) counts more: every
  room that is not archived.
- `loaded`: the list was computed after the account's first load of this
  sign-in was applied (after a login, and after a restore from a saved
  account, whose start always loads in full). Until then an empty list means
  "not loaded yet", not "no rooms"; choose between a progress indicator and
  "no rooms" by it alone. It stays true through reconnects, catch-ups and
  suspensions of the same sign-in, and is false when signed out and for a new
  sign-in until its load. A list shown from saved data before the first load
  is not `loaded` either; `AccountSnapshot.saved_data` says so (Offline
  cache, below). The first load replaces it in one step: no empty list is
  published between the saved rooms and the loaded ones.
- Order at the end of a batch of the actor: the open rooms' timelines are
  published first, then the account state, then the room list, then the
  replies of the calls the batch answers. A few commands publish the state
  themselves before that (suspend, a sign-in, a sign-out, a removal): their
  state comes before the timelines of the same batch. Suspend's own reply
  comes last in the batch when the account has its offline cache open (after
  the batch's changes were queued for the disk), else right after its state,
  before the batch's timelines. So a state can arrive before the list of the
  same change (the state that ends a load before the loaded list): never
  derive the list's state from the account state.
- `RoomSection.id` is stable (`unread`, `favorites`, `channels`, …,
  `group:<id>`, `flag:<color>`), `kind` is `None` for a user-defined group
  and a flag section, `title` a `TextLabel` (a key, such as
  `sidebar.flag.red` for a flag the user has not named, or the group's or
  flag's own name). `RoomRow.rid` is the row's
  stable key. No thread rows; favorites are shown.
- `RoomRow.read`: the server counts nothing unread in the room (no alert, no
  unread message, no mention, no unread thread), also for a room that hides
  its unread state or is muted. `Indicator.marked` false does not say so: it
  is what the row shows. `read` does not prove that a pushed message was seen.
  With the default `Unread_Count` a plain message sets only the alert, and
  reading the last unread thread elsewhere clears it while the message is
  unseen; a thread reply also sent to the channel is pushed to people whose
  subscription it does not touch. So never take a notification away because of
  `read` alone.
- `RoomRow.last_seen_ms` (the subscription's `ls`) and `last_message_ms` (the
  room's `lm`, else its last message's time: messages outside threads and
  replies also sent to the channel), both by the server's clock and absent
  when it sent none. Every reading of the room moves the first, also on
  another device; reading a thread does not. A list is published when only
  one of them moved: that takes a reading or a message, so no more lists than
  either gives already or a person can cause.
- `caught_up`: the rows hold what the server had when the list was made:
  online, `loaded`, and no catch-up due, running or waiting for its retry.
  False from a lost connection or a suspension until the sync that follows is
  in the list, also in the moment between `Online` and the start of that sync,
  which `sync` shows as `Idle`. A change of it alone publishes the list
  without computing it again: two more lists for each loss and return.
- **A room read elsewhere** (`mobile/rules/read-elsewhere.json`): a host may
  take a room's notification away when a list that is `caught_up` and has no
  filter holds the room's row, the row is `read`, `last_message_ms` is not
  later than `last_seen_ms` (or is of the person's own message:
  `last_message_own`), and neither is the time the notification's newest push
  was sent; never one that holds a call, a thread's reply or an id-only push. A
  thread's own notification says nothing of the room's.
  In doubt it stays. What each part is for: Push
  notifications, Android.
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
  against `room_name`, and only of the rows the path's kind can name:
  `channel` and `group` channels, private groups, teams and discussions (a
  channel may have become a private group since), `direct` direct messages (a
  group's only by its `rid`), `live` conversations by their `rid`. Never
  against `name`: anybody can give a room the shown name of another. Decide
  only once `loaded` is
  true (before, wait); no row then: the room is not in the account's list.
  `link_room(path) -> Option<LinkRoom { name, target }>` does the reading of
  the path: `name` is that decoded segment, `None` when the path names no room
  or is over 8 KiB. `target` is what `Account.open_target` opens when the list
  lacks the room: a `RoomTarget::Name` for the kinds `channel` and `group`
  with a name of at most 255 bytes that is not blank and has no leading `#`,
  `None` for any other path. It looks
  nothing up and asks nothing. Both types have no `Debug` in Rust; the
  bindings' text form of `LinkRoom` prints the name, so do not log it. The
  iPhone app uses it; Android reads the path in Kotlin (`RoomRequestRules`),
  and `RuleParityTest` compares the two. They differ in two cases on purpose: an
  emoji in a segment that also has a `%XX` (Android gets `??`), and an
  encoded half of a surrogate pair (`%ED%A0%80`: one replacement character
  on Android, three here), which no room name holds. Android has neither of
  the two limits, the 255 bytes and the 8 KiB.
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
  room loaded), `saved_rows` (rows from the data saved on the device, or
  from before the timeline was loaded again, are shown because the first
  page has not arrived; Offline cache, below:
  show them as they are and say they are saved; the facade ignores reports
  of them, and the first page comes with another `viewing`),
  `history_error`, `viewing` (the number of the timeline's current viewing,
  which each `message_shown` hands back: when it differs from the snapshot
  laid out before, forget what was reported and report the rows on screen;
  Marking read, below),
  `unread_divider_id` (draw the divider above that row; it stays where the
  user began to read while the room stays visible), `typing`, and the
  reading state (Marking read, below): `reading` and `first_unread_id`.
  `loaded_from_ms`: every message later than this time is loaded, or not
  shown on purpose (hidden, or not readable); one at exactly this time may
  still be above. It follows the pages, never the rows, and while the pages
  of a thread fill a gap it stays above the gap. `None` when the time is not
  known (before the first page) and once `has_more_before` is false. Messages
  missed over a lost connection are absent until the resync.
- `Room.draft()` and `Room.set_draft(text)`: the room's draft as the core
  keeps it (the desktop's drafts), whose `RoomRow.has_draft` the room list
  shows. `set_draft` only queues the change, in call order; every change of
  the text recomputes the room list, so call it when the user pauses typing
  (the desktop waits for a pause too), when the room is left and when the app
  goes to the background, and at once when the field is emptied (a send),
  not at every keystroke. White space only clears it; the draft stays when
  the room is closed. Without `KeepUnsent.drafts` drafts live in memory
  only: they go with the process, a sign-out and a sign-in. With it they are
  in the saved data (What is unsent, below), and `draft()` waits for that to
  be read (at most 2 s), so a room opened first thing at a start shows its
  text.
- `RoomHeader.upload` (`UploadAvailability`): `Allowed`, `Off` (the server
  takes no files, `FileUpload_Enabled`), `OffInDirectMessages`
  (`FileUpload_Enabled_Direct` off and this is a direct message) or
  `Blocked` (the room takes no messages from the user: `send` says why;
  while `send` says `KeysLoading` the two `Off` values, and `Encrypted` where
  no key would let a file go, are said instead) or
  `Encrypted` (files may not go unencrypted into this encrypted room and this
  device cannot encrypt them: `send_file` is refused
  `FilesMustBeEncrypted`).
  `RoomHeader.upload_max_bytes`: the server's `FileUpload_MaxFileSize`,
  `None` without a limit (Sending files, below).
- `RoomHeader.send` (`SendAvailability`): `Allowed`, or why the composer is
  disabled: `EncryptionRequired { block }`, `AskUnencrypted { why, key_locked }`
  (a question to the person: Writing into encrypted rooms, below), `NotJoined`,
  `Archived`, `Muted`, `ReadOnly`, `YouBlocked`, `BlockedByPartner`. `block` (`EncryptionBlock`)
  says what an encrypted room waits for, as the desktop's composer says it:
  `SettingsUnknown`, `RoomUnknown`, `Locked` (the passphrase), `KeysLoading`
  (keep the field: Writing into encrypted rooms, below), `WaitingKeys`
  (a member has to share the room's key), `Unavailable`. `RoomHeader.encryption` (`RoomEncryption`):
  End-to-end encryption, below. `RoomHeader.can_react`:
  whether reaction chips may be tapped (a member, not muted, and in a
  read-only room only where reacting is allowed: the core's `can_react`).
- `MessageBody`: `Rich { text, text_cut }` (a flat `RichText`: blocks with a
  kind and a quote depth, spans with style flags and an optional link,
  mention, emoji or timestamp; links only `http`, `https`, `mailto`;
  `text_cut`: the text is only the beginning of the message's text (the
  core keeps at most 1 MiB of it, a row less: Sizes of a row): add a note
  under the body, and a copy of it holds only the beginning),
  `System { text }` (a `LocalizedText`), `Encrypted { reason }` (not
  decrypted: a placeholder with the reason, End-to-end encryption, below;
  such a row has no attachments), `Removed`. `MessageRow.encrypted`
  (`EncryptedMark`) is set on a row decrypted on this device:
  `Decrypted`, or `DecryptedPlaintextEdited` (the server's copy also
  carries plain text, an edit made by a client that does not encrypt, or
  the row quotes a message that was not encrypted);
  `None` on every other row. `MessageRow.open_lock` is the opposite mark: in
  a room that is encrypted now, a person's message that did not come
  encrypted (`docs/e2e.md` §7.6.1, The open lock). `MessageRow.collapsed` (`Collapsed`) is set
  on a row whose author the user ignores in this room (`IgnoredAuthor`,
  the subscription's `ignored` list) or is the partner the user blocked in
  this direct room (`BlockedAuthor`, the subscription's `blocker`); never
  on system messages, and never on the user's own messages for a block
  (the user's own id in the room's `ignored` list marks their own rows
  `IgnoredAuthor`, as on the desktop). The row keeps its
  content: draw one line in its place ("Message ignored", the desktop's
  `room_timeline.message_ignored`; "Message from a blocked user",
  `moderation.message_blocked`) and show the content when the person taps
  it, as the desktop does. The mark follows the subscription: ignoring
  someone, from here or another client, redraws their rows (their
  `revision` changes) without a new message. Room and thread rows only:
  the thread list's previews, the pinned, starred and mention lists,
  search results, quotes and the room list's preview show such messages
  as they are, as on the desktop (a push's text is the server's, which
  sends none for an ignored sender).
  `MessageRow.follows_previous`: the row continues the group of the row
  before it in `rows` (draw it without avatar and name), by the desktop's rule
  on the two messages: same author, alias, avatar and emoji, the same thread
  or none, neither a system message nor ungroupable, less than the server's
  `Message_GroupingPeriod` apart. The host adds what hangs on the device: a
  group also starts under a day line and under the unread divider it draws.
  `false` on the first row, a thread's first loaded reply and its parent. It
  is part of `revision`: the oldest row can turn `true` when the page above
  arrives, and rows turn when the server's setting changes. Android does not
  read it yet: `GroupingRules` groups with Rocket.Chat's default, 300 s.
  `MessageRow.maybe_sent`, beside `Failed` only: the message may be on the
  server all the same (Whether a failed message may have arrived, below).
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
    inline preview is not in the snapshot: every callback copies every row).
    `mime` is the type of `url` (with a thumbnail, the original may be of
    another type: an SVG behind a PNG thumbnail). Decode by
    `Asset.content_type`, not by `mime`: never hand `image/svg+xml` to a
    decoder that renders it (the desktop never parses SVG), and bound the
    decode (the desktop caps at 10000 px a side; Android at the memory the
    decode holds, by the file's header: `PictureFrames`). `size` is the original's
    bytes, `name` the file name, `caption` the uploader's description as rich
    text, only for an upload as on the desktop (`descriptionMd`, else
    `description`, else `image_alt`, where Rocket.Chat 8 keeps it, when the
    attachment has no description at all and it is not the file name).
  - `File { url, name, mime, size, media, caption }`: any other upload;
    `media` `Audio` (`audio_url`), `Video` (`video_url`) or `Other`
    (`title_link`). Show a file card (name, size, type) and `caption`, as
    for an image; `Account.download` gives the file to open, save or play
    (Downloads, below). A file inside a quote has no `mime` unless the attachment gives
    one (`audio_type`, `video_type`): its record is the quoted message's,
    which the payload does not carry, and it never takes the type of the
    quoting message's own upload.
  - `Quote { author, avatar_url, ts_ms, text, message_id, link_host }`: a quoted
    message (a quote reply, a forward); `author` is empty when the server
    named nobody (draw no name). `message_id` is the quoted message's
    id when its link is a permalink of this server (its address or
    `Site_Url`). It names a message of this server in any room (a forward,
    or whatever a member put into a quote), possibly one the user cannot see
    or none: on a tap the host asks `Room.quote_target(row, message_id)`
    for its room first (Searching a room and showing a message). Its own
    attachments follow
    it one level deeper; its text leaves out its own quote links as a
    message's does. A quote whose link is no message of this server has no
    `message_id`: offer no jump, and show `link_host`, the host its link
    opens, under the author on lines of its own, whole. A quote with neither
    has no link that anything opens.
  - `Card { title, link, author, text, link_host }`: an integration's card, or a
    picture or file of another server: what of it is plain (`link` only
    `http`, `https`, `mailto`, user info removed; `text` is `pretext` above
    `md` or `text`, as plain lines). Every field may be `None`: a card with
    nothing in it draws nothing itself (its nested attachments still show).
    `link_host`: the host `link` opens, given when the title reads as
    another place; draw it under the title on lines of its own, whole.
    Its pictures, colour and fields are not given (Open items).
  - `LinkPreview { url, title, description, site }`: the server's preview of
    a link in the text (`urls[].meta`), description at most 300 characters;
    `site` is the host the link opens, then the page's name of its site
    (`example.org · Example`): when it needs more than one line give it
    them, the end of a long host says whose it is;
    a preview with only a picture is left out, and so is one whose link is
    not `http`, `https` or `mailto` (the desktop shows it, not clickable).
  - `Removed`: a removed file; show a placeholder (the desktop's
    `room_render.file_removed`).

  Where a link leads (`rustket_core::links`, one rule for both apps and the
  desktop): when the words of a link read as another place than the one it
  opens, a span ` (host)` with `names_host` follows the label, before a
  text's `…`. A label of more than 120 characters (a line break counts as 60)
  has it before it, as `(host) `, so that it is not pushed out of sight: the
  space says which link it belongs to. It opens nothing and belongs to the
  label: a host app that cuts a text further pays for it before the label and
  never shows the label without it (the rows "host" of
  `mobile/rules/row-texts.json`). A label that names its own host, and one that
  names no place, has none. What stands together without a space is read as one
  word, also over several links; the text before and after a space is not:
  `[docs](https://b.example) (a.example)` stays as it was written. A spoiler is
  read covered (a gap in its word) and open, several in a word in every state
  the desktop can show, and the host is named when one of these asks for it; a
  label ends where a spoiler starts or ends, so the host of a visible link is
  visible and that of a covered one is covered (`spoiler`). In a
  paragraph with right-to-left letters a label that is more than the bare host
  (a path, a port) names it too. A name with dots alone (`john.doe`) is a host
  only by a top-level domain that exists; letters of another script count as
  the Latin ones they are drawn like (`со` as `co`), and a last part of two
  scripts is a domain. Not read as a host are a name with two dots together
  (`github..com`), one with more words behind it (`github.com.login`,
  `github.com.pdf`, `github.comlogin`), and a name without dots or with the
  ending of a file before a path (`localhost/login`, `[::1]/login`,
  `bank.html/login`), unless a scheme stands before it. A mention inside a label opens the
  mention: its span has no `link`. The host
  is the one the browser opens: in its ASCII form, without `www.`, with a
  port that is not the scheme's own, a long one by its end; with the path
  when the label names another page of the same host; for `mailto:` the
  recipient's.

  File names (`name`) are cleaned to be shown
  (`rustket_core::files::clean_file_name`: no separators, controls, leading
  dots or invisible formatting characters such as bidi overrides; at most
  200 characters, an extension of up to 16 bytes kept). `Account.download`
  cleans the name it is given once more for the disk.
  Labels are on one line, without bidi controls, at most 300 characters,
  and never empty (`None` instead) except `Quote.author`.
  A caption's or a quote's text without an `md` tree (Rocket.Chat 8 keeps an
  image's caption in `image_alt`) is parsed as Rocket.Chat markdown
  (`rustket_core::markdown`, the desktop's parser), so its `**bold**` and
  spoilers show as on the desktop; a card's text is not.
  That parser (it also makes the tree of a decrypted message) builds at most
  24,576 nodes: the text after them is one paragraph of plain text that keeps
  its line breaks (inside a code block one line that does), so none of it is
  lost. More than 255 bytes behind a code fence are the first line of the
  code, not its language.

  Sizes of a row. Every publish builds every row and every callback copies
  them (the handles of a room or thread share one published snapshot inside
  the facade; a host gets its own copy), and a text can be small on
  the wire and large as spans (a link's target goes into every span of its
  label, a timestamp shows its fallback, an inline picture without a label
  shows its address), so the facade bounds what it renders, in the bytes
  UniFFI writes for it (`rich::weight`, `attachment::attachment_weight`,
  checked against the real encoding in the tests):
  - one text (a message's body, or one attachment's text): at most 256 KiB.
    A message at the server's default limit (5000 characters) weighs about
    5 KiB as plain prose and 10 KiB with the usual markup; dense markup
    weighs more (single-unit emoji one after another: `⚡` × 4900 is 161 713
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
  - a call card (`MessageRow.call`): at most about 7 KiB. The call's id at
    most 64 bytes (a message with a longer one has no card), three faces with
    a name as other names and an avatar address of a user name of at most
    255 bytes;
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
  and what a node reads is charged to the text and row also when it is not
  shown (a blank label dropped for its target, the direction controls taken
  out of any span or plain line). What is still read whole, or read without its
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

  What a host lays out. These bounds are in bytes, and a text of line breaks
  only is small and very tall: a host bounds the height as well before it lays
  a row out. Android counts a line break as much as a block (Rule tables,
  `row-texts.json`: about 300 lines of a body), and so a link, a mention, a
  spoiler and a time, each of which costs a layout more than its characters
  (a text may hold thousands); any other span after a block's first counts as
  eight characters, for the layout's work grows with the square of their
  number. It offers the rest, bounded
  too, with "Show more"; it draws at most eight quote bars beside a text
  (`quote_depth` goes up to 255), and never fixes a text's height.

  Threads. A room's row carries a `thread` summary whose `participants` are
  the first three followers with an id of at most 255 bytes (longer ones
  are skipped, not cut), each with its `/avatar/uid/` address; a `tshow`
  reply's `in_thread` is the parent's first 120 characters on one line,
  read from at most 2,048 characters of its text and made once per version
  of the parent and real-names setting, not per row, a mentioned user named
  as in the rows; it is empty while the parent's author is
  ignored or blocked. A thread handle's `ThreadInfo` has its
  `tmid` (at most 255 bytes: a longer one opens no thread), a `title` of at
  most 120 characters, and its `parent` built as a row of its own, with the
  512 KiB of one row and outside the 4 MiB the replies share. A thread
  list's row (`ThreadListRow`) is built once per version of its parent and
  kept without the message: its id (at most 255 bytes), the author as a
  row's (names of at most 300 characters; the name of the other real-names
  setting is kept beside it, as bounded, and picked at publish, and so is
  the preview where it mentions somebody), the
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
  of the room or while a page loads. Such pages follow one another by
  themselves at most 200 in a row, about 10,000 hidden messages (also
  after the first page of a room whose newest messages show nothing): then
  the call answers `true` with
  nothing new shown and `has_more_before` as the server says, and the next
  `load_older` goes on from there. A failure is returned and shown as
  `history_error`; calling again retries.
- `send(text, options)` sends as the desktop's composer does
  (`rustket_core::compose`, which the desktop's composer uses too) and
  returns the message id at once; the row is `Sending` in the timeline
  published before it returns, then `Sent`, `Waiting { reason }` (sent by
  itself later, next item) or `Failed { error }` under the
  same id. The text is trimmed and an unclosed code block closed. A text
  the desktop takes for a slash command (`/name …` after trimming) is never
  posted: `Refused { CommandNotSent }`, keep the text in the field and,
  when there were no quotes, run it with `Room.run_command` (Running a
  slash command, below; `//text`, `\/text` and a `/` after another line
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
  for a text over 1 MiB of UTF-8, which the core would cut). `send` runs
  no slash command (`Room.run_command` does, Running a slash command
  below). Not done here, unlike the desktop: mention groups, the
  confirmation before `@all`/`@here`. Sends use the account's REST client,
  not the session: one that is on its way goes on while the session
  reconnects or the app is suspended, and settles after the room is closed. `retry_send(id, only_encrypted)` sends a
  `Failed` message again under the same id with the same whole text (the
  room checks apply first); `discard(id)` removes a `Failed` or `Sending`
  row (one on its way may still arrive).
- **Sent by itself.** A message that cannot go out now waits and is sent
  without the person, by the desktop's rule (`rustket_core::send_queue`, which
  the desktop's queue uses too; the facade's part is
  `crates/rustket-ffi/src/account/rooms/sends.rs`, run at the end of every
  batch of the account's actor).
  - It waits (`Delivery::Waiting { reason }`) when it is written over saved
    data (`Connection`), behind an earlier message of its room that waits
    (`Earlier`), or when its send failed in passing: no connection, a time-out,
    a lost answer, a 5xx, a rate limit (`Error::is_passing`). One written while
    an earlier one of its room is on its way shows `Sending` and follows it.
    Anything else the server says is `Failed` at once and is not repeated.
  - It goes out once the session is connected and the rooms are up to date since
    (`Workspace::is_up_to_date`): the oldest of a room first, one of a room at a
    time, replies of its threads among them, at most four rooms at once. One on
    its way holds the older ones too, also one that `retry_send` asks for (it
    shows `Sending` and goes next): until its answer, the time limits of its
    requests (60 s for the send, 10 s for each look-up before it or after a
    refusal), or a reconnect that gives it up. When the connection is lost or
    the app is suspended before that, the one asked for is `Waiting` like the
    others: the room may be encrypted by then. A suspension does the same to
    one written behind a message on its way; after a connection that was only
    lost such a one still follows. Nor does one go out on the answer of a
    look-up that ran at a suspension (after a lost connection it may): when
    the message is there its row is `Sent`, else it is `Waiting` and looked
    for again after the sync. All go
    by themselves after the sync, as the room is then; one accepted
    unencrypted in a room without a key too after a lost connection, but not
    after a suspension, which stops the keys' manager: it waits for
    `retry_send` (`RoomKey`). The order is that of writing, also when the
    device's clock was set back meanwhile
    (`Workspace::local_time`). One that may have arrived is looked for first
    (below), also one whose send began on an earlier connection and has no
    answer when the rooms are up to date.
  - One that failed in passing while connected goes out again at once, then
    after 15 s and twice as long each time up to 5 minutes (`NextTry`), and is
    `Failed` when the try after the fifth pause failed; a rate limit holds
    what goes out by itself in every room for the server's time, at most 10
    minutes. When the device's clock is set back meanwhile, the next look at
    the queue cuts either wait to 10 minutes from then. Any event of the
    account looks; an idle phone looks only when its old timer fires, so there
    it can be about 20 minutes. A reconnect starts the count again. There is
    no limit of age: a message written long ago goes out like any other.
  - It does not mark its room as read. The server reads the sender's whole
    room for every message that is no reply (last seen time, mark, numbers),
    also for one that leaves with nobody looking. So a room that is unread
    when one goes out by itself is kept unread (`rustket_core::unseen`, for
    the desktop too): after the answer of the room's last one on its way the
    server is asked (`subscriptions.unread`) to mark it unread from the oldest
    message of someone else later than the last seen time from before (when it
    was joined, for a room never opened). One request for all of them, in the
    order of the room's own marks; the next one that goes by itself waits for
    its answer. A failure is not repeated and not reported. "Too many
    requests" is none (the server takes ten a minute from one address): the
    room stays unread here for as long as the server names, at most a minute,
    with no request under way, so nothing waits for it, and is then asked for
    anew. After a second such answer it waits for a whole minute, since the
    time named was too short (the device's clock is ahead of the server's).
    Meanwhile no such request of the account leaves, and afterwards six
    in a minute while more rooms wait; after three such answers, or where it
    would take longer than three minutes, it ends as a failure. A `mark_unread`
    of the person's that is refused during the wait changes nothing of this.
    - Not when nothing was unread, when the room is visible and its first
      unread message was seen (Marking read, below), after a read mark of this
      device that did not fail, or when a message on the person's own word goes
      into the room meanwhile (`send`, `retry_send`): that one reads it as
      always. All of these stop also a request that is still looking for the
      first message; a read mark goes after one that has left, a message
      does not wait for it, and the room may then stay unread. A reply
      reads no room on the server.
    - Not when only a thread is unread: joins, roles, topics, pins and the like
      mark no room unread, so nothing is marked from them. Five system messages
      do mark one, as the server does (`unseen::marks_unread`): a call, a
      discussion somebody starts, and an omnichannel chat's start, transfer and
      closing.
    - A reading on another device is told by the last seen times the server
      reports: each message accounts for one, not before it. With one more, only
      what came after it and before a later message is marked unread. Where it
      cannot be told, nothing is asked: the connection was lost, the app was
      suspended, a send has no answer. The room is then as the server has it.
      A reading elsewhere that is reported after the request went out is not
      noticed, nor one within the same moment as the message, which the server
      may tell of as one: the room is unread once more. Nor is a reading noticed
      that the server does not tell of: until the request it has the room as
      read, and a client that opens such a room (Rocket.Chat's web client,
      Rustket) sends no read mark. Mostly that is a moment; while the room waits
      for the server's limit it is up to three minutes, and the room read
      elsewhere in that time is unread again after it. Where a read mark or
      a "mark unread" of this device crosses a message on its way and the
      server's news of both, a message may rarely count as read.
    - Until the request has ended the server's reading is held back, so the room
      keeps its mark, number, divider and notification here: at most 5 s from
      the reading or the end of the server's wait, then the room is shown as the
      server has it. The request
      still comes, also when the next message goes out meanwhile.
    - The server keeps what the request left just as after a "mark unread" of the
      person's. "Mark as read" of a notification tells the two apart
      (`Workspace::left_unread_here`), but only in the process that sent the
      request: to another device, or after the process ended, the room was
      marked unread by hand. Once the server tells of a later reading that no
      message of ours explains, a "mark unread" from the same message is the
      person's too.
    - Mentions are lost: the server leaves the room with the number 1 and
      without its mention mark. Another client of the person sees the room read
      for a moment (up to three minutes with the server's limit), then unread;
      nothing here answers what that client does.
    - Files are not covered: an upload that starts by itself reads its room.
  - Whether it goes encrypted is decided when its turn comes: into a room
    that was encrypted meanwhile never readable. One whose keys went away
    before it could be encrypted, also at its first send, waits. It waits for the keys
    (`Encryption`; `RoomKey` where the server allows unencrypted messages: then
    `retry_send` sends it readable, on the person's word only). While the room
    asks (`SendAvailability::AskUnencrypted`), and for one accepted encrypted in
    a room whose encryption is off, the row is `Failed` with
    `EncryptionRequired`; it goes out by itself once the person agreed, one
    accepted encrypted only when the room encrypts again.
  - `retry_send` sends a waiting one now, `discard` deletes it. While the app
    is suspended none written before starts by itself, also not behind a
    message on its way that is answered then. The next `resume` sends them
    after its sync. There is no background work for it: promise no more than
    "while the app is open".
  - One that stays off the disk (of an encrypted room:
    `rustket_core::cache::outbox::persistable`) ends with the process, whatever
    the host keeps: `MessageRow.lost_with_app` beside `Waiting`. Say so there.
  - Uploads, commands, edits, reactions and deletions do not wait like this.
- `RoomRow.unsent` marks the room in the list, for the room and its threads,
  in every phase and over saved data too: `Failed` when a message needs the
  person, else `Waiting` when one is sent by itself, else `None` (nothing, or
  only messages on their way). It stands in the place of the draft mark
  (`typed` in Rule tables); unread filters and the account switcher do not use it.
- Whether a failed message may have arrived is `MessageRow.maybe_sent`, and
  only that: the kind of the error does not tell (a connection never made
  and a lost answer are both `Network`). `true` beside `Failed` when an
  attempt ended without the server's own word on it and nothing has settled
  it since: say that the message may have been sent, never that it was not.
  The rule is `rocketchat::Error::may_have_arrived` (the desktop's too), a
  `match` over every error. Certain: a connection that could not be made, also
  one that timed out or failed in TLS while it was made (a network's login
  page on the server's port); Rocket.Chat's JSON answers below
  500, a rate limit, a rejected session and a two-factor question among
  them; an address or a certificate refused; a text that could not be
  encrypted. Uncertain: any other transport failure, an answer from 500, a
  page that is not Rocket.Chat's (a proxy's, but for 401 and 429, which are
  certain whoever says them), a redirect not followed, and an answer that
  could not be read.
  - A certain failure after an uncertain one leaves the flag `true`: the
    earlier attempt may have arrived. The ids are kept beside the errors
    (`SendQueue::unconfirmed`), also while a retry runs, as long as the message
    is pending. The server's copy, from the stream, a page or a sync, turns
    the row `Sent` at any time; `discard`, the end of the room and of the
    session forget it.
  - A deletion the account hears of (`deleteMessage`, the ids of a
    `deleteMessageBulk`, the `deleted` of a room sync) settles a message
    that waits here under that id: it had arrived, so its row goes and does
    not come back (`rooms::deleted`). These come only for open rooms. A
    prune told as a time range alone takes the row out of the open room; it
    is back, still unsure, once the room is opened again. A message deleted while its room was closed still says "may have been
    sent" until its retry.
  - The retry of such a message first asks for it, as the desktop does
    (`rooms::arrived`): `chat.getMessage`, then `chat.syncMessages` for a
    deletion since 15 minutes before the message's own time (a day before now
    when that time is ahead of the phone's clock), each for at most 10 s.
    There: the row is `Sent`, with the text it has there now. Deleted since:
    the row goes, where a second send would bring the message back. The
    server cannot be asked: the message waits for its next try and nothing went
    out. Else it is sent. Discarded meanwhile, it does not go out any more
    (`sends::Going`). A deletion that could not be looked up does not
    stop the retry. While `saved_data` is set a retry is refused with
    `Network`: saved rooms do not know yet whether one was encrypted since.
  - A retry sends the same id, and the server keeps one message per id: it
    refuses the second one with a 400 that has no code (`Cannot read
    properties of undefined (reading 'starred')` on 8.9.1, `'u'` on 8.9.3), also
    with another text. So when a retry of a message that may have arrived is refused (HTTP
    4xx in its JSON, not 401 or 429, or a filter's page with a 4xx, not a
    proxy's 408), the send's task asks `chat.getMessage` once more, for at most 10
    s; the row is `Sending` until then. Found with this id, in this room, by
    this user: the row is `Sent`, or it goes when the message is `_hidden`
    (deleted since, on a server that keeps deleted messages). No such message
    (a bare `{"success": false}`): the refusal stands and `maybe_sent` is
    `false` from then on. Any other answer, or none: the refusal stands and
    `maybe_sent` stays `true`. Nothing is asked after a first attempt, but for
    a message whose id the host gave (`SendOptions.id`) or that an earlier
    process left: that process, or one before it, may have sent it. Its
    `maybe_sent` is `true` then too when the question had no clear answer.
  - Not told apart: a message the server stored and then refused because one
    of its own later steps failed. Its row says "not sent" until the copy
    arrives. Uploads have no such flag.
- Acting on a message: `message_actions(id)` lists what the user may do
  with row `id` now, as `MessageAction` in the desktop's menu order: `React`,
  `ReplyInThread`, `Quote`, `Reactions` (who reacted), `CopyLink`,
  `Forward`, `Edit`, `Pin` or `Unpin`, `Star` or `Unstar` (both where more
  people starred it than a client keeps), `MarkUnread`, `StartDiscussion`
  (a room's handle only, a top-level message; Discussions and a team's
  rooms, below), `Follow` or
  `Unfollow`, `Report`, `ReportUser`, `Delete`. A screen shows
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
  encrypted room; `Quote` and `CopyLink` only where a link can be made), `Edit`
  only of a source the server's limit allows (the list reads no text: it
  counts the UTF-16 units of a source only when its length in bytes lies
  between the limit and three times the limit). An
  end-to-end encrypted message (`MessageBody::Encrypted`) lists at most
  `React`, `Reactions`, `Pin`, `Star`, `MarkUnread` and `Delete`; neither
  its link nor `Forward` is offered, as on the desktop. `MarkUnread` is
  listed on room handles only (the desktop has it in threads too).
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
    the check `Edit` is listed by: in an encrypted room the refusals of
    Writing into encrypted rooms (below), `NotAllowed` without the permission (moderators may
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
  - `edit(id, text, base)` saves the text with the rules of `send`: trimmed, an
    unclosed code block closed, the limit checked. An empty text is
    `InvalidArgument` (offer to delete the message instead); an unchanged
    one (equal to the trimmed source) answers `Ok` at once with nothing
    sent; a slash command, also as the first line after a quote reply's
    links (blank lines between them included), is
    `Refused { CommandNotSent }` and never posted (the desktop posts it as
    the new text); before the first load is in it is
    `Refused { CatchingUp }` (`NotConnected` without a connection), since
    saved rooms do not say whether a room was encrypted since. Otherwise the call answers once the server
    saved it, with the edited row (`edited`) already in the timeline.
    `base` (optional) is what `edit_source` gave when the edit began. When
    the message has another source now, somebody changed it meanwhile:
    `Refused { ChangedMeanwhile }`, nothing is sent and nothing changes. Say
    so, keep the text, and save without `base` when the person saves again:
    that replaces what is there, as every `edit` without `base` does (and
    the desktop). The two are compared as they are, not trimmed, an encrypted
    message by its decrypted source. An unchanged text answers `Ok` before
    that, also with an old `base`: so does the second save of an edit whose
    lost answer had arrived. A text this account's own edit gave the message
    since `edit_source` is no change by somebody else: an edit that goes on
    after a save may keep its first `base`; better is the text that was saved,
    trimmed. What the account wrote is not kept over the end of the process:
    with its first `base` such an edit may then be answered `ChangedMeanwhile`
    once though nobody else touched the message. With a
    `base` the call is `Refused { CatchingUp }`, nothing sent, while this
    device's copy may be an old one: before the first load, while the room or
    thread shows saved rows (`saved_rows`) and while what a lost connection
    missed is on its way; `NotConnected` where no connection brings it. Keep the
    `base` then and save again. Beyond that it is compared with
    this device's copy: a change that has not reached it is not seen, and the
    server has no such check.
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
  A failure of `react`, `edit`, `delete_message`, `pin_message`,
  `star_message`, `follow_thread` (of a room, a thread and the thread list)
  or `mark_unread` says whether the change may have been made all the same:
  `FfiError.may_have_happened()` (`FfiError::of_write`). `false` means that
  the server refused it, or that it never left (`NotConnected` when no
  request reached the server). `true` means that the server did not confirm
  it (`Network`, `Timeout`, `Tls`, `Server`, `Internal`, `Cancelled`,
  `AccountStopped`, the last also for a call that was not begun): nothing
  shown changes by the failure, and the stream brings the change if it was
  made. Two exceptions: a failed `mark_unread` puts back the room it had
  shown unread at once, and the server tells of a pin that was made only by
  the room's "pinned a message" row, so `message_actions` lists `Pin` until
  the message is read again (a second `pin_message` ends well). A page below
  500 that is not Rocket.Chat's (a proxy's) counts as a refusal. The three
  reports, `Room.member_action` and `Account.block_person` say it by the same
  word (Managing a room's people; Reports and blocks). The other
  writes have rules of their own, given with each.
  `Quote` is `send` with `SendOptions.quoting` (above). Copying the text is
  the host's (the row's text is in the snapshot). `Report` and
  `ReportUser` are `Room.report_message` and `Room.report_author`
  (Reports and blocks, below). Reminders and the other entries of the
  desktop's menu come in later slices.
  - `pin_message(id, pin)` and `star_message(id, star)` pin the message for
    the room and star it for the user alone, or take that back. The call
    answers once the server took it, with the message read back: its list of
    actions has the opposite entry then, and the server's pinned and starred
    lists (`message_list`) have it. Nothing changes before, as on the
    desktop, so a refusal leaves everything as it was. `Ok` with nothing
    sent when it is so already; `NotAllowed` when the list does not offer it
    now. A row shows neither mark.
  - `mark_unread(id)` marks the room unread from someone else's message on
    (`subscriptions.unread`). The room list shows it at once, and the room
    stays unread: the handles open then count for nothing any more
    (whatever they report, a new message, a reconnect, a resume), until the
    room is opened again or `mark_read` is called. So a host leaves the room
    after the call, without waiting for its answer; neither a cancelled
    caller nor `detach` stops it. A failure puts the room back. The call
    goes out after the read marks on their way, and later ones after it. It
    stands over a message on its way that goes by itself (Sent by itself,
    above).
  - `forward_message(id)` chooses the message for a send into another room.
    It asks the server nothing and holds until the session ends (a sign-out,
    or the server's end of it: a host that keeps what was typed drops the
    message from it then), for the 64 chosen last, also after the room was
    left. `Encrypted` for an encrypted message. Then the host lets the user pick a room
    (`Account.forward_targets`), opens it (`Account.open_target_for`) and
    sends there with `SendOptions.forwarding` (`ForwardedMessage { rid, id
    }`), with words or with an empty text: the message goes as its link,
    which the server turns into a quote, like the desktop's (until then a
    row without words shows the address). That send is
    refused with `InvalidArgument` for a message not chosen, `MessageGone`
    for one deleted since, `Encrypted` for one that is encrypted by then and
    `ForwardRefused` when its room no longer takes a forwarded message.
    Never goes into an encrypted room: the server makes the quote.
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
    as it becomes visible with `message_shown(message_id, viewing)` through a
    visible handle, `viewing` being that of the snapshot the row was laid out
    from; the facade keeps the oldest and the newest row each handle reported
    in the current viewing, and the first unread counts as seen when it lies
    between those of one handle, its own row included. So a list that opens at the bottom
    (Compose `reverseLayout`, a SwiftUI list scrolled to its end) and shows
    the newest rows leaves a room with more unread messages than one screen
    unread until the user scrolls up to the first one; a fast scroll that
    skips its row but reports rows on both sides of it counts. This is the
    desktop's rule: it keeps such a room unread until the first unread row
    has been in view. Unlike the desktop, which marks only while the view is
    at the bottom, the facade has no viewport: a list that opens at the
    divider, or jumps to it, is marked as soon as the first unread row is
    reported, the rows below the first screen included. A host can be
    stricter about a fast scroll: after a movement that passed rows without
    showing them it begins a new viewing (`renew_viewing()`) before it
    reports, whatever `reading` says. Under `NotWaiting` too: the facade
    judges a range before it publishes that something waits, so when the
    subscription tells only after a cut that a live message is unread, rows
    reported on both sides of it can mark it, unseen; after a new viewing
    they cannot. Under `AskingServer` a question under way goes on, and one
    that failed is asked again. `renew_viewing()` is `set_visible(false)`
    and `set_visible(true)` for a user who did not leave: the unread divider
    stays where the reading began (the pair moves it to what is unread now).
    Both apps do so (`ReportGap`). For such a rule a host keeps what it
    reported since it last began a viewing itself, across every other new
    `viewing` (below).

    The range starts over whenever it could bracket a first unread it
    never showed: when the room becomes visible again (reports of hidden
    handles never count), when the first unread moves to a message newer
    than every report (the room was read, here or elsewhere, and something
    new arrived, or the server moved the last seen time past the reports),
    when a message that takes its place among the rows shown becomes the
    first unread (one the server sent late, a row unhidden: the reports on
    both sides of it were made without it), for a handle shown while
    another one shows the room (its own reports only: a jump), across a
    suspension and a reconnect, when a sync or the answer of row (e)
    (below) fills in a message, wherever it stands and whichever message is
    the first unread, or a sync replaces the timeline (rows reported after a
    reconnect, before its resync ended, may bracket messages that were
    missing then, together with each other or with a row reported later),
    when the first page of history is in (also in place of saved rows), when
    the last seen time goes back, or changes and stays below what a mark
    sent from here covered (a "mark unread" elsewhere, also over
    messages reported or passed over before: only what is on screen from then
    on counts), and for a room opened again. The end of a sync that brings no row keeps it,
    and so do an older page (`load_older`; but one that also brings a message
    of the oldest row's millisecond, below that row, fills it in) and a newer
    first unread within the range because the first was deleted or hidden.

    What was read stays read across all of this. Once the range covers the
    first unread, it and every unread message of the timeline published at
    that moment count as seen, as a mark sent at once would cover them, and
    `first_unread_id` goes to the oldest message that does not count, or to
    `None`. So a mark that cannot go out yet (a catch-up, an earlier mark on
    its way) or that failed goes out by itself later, at the next change,
    the reconnect, the end of the sync or the next show, with no further
    report, when nothing came meanwhile. A message that came meanwhile, live
    or filled in by a sync, after the messages seen or between them, does
    not count: `reading` is `FirstUnread`, the bar and `first_unread_id`
    stand at the oldest such message at once, and the mark goes out for all
    once that row was on screen in its turn. The unread divider does not
    move while the room stays on screen, as with any live message; it stands
    there when the room is shown again. In short, a new viewing asks for the
    reports of the rows on screen again; it never takes back what counts as
    seen, and what counts as seen never stands for a message that came
    later. It ends only once the server's last seen time reaches it or goes
    back: a "mark unread" made elsewhere from that message waits for its row
    again. That holds also when the subscription change of a mark sent from
    here comes together with the "mark unread" after it, or is lost (a
    suspension or a reconnect right after the mark): a new last seen time
    below what the mark covered, or below what counts as seen, with a number
    of unread messages (a "mark unread" always leaves one), counts as one
    that went back (so does a read on another device that ends between two
    messages that count here and leaves a number: nothing tells the two
    apart, and the rows after it have to be on screen again). Without a
    number it is a read the server took before the mark, and the room waits
    for the mark's own change. One case is not seen: the "mark unread" sets
    the very last seen time the facade knew before the mark, and the mark's
    own change came with it or was lost. The room is then marked with the
    next message, without that row.

    Each time what was reported stops counting, the snapshot's `viewing`
    grows (a snapshot comes even when nothing else changed; rows filled in
    raise it also when nothing was reported yet, for reports on their way),
    and a report
    counts only with the current number: one with an older number, or with
    one the facade never gave, changes nothing. It also grows, although
    nothing is dropped, whenever another message becomes the first unread
    and the reports do not cover it: missed messages a resync brings, a
    new message in a room that was read, one that arrives late above a row
    already shown. An earlier report may still be on its way then, and its
    row would be the lower end of a range that the next report from below
    closes. So every snapshot of the current number shows the first
    unread, and a report of rows laid out before it came counts nothing.
    The snapshot that brings the message has the new number already, so
    the message's own report counts; the price is that the rows on screen
    are reported again with each message read along. An older page
    (`load_older`) that brings the first unread does not grow it: layouts
    without that page show newer rows only. The one rule for a host: when
    the snapshot it lays out has another `viewing` than the one laid out
    before, it forgets what it reported and reports the rows on screen of
    this layout, each with this number. What it forgets is only which rows
    need no second report. A host with a gap rule of its own (above) keeps
    what it needs for that: which rows it reported since it last hid and
    showed this handle or renewed its viewing itself, and their times. A new
    number does not say that the facade dropped the range: it keeps it when a second handle is
    shown and when another message becomes the first unread that no report
    covers from both sides, and a row reported under the new number then
    widens the old range. Nor does the host learn when it was dropped, as
    after a "mark unread" elsewhere: rows reported before that would then
    hide what a movement passed. So a row counts by the last number it was
    reported with, and a movement has passed a message when it lies between
    two others that both have a higher number than it (one never reported
    has none, the rows now on screen have the present one). That holds
    whether the range was kept or dropped. Only the host's own
    `renew_viewing()`, or `set_visible(false)` and `set_visible(true)`,
    empties that memory. There is nothing else to watch:
    not the account's `sync`, not the connection, not `saved_rows`, and no
    report is due by itself after `set_visible(true)`, whose viewing comes
    with the next snapshot. A second handle that becomes visible grows it
    too (what it reported while hidden was ignored; what the other handle
    reported still counts). Numbers of different viewings of a handle are
    never the same; do not compare them otherwise.

    A visible room whose subscription says unread (a count, or the alert
    without unread threads), not dismissed by `mark_read` (below), follows
    this table (`account/reading.rs` holds the same; a room without a last
    seen time waits only for its first page, below):

    | | When | Rule B |
    |---|---|---|
    | (a) | a catch-up that can still bring rows into the timeline is outstanding | waits |
    | (b) | unread messages may be older than the loaded page | waits; the host pages back |
    | (c) | a message from someone else newer than the last seen time is loaded and shown | the oldest such row is the first unread: marked once it lies in the range |
    | (d) | such messages are loaded, none is shown | marked, as under rule A |
    | (e) | no loaded row explains the unread state, or all of them count as seen and the subscription counts more unread messages than it did then | waits three seconds, then asks the server: (c), (d) or marked |

    (a) A catch-up starts at a lost connection, a stream that is down
    (other than a room's own, which bring no messages), a resync, a new
    session and a suspension (a room opened meanwhile catches
    up too), and ends when a sync that started after it was applied (the
    full load counts for every room). Until then the timeline may lack
    messages that came during the gap, and a live message after it would
    otherwise be taken for the first unread. Rows reported meanwhile still
    count. When the sync fills in a message, wherever it stands, only the
    reports start over (above): what was seen by them stays seen, and the
    message filled in waits. Once all that is loaded was seen, and the
    subscription counts no further message, `reading` is `NotWaiting`
    although the mark still waits for the sync: nothing is left for the
    user to do. So a host may report under `CatchingUp`: with its gap rule
    nothing it reports then stands for a row that was not on screen, and
    what was read during a cut stays read. An open room whose message sync
    failed, or whose first page was asked for before the sync started and
    that the sync could not cover, loads its timeline again, and waits
    under (b) until that page arrived.

    (b) As on the desktop, the host pages back with `load_older` as the
    user scrolls up while `reading` is `OlderMessages` (a page too many is
    harmless), and the range is judged once the first unread is loaded
    (rows reported before count with those reported after).

    (c) and (d): rows the timeline does not show (thread replies, hidden
    system messages, a deleted message) are never the first unread: the
    first shown unread row after them is, and when there is none the room
    is marked, as on the desktop: no room stays unread for rows the user
    cannot see. A room without a last seen time (nobody of this account has
    read it yet, such as a group just created by someone else) has no first
    unread message to wait for: it is marked as soon as its first page is
    loaded.

    No room is marked by itself while its first page is not loaded, whether
    the page is on its way or failed, with a last seen time or without one:
    nothing of it was on screen. `reading` is `OlderMessages` (or
    `CatchingUp`) then. Once the page is in, asked for again by `load_older`
    or by a reconnect, the table decides; a room without a last seen time is
    then marked with no call of the host. Under rule A a connected account
    does not wait for the page.

    (e) Everything loaded may have been seen while its mark waited or
    failed: a number that rose since then tells of a message that is not
    here yet, and the mark waits for it like any state without a row. The
    facade cannot tell whether the message is still on its way (Rocket.Chat
    sends the subscription change of a new message before the message
    itself, which it broadcasts after the URL preview parser) or there is
    nothing to load (the message was deleted, also before this client
    loaded it; the alert has another cause, such as the user's own rename
    of the room, a deleted thread reply or an unfollowed thread). It first
    waits three seconds from when the room saw this unread state
    unexplained while it could ask: the message normally arrives meanwhile
    and (c) or (d) takes over, so a visible room the user reads along asks
    nothing per message. One such wait runs per room; a new unread state
    restarts it, and it is dropped when the room is hidden, closed or
    signed out, at a catch-up after a reconnect or a suspension, or when
    the state is explained. When it ends with the state still current and
    unexplained, the room asks the server: its messages since the last seen
    time (`chat.syncMessages`, as a resync fetches them), asked after this
    unread state was seen, so that the message that caused it is in the
    answer unless it is gone. If the answer brings it, the table is read
    again with it loaded: usually (c), whose row has to be reported
    (Rocket.Chat stores a message before it counts it in a subscription).
    If nothing explains the state, it counts as explained and the room is
    marked, as the desktop marks it (a decision: no row is left for the
    user to see): at once if the room can be marked then, otherwise at the
    next occasion while the subscription is still in that state (shown
    again, the end of a catch-up, its page loaded again, a later change). A
    failed question leaves the room waiting; it is asked again, after a new
    wait, at the next sync, reconnect or show, never in a loop. One
    question runs per open room at a time, none while (a) or (b) holds or a
    mark sent from here is on its way. The unread state is the last seen
    time, the count and the alert: a later one needs its own answer, while
    a subscription change that leaves them as they were (a favourite,
    notification preferences) asks nothing new.

    Once the first unread was seen, the room is marked as under rule A,
    and while it stays visible each new message is marked once its row is
    reported in turn (the desktop marks it once its row is on screen while
    the view is at the bottom). A report only marks when it ends the wait:
    a mark that failed is tried again at the next change or reconnect, as
    under rule A, but not over messages that came after the first unread was
    seen: the first of them has to be on screen first (above). Switching to
    rule A marks a visible room that waited; switching to rule B makes new
    messages wait.

    The timeline snapshot says what the room waits for, as this table sees
    it now (`TimelineSnapshot.reading`, `RoomReading`): `FirstUnread` (c),
    `OlderMessages` (b), `CatchingUp` (a), `AskingServer` (e, while the room
    waits for the message or the server's answer; also when the unread state
    changed after a mark sent from here before that mark's last seen time
    arrived and that time stayed, such as a count that rose before its
    message came: nothing is asked then, the room waits for the message, the
    next change or `mark_read`), or `NotWaiting` (read,
    or marked as soon as it is visible and a mark can go out; also under
    rule A, after `mark_read` until the last seen time changes or something
    newer comes, during a catch-up once all that is known was seen, while a
    mark sent from here is on its way and the unread state is the one it was
    sent at, for a room unread only by its threads and for a room without a last
    seen time whose first page is loaded). `first_unread_id` is the row the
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
    not loading) the bar shows, as on the desktop (there only in a room with
    a last seen time).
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
  `LazyListState.layoutInfo`; iOS: the frames of the list's rows, never
  `onAppear`, which also runs for rows made ahead of the screen) while the
  list is at rest or has gone slowly with a finger for a moment (`seen.json`,
  Rule tables), and for all rows on screen when the layout's
  `viewing` is another one. A pending row's report changes nothing: report
  it again once it is sent. Two rows of one millisecond are told apart as
  the timeline orders them, by their ids.
  `mark_read(include_threads)` marks now under either rule. Under rule B
  the room then waits for nothing of what was there when it was called,
  until its last seen time changes, also when the call fails: the bar goes,
  the room stays unread on the server and is marked by itself, while
  visible, at the next change or reconnect. That covers only what was
  there: once a message from someone else comes after the call (or the
  unread state changes, or a resync that may bring one is outstanding), a
  mark would reach over it, so the failed one is not repeated by itself
  before the first such message was seen (`first_unread_id` names it, not
  the older ones the user asked to mark). The desktop likewise ends the
  dismissal when something newer comes; its bar then starts again at the
  last seen time. One request runs per room at a time, a call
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
  with a raster decoder that cannot render SVG, or show the file card.
  `Asset.letter` (`LetterAvatar { background, foreground, text }`, colours
  `0xAARRGGBB`) is set when the bytes have the form of the server's own
  picture of a user or room without one, an SVG with a letter, whatever the
  content type says. For a picture asked for as an avatar draw the colours and
  the one to three letters, and give the SVG to no decoder and no web view.
  The form does not say who made the bytes: a member can upload such an SVG,
  encrypted too. Use `letter` for avatars only; a message's picture of that
  form is shown as the file card, as on Android. `Asset`'s `Debug` in Rust
  says only whether there is a letter; the bindings' text form prints it, so
  do not log an `Asset`.
  The iPhone app uses it; Android reads the bytes itself (`LetterAvatars`), by
  the same rule (Rule tables, below). An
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
  failed parent). A page of replies the thread does not show asks the next
  by itself only when it added a reply the thread did not hold, or the core
  dropped it because it did not adjoin the loaded replies, or while the
  pages fill a gap (`docs/protocol.md`, the pages of a thread; the desktop asks
  again too; a server that repeats a page is not asked it again:
  `load_older` answers `true`, `has_more_before` stays as the server's
  total says, and each further call asks one page), and at most 200 in a
  row, as a room's. An id the facade holds (a row of an open room or thread)
  answers at once; another costs one `chat.getMessage` first (rate-limited
  by the server: 10 per 60 s), and a reply whose parent is not held a second
  one after the answer (the snapshot shows `parent: None` meanwhile; a
  parent of a system type the room hides stays `None` with no
  `parent_error`). `ThreadInfo.parent_loading` says when a missing parent is
  on its way (first opening, a retry, a connection being made): show the
  spinner in its place exactly then.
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
  counts); `Room.recover_thread` on the room then gives back what the person
  wrote there (What is unsent, below). A deleted parent alone does not end it (the parent row reads
  `Removed`, the title "Thread removed"). A failed parent fetch (a proxy's
  page, a 401, a rate limit) is `parent_error` and keeps the thread; the
  room's end ends its threads with `Gone`, a sign-out with `SignedOut`.
- A thread is marked read by the facade (`chat.readThread`) once its
  newest reply was on screen. Report a thread's rows as a room's: show the
  handle with `set_visible(true)` while the thread's screen is on screen
  (`false` when it leaves) and call `message_shown(id, viewing)` for each row
  laid out on screen, the parent included, with the `viewing` of the
  thread's snapshot (its own numbers, the same rule as a room's). The facade
  marks the thread when the room's subscription lists it as unread (its
  `tunread`, `tunreadUser` or `tunreadGroup`; `header.unread_threads` shows
  the first 50 of `tunread`), a handle of it is visible, its first page is
  loaded, the room is not catching up (after a reconnect or a resume, until
  its sync is applied), its newest reply the server sent (the parent when it
  has none) was reported in this viewing, and every reply the server
  announced is accounted for. Rocket.Chat lists a thread and moves the
  subscription's `lr` and the parent's `tlm` before it sends the reply, and
  sends a reply with links only after it fetched their previews (up to 10 s
  a link), so a later reply can arrive first. So a reply the facade holds
  never stands for one the server announced: after each reply announced to
  the user in a thread that is on screen and unread, the facade reads the
  thread's newest replies once before it marks (a question, one
  `chat.getThreadMessages`): at once when a newer reply from someone else
  has arrived, after 3 s otherwise, and never sooner than 3 s after the
  previous question's answer, so at most one question per thread per 3 s
  (the thread's pages are not counted). Opening an unread thread costs
  nothing more: its first page is that read. A reply a question's answer
  brings in below the newest row already reported (the one the preview held
  back) must be laid out and reported too before the thread is marked in
  this viewing, and so must the replies a room sync brings in there (missed
  ones, when a live reply was reported while a reconnect's sync was on its
  way; of more than 50, the oldest 50); a new viewing no longer waits for
  them. Nothing else below the newest report is waited for: not what the
  thread's first page brings in there (when a live reply was reported while
  that page was on its way), nor a reply that arrives live there (lay them
  out as they come). A viewing starts over when the thread is
  shown again (no handle of it was visible), at a reconnect, a suspension
  and a reload of the thread: what was reported before counts no more, and
  the thread's snapshot comes with another `viewing` (also when nothing else
  in the thread changed): report the rows on screen again then. The number
  also grows when a question's answer or a sync brings in a reply at or below
  the thread's newest, without dropping what was reported. Reports of a hidden
  handle, of a pending, failed or ephemeral row and of an unknown id count
  nothing. Both reading rules (`mark_read_on_open`) read threads this way: a
  thread opened at an older reply stays unread until its newest reply is on
  screen (so while a host scrolls to a focused reply it reports no row,
  Changes for hosts item 5). A visible thread never makes its room visible
  and never marks the room's messages; marking a room's last unread thread
  clears the room's alert on the server (as on the desktop and the web).
  `mark_read(_)` on a thread handle marks the thread now, without waiting
  for the rule (the flag is ignored): one `chat.readThread` per thread at a
  time, the rule's and the calls' (a call while one runs waits for it and
  sends its own afterwards), answered when the server did. `mark_read` on a
  thread is `Ok` without a request when the room has no subscription, and
  `NotConnected` while the account has no connection. A failed automatic
  mark is tried again at a newer reply, when the thread is shown again and
  at a reconnect or the end of a sync, never at once. While a thread screen
  covers the room's screen, the room handle is not on screen: call
  `set_visible(false)` on it (and `true` again when the room's screen is
  back). A visible room handle keeps the room's reading rule running, and
  its new messages are marked read.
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
  `following`, the unread mark (`unread`, from the room's subscription,
  as `ThreadSummary.unread`) and `unsent`: the thread holds a reply of the
  user's that was not sent, also one that was to be shown in the room. Rows change while the list is open (a new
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

#### Downloads

`Account.download(url, name, max_bytes, listener)` writes a file of the
server into the host's cache directory and answers `DownloadedFile { path,
content_type, size }` (`crates/rustket-ffi/src/account/download.rs`).
`fetch_asset` stays for thumbnails, avatars and emoji (whole in memory, 8
MiB at most); `download` is for opening, sharing, saving and playing a
file, of any size the server allows.

- The address rule, the signed-in and the cleartext checks and the error
  texts are `fetch_asset`'s: this server's file and image routes only, the
  `rc_*` parameters removed, no address in an error.
- Where: `<cache_dir>/downloads/<account>/<key>/<file name>`. `<account>`
  is the server id when it is 1 to 64 ASCII letters and digits (the ids the
  core makes), else `x` and the hex of its SHA-256. `<file name>` is
  `name` (an attachment's `name`), else the address's last path segment
  percent-decoded, cleaned by the core's `safe_file_name` (as a shown name,
  and also no dots at its end, `_` for `% : * ? " < > |` and before a
  Windows device's name) and cut there to 240 bytes, keeping an extension
  of up to 16 bytes (a longer one is dropped and the name then has none;
  `download` when nothing is left). A
  `name` over 4 KiB is `InvalidArgument` before anything reads it. `<key>`
  is the hex of SHA-256 over the signed-in user's id (its length first),
  the cleaned address, a zero byte and the file name: a file one user
  downloaded is never answered to another, even when a removal failed.
  Directories are made 0700, files 0600 (Unix modes).
- The same address and name again answer from the disk without a request,
  with the same `content_type` (kept beside the file in `.type`); the
  file's modification time is set to now, so the start's sweep keeps it.
  A file on the disk larger than `max_bytes` is `Refused { FileTooLarge }`.
- The transfer streams into a part file (`.part-` and a random suffix,
  created exclusively in `<key>`), flushed and renamed onto the file name.
  No size limit and no deadline of the facade's own; the limit between
  reads of the REST client stays (`Timeout`). With `max_bytes`, a
  `Content-Length` above it is refused before the body is read, and a
  body that passes it is stopped: `Refused { FileTooLarge }`.
- Every way out but success removes the part file (a guard that removes on
  drop, made on the blocking thread that creates the file, so that a
  cancellation while that thread works drops it with the thread's result):
  an error, the listener's refusal, a Kotlin cancellation (a read in
  `runtime::run`, aborted), the account stopping (`AccountStopped`), a
  sign-out (`NotSignedIn`).
- Progress: `TransferListener.on_progress(done, total)` on the callback
  thread `rustket-cb`, through a slot like the snapshots: `(0, total)` once
  the server answered, then at most one call per 100 ms, coalesced (a slow
  listener gets the newest count only and never slows the transfer), and
  the final count, delivered before the call returns (also for an answer
  from the disk). `total` is the `Content-Length`, `None` without one. An
  error the listener returns stops the transfer: `Cancelled` (how a Swift
  host cancels; a Kotlin host cancels the coroutine). The listener is
  released on the callback thread, on every way out, and not called once
  the call returned successfully; after an error, a call already running
  on the callback thread may still end after the answer.
- Disk failures: `Storage { failure }`, `Full` (no space, a quota),
  `Denied` (permissions, a read-only file system) or `Other`; never the
  path or the system's text.
- At most four downloads of an account transfer at once; a fifth waits
  its turn (cancellable, and stopped by a sign-out while it waits).
- Removal: the account's download directory is removed at every sign-out
  (the user's, one the server ended, `remove_server`) and when a login
  signs in another user than the one the config saved (a login that wins
  over a token read): one user's files are never answered from the disk to
  another. A download in flight
  then answers `NotSignedIn` (or `AccountStopped`) and leaves nothing:
  once `logout` (or `remove_server`) returned and the calls in flight
  ended, the directory holds no file. `logout` waits up to 10 s for that,
  beside the revoke; a removal that takes longer ends a moment after the
  last call answered. At `start`, on a blocking thread, a sweep removes
  files not used for 24 hours, part files left behind (older than the
  start) and the directories of servers the config no longer has. It
  sweeps an account only when none of its downloads runs (else
  the next start does), so a download waits at most for the sweep of its
  own account's stale entries; it leaves the directory of a server added
  since alone.
- Order on the disk: each account has a download gate (an async
  semaphore). A download holds one shared permit from the start until its
  file is in place (network included), and each of its blocking file steps
  holds it until the step has finished, also when the call was cancelled
  meanwhile; the removal and the sweep take all permits and then do only
  file work (the sweep also reads the config). A sign-out first moves the
  account's cut (a `watch` channel), which every download in flight
  watches, so they end at once and let the removal in; the removal's wait
  is queued in the semaphore before the sign-out's handler returns, so a
  download that asks later waits behind it (the semaphore is fair) and then
  sees the new cut. The gate is taken with no other lock of the facade
  held and never `secret_writes`.

#### Sending files

`Room.send_file(file, options)` sends a file into the handle's room, or into
the thread of a thread handle, as the desktop's upload dialog does
(`rooms.media`, then `rooms.mediaConfirm`; `crates/rustket-ffi/src/account/rooms/uploads.rs`).
`FileToSend { path, name, mime, width, height }`: an absolute path of a regular file the
app can read (a relative one is `InvalidArgument`; Android: copy a picked
document into the cache first), the
name the room shows (empty: the path's last component), the type when
the host knows it, and a picture's sides as it is shown, turned by its EXIF data
(they go only into an encrypted message's payload as `image_dimensions`; the server
measures the files it can read). `FileOptions { text, description, readable }`: the message sent
with the file (`msg`), its caption (`description`), and the person's yes to a
file that goes out readable although the room is encrypted (Encrypted files, below). The call answers the
upload's id once its row is in the uploads.

- Refused with nothing registered (no request, no row), in this order:
  `NotSignedIn`, `UnknownRoom` (after `detach`); `InvalidArgument` for an
  empty or relative path, a path or name over 4 KiB; the room's refusals of a text
  (`Refused { RoomNotWritable }`, `EncryptionRequired`, on a thread handle
  `Refused { ThreadsOff }` or `{ MessageGone }`);
  `Refused { FilesMustBeEncrypted }` and `Refused { EncryptionChanged }`
  (Encrypted files, below); `Refused { UploadsOff }`
  (`RoomHeader.upload` `Off` or `OffInDirectMessages`); `text` as `send`
  checks it (`Refused { CommandNotSent }`, `MessageTooLong`), `description`
  against the same limit (`MessageTooLong`; the server's
  `error-message-size-exceeded`); `Refused { TooManyUploads }` with 50
  uploads of the account waiting, running or failed; `CleartextNotAllowed`.
  Then the file is looked at on a blocking thread: not a regular file the
  app can read is `InvalidArgument` (no path in the text), size 0
  `Refused { FileEmpty }`, over `FileUpload_MaxFileSize`
  `Refused { FileTooLarge }`, a type the server's lists refuse
  `Refused { FileTypeNotAllowed }` (`mime` cleaned as an attachment's type
  is, else the type of the name's extension: the core's `mime_for`, the
  desktop's table). The core's `upload_block` and `direct_uploads_off` make
  these decisions (`rustket_core::files`).
- The name is cleaned as a shown one (`clean_file_name`). The text
  is trimmed and an unclosed code block closed, as `send` does; the
  description is trimmed. Not done, as for `send`: mention groups, the `@all`
  confirmation. There is no "also to the room" for a thread's file: the
  server's `sendFileMessage` checks the confirm body against a fixed list
  (`msg`, `tmid`, `description`, ...) without `tshow` and would refuse it.
- `Room.uploads()` and `RoomObserver.on_uploads(uploads)`: the uploads of
  the handle's room or thread (a room handle does not list a thread's), as
  `UploadRow { id, name, size, sent, state, asks, maybe_sent }` in queue order (a
  retried one goes last; `asks`: Encrypted files, below; `maybe_sent`: the next
  point but one). `state`: `Waiting` (two uploads of an account run at once,
  the others wait in order), `Uploading`, `Failed { error }`. When its turn
  comes, a waiting upload is checked again as `send_file` checked it (the
  room's refusals, `UploadsOff`, the direct-message rule) and its file is
  looked at again (still a regular file, never opened otherwise): a
  refusal makes it `Failed` with that error and sends nothing (a room that
  became end-to-end encrypted meanwhile never gets the file in plain
  text), a file that became something else `Failed { InvalidArgument }`.
  The same holds for a retried upload. `sent` moves by
  whole percents of `size`, at most every 200 ms, and reaches `size` when
  the whole file was handed to the connection (the server's answer may take
  longer). Every handle gets a first list when it opens (empty when there is
  none), then each change, coalesced like the timeline.
- A finished upload leaves the list; its message comes as the server's
  message (`rooms.mediaConfirm` answers it and the stream brings it too: it
  shows once). A failed one stays `Failed { error }` (an `ErrorInfo`: the
  server's refusals as `Refused` kinds, `error-file-upload-disabled` and
  `error-direct-message-file-upload-not-allowed` as `UploadsOff`,
  `error-file-too-large` as `FileTooLarge`, `error-invalid-file-type` as
  `FileTypeNotAllowed`, `error-app-prevented` as `NotAllowed`;
  `InvalidArgument` when the file can no longer be read; `Server`,
  `Network`, `Timeout` (the watchdog: 60 s without progress, 120 s without
  an answer) otherwise) until `retry_upload(id)` (both steps again, from the
  same path, after the room checks of `send_file`; a retry those checks
  refuse answers the refusal and leaves the row `Failed` with it as its
  error, published before the answer, with no second `UploadFailed`) or
  `discard_upload(id)`.
  `cancel_upload(id)` stops a waiting or running upload and removes it (a
  failed one too); a file whose message the server was already posting may
  still appear. `cancel_upload` and `retry_upload` answer `InvalidArgument`
  for an id the handle's list does not hold.
- A failure of the confirm step whose answer was lost (`Network`, `Timeout`, a
  gateway's error: the rule of a text, `Error::may_have_arrived`) may come after
  the server posted the file: the row then says `maybe_sent`. Offer its retry as
  any other, with a word that it may have been sent (the desktop's
  `room_composer.upload.maybe_there`): `retry_upload` looks for the message
  first (`rustket_core::posted_file`, the desktop's rule too), in the open
  timelines and then among the room's changes on the server since the newest
  `_updatedAt` that the room or its subscription had when the first attempt
  began, less 30 s (the server's clock; the time of a message may be another
  server's);
  it is the message of this user that names the file's id, which an encrypted
  one has outside its encrypted content. The row is `Uploading` meanwhile and
  counts as a running upload in everything (two at once, `cancel_upload`, a
  sign-out, a suspension). Found, the message is shown and the row leaves the
  list; not found, the file goes out as any retry does, with every question of
  the room asked then; when the look fails, the row is `Failed` with its error
  and still `maybe_sent`: a file is never posted again unseen. A message that
  comes by itself (the stream, a catch-up) takes the failed row along.
  The server may still be working on a lost confirm when the look finds nothing.
  So the files of all attempts are remembered: an attempt that follows looks once
  more when its file is at the server, right before it asks whether it may
  confirm, and a message that comes by itself ends it as long as its confirm has
  not begun (`Confirming`). A look that fails there fails the row, `maybe_sent`,
  and so does any other failure of such an attempt: the next retry looks first.
  What stays open: an earlier message made between that last look and the new
  confirm that no stream told of.
- Uploads belong to the account, keyed by room and thread: they go on when
  the handle is closed, and a handle opened later on the same room or
  thread lists them at once. An upload that fails while no handle of its
  room or thread is open raises `AccountNotice::UploadFailed { rid, tmid }`
  once; it waits, failed, for the next handle. A sign-out (also one the
  server ended), `remove_server` and the account's end stop every upload
  and empty the lists, also of the handles they close; a suspension does
  not (Lifecycle). The uploads of a room the account no longer has (left,
  removed from it, deleted: its handles end with `on_closed(Gone)`) stop,
  running ones aborted, and leave the lists; they no longer count toward
  the 50, and raise no notice.
- For a host that keeps its process running while files are sent:
  `AccountSnapshot.uploads_active` counts the account's unfinished uploads
  (being checked, waiting, running; not the failed ones) and so changes the
  state only when one starts or ends; it is up to date when `send_file`,
  `retry_upload` or a cancel answers. `Account.uploads_summary()` answers at
  once `UploadsSummary { active, sent, total, failures, last_failure }`: the
  same count, the bytes sent and in all of the unfinished files (an upload
  that ends leaves both), how often an upload failed in this process (it
  only grows: take a difference; neither a cancel nor a refused retry
  counts) and the room and thread of the last failure (forgotten at a
  sign-out). It is never behind the state or the rows, may be ahead of them,
  and names no file. Every end takes an upload out of the count: a
  sign-out, a removed server and the end of the account's actor, also a
  panic of it or of the upload's own task (the row is then `Failed`).
  `Account.cancel_uploads()` stops and removes every waiting and running
  upload of the account in one step (none starts in the place of a stopped
  one); the failed ones stay, and so does a file `send_file` is still
  looking at. What `cancel_upload` says of a file the server was already
  posting holds here too.
- The facade only reads the host's file, never changes or deletes it. The
  host may delete its copy once the upload's row has left the list (posted,
  cancelled, discarded) or the account signed out; a failed upload reads it
  again when retried.
- Nothing of the file (path, name, type, text, description) reaches a log
  line, an error text or a `Debug` output: the failure's log line names its
  kind only, and `UploadRow`'s `Debug` leaves the name out.

#### Offline cache

Each signed-in account keeps a copy of what the server sent on the device,
so that a cold start without a network shows the room list at once
(`crates/rustket-ffi/src/account/cache.rs`, with the core's rules in
`rustket_core::cache::account`, which the desktop uses too).

- What is saved: the own user, the server's information, the
  settings, the permissions and roles, the rooms and subscriptions, the
  custom emoji and statuses, the "Later" list, and the newest 100 messages
  of each room or thread timeline the account loaded while live (a thread
  loaded before the cache was open, or carried by a write that failed, only
  from its next change; at most
  16 MiB a timeline, 50 MiB of messages and 400 timelines an account; the
  least recently used go first). Not saved: messages being sent, uploads,
  the sidebar's thread data, pictures, avatars and downloads (those are in
  the cache directory, Downloads above).
- Where: `<data_dir>/offline/<server>/cache.sqlite` (an SQLite database in
  WAL mode, with its `-wal` and `-shm` files). `<server>` is the server id
  when it is 1 to 64 ASCII letters, digits, `-` and `_` (the ids the core
  makes), else `x` and the hex of its bytes, cut to 120 characters. The
  directory is made with mode 0700 and the files with 0600 where the
  system has modes.
- **It is not encrypted.** The database holds room names, member names
  and message texts in the clear (in an end-to-end encrypted room, the
  ciphertext as the server sent it). What protects it is the app's private
  storage and the device's own encryption: another app cannot read it, a
  rooted device, a debug build or a backup that includes the directory
  can. Android app backups are off (Host directories). iOS backs up
  Application Support by default: the iOS app excludes `<data_dir>/offline`
  from backups at every start, before the core starts.
- When it is written: after each batch of the account's actor once the
  account has loaded from the server in this sign-in, only what changed (the
  first write after an open writes everything). The write is queued to a
  thread of its own (`rustket-cache`, one per open cache); the actor never
  waits for the disk. A write that fails (a full disk) is written again in
  full, after a pause in which nothing is collected or written: 10 seconds,
  doubling while writes keep failing, at most 5 minutes; for the account's
  state, its rooms and its room timelines nothing is lost, the next write
  carries them all; a thread timeline the failed write carried is written
  again only at that thread's next change (Open items). What is still queued
  when the account ends (`Rustket` dropped, shutdown) is written before its
  thread stops.
- At `suspend`: each account with its cache open queues, at the end of the
  batch that handles the suspension, what that batch changed and the "Later"
  list, and answers only then; an account whose cache is still being opened
  (right after a sign-in, at a cold start) answers at the end of the batch
  that ends the open (that batch writes everything when the account is
  live), and one whose open fails, or that waits for a busy directory or has
  no cache, answers at once. `suspend` then waits on a blocking thread until
  that cache's queue is on disk, at most 1 s, for all accounts in parallel
  and beside the sessions' close and the config's flush, never past the
  call's own bound of about 3 s. When the second runs out, or an account has
  not answered by that bound (it is suspended all the same; its session's
  close is then not awaited), a debug line "the offline data may not be
  saved before the app is suspended" names the server and the write goes on
  by itself. So a process killed after `suspend` returned loses nothing of
  what the cache had collected, unless that line was logged. That is not all
  the account showed: nothing is collected in the pause after a failed write
  (those changes wait for the next write), a thread timeline a failed write
  carried is saved again only at its next change, and what is not saved by
  rule (a timeline without its first page, a previewed room) never is.
  Without a suspension a kill loses at most what was still queued (the
  batches of the last moments; what the database committed stays, SQLite's
  WAL with `synchronous = NORMAL`) and changes held back after a failed
  write; the next start shows the data as last committed, and the first load
  replaces it. Nothing in the suspension's write asks for a session: while
  suspended, nothing connects (Lifecycle).
- Once an account has answered `suspend` (or `suspend` gave its answer up),
  it neither opens nor writes its cache until `resume`: iOS can kill a
  suspended app for it, and a host may have deleted the directory. A sign-in
  or a token read that ends meanwhile opens the cache at the resume, what the
  account collects meanwhile is held in memory and written then, and a room
  or thread opened meanwhile gets its saved rows then (reading them is a
  write too: it marks them as used). An account that ends while suspended
  closes its cache without that write. The one exception is what is unsent, for
  a host that asked to keep it `while_suspended` (below): it is written also
  then. A deletion under way (below: a
  sign-out, a sign-in, a removal, the start's sweep; it first writes what was
  queued) is waited for before `suspend` returns, inside the same bound. Not
  held back: a deletion that a sign-out, a sign-in or a removal starts while
  suspended (for a host that keeps something unsent without `while_suspended`
  only its own `logout` and `remove_server`: when the server ends the session,
  another user signs in, or the answer to a reset of the encryption keys or to
  the account's deletion comes only then, the files go at the resume, or with the
  next start's open; at once where the open of the saved data was still
  running), and an open, a write or a deletion that was still running when
  `suspend` gave up waiting. A
  process that `begin_suspended` opens its caches as at any start, until a
  `suspend`.
- When it is read: when a user is signed in, the account opens that user's
  cache (in a task of its own, local disk only). At a cold start this
  happens right after the stored token was read: the saved state is applied
  before the server's first load if that load has not arrived yet, and the
  same batch publishes the state with `saved_data` and the room list with
  the saved rooms. When the load arrived first, nothing saved is shown and
  the cache is written in full from the live data. An account whose token
  cannot be read (missing, or the store not usable yet) shows nothing saved
  and keeps the data; a sign-in of the same user then shows it, a sign-in
  of another user deletes it first.
- Saved rows of a room or a thread: a timeline opened before its first page
  while the account shows saved data or is not connected (also a live
  account that lost its session) reads its saved rows, once per timeline
  (in a task of its own; also while the writes are held after a failed
  write). `open_room` and `open_thread` answer before they arrive: the
  snapshot after them shows the saved rows with `saved_rows` true and
  `first_page_loaded` false. They go through the same row builders and
  limits as the server's rows. The first page is asked for as usual: when
  it fails the rows stay and `history_error` is set; when it arrives it
  replaces them (rows sent or received meanwhile stay) and `saved_rows`
  turns false. A timeline that is loaded again (after the full load, a room
  sync that failed or one that cannot be applied, an import) is shown the
  same way: a new `epoch`, its rows kept with `saved_rows` true, then the
  page in one step. They are never written to the cache. While connected,
  the facade asks a first page that failed over such rows again by itself,
  after 2, 4, 8 … at most 60 seconds, until it arrives (a thread's too).
  `load_older` on
  saved rows asks for that first page again: it fails with its error or
  loads it, and never leaves `loading_before` set. A timeline replaced
  meanwhile (closed and opened again, reset) never gets the rows read for
  the old one.
- What a host does with it: while `saved_data` is set, show the saved room
  list with a line saying it is saved data (with `at_ms` as its time) and
  keep the usual connection line; a list that is not `loaded` but has rooms
  is shown as it is. Rooms open from the saved list like any other room.
  While `saved_rows` is set, show the rows (not a spinner for the first
  page), say they are saved, and show no unread bar. Calls that need the
  server fail with their usual errors while it cannot be reached; a message
  waits and goes out by itself (Sent by itself, above).
- Reading: nothing is marked read from saved data. While the account shows
  saved data (`saved_data`) no automatic mark goes out. While a room or
  thread timeline shows saved rows (`saved_rows`), `message_shown` on it is
  ignored (nothing is recorded as seen, under either rule and for a
  thread's rule) and no automatic mark goes out for it. Nor does one go out
  for a room whose first page has not arrived while the account is not
  connected (the saved rows may still be on their way: `open_room` answers
  before they arrive): under rule A a visible room is marked only once the
  first page replaced the saved rows, also when the host made it visible
  straight after `open_room`. The first page
  that replaces them comes with another `viewing`, so the rows on screen
  are reported again and the normal rules apply from then on. A report of
  the saved layout that is handled after the first page arrived carries the
  old number and counts nothing.
- When it is deleted: at `logout` (before the call returns; it waits up to
  10 s, beside the revoke), at a sign-out the server ended (a rejected
  token, a forced logout, an expiry: at once, nobody waits), at
  `remove_server` (before the call returns, at most about 10 s, also for an
  account whose actor had stopped; when the bound passes the files may still
  be there until the next start's sweep), and when a login signs in another
  user than the one the config saved. At `start`, an account without a saved
  user deletes what its directory still holds (a deletion that failed, or
  that a process kill cut short), and a sweep deletes the directories of
  servers the config no longer has. A directory is never opened while a
  deletion of it may still run: the next open waits until the deletion has
  reported, and an open that was in flight at a sign-out is deleted again
  when it comes back. A directory whose deletion never reports has no cache
  until the next start. An account whose actor ended abnormally while its
  open was in flight, removed before that open came back, can leave an empty
  database (no messages) in its directory until the next start's sweep
  deletes it.
- Errors: a cache that cannot be opened leaves the account without saved
  data for the run (a warning in the log, no error for the host). A
  database that is damaged, or that a newer version wrote, is moved aside
  inside the directory (`cache.sqlite.broken`) and a new one started,
  whichever step meets the damage: the open, a room's saved rows, a write
  (also one that meets a stored document whose JSON is cut) or the check
  below. Damage again within a day of the same run leaves the account
  without saved data until the next start; a newer version's file does not
  count. The new file gets what the person has not sent (messages,
  reactions, scheduled messages, drafts and the names of cut uploads of the
  same user) as far as it can still be read, a garbled row costing only
  itself; the next write brings the rest from memory. The first write after
  that of the messages, of the drafts and of the names empties the journal,
  so that a text it leaves out is in no file. The copy is deleted with the
  directory, once a later check ended well, and whenever the journal is
  emptied because a text has to leave the disk (so also by those first
  writes, and at a start after a run that was cut off). When it cannot be
  deleted then, it is tried again the next time and at the next start. The
  log lines name the server id, a table and the error
  only, never a message, a room or a path.
- Check: the open does not read the whole file. `PRAGMA quick_check` runs at
  most once in seven days (`checked_at` in the table `meta`), 10 seconds after
  a write of live data, on a read-only connection and a thread of its own
  (`rustket-cache-check`), so no write and no `suspend` waits for it to finish.
  It is interrupted, and its connection closed, before the flush of a
  suspension answers, before the directory is deleted and when the cache
  closes; one cut short does not count and comes again after the next live
  write.
- Later: a "Clear saved data" action and the saved size in the account
  screen, pictures and avatars on disk, and a local search.

#### What is unsent

`Rustket.set_keep_unsent(KeepUnsent)`, before `start` and at every start: what
a person has not sent yet outlives the process
(`crates/rustket-ffi/src/account/cache/unsent.rs`). `KeepUnsent { messages,
drafts, uploads, while_suspended }`, all false by default. What is false is not
written, and what an earlier process kept of it is deleted at the open.
Android sets all four; the iPhone app `messages` only (`mobile/ios/README.md`,
What was typed survives).

- `messages` without `drafts`: a message's text is written, the draft it came
  from is not, and the host ends that draft itself. With both, `send` ends it
  in the transaction that writes the message.
- `while_suspended` false, for a host that the system ends when it touches a
  file while suspended (iOS): everything that is kept is on the disk before
  `suspend` returns (inside its bound; the debug line "the offline data may not
  be saved before the app is suspended" when not, also when the saved data was
  not open yet). From then until `resume` nothing of it is written, read or
  deleted. What changes meanwhile, an answer that comes late or a discard, is
  written by the resume's first pass, whatever a failed write holds back; a
  process that ends before finds the disk as the suspension left it, so a
  message sent meanwhile is looked for, and one discarded meanwhile is back.
  `send` and `retry_send` wait for no disk then, and a reply from a
  notification is `Unsure`, not `Kept`; an `InField` text is then only in this
  process. This is about what is unsent. The memory of encrypted rooms
  (`account/kept.rs`) is written also then, in one short write, when an answer
  that comes late (a notification's reply asks for its room) shows that a room is
  encrypted: a process that ends must not forget that.

- Messages: every pending message of a room that is not encrypted, on its way
  or failed, stands in the core's outbox. It is there before its request
  leaves and before `send` or `retry_send` returns; a disk that takes longer
  than 2 s is not waited for. The row itself may be published as `Sending` a
  moment earlier. The draft the text came from goes in the same transaction.
- At the next start they are back in their rooms at their time. One that
  waited, or was on its way, is `Waiting` and goes out by the same rule, looked
  for first when it may have arrived. One that had failed, or that the room's
  question held, is `Failed` with `Refused { NotSent }` (`maybe_sent` as it
  was) and stays with the person; so is every row an earlier version of the
  app left (it wrote no word on waiting, `unsent::WAITS`).
  `retry_send` and `discard` do what they always do. They come with the saved
  data, before or after the first load, whichever is first.
  Such a row may be older than the loaded pages and stay on top of them: a
  host that tells one page from the next by the oldest row takes the two
  oldest that are `Sent`: one that `retry_send` found on the server keeps its
  old time above the pages, and a page then comes between the two.
- Drafts of rooms and threads: the core's rules (`cache::drafts`). The text of
  a `Room.run_command` that ends in an error is the draft of its room or
  thread again, in front of one set since, also when the handle was detached
  or nobody waits; not after a sign-out. A host ends the draft when the
  command starts: a process that ends while it runs leaves none, since the
  command may have run.
- `Room.recover_thread(thread_id, draft, restored) -> String?` is for a thread that is
  gone, which nobody can open again: `on_closed(ThreadGone)`, or the opening by
  the thread's own id refused with `MessageGone` (a refusal by a reply's id says
  only that the reply is gone), or `Room.thread_is_gone` answering `true` where
  nobody has a handle of it. `MessageGone` from `Room.locate` is no such sign.
  The call does not check it. In one step, on the
  disk too, the replies of the thread that are `Failed` are discarded, its draft
  is cleared, and their text stands in front of the room's draft: the replies,
  oldest first, without what they quote or forward, then `draft`, the host's
  field of the thread (`None`: the core's draft of it), one line break between
  two parts. The answer is that text without the room's own draft; the host puts
  it in front of its field of the room, whose text it told with `set_draft`
  before the call. A reply on its way or waiting stays; when it fails later
  (`KeptMessage.failed` with its `tmid`), the host calls again with `None`.
  Without `KeepUnsent.drafts` the room's draft in the core stays as it is and
  the text is only in the answer. Files are not part of it.
  `restored` says that `draft` is a saved state's text the core had been told
  of, unchanged and never compared with the thread's `draft()`, since the thread
  did not open: the core's draft of the thread counts then where it holds that
  text whole, or where the room's draft has the text as lines of its own already
  (moved before the process ended; without a draft of the thread nothing moves).
  A joined text the disk does not take (over 32,000 characters, or in a room
  whose question about encryption is open) lives only as long as the process,
  and the replies and drafts it came from are not on the disk any more.
- Encrypted rooms: nothing of a text is written. `cache::outbox::persistable`
  and `cache::drafts::room_plaintext_on_disk` decide, for the desktop too, and
  count a room whose question ("this room was encrypted") is open as
  encrypted. A room that turns encrypted loses its rows, and the freed pages
  are overwritten.
- Uploads are not continued. Those the process left behind (waiting, running
  or failed) are told once: `AccountNotice::UploadsCut`, then
  `Account.take_cut_uploads()` (ask also once after the observer is set) with
  `CutUpload { rid, tmid, room_name, file }`; `file` is `None` for a room that
  is encrypted now or was when the file was accepted. A path is never written.
  They stay on the disk until they are taken.
- Bounds of an account: the newest 500 messages and 4 MiB of their texts, 100
  cut uploads, drafts of 32,000 characters and 1 MiB in all. What is beyond
  them lives as long as the process.
- A failed write: a send, a suspension and the pass that hears of the failure
  do not wait for the pause of the other writes.
- `Account.kept_messages() -> [KeptMessage { rid, id, on_disk, room_gone,
  room_name, settled, tmid, failed }]`: every
  message of the person's in the outbox (on its way, waiting, failed; encrypted
  rooms too), ids only, in the order of writing. After a start it answers once the
  saved data was read, with the 2 s and the `Storage` of `unsent()` (below).
  `on_disk`: it was written and is there after a kill now; false for one of an
  encrypted room, over the bounds, refused by the disk, not confirmed by the
  disk within those 2 s, or of a host that keeps no messages. While nothing
  may be read it says what the suspension left there. `tmid`: the thread it was
  written in, also of one that goes to the room too; `None` for one of the room
  itself. Every kind below has it as well. `failed`: its row says
  `Delivery::Failed`, also where no open handle has the row, as of a reply whose
  thread went; false for one on its way or waiting and for the kinds below.
- One whose room went (left, removed, deleted) is not sent any more, but stays
  named: `room_gone`, `on_disk` false, `room_name` the name the room had (`None`
  when none was known). So is one that was on its way then: nobody knows
  whether it arrived. It goes when the server has it (the answer, the message's
  own copy or its deletion) or its id is sent again, not when the room
  returns; else it stays until the session or the process ends. A message of the
  saved data whose room is missing once the server's rooms are in is one too. The
  newest 500 of a session, ids and the room's name in memory only; `unsent()`
  does not count them. The room list published before the answer is without
  the room.
- One that this process read from the saved data is named for the life of its
  session in the process, also once the server has it or it was deleted or
  discarded: `settled`, the other two false. So a host with a copy of its own
  can tell, at any time after the start, a message that was sent (named) from
  one that the core never had (not named, with an answer that is no
  `Storage`). One written in this process is not named `settled`: `send` has
  answered for it.
- `AccountSnapshot.kept_revision` goes up when what `kept_messages()` would
  name changes: an id comes or goes, `room_gone` or `settled` turns true,
  `failed` turns either way. Not for `on_disk` alone, which only the disk knows. It also goes up once the call can be
  answered after it said `Storage`. It never goes down in a process, also over
  a sign-out and a restart of the account's actor. A host reads it before it
  asks, remembers that number, also with a `Storage`, and asks again when a
  state has a higher one. The number read after the answer is not the answer's:
  the list may be from before a change that the state shows already.
- Saved data that could not be opened (a full disk) is tried again at each
  resume; until then `unsent()` and `kept_messages()` say `Storage`.
- One that is not named any more was sent or discarded, for the life of the
  process, unless its session ended (or the account stopped, `Failed`, with one
  that was not `on_disk`). That can be told: the
  list is empty only once `state()` shows it. So a host asks
  `kept_messages()` first and reads `state()` after the answer: `phase` is
  `SignedOut` (with `LoginScreen.lost` when the server ended the session and
  something went) or `me` is another user: the messages went with the session,
  and nothing says that they were sent.
- `SendOptions.id`, made with `new_message_id()`: the same id twice is one
  message. While the outbox or a loaded timeline of the room holds a message of
  the user with it, `send` makes nothing new and answers as for that one,
  whatever became of it (also `Failed`: `retry_send` sends it) and whatever
  the text says. `Refused { MessageIdRefused }` for an id of another form (17
  letters and digits of Meteor's alphabet), of somebody else's message or of
  another room. Right after a start such a send, and those after it, wait for
  the saved data (at most 2 s), which may hold the message. One an earlier
  process sent and that is not loaded yet goes out again: the server keeps one
  per id and refuses the second, which is then looked for, and its row is
  `Sent`. If it was deleted meanwhile and nothing here says so, it comes back. A
  reply from a notification has the core's id.
- A sign-out, a removal and another user's sign-in delete it with the saved
  data. When the server ends the session, `LoginScreen.lost` (`LostUnsent {
  messages, drafts }`) says how much went, until the next sign-in or the end
  of the process. A session that ends while the saved data is still being
  read brings the numbers of the disk a moment later.
- `Account.unsent() -> Unsent { messages, drafts, files }`: what `logout` or
  `Rustket.remove_server` would delete now, for the question before it, counted
  where `lost` is: messages on their way, waiting or failed, rooms and threads with a
  draft, uploads waiting, running or failed, those of encrypted rooms too. It
  changes nothing and answers in every phase, zeros when nobody is signed in.
  While the saved data is still being read it answers after that read, as
  `draft()` does; `Storage` when that takes longer than 2 s or cannot begin yet
  (`Restoring`, `WaitingForSecrets`, a start in the background) or when it
  could not be opened (a full disk). A host takes an error or a slow answer for
  "there may be some". The files that an earlier process left
  (`take_cut_uploads`) are not among them: they are not continued.

#### Finding and starting conversations

The reads of the find slice (`crates/rustket-ffi/src/account/find.rs`,
records in `dto/find.rs`), then its writes: opening what was found,
previews, new rooms and joining (`account/rooms/targets.rs`).

- `Account.find(text) -> FindResults { rooms, people, complete,
  retry_after_ms }`: the quick switcher. The account's own rooms that match
  the text (the core's `find::candidates`, the desktop's switcher rules:
  names, full names and partners scored; unread first, then the best
  match, then the latest activity), hidden and archived ones included and
  marked, then what the
  server's `spotlight` adds: rooms the user can see but has not joined, and
  people. A person with a direct room is listed as that room, or, when the
  room is hidden, as a person whose `direct_rid` names it (open it, which
  shows it again). At most 50 rooms and 50 people. The text is trimmed; an
  empty text lists the own rooms in the switcher's order with no request
  (`complete` true); `@` or `#` first asks the server for people or rooms
  only, as the desktop does. `complete` is false when the server's part
  failed (network, a 5xx, a refusal): the own rooms are still listed, and
  `retry_after_ms` says how long to wait after a rate limit. One search
  per account asks the server at a time: a call while one runs waits, and a
  newer call replaces the waiting one, which ends `Cancelled`. A Kotlin
  cancellation stops the call (the server's answer, if any, is dropped). A
  sign-out or the account's end stops the request in flight and answers
  it at once (`NotSignedIn`, `AccountStopped`); a suspension answers the
  call in flight and the waiting one at once with the own rooms and
  `complete` false.
- `Account.forward_targets(text, rooms) -> FindResults`: `find` for a page
  that picks where something goes. Of the user's own rooms only those that
  `rooms` allows, none the user has not joined, and no person whose existing
  direct message it does not allow; an empty text lists the rooms alone.
  `TargetRooms` is `Forward` (the desktop's rule, `find::forward_target`: the
  user may post, not encrypted, no omnichannel conversation) or `Write` (new
  content: encrypted rooms too, where this device can encrypt). It shares
  `find`'s one place on the server. Without a connection the user's rooms
  are listed with `complete` false.
- `FoundRoom { rid, kind, title, name, avatar_url, joined, hidden,
  archived }`: `kind` is the room list's `RoomKind`; `joined` false for a
  room the user has not joined (`open_target` opens it as a preview;
  `open_room` opens only the account's own rooms); a joined room beyond the
  50 own rows that match can come back in the server's part with `joined`
  true.
- `FoundPerson { user, direct_rid }` with `UserRow { user_id, username,
  name, avatar_url, status }` (`status` null when unknown). Never an
  e-mail address.
- `Account.directory(query) -> DirectoryPage { rows, offset, total,
  next_offset }`:
  one page (25 rows) of the server's directory. `DirectoryQuery { kind,
  text, sort, ascending, offset }`, `kind` one of `Channels`, `People`,
  `Teams`; `sort` (`Name`, `Username`, `Members`, `Created`) must be one the
  kind offers: channels and teams `Name`, `Members`, `Created`; people
  `Name`, `Username`, `Created` (another is `InvalidArgument`). Ask the
  first page with `offset` 0 and the next one with the page's
  `next_offset` while it is set (`None`: the server has no more). It counts
  the rows the server sent, not `rows`: a page can hold fewer rows than
  that (the service room and rows with over-long ids are left out), so
  paging by the rows shown would bring a row twice. `total` is the server's
  count, the rows left out included.
  `DirectoryRow { id, kind, title, name, username, topic, users_count,
  rooms_count, created_ms, avatar_url, joined }`, `kind` one of
  `Channel { private }`, `Team { private }`, `User`; `joined` means
  "already one of the user's rooms" (for a person: a direct room exists).
  The account's own service room is never listed. Channels need
  `Abilities.directory_rooms` and people `Abilities.directory_people`
  (`Refused { NotAllowed }` with no request otherwise); teams need none.
  Before the account's first load is done the answer is `NotConnected`
  (the abilities are not known yet).
- `Account.check_room_name(name) -> NameCheck`: `Empty` (only white
  space), `Invalid` (the server's name rule as configured,
  `UTF8_Channel_Names_Validation` and
  `UI_Allow_room_names_with_special_chars`, read as the desktop's
  `check_room_name` reads them), `Taken` (`rooms.nameExists`), `Ok`. For
  the name field of a new room, while the user types; the server checks
  again when the room is made. Before the account's first load the
  settings are not read yet and the default rule applies, so `Invalid` can
  come for a name the server allows (`create_room` answers `NotConnected`
  then: wait for the load).
- `AccountSnapshot.abilities: Abilities { create_channel, create_private,
  create_direct, directory_rooms, directory_people, create_encrypted,
  create_encrypted_default, create_encrypted_forced }`: from the user's
  roles and the server's permissions, republished when either changes, all
  false while not signed in or before the first load. Hide what is false.
  The last three come from the server's encryption settings (the core's
  `create_room::private_encryption`, the web's create dialog):
  `create_encrypted` offers the "encrypted" switch of a new private group
  (`create_private` and `E2E_Enable`), `create_encrypted_default` is its
  initial value (`E2E_Enabled_Default_PrivateRooms`, or forced),
  `create_encrypted_forced` shows it on and fixed
  (`E2E_Force_Encryption_For_Private_Rooms`).
- Every call needs a signed-in account (`NotSignedIn`) and follows the
  cleartext rule (`CleartextNotAllowed`); a text or name over 256
  characters is `InvalidArgument` before anything is read. Server errors
  are mapped as for the message actions (Refusals, below): no server text,
  `RateLimited` with its wait. The search text, names and topics reach no
  log line and no error text.
- Sizes: titles and names are labels (`dto::text::label`), a topic one line
  (`MAX_LINE`), a row whose id or username is longer than 255 bytes is left
  out, addresses within `MAX_URL_LEN`; the server's answers are bounded by
  the protocol's gates before the facade reads them.

The writes are actor commands that run to their end whatever the caller
does (`open_target`, `create_room` and `Room.join` change the server: a
room shown again, a direct message or a room made, a join): the request
runs in a task of its own, the actor applies its result to the account's
rooms, publishes the state and the room list (and the handle's timeline)
and only then answers. A sign-out, a sign-in or the account's end while one
is in flight answers it `NotSignedIn` (or `AccountStopped`), and its late
result changes nothing.

Membership is never guessed: a room counts as not joined only when the
server answers that the user has no subscription to it
(`subscriptions.getOne` with `subscription: null`). Any other failure of
that read (a rate limit, the network, a server error) is the call's error,
never a preview. A creation or a join the server carried out whose read
failed waits for the session to bring the subscription (its stream does
within moments while connected), at most 10 seconds, then answers the
read's error; a suspension answers it at once, a sign-out `NotSignedIn`.

- `Account.open_target(target, observer) -> Room`: opens what a search, the
  directory, a mention or a link names, as `open_room` does (the first
  timeline published before it returns; `Room.rid()` names the room).
  `RoomTarget` is `Room { rid }` (a `FoundRoom`, a `DirectoryRow`, a
  permalink's room), `Name { name }` (a `#room` mention or a link by name;
  with a leading `#`, as a mention is written, also by its display name), `User { username }` (a `@user` mention, a
  `FoundPerson`, a person of the directory; a leading `@` ignored) or
  `Users { usernames }` (a group direct message). A name opens a channel,
  a group, a team or a discussion, never a direct message (whose name is
  its partner's user name): by its own name; with a leading `#` else
  by its display name (write a mention's target so, and never a link's); a
  `rooms.info` by name that answers a direct room is
  `UnknownRoom`. A room the account has opens at once (the core's
  `open::local`, with names narrowed so); otherwise one request round:
  `rooms.info` and the user's subscription, `rooms.open` for a hidden room
  (it is in the room list again when the call returns), and for people
  `users.info` of each user (the server's `im.create` makes a room also
  for a user name nobody has, so the facade looks the users up first; a
  user counts only when the answer's user name is the one asked, since the
  lookup also matches ids), then `im.create` when the account has no
  direct room with them (a hidden one is shown again instead). `Users`
  drops the user's own name and repeated names, then allows at most as many
  as a direct room may have besides the user (the server's
  `DirectMesssage_maxUsers` less one, 7 when the workspace does not know
  it; more is `InvalidArgument`). Refused, with nothing opened: `InvalidArgument` (an empty id, name
  or user name, more than 100 names, more users than a direct room may
  have, no name but the user's own);
  `UnknownRoom` for a room that does not exist or that the user may not see
  (the server's `error-room-not-found`, `not-allowed`, any other refusal of
  `rooms.info`; an id or name over 255 bytes, with no request);
  `Refused { Other }` for a user name nobody has; `Refused { NotAllowed }`
  to make a direct message without `Abilities.create_direct` (no request),
  or when the server refuses; `NotConnected` where that ability is needed
  before the first load, or without a client; `NotSignedIn`;
  `CleartextNotAllowed`; transport errors and `RateLimited` (also when
  the subscription read failed). After `im.create` made the direct room a
  failed read-back (`rooms.info`, the subscription) answers its error all
  the same: the room exists, arrives in the room list, and a retry finds
  it.
- `Account.open_target_for(target, rooms, observer) -> Room`: `open_target`
  for a room picked with `forward_targets`, which asks its rule again on the
  room as it is by then (it may have become read-only or encrypted, and so
  may a direct message made or shown again here). Refused with no handle:
  with `Forward` `Refused { ForwardRefused }`, with `Write`
  `Refused { RoomNotWritable }` or `EncryptionRequired`.
- A preview is a room the user has not joined, opened by `open_target`: its
  header's `send` is `NotJoined` and `join` (`Option<JoinOffer {
  code_required }>`) says whether it may be joined (a channel or a
  discussion: the core's `permissions::can_join`) and whether a join code is
  asked (`needs_join_code`: the room requires one and the user lacks
  `join-without-join-code`); the history loads where the server lets
  non-members read (`preview-c-room`). Where it does not, no page is asked
  for: the timeline stays with `first_page_loaded` false, `loading_before`
  false and no `history_error` (a page being loaded has `loading_before`
  true): show "join to read" when `join` is set, else that the room cannot
  be read. A thread handle's header never offers a join (join on the
  room's handle). A preview is not in the room list.
  It ends when its last handle is detached: the account forgets the room
  (the next open asks the server again), or when it is joined (it becomes
  one of the account's rooms). A Kotlin caller that stops waiting for an
  `open_target` leaves no handle: a preview it would have shown is dropped
  at once, a room shown again or a direct message made stays the user's
  (it exists on the server) and is in the room list.
- `Account.create_room(room) -> String` (the new room's id): `NewRoom {
  private, name, topic, members, read_only, broadcast, encrypted }` makes a
  public channel (`channels.create`) or a private group (`groups.create`,
  always sent with `extraData.encrypted` as `encrypted` says, so the
  server's default never decides behind the switch); teams are not in this
  version, a discussion is `Room.create_discussion`. `encrypted` for a channel, or where
  `Abilities.create_encrypted` is false, is `InvalidArgument`; a group
  without it where `create_encrypted_forced` is `Refused { NotAllowed }`;
  both with no request. An encrypted group gets its first key from this
  device once its keys are loaded (the room's `key` passes `Establishing`).
  The name is trimmed and checked by the server's name rule first (the
  core's `check_room_name`: `Refused { NameInvalid }`, no request); a name
  in use is `Refused { NameTaken }` (`error-duplicate-channel-name`,
  `error-archived-duplicate-name`), a name the server's rule refuses
  `Refused { NameInvalid }` (`error-invalid-room-name`); without
  `Abilities.create_channel` (or `create_private`) `Refused { NotAllowed }`
  with no request, and so is a server that requires encrypted private
  groups (`error-encrypted-private-rooms-enforced`). `members` are user
  names (a leading `@` ignored, duplicates dropped), at most 100, each at
  most 255 bytes and not empty (also not `@` alone); names the server does
  not know it leaves out. A name over 256 characters or a topic over 1,000
  is `InvalidArgument`. The room is taken from the creating call's own
  answer (no `rooms.info`, whose rate limit is shared with every remote
  open). `Ok(id)` comes only once the room and the user's subscription are
  in the account's rooms and the room list is published: `open_room(id)`
  opens it as the user's own. After `RateLimited`, `Network`, `Timeout` or
  `Server` the room may exist all the same (made, then its subscription
  could not be read within the wait, or the answer was lost): it then
  arrives in the room list, and a retry may answer `NameTaken`.
  `NotConnected` before the first load (the abilities are not known), and
  when no connection could be made: the request never left.
- `Room.join(code)`: joins the handle's previewed room (`rooms.join` with
  the code when given, then the user's subscription) and returns once the
  handle's published header no longer says `NotJoined` and the room is in
  the room list; the history then loads as a member's. A missing code where
  `join.code_required` (also a blank one) is `Refused { WrongJoinCode }`
  with no request; a wrong or missing code the server refuses
  (`error-code-invalid`, `error-code-required`) is the same. One join of a
  room runs at a time: a second call waits for the first to end, and is
  then answered from its success, or, when the room is still not joined,
  runs with its own code (a code is never answered by another call's
  request). When the subscription read after a successful `rooms.join`
  fails, the call waits for the session to bring it (at most 10 seconds),
  then answers the read's error: the join may have gone through, and a
  retry is harmless. Joining a room the user has already joined does
  nothing; `UnknownRoom` after `detach` or on a thread handle;
  `Refused { NotAllowed }` where `join` is `None`;
  `InvalidArgument` for a code over 1,024 bytes. The code is the room's
  password: the command that carries it has no `Debug`, and it reaches no
  log line and no error text.
- No error of the writes repeats a name, user name or code (refusals are by
  the server's error code, `FfiError::of_action`); their log lines name the
  error's kind and the room id only.

#### Searching a room and showing a message

Searching the messages of one room (`crates/rustket-ffi/src/account/rooms/search.rs`,
records in `dto/search.rs`) and showing a given message in a room or a
thread (`account/rooms/reveal.rs`). Searching all rooms at once is the
next section.

- `Room.search(text, offset) -> SearchPage { hits, next_offset }`: one page
  of the server's `chat.search` of the handle's room, as the desktop's
  search panel asks it: the text trimmed and passed as typed (the server
  reads its own syntax: words, `/regex/`, `from:user`, `mention:user`,
  `has:star`, `is:pinned`, `before:`/`after:`/`on:` dates, `order:asc` and
  more), 25 hits a page from `offset`, in the server's order (newest first
  unless the text asks otherwise). `next_offset` is set when the server
  filled the page (there may be more: ask the next page with it; the
  server sends no total) and `None` at the end; it counts the messages the
  server sent, also those left out, so never page by the number of hits.
  A blank text answers an empty page with no request.
- A hit (`SearchHit`) is a small record, not a timeline row:
  `message_id`, `thread_id` (the thread of a reply, `None` for a message of
  the room's own timeline), `ts_ms`, `author` (as the timeline names the
  sender, with its avatar address and `is_me`), `text` (the message's text
  as plain text on one line, markup not rendered, a mentioned user named
  as the timeline does, at most 1,000 characters with `…` when cut; empty for a file alone and for an encrypted
  message; the blank-labelled links to its own quotes that a quoting
  message starts with are left out by the timeline's rule, so a message
  that is only quotes has an empty text; a thread list row's and a `tshow`
  row's one-line text leave them out the same way), `files` (the count of
  attached files) and `edited`. System
  messages, messages the timeline does not show (a type the server's or the
  room's settings hide, `command` messages), messages of another room and
  ids or thread ids longer than 255 bytes are left out, and a page holds at
  most 25 hits whatever the server sent. The hits are built against the
  account's rooms when the answer arrives (the real-names preference of
  that moment).
- It is a read: it changes nothing. Cancelling the call (Kotlin) stops the
  request; a sign-out stops it and answers `NotSignedIn` at once, the
  account's end `AccountStopped`. Refused with no request:
  `InvalidArgument` for a text longer than 256 characters (before anything
  reads it) and on a thread's handle (the search is the room's: search on
  the room's handle and show a reply's hit in its thread);
  `Refused` with `Encrypted`, `MaybeEncrypted` or `EncryptionUnknown` where
  the room is not searched (Words to search for, below); `UnknownRoom` after
  `detach`; `NotSignedIn`; `NotConnected` without a client;
  `CleartextNotAllowed`. A preview may search where the server lets it.
  The server's answers: `Refused { NotAllowed }` where it does not let the
  user read the room (its bare failure, or a permission code); a pattern
  its database cannot run (`error-while-finding-messages`, or on other
  versions the database's sentence, which may quote the pattern) is
  `InvalidArgument` with the facade's own words, never the server's;
  `RateLimited` passes with its wait; the rest as for the other actions
  (`FfiError::of_action`). The server answers a pattern JavaScript cannot
  parse with an empty page, not an error.
- `chat.search` has the server's default REST rate limit, about 10 calls a
  minute per user: search when the typing paused (the desktop waits for a
  short pause), not at every key stroke, and page only when the user
  scrolls to the end of the hits.
- The search text and the hits' texts reach no log line and no error text;
  the command that carries them has no `Debug`, and `SearchHit`'s `Debug`
  shows the length of its text, not the text.
- `Room.reveal(message_id, ts_ms) -> Reveal` shows a message on the handle
  it is called on: a search hit, a quoted message, a link to a message, the
  first unread once `first_unread_id` names it. It follows the desktop's jump to a message
  (`room/timeline.rs`, `jump_to` and `continue_seek`) and answers `Shown`
  once the message is a row of the timeline this handle published before
  the answer (on a thread handle the thread's own id stands for its
  parent, `ThreadInfo.parent`): the host scrolls to the row and marks it
  for a moment (the desktop highlights it for a few seconds). A message
  already loaded answers at once. Otherwise the seek waits for the first
  page when it is still on its way (what the timeline holds before it, a
  live message, may go with the page), then loads older pages, the ones
  `load_older` loads (one in flight per room or thread, shared with a
  `load_older` the host makes meanwhile, which answers `false` while the
  seek's page loads), until the message is loaded. It answers `NotLoaded`
  when the oldest loaded message the server has is older than `ts_ms` without
  it (deleted, or a thread reply that only its thread holds), when the start of the
  room or thread was reached, or after 20 pages it asked for itself; for
  a message that is loaded but not shown (a hidden system message) too.
  As the desktop's `continue_seek`, only the pages the seek asks for count
  toward the 20: a page that follows by itself because the one before
  showed nothing (hidden thread replies), a `load_older` of the host and a
  reload's first page are waited for and do not count (such pages follow
  at most 200 in a row; past that the seek asks its next page itself,
  which counts). A second bound
  keeps the wait finite: every request started for the room or thread
  while the seek runs, whoever started it, counts toward 100, after which
  the seek answers `NotLoaded`. On a thread handle, a reveal of the parent
  while its fetch is in flight waits for the fetch (`Shown` when it lands,
  `NotLoaded` when it fails; a parent that no longer exists ends the
  thread (`on_closed(ThreadGone)`) and the seek answers `UnknownRoom`).
  Without `ts_ms` (a link carries none) it pages to the start or to the
  limit (the desktop does not page without a time). `Gone` when the
  timeline holds the message as removed (the server keeps removed
  messages, `MessageBody::Removed`); a message deleted without a trace is
  `NotLoaded`.
- How a seek ends, each answered once and nothing left behind: a failed
  page ends it with that page's error (also the timeline's
  `history_error`; a later `reveal` or `load_older` retries); a newer
  `reveal` on the same handle answers the running one `Cancelled`;
  `detach`, and the end of the room or thread (closed, left, deleted),
  answer `UnknownRoom` at the end of that batch (the page in flight still
  lands for the other handles); a sign-out answers `NotSignedIn`; the
  account's end `AccountStopped`; a suspension lets the page in flight
  land and be judged, then answers `NotConnected` instead of asking
  another (no new traffic for a seek while the app is in the background);
  `NotConnected` too without a client. A full reload of the timeline
  meanwhile (a reconnect after a long suspension, a reset) keeps the seek:
  it waits for the new first page and goes on, its counts kept. A
  caller that stops waiting (a Kotlin cancellation) lets the page in
  flight finish and asks no further page. Refused before anything:
  `InvalidArgument` for an empty id or one over 255 bytes; `UnknownRoom`
  after `detach`. The id reaches no log line and no error text; the
  command has no `Debug`. A thread handle with threads turned off answers
  the threads' refusal when it needs a page.
- A link to a message (`account/rooms/links.rs`): on a tap on an `https`
  link the host asks `Account.link_target(url) -> Option<LinkTarget
  { target, message_id }>` first. It answers from the account's workspace
  alone, with the core's permalink rule the desktop uses
  (`rustket_core::deeplink::permalink_path`, `find_room`; the desktop's
  `open_room_url`): a link on the server's
  address or its `Site_Url` whose path is `channel/`, `group/`, `direct/`
  or `live/` and a room, with a `msg` parameter (at most 64 bytes). The
  target is `RoomTarget::Room` when the account has the room (one of
  the path's kind, by id, a direct room by the user name, others by their own
  name; never by a display name, which anybody can give a room of theirs),
  otherwise `RoomTarget::Name` for a `channel` or `group` path (it opens as
  a preview through `open_target` where the server lets the user see it).
  `None`, and the link goes to the browser as before: another host or
  scheme, another path, no `msg`, a `direct` or `live` path of a room the
  account does not have, a link over 8 KiB (not parsed), signed out, or before the
  account's first load (the desktop queues such a link until the load; the
  facade answers nothing). It sends nothing and changes nothing, and it is
  never a path that signs a user in (`rocketchat://` links stay with
  `Rustket.handle_url` and the core's `deeplink::decide`).
- With an answer the host opens the target (`open_target`), asks
  `Room.locate(message_id) -> MessagePlace { thread_id, ts_ms }` on the
  room's handle, opens the thread when `thread_id` is set
  (`open_thread(rid, thread_id)`) and calls `reveal(message_id, ts_ms)`
  there, else `reveal` on the room's handle. `locate` answers from the
  room's loaded timeline when it holds the message, as the desktop's
  `RoomView::focus_message` looks there first; otherwise it is one
  request, `chat.getMessage`, the call the desktop makes for a linked
  message that is not loaded, under the caller's `runtime::run`: a read
  that changes nothing, which a Kotlin cancellation stops. Its rule is the desktop's `show_message`: a reply with `tmid` is
  shown in its thread, also a reply that was sent to the room as well
  (`tshow`; the desktop opens the thread for it too); anything else in
  the room's timeline. The same answer on a thread's handle as on its
  room's. An empty `tmid`, or the message's own id, is no thread (as in a
  search hit). `Refused { MessageGone }` for a message of another room, a
  missing one (the server's bare failure), a removed one (`rm`), one the
  user may not read (`error-not-allowed`, or any refusal of access), one
  without a time, an answer about another message than the one asked
  and a thread id over 255 bytes; never with the server's text. A record
  the protocol crate refuses as too large (a `tmid` over 255 bytes from
  the server) is `Server` with the facade's fixed text, as for any record
  too large to load. `chat.getMessage` has the default rate limit (about 10 calls a
  minute): `RateLimited` passes with its wait. Refused before anything:
  `InvalidArgument` for an empty id or one over 255 bytes; `UnknownRoom`
  after `detach`; `NotSignedIn`; `NotConnected` without a client;
  `CleartextNotAllowed`. A quote's tap uses the same two
  steps when its thread is not known; a search hit already carries
  `thread_id` and `ts_ms` and needs no `locate`. The link and the id reach
  no error text; `LinkTarget` has no `Debug`. While the header says that threads
  are off (`RoomHeader.threads`), `open_thread` would refuse: a host then goes on
  with `reveal` on the room's handle, whatever `thread_id` says. The room has a
  reply only if it was sent there too, so `NotLoaded` for it then
  means that threads are off, which is what a host says; `Gone` still means deleted.
- `Room.thread_is_gone(thread_id) -> bool` on a handle of the room (or of a thread
  of it) says whether a thread no longer exists, for a host that keeps something
  of the person's in it and has no handle that would hear `on_closed(ThreadGone)`.
  `locate` cannot tell: it answers `MessageGone` also for a first message that was
  removed (`rm`), which Rocket.Chat keeps for the replies and whose thread still
  takes some, and for one the user may not read. The rule is that of
  `open_thread`: `true` only when the server says that there is no such message
  (its bare failure, or a code that names a missing message) or that it stands in
  another room; `false` for one that is there, removed or not, and without a
  request while the room's loaded timeline or an open thread of the room holds it
  (rows of the offline cache do not count). Everything else says nothing and is an
  error, never `true` and never `MessageGone`: `NotAllowed`, a proxy's page, a
  server's failure, an answer about another message (`Server`), `RateLimited`,
  `NotConnected`, `NotSignedIn`. The bounds of the id, the cleartext rule, the
  cancellation, the one `chat.getMessage` and what is logged (nothing) are those
  of `locate`; it changes nothing.
- A quote's tap: `Room.quote_target(message_id, quoted_message_id) ->
  Option<LinkTarget>` on the handle whose timeline shows the row
  `message_id` (on a thread's handle also its parent's row) answers where
  the row's quote of `quoted_message_id` (its `AttachmentContent::Quote`
  `message_id`, found as the row's attachments nest) leads: the quote's
  own link resolved by `link_target`'s rule (the same function). With an
  answer open it as a link's target (`open_target`, `locate`, `reveal`);
  `None` (the row or the quote not there, a link that is no message link
  of this server, or one into this very room) means: show the message in
  this room (`locate`, then `reveal` on the right handle). It answers from
  the account's workspace: no request, nothing in a snapshot changes.
  Refused: `InvalidArgument` for an empty id or one over 255 bytes,
  `UnknownRoom` after `detach`.
- A `rocketchat://room` link (`Rustket.handle_url`) answers
  `LinkOutcome::OpenRoom { server_id, rid, path, message_id }`;
  `message_id` is the message its path names (the core's
  `deeplink::message_id_from_path`: a `msg` parameter of at most 64
  bytes), `None` without one. With one, once the room is open go on as for
  a link's target (`locate`, then `reveal`). It decides nothing about
  signing in.

#### Searching all rooms

Searching the messages of every room of an account at once, as the
desktop's search view does (`crates/rustket-ffi/src/account/search.rs`,
the handle in `message_search.rs`, records in `dto/search.rs`; the run,
its pacing and the server's search provider are the core's
`rustket_core::search`, which the desktop uses too).

- `Account.open_message_search(observer) -> MessageSearch`: one search per
  account; opening another ends the older one (`on_closed(Replaced)`).
  `NotSignedIn` when signed out. The observer (`MessageSearchObserver`)
  has `on_search(MessageSearchSnapshot)` and `on_closed(reason)`: calls
  are coalesced (a slow observer sees the newest snapshot, not every
  one), made on the facade's callback thread, never under a lock.
- `MessageSearch.set_query(text) -> serial` starts a new search (the one
  before it ends: its requests are dropped and its late answers ignored)
  and answers its serial (it grows by one with each call) once the
  snapshot that shows it is published, so `snapshot().serial` matches it
  then. The text is passed in the server's syntax, as the desktop takes
  it: words, `from:`, `mention:`, `has:`, `is:`, dates, and `in:` names
  that limit the search to rooms of the account (resolved by the core,
  not sent). A blank text clears the results (`Idle`) with no request.
  Refused before anything changes: `InvalidArgument` for a text longer
  than 256 characters; `NotConnected` while the app is suspended or
  without a client; `CleartextNotAllowed`; `UnknownRoom` once the search
  was closed, replaced or ended.
- `snapshot()` and `room_hits(rid, serial)` are reads with no call to the
  actor. `room_hits` gives every hit the search holds of a room for the
  query of `serial`, newest first (the group shows five), for a "show
  all" list: pass the `serial` of the snapshot on screen. It is empty when
  that serial is not the query last published (a newer snapshot is on its
  way and rebuilds the screen). The room lists and the snapshot are
  published together.
- `detach()`: ends the search; its requests are dropped and no observer
  call starts after it returns (one being delivered may still complete).
  In Kotlin the generated `close()` (or `use {}`) releases the object,
  which ends the search too; releasing the last reference ends it in
  Swift. A sign-out, a session the server ended and a new login end it
  with `on_closed(SignedOut)`; the account's end makes no call.
- `MessageSearchSnapshot { serial, phase, rooms_done, rooms_total,
  rooms_failed, rooms_encrypted, rooms_skipped, hits_total, groups,
  groups_more }`. `phase`, and what a host shows for it:
  - `Idle`: no query; the empty screen.
  - `Searching`: requests run, or wait: for the account's rooms right
    after a sign-in (the plan is made once they are loaded), for the
    server's search provider, or for the session while it reconnects
    and catches up (show the account's `connection` when it is not `Online`); a
    progress line from `rooms_done` of `rooms_total`. `rooms_total` is 0
    until the account's rooms are loaded: show "Searching…" without
    numbers then.
  - `Waiting`: the server asked the client to slow down; the search goes
    on by itself after the server's wait. "Waiting for the server".
  - `Done`: every room asked.
  - `Stopped { why }`: `Rejected` (three rooms in a row refused the
    query: a bad pattern, say so and keep the text), `TooLarge` (the
    server's answer was over the facade's size bound), `TooMany` (1,000
    hits held: narrow the query), `NotConnected` (the app was suspended
    or the client went: call `set_query` again after the resume).
    What the search found until then stays shown.
- Counters, the same after every end: `rooms_done` rooms asked and
  answered, or given up after being asked; `rooms_failed` rooms given up
  after being asked (no access, three failures, a rejection); rooms a stop
  left unasked or unanswered are `rooms_total - rooms_done` (counted by
  neither).
  `rooms_encrypted` rooms that are, were or may have been encrypted (the core's
  `outgoing::search_block`; not searched one by one, nor is a room that
  becomes one while it waits for its turn; a server-wide
  answer may still bring and show their unencrypted messages, as on the
  desktop), `rooms_skipped` rooms past the 200 most recently active (not
  searched), `hits_total` every hit held.
- `groups`: at most 100 rooms with hits, the room with the newest hit
  first. A group (`SearchGroup`) has the room's `rid`, `name` and `kind`
  as the room list shows them, `avatar_url`, `hits` (its five newest, the
  room search's `SearchHit`), `count` (every hit held of the room) and
  `cut` (the server's answer reached its limit, 25 a room or 100 for a
  server-wide search, so it may have more; show "more in the room" that
  opens the room's own search, `Room.search`). `groups_more` counts the
  rooms with hits past the 100 (rooms gone from the account among them).
- How it runs: when the server's search provider (asked once a session,
  `rocketchatSearch.getProvider`) allows a server-wide search, one
  request answers for every room (100 hits); otherwise the rooms are
  asked one by one, the most recently active first, at most two at once,
  the provider's 1.1 s apart (`rocketchatSearch.search`, 25 a room), or
  6.5 s apart with `chat.search` when the server's provider is another
  one or its lookup failed (it is asked again after 30 s, doubling to ten
  minutes). A room that fails is asked again after 5 s, then 10 s, and
  counted failed after three tries. Every request goes through the
  account's client; no request starts while the app is suspended or the
  session is not connected (the provider's lookup included; one already
  running finishes), nor one with the words before the first sync after a
  reconnect or a resume has brought the rooms (a room encrypted meanwhile is
  known then); a suspension stops a search that is not over. A
  new session asks the provider again and the search goes on; one that
  had asked nothing yet is planned again with the new provider.
- Bounds: the 200 most recently active rooms; at most 1,000 hits, then
  `Stopped { TooMany }`; at most 100 groups of five hits in a snapshot.
  A hit is the room search's record (text at most 1,000 characters on one
  line), built once when it arrives and again only when the server sends
  the message changed. What a hit can weigh, and so a search: one hit at
  most about 16 KiB (its text 4,000 bytes, three ids of 255 bytes, the
  author's two labels, an avatar address of at most 8 KiB); the search
  holds each hit twice (its results and the published list of its room:
  2 × 1,000 × 16 KiB, about 32 MiB) and the published snapshot at most
  500 (about 8 MiB), so one search holds at most about 40 MiB. For a
  moment more: a publish that builds the groups again holds the new ones
  beside the published (8 MiB) and the new lists of the rooms one answer
  changed beside the old (at most 100 hits, 1.6 MiB), while a delivery and
  each `snapshot()` call in progress may hold its copy of the snapshot and
  the buffer it is lowered into for the host (8 MiB each): about 66 MiB
  with one delivery. A change of the counters alone
  changes the published snapshot in place (no copy of its groups), and
  the groups are built again only when the hits change or a room of them
  shows itself otherwise (its name, kind or picture). The snapshot a host
  receives is at most about 8 MiB. Real hits are far smaller (an avatar
  address is the server's address and a user name).
- Not there: a local search (the facade keeps no message store to
  search), encrypted rooms (counted, not searched), the desktop's query
  builder (the host may build `from:` and `in:` words itself), a search of
  threads apart from their rooms (a reply's hit names its thread).
- The query, the hits' texts and the rooms' and people's names reach no
  log line, no error text and no `Debug` output (`SearchGroup`'s and
  `SearchHit`'s `Debug` show lengths); failures are logged by kind.

#### Room details

What a room is, who is in it, its pinned, starred and mentioning messages,
its files, and who a person is: the desktop's room panels
(`crates/rustket/src/room/panel/`: `info.rs`, `members.rs`, `messages.rs`,
`files.rs`, `user_info.rs`) without their widgets. Their rules and REST
helpers are the core's `rustket_core::room_details`; the facade's part is
`crates/rustket-ffi/src/account/rooms/details.rs`, records in
`dto/details.rs`; favouriting, hiding and leaving a room are
`account/rooms/room_actions.rs`. Roles, muting, removing and adding
members and the invite link are Managing a room's people, below; a room's
settings, archiving and deleting it are A room's settings, below; the
user's notification settings of a room are A room's notifications, below;
its discussions and a team's rooms are Discussions and a team's rooms.

- `Room.details() -> RoomDetails`: from what the account holds, no
  request, so it answers at once, also offline. `rid`; `name` (as the room
  list shows it, real or user names as configured, one line of at most
  300 characters); `room_name` (the server's own name, for a direct
  message the partner's user name, empty when longer than 255 bytes; not
  for display); `kind` (`RoomKind`, with `Team { private }` and
  `Discussion`); `avatar_url` (same-origin, `fetch_asset`); `topic`,
  `announcement`, `description` (plain text that keeps its line breaks,
  markup not rendered, at most 2,000 characters each with `…` when cut,
  `None` when empty); `member_count` (the server's `usersCount`, when it
  sent one); the marks `read_only`, `archived`, `encrypted`, `broadcast`;
  `joined` (false for a preview); `favorite`; `dm_username` (the partner of
  a one-to-one direct message, for `user_card(UserRef.Username …)`);
  `notifications` (A room's notifications, below); `discussions`,
  `start_discussion`, `team_channels` and `parent` (Discussions and a team's
  rooms, below); `actions: RoomActions
  { favorite, hide, leave }`, whether each is offered now by the desktop's
  rule (`room_action_allowed`: a member, favourites not turned off by
  `Favorite_Rooms`; leaving a channel or private group with `leave-c` or
  `leave-p`; never in a direct message, which is hidden instead). A
  preview answers what the account holds of it, the actions all false; a
  room the account has not loaded yet (opened from a link) answers its id
  as its name. On a thread's handle it answers for the thread's room.
  `UnknownRoom` after `detach`.
- `Account.room_details(rid) -> RoomDetails`: the same answer for a room that
  is not open, for the menu of a row of the room list. Opening a room to ask
  costs a `rooms.history`; this asks nobody, also offline. `UnknownRoom` for a
  room that the account does not have, `NotSignedIn`, `InvalidArgument` for an
  id that is empty or longer than 255 bytes.
- When it changes: every change of what `details` answers (the room's
  record or the user's subscription changed elsewhere: a new topic,
  announcement or description, a favourite set from another client, a
  member joining or leaving and so the count, the room archived or made
  read-only, a role or permission that changes an action) publishes the
  handle's timeline with a new `RoomHeader.details_digest`, a digest of the
  answer `details` would give, also when nothing else of the header
  changed. So a details screen listens to the room handle's `on_timeline`
  and calls `details` again when `details_digest` differs from the one it
  showed; it never reads anything into the number.
- `Room.members(MembersQuery { text, online_only, offset }) -> MembersPage
  { rows, total, next_offset }`: one page of `rooms.membersOrderedByRole`
  (owners, then moderators, then the others; in a direct message
  `im.members`), 25 a page as the desktop's list. `text` filters by user
  name and name on the server (trimmed; empty for all; at most 256
  characters, refused `InvalidArgument` before anything reads it);
  `online_only` asks only the members online now. A row (`MemberRow`):
  `user_id`, `username` (exact, at most 255 bytes), `name` (as the timeline
  names people: the real name when the account uses real names, else the
  user name; one line of at most 300 characters), `avatar_url`
  (`/avatar/<username>`), `status` (the presence the account knows, else
  the row's, else offline) and `roles` (the member's room roles the
  desktop's row shows: `owner`, `moderator`, `leader`, from the same
  answer, no second request). A member without a user name or with an id
  or user name longer than 255 bytes is left out. `total` is the server's
  count of the members that match.
- `Room.message_list(kind, offset) -> SearchPage`: `MessageListKind
  { Pinned, Starred, Mentions }`, one page of `chat.getPinnedMessages`,
  `chat.getStarredMessages` (the user's own stars in this room) or
  `chat.getMentionedMessages`, 25 a page, newest first, but the pinned ones in
  the order in which they were written, as the server gives them. The answer is the
  same `SearchPage` of `SearchHit`s as `Room.search`, built by the same
  function, with the same bounds and left-out messages: list them and show
  one with `reveal` exactly as a search hit (Searching a room and showing a
  message, above). The server tells these lists' total, so `next_offset`
  goes by it: a page of heavy messages is shorter than 25 (the core asks
  again for fewer when an answer would keep too much), and only
  `next_offset` `None` is the end, not a short or an empty page. It works in
  an encrypted room too; an encrypted message's hit has no text.
- `Room.files(FilesQuery { kind, text, offset }) -> FilesPage { rows,
  next_offset }`: one page of `channels.files`, `groups.files` or
  `im.files`, newest first, 25 a page; `kind` (`FileKind { All, Images,
  Videos, Audio, Texts, Other }`) is the desktop's type groups (`Other` is
  the server's `application` group: documents, archives); `text` filters by
  name (at most 256 characters): a file is found by any part of its name as it
  was typed, in letters of any size (the server takes a pattern, so the core
  escapes its signs). A row (`FileRow`): `file_id`, `name` (one
  line of at most 300 characters), `mime` (when a plain type), `size`,
  `url`, `uploaded_ms`, `uploader` (an `Author` as the timeline names
  people), `shape` (`FileShape { Image, Audio, Video, Other }`, by the file's
  type, the rule by which the server gives a message's attachment its
  picture, sound or video fields) and `encrypted`. `url` is the file's
  address on this server with no credentials (absolute, made from a path
  of at most 8 KiB, so up to 8 KiB longer than the server's address);
  empty when the server gave none of its own or the file is an end-to-end
  encrypted upload whose metadata cannot be decrypted here (show a
  placeholder); an encrypted upload that decrypts has its decrypted name
  and type and a marked `url` (Encrypted files).
  Open a file as the desktop's files list does: it saves it
  (`Account.download(url, name, max_bytes, listener)`, then the host opens
  or shares the saved file); a picture may be shown first with
  `Account.fetch_asset(url)` (up to 8 MiB).
- `Account.user_card(who, rid) -> UserCard`: `users.info` of the user and,
  with `rid` (a room of the account), their roles in that room
  (`channels.roles`, `groups.roles`; none asked in a direct message), the
  two requests at the same time (a failed `users.info` ends the call at
  once and drops the other). `who` is a `UserRef`: `Id { user_id }` from a
  member's row (`MemberRow.user_id`) and from a message's author
  (`Author.user_id`, exact, where the author's `username` is cut for
  showing), asked by `userId`; `Username { username }` from a mention and
  from a direct room's partner (`RoomDetails.dm_username`), asked by
  `username`. The card: `user_id`, `username`, `name`
  (the real name, else the user name, as the desktop's card), `avatar_url`,
  `status` and `status_text` (the presence the account knows, else the
  record's; the text one line of at most 300 characters), `roles` (the
  user's server roles the desktop shows, all but `user`: role ids such as
  `admin`, `bot` or a custom role's name, for the host's own labels),
  `room_roles` (`owner`, `moderator`, `leader`, …; `None` when no room was
  named or the room's roles could not be had: the card still shows, as on
  the desktop), `bio` (plain text with its line breaks, at most 1,000
  characters), `utc_offset_min` (the host shows the local time),
  `is_me`, `direct_rid` (the account's one-to-one room with this user,
  hidden ones too: open it with `open_target(Room …)`), `can_message`
  (not the user's own card, and the room exists or the user may create
  direct messages: open it with `open_target(User { username })`),
  `block` and `blocking` (Blocking, under Managing a room's people) and `can_report`
  (signed in and not the user's own card: offer "Report user",
  `Account.report_user`). Lists
  of roles hold at most 32 ids of at most 255 bytes. Refused with nothing
  asked: `InvalidArgument` for an empty user name or id or one longer than
  255 bytes, or such a `rid`; `UnknownRoom` for a `rid` the account does
  not have. `Refused { UnknownUser }` for a user the server does not know
  or show (its "User not found."), for an answer about another user, and
  (asked by id) for a record without a user name of at most 255 bytes.
- All four requests are reads, as `Room.search`: they change nothing, run
  through the account's one client (signed in, the cleartext rule;
  `NotConnected` without a client: a cleartext server no longer allowed,
  an account signed in while its server was refused; a suspension keeps
  the client, so they run while suspended), and the actor builds the answer
  against the account's state when it arrives (names, presence, the
  user's rooms). Cancelling the call (Kotlin) stops the request; a
  sign-out stops it and answers `NotSignedIn` at once, the account's end
  `AccountStopped`. On a thread's handle the lists are the thread's
  room's. The server's answers: `Refused { NotAllowed }` where it does not
  let the user see the members or read the room (a broadcast room's
  members without `view-broadcast-member-list` is a 403, a room the user
  may not read a 404 or a bare failure); `RateLimited` with its wait; the
  rest as for the other actions (`FfiError::of_action`), never the
  server's text. Each page holds at most 25 rows whatever the server
  sent; `next_offset` is set when the server filled the page and counts
  the rows left out too. Filter texts, names, bios and status texts reach
  no log line and no error text; the commands carry no `Debug`, and
  `RoomDetails` and `UserCard` show lengths, not texts, in theirs.
- `Room.set_favorite(on)`, `Room.hide()`, `Room.leave()`: the desktop's
  room actions (`rooms.favorite`, `rooms.hide`, `rooms.leave` through the
  core's `RoomAction::run`), offered when `RoomDetails.actions` says so
  (the rule above). A confirmation before hiding or leaving is the host's,
  as on the desktop. They are writes: actor commands that run to their end
  whatever the caller does (Kotlin's cancellation stops only the wait; the
  action ends and the state shows it). Each answers `Ok` only after the
  state that shows it was published: `set_favorite` once the room list's
  row carries the new `favorite` (and `details` answers it); `hide` once
  the room is out of the room list (unless a newer copy came meanwhile,
  below); `leave` once it is out of the room list and every open handle
  of the room ended (`on_closed(Gone)` is queued before the reply; the
  handles answer `UnknownRoom` from then on).
  The server's change of the user's subscription comes on the session's
  stream, before or after its answer; the call answers once both are in.
  When the change has not arrived 5 seconds after the server's answer (a
  stream that lags or reconnects), or the app is suspended (no session
  brings it), the account applies what the server confirmed to its own
  copy of the subscription, but only when that copy is still the one the
  request started from, and answers; the server's next copy replaces it.
  When a newer copy came meanwhile (another client changed the room again,
  a reconnect's sync), that copy stays as it is and the call answers `Ok`
  all the same: the server confirmed the action, and what the list shows
  is the server's later word. Setting the favourite the room has already,
  and hiding a hidden room, answer `Ok` with no request. On a thread's
  handle they act on the thread's room.
- `Account.set_room_favorite(rid, on)`, `hide_room(rid)`, `leave_room(rid)`
  and `save_room_notifications(rid, changes)`: the same calls for a room that
  is not open (the last one is `Room.save_notifications`, below). They stand in
  the same queue of the room as those of its handles, answer and refuse as they
  do, and send nothing but the action. The refusals of the id as for
  `room_details`.
- What an open handle does afterwards is what it does when the same
  happens from another client: after `hide` the handle stays open and its
  timeline goes on (the room is only out of the list); a new message in the
  room brings the room back to the room list by itself (the server opens
  the subscription again and its stream says so), and so does
  `Account.open_target(Room …)` (`rooms.open`). After `leave` every handle
  of the room ends with `on_closed(Gone)`, as when the user leaves from
  another client or is removed.
- One action of a room at a time: a second call while one runs (its
  request or its wait for the change) is answered with it when it is the
  same action and no other call waits behind it (one request); otherwise
  it waits and runs after the calls before it, in the order they were
  made (on, off, on ends favourited), checked again at its turn (its
  handle, its rule, the state): a call whose room is gone by then (left
  by a `leave` before it, or from elsewhere) answers `UnknownRoom` with
  nothing asked. A sign-out answers every call
  `NotSignedIn` at once and the account's end `AccountStopped`; a request
  already sent still reaches the server, and a later sign-in shows its
  result.
- Refused with nothing asked: `UnknownRoom` after `detach`;
  `NotSignedIn`; `Refused { NotAllowed }` where `RoomDetails.actions` does
  not offer it (a preview, `Favorite_Rooms` off, no `leave-c`/`leave-p`, a
  direct message's `leave`); `CleartextNotAllowed`; `NotConnected` without
  a client (as for the reads above). The server's refusals, by their code, never its text: `Refused
  { LastOwner }` for the room's last owner leaving
  (`error-you-are-last-owner`: name another owner first); `Refused
  { NotAllowed }` without the permission, for an archived room
  (`error-room-archived`), a favourite of a room the user is not in
  (`error-invalid-subscription`) and `rooms.hide`'s 401 `unauthorized`;
  `UnknownRoom` for a room that no longer exists (`error-room-not-found`,
  `error-invalid-room`), also for a favourite of a room the user left
  meanwhile; `RateLimited` with its wait and the others as for the other
  actions. Two answers say the action holds already and count as done:
  `rooms.hide`'s `error-room-already-hidden` and `rooms.leave`'s
  `error-user-not-in-room`: the server changed nothing, so no change will
  come, and the account applies them at once (as at the bound, to the copy
  the request started from) and answers after the publish that follows
  (the room out of the list unless a newer copy came meanwhile, as at the
  bound). After `RateLimited`, `Network`,
  `Timeout` or `Server` the action may have reached the server all the
  same: the room list shows it when it did (as for `create_room`).

#### Managing a room's people

Roles, muting, removing and ignoring a member, adding people and the
room's invite link: the desktop's user panel
(`crates/rustket/src/room/panel/user_info.rs`) and invite panel
(`invite.rs`: adding people and the link) without their widgets. Who may do what and the requests are the core's
`rustket_core::room_admin` (`available_actions`, `member_action_call`,
`invite_users`, `find_or_create_invite`); the facade's part is
`crates/rustket-ffi/src/account/rooms/people.rs`, run in the room's action
queue of `room_actions.rs`, records in `dto/people.rs`.

- What is offered: `UserCard.member: MemberActions?` on a card asked with
  a `rid` of a channel or private group (teams and discussions too), by
  the desktop's rule, with the room roles the card already read (no other
  request): `owner`, `moderator`, `leader` (`RoleAction { NotOffered, Set,
  Remove }`: `set-owner`, `set-moderator`, `set-leader`, by whether the
  member has the role), `mute` (`MuteAction { NotOffered, Mute, Unmute,
  Either }`: `mute-user`; `Unmute` when the room lists the member as muted
  or, in a read-only room, as not unmuted and the user (the one viewing,
  as the web client tests it) has no `post-readonly` there; `Either` when
  the account cannot tell), `remove` (`remove-user`)
  and `ignore` (`IgnoreAction { NotOffered, Ignore, Unignore }`: any member
  for anyone but themselves). On the user's own card only the roles. `None`
  without a `rid`, in a direct message or a livechat room, or when nothing
  is offered. The permissions count the user's server roles and the room
  roles of their subscription, as on the desktop (an administrator is
  offered everything). `RoomDetails.actions` has `invite` (add people:
  `add-user-to-joined-room` for a member, `add-user-to-any-c-room` or
  `add-user-to-any-p-room`; channels and private groups only: an
  archived room is offered and refused by the server) and `invite_link`
  (`create-invite-links`, channels and private groups only). Both follow
  `details_digest` like the other actions.
- `Room.member_action(user_id, username, action)`: `MemberAction { SetOwner,
  RemoveOwner, SetModerator, RemoveModerator, SetLeader, RemoveLeader,
  Mute, Unmute, Remove, Ignore, Unignore, Block, Unblock }` on the member (the card's
  `user_id` and `username`). The desktop's requests: the role calls and
  removal by id (`channels.addOwner` … or `groups.*`; removal is
  `channels.kick`, `groups.kick`, in a team's main room
  `teams.removeMember`), muting by user name (`rooms.muteUser`,
  `rooms.unmuteUser`), ignoring as `chat.ignoreUser`; `Block` and
  `Unblock` below. The call does what it names, whatever the card showed
  (every action but a block: one the room already shows answers `Ok` with
  nothing sent): muting a muted member asks again (the server answers
  success). A role or a removal answers after the server's
  answer (`user_card` asked again reads the room roles from the server
  each time). A mute, unmute, ignore or unignore answers once the
  account's state shows it: the card's muted and ignored marks come from
  the account's copy of the room's record (its `muted` list) and of the
  user's subscription (its `ignored` list), which the server streams
  within moments of its answer; answered after the publish that shows
  the change, or, when the server confirmed it and 5 seconds passed (or
  the app is suspended meanwhile), after the change was applied to the
  copy the request started from; when a newer copy came meanwhile, that
  copy stands and the server's next one corrects it. So `user_card` asked
  right after the answer shows the change, except a mute in a read-only
  room seen by a user with `post-readonly` (by default owners and
  administrators): the server only takes the member out of `unmuted`, so
  the card offers Mute again, as the web client does. Read the card again
  after the call's answer and whenever it opens: a mute or an ignore made
  from another client shows at the card's next read (`details_digest` does
  not follow these marks).
- Blocking the partner of a direct room: `UserCard.block` (`BlockAction {
  NotOffered, Block, Unblock }`) on a card asked with the `rid` of the
  user's direct room with that person (by the core's `block_offer`: not
  the user's own card, a direct room of two whose partner is the card's
  user, known only once the room's record lists its members: its `uids`,
  two at most and the card's `user_id` among them, or without `uids` its
  `usernames`, exactly two);
  `Unblock` when the subscription's `blocker` is set. `NotOffered`
  without a `rid`, in any other room, on the user's own card, and for a
  moment in a direct room whose record has not come yet.
  `Room.member_action(user_id, username, Block)` and `Unblock` on that
  room's handle carry it out (refused with `Refused { NotAllowed }` and
  nothing sent where the card does not offer it, an id the room's `uids`
  does not list included) (`im.blockUser` from Rocket.Chat 8.6, the
  methods `blockUser` and `unblockUser` before, by the server's version),
  in the room's action queue like ignoring: refused with
  `Refused { NotAllowed }` and nothing sent where the card would not offer
  it (another room, another user, the user's own id), `Ok` with nothing
  sent when the room already shows it, a second same call while one runs
  joins it. The answer comes once the state shows it: the composer's
  `RoomHeader.send` is `YouBlocked` after a block and no longer after an
  unblock, and `user_card` asked again offers the other one (the same
  5-second rule as an ignore). A failure leaves both as they were. A
  blocked partner's messages are marked `BlockedAuthor`
  (`MessageRow.collapsed`). Blocking does not change what the partner
  sees of their own messages; `SendAvailability::BlockedByPartner` (the
  partner blocked the user) is the server's, nothing to undo here.
- Blocking a person from a card opened in any room: `UserCard.blocking`
  (`Blocking { action: BlockAction, ignores: bool }`) and
  `Account.block_person(user_id, username, rid, block) -> BlockOutcome`,
  by the core's `moderation::person_block` and `block_ignores` (the desktop
  offers Block in the direct room only). The server blocks nowhere but
  inside a one-to-one direct room, so `action` is the state of the user's
  room with this person: the direct room the user is subscribed to whose
  `uids` are exactly the two. A name never decides (a renamed person keeps
  their room), and a direct room of several people is nobody's. Where no
  such room is known, `Block` is offered when the user may create one
  (`create-d`); else, and for the user themselves, `NotOffered`. `ignores`
  says that a block also ignores the person in `rid`: Ignore is offered
  there and they are not ignored yet.

  The call runs its steps one after the other in the account
  (`rooms/person_block.rs`), whatever the caller does: the ignoring in
  `rid`; without a direct room `users.info` by the id (its present user name),
  `im.create` and `rooms.info`, whose `uids` must be the two, else nothing is
  blocked (`Refused { NotAllowed }`); the block, as `Room.member_action`
  sends it. Each step's end is in the published state before the next one
  starts and before the answer. A room that was made stays, also when the
  block then fails; once the person is blocked it is hidden from the user's
  room list (`rooms.hide`) while it holds no message and is not open, and how
  that ends is not part of the outcome. The card keeps offering `Unblock`,
  which does not bring the room back. The next call hides a room of a call
  before it whose answer was lost, but not after a restart of the app. A room
  that was there before keeps its place. A lost answer of the block is no
  failure when the state already shows it. `BlockOutcome.ignore` is
  `Ignored`, `Refused` (the server
  refused it, say because the person left the room; the block went on) or
  `NotAsked`; `failed` holds the error of a call that carried the ignoring
  out and then could not block. An error of the call itself: the person was
  not ignored by it (or that is not known), and the step that failed says the
  rest. Whether that step may have been done all the same is said by
  `FfiError.may_have_happened()` of the call's error and by
  `ErrorInfo.may_have_happened()` of `failed`, which is about the block alone:
  with `false` say that the block was not carried out and why, with `true`
  that its end is not known. Never say after a failed block that nothing was
  changed: a direct room made for it may stay in the list also with `false`
  (`NotConnected` when the app was suspended meanwhile). Read the card again
  after `true`, after a refusal and with every `failed`: it offers what is
  left, and the next call does only that. After the other errors with `false`
  the card's offer still holds. After a sign-out no further step starts, nor
  `im.create` when only `users.info` was out: the call answers once the step
  that runs has ended, with that step's end, or with `NotSignedIn` for a
  block that never began. A second same call joins the one that runs, another one about the
  same person waits for it. An unblock takes back the block alone; the
  ignoring goes by `Unignore`.
- `Room.invite(usernames) -> InviteOutcome { added, failed, stopped }`:
  1 to 50 user names (`MAX_INVITES` in the Rust code; the bindings do not
  carry it) (each 1 to 255 bytes, no two the same
  ignoring case; else `InvalidArgument` with nothing asked), added one at a
  time in their order (`channels.invite` or `groups.invite`, one name a
  request, as the desktop's add-members box). A name the server does not
  know (or a banned user, or one an app refused) goes to `failed` as an
  `InviteFailure { username, refusal }` and the next name is tried. A name
  already in the room counts as `added` (the server answers success). The
  call stops early, with what it did, when going on cannot help: the room
  refuses everyone (no permission, archived: that name in `failed` with
  `NotAllowed`), a rate limit, the connection lost, a suspension or a
  sign-out between two names. `stopped: InviteStop { error, unsure,
  not_tried }` then says why (`error` an `ErrorInfo`), the name whose
  answer was lost (`unsure`: the server may have added them; the members
  list tells) and the names not asked. `stopped` is `None` when every name
  was tried. A name in `not_tried` was never carried out; the `unsure` one
  may have been (an answer lost, cut or not understood after its request
  was sent: `Network`, `Timeout`, `Server`, `Internal`). A server's default
  rate limit is ten calls a minute for an endpoint and an invite makes one
  call a name: an invite of more names stops with `RateLimited` and its
  `not_tried` list; offer that list again after the wait the error
  carries (`retry_after_ms`). Nothing waits inside the call. Refused with
  nothing asked (an `Err`): what `actions.invite` does not offer, and the
  checks below.
- `Room.invite_link() -> InviteLink { url, expires_ms, uses_left }`: the
  room's link as the desktop's members panel makes it
  (`findOrCreateInvite` with the desktop's defaults: one day, no limit of
  uses; the server gives the same link while one with those settings is
  valid). `expires_ms` is `None` for a link that does not expire,
  `uses_left` `None` without a limit. The link lets anyone join the room:
  it is a capability. It never reaches a log line, an error text, a
  snapshot or a `Debug` output (`InviteLink`'s prints none); show it, copy
  it, share it only on the user's action. The record the bindings generate
  is another matter: a Kotlin data class and a Swift struct print every
  field (`toString`, `description`), so a host never prints, logs or
  interpolates an `InviteLink` (the Android app turns it at once into a
  type of its own that prints no address), and the same holds for the
  records that carry a room's texts or people's names (`RoomSettings`,
  `RoomSettingsChanges`, `InviteOutcome`, `UserCard`). `url` is at most 8 KiB and is
  either `https://` or on the account's own server address (the server's
  own fallback, `Site_Url` plain HTTP), written out as the facade parsed
  and checked it (a `\` read as `/`, so that another parser, Android's
  `Uri`, reads the same host); any other answer is `FfiError::Server`
  without the address. The server keeps the link after
  the room is deleted; this version has no call to revoke it.
- They are writes, run in the room's queue with favouriting, hiding and
  leaving (one call of a room at a time, in the order made, each checked
  again at its turn: its handle, the room, the rule, the state): a caller
  that stops waiting (Kotlin) does not stop them (an invite goes on to its
  last name, also when the host detaches or drops the handle of a room
  the user is in (a previewed room is forgotten with its last handle, and
  the invite stops before its next name with `UnknownRoom`): the handle
  is checked only at the call's turn; each later name checks the room by
  its id, the rule, the sign-in, the suspension and the cleartext rule),
  and nothing is asked twice. A suspension: the request that
  runs ends and answers the server's answer, a call whose turn comes while
  suspended is refused `NotConnected` with nothing asked, an invite stops
  before its next name. After a sign-out `member_action` answers what the
  server says of a request that had left (`Ok` where it had confirmed the
  change already) and `NotSignedIn` for one that had not; `invite` and
  `invite_link` answer at once (`invite`: its outcome so far, `stopped` with
  `NotSignedIn` and the name in flight as `unsure`; `invite_link`:
  `NotSignedIn`). A member action or a block that the server confirmed is
  `Ok` also when its room went away meanwhile. On a thread's handle they act on the
  thread's room.
- Refused with nothing asked: `UnknownRoom` after `detach` or a room gone
  by the call's turn; `NotSignedIn`; `InvalidArgument` for an id or user
  name that is empty or longer than 255 bytes; `Refused { NotAllowed }`
  where the rule does not offer it (also the user acting on themselves by
  id or by their own user name); `NotConnected` while suspended or without
  a client; `CleartextNotAllowed`. The server's refusals by their code
  (Rocket.Chat 8.9.1), never its text: `Refused { NotInRoom }` for a
  member who left meanwhile (`error-user-not-in-room`; taking a role from
  someone without a subscription, where the server answers
  `error-invalid-room`), `Refused
  { NoChange }` for a role the member has already or has not
  (`error-user-already-owner`, `error-user-not-moderator`, …), `Refused
  { LastOwner }` for taking the owner role from the room's last owner or
  removing them: the room would be left without an owner
  (`error-remove-last-owner`, `error-you-are-last-owner`), `Refused { UnknownUser }` for a user the
  server does not know (`error-invalid-user`, `error-user-not-found`,
  `invalid-user-invite-list`, `invalid-user`), `UnknownRoom` for a room
  gone (`error-room-not-found`, `error-invalid-room`,
  `team-does-not-exist`), `Refused { NotAllowed }` without the permission
  (`error-not-allowed`, a 403, `not_authorized`), for an archived room,
  a room type without the action; `RateLimited` with its wait, the others
  as for the other actions (`FfiError::of_action`). A connection that
  could not be made answers `NotConnected` (nothing was sent). Whether a
  failed `member_action` may have been done all the same is said by
  `FfiError.may_have_happened()` (`FfiError::of_write`): `true` for
  `Network` (also an answer that broke off after its headers), `Timeout`,
  `Tls`, `Server`, `Internal` (an answer that came whole and was not
  understood), `Cancelled` and `AccountStopped`: read the card or the
  members again, never retry by itself. `false` for everything else,
  `RateLimited` included: it was not done. `invite` names what is not known
  in its outcome (`unsure`). No name, user name or link reaches a log line or an error
  text.

#### A room's settings

A room's name, topic, announcement, description, type and read-only
marks, its system messages, archiving and deleting it: the desktop's room
settings panel (`crates/rustket/src/room/panel/settings.rs`) and the
delete of its info panel, without their widgets. The rules, the form and the requests are
the core's `rustket_core::room_admin` (`Allowed`, `RoomSettings`,
`save_room_settings`, `set_archived`) and `room_details`
(`RoomAction::Delete`); the facade's part is
`crates/rustket-ffi/src/account/rooms/settings.rs`, run in the room's
action queue of `room_actions.rs`, records in `dto/settings.rs`.

- What is offered: `RoomActions.edit` (`edit-room`, channels and private
  groups, teams and discussions too; not for a room known only by the
  user's subscription, whose record the account does not hold), `archive` (`ArchiveAction {
  NotOffered, Archive, Unarchive }` by the room's archived mark:
  `archive-room`, `unarchive-room`; by default only an administrator
  unarchives), `delete` (`delete-c`, `delete-p`, `delete-d`, in a team's
  room also `delete-team-channel` / `delete-team-group`; never a team's
  main room or a federated room). They follow `details_digest` like the
  other actions.
- `Room.settings() -> RoomSettings { name, topic, announcement,
  description, private, read_only, react_when_read_only,
  hide_system_messages, locks: SettingLocks }`: from what the account
  holds, no request, also offline. What an editable field shows is
  exactly what the room holds: `name` is the server's name (the desktop's
  form: `fname` where the server allows special characters) when it is
  one line of at most 300 characters as a label keeps it; the topic, the
  announcement and the description are the room's own texts, unchanged
  (white space, blank lines, indentation), when each has at most 2,000
  characters and no control character but line feed, carriage return and
  tab, and no bidi control: an edit of one word then sends exactly the
  room's text with that word. Any other value is shown as `RoomDetails`
  shows it (a label; plain text with line breaks, white space collapsed,
  `…` when cut) and its field is locked. Empty when unset. `locks` has
  one mark a field, by the desktop's rule: every field without `edit`; a
  field the room's own edit locks hold (`permissions::room_edit_locks`,
  as federated rooms have); the type for a default room unless an
  administrator, and without `create-c` (to
  make a group public) or `create-p` (to make a channel private);
  read-only and reacting when read-only for a broadcast room and without
  `set-readonly` / `set-react-when-readonly`; and a value the facade
  cannot show as the room holds it (above), so that a save never writes a
  reworked or cut text over the room's own. A room known only by the
  user's subscription (no record) has every field locked and empty, and
  `actions.edit` is false there.
- `Room.save_settings(changes: RoomSettingsChanges)`: each field optional
  (`None`: keep). The facade compares each given field with what
  `settings` shows now (the name trimmed) and sends only those that
  differ, in one `rooms.saveRoomSettings` with the desktop's body
  (`roomName`, `roomTopic`, `roomAnnouncement`, `roomDescription`,
  `roomType`, `readOnly`, `reactWhenReadOnly`, `systemMessages`: every
  kind, or none). A call that changes nothing (no field, or every field as
  shown, locked ones too) answers `Ok` at once with nothing asked; a
  locked field given with another value refuses the whole call
  `Refused { NotAllowed }` with nothing asked. A name changed is checked
  as the desktop does: empty is `InvalidArgument`, and so is white space
  where the server does not allow special characters. A new name equal to
  the room's address name (its slug, where the form shows the display
  name) is no change: the server keeps the name as it is, so nothing is
  sent for it. A name over 300 characters or a text over 2,000 is
  `InvalidArgument` before it is copied.
- `Room.set_archived(archived)`: `rooms.changeArchivationState`. The
  state the room has already answers `Ok` with nothing asked; what
  `archive` does not offer is `Refused { NotAllowed }`. An archived room
  leaves the room list (the server closes the subscription); its handle
  goes on.
- `Room.delete()`: `rooms.delete`. It answers once the room is out of the
  account; each open handle of it (also a thread's) ends once with
  `RoomClosedReason.Gone` before the answer, as after a leave. Ask the
  user to confirm first: the room and its messages are gone for everyone.
- Each call is a write in the room's queue (one call of a room at a time,
  in the order made, checked again at its turn: its handle, the room, the
  rule, the values shown), sent once and never repeated. It answers after
  the publish that shows the change (the stream's room and, for the name,
  the type and the archived mark, the subscription); or, when the server
  confirmed it and 5 seconds passed, after the change was applied to the
  copies the request started from; when a newer copy came meanwhile, that
  copy stands (another client's change, or an earlier save's late copy)
  and the server's next one corrects it; the call answers `Ok`. A type
  change keeps the room's id and its handles. Two archivings of the same
  room share one request; two saves never do (the second compares with
  what the first saved). A caller that stops waiting (Kotlin) does not
  stop the call. A suspension: the request that runs ends and answers; a
  call whose turn comes while suspended is `NotConnected` with nothing
  asked. A sign-out answers `NotSignedIn` at once. On a thread's handle
  they act on the thread's room.
- Refused with nothing asked: `UnknownRoom` after `detach` or a room gone
  by the call's turn; `NotSignedIn`; `NotConnected` while suspended or
  without a client; `CleartextNotAllowed`; `Refused { NotAllowed }` and
  `InvalidArgument` as above. The server's refusals by their code
  (Rocket.Chat 8.9.1), never its text: `Refused { NameTaken }` for
  `error-duplicate-channel-name`, `error-archived-duplicate-name`,
  `error-duplicate-handle`; `Refused { NameInvalid }` for
  `error-invalid-room-name` (the server's name rule); `UnknownRoom` for
  `error-room-not-found`, `error-invalid-room`, `invalid-room`;
  `Refused { NotAllowed }` for `error-action-not-allowed`,
  `error-not-authorized`, `error-not-allowed`, `error-room-archived`,
  `error-direct-room`, `error-invalid-room-type`,
  `error-cannot-delete-team-channel`, `error-cannot-delete-federated-room`,
  `error-app-prevented-deleting` and a 403; `RateLimited` with its wait,
  the others as for the other actions (`FfiError::of_action`). The server
  saves a request's fields one after the other (in the order of their
  keys) and stops at one it refuses (a taken name, a refused type change),
  leaving the ones before it saved and telling no client: a refused save
  of several fields may have saved some of them, so the account reads the
  room once (`rooms.info`) and answers the refusal after that publish;
  `settings()` after the answer shows what the room holds (when the read
  fails, the next sync brings it). A refused save of one field reads
  nothing. A connection that could not be made answers `NotConnected`
  (nothing was sent). After a write, `Network`, `Timeout`, `Server`,
  `RateLimited` and `Internal` all mean "may have happened": read
  `settings` again, never retry by itself; only `NotConnected`, a refusal
  and the argument errors mean it did not. No name or text
  of a room reaches a log line, an error text or a `Debug` output
  (`RoomSettings` and `RoomSettingsChanges` print only lengths).

#### A room's notifications

The user's own notification settings of a room, the part of the desktop's
panel (`crates/rustket/src/room/panel/notify.rs`) that concerns a phone. The
rule, the form and the bodies are the core's `rustket_core::room_notify`
(the desktop's too); records in `dto/room_notify.rs`, the call in
`room_actions.rs`.

- `RoomDetails.notifications: RoomNotifications { on, phones,
  phones_default, mute_group_mentions, show_counter, show_mentions }`,
  `None` where the desktop does not offer them: a room without a
  subscription of the user (a preview). Every other room has them, of any
  type, archived and read-only ones too: the server asks for nothing but
  the subscription. No request, also offline; they follow
  `details_digest`. `on` false is the server's `disableNotifications`:
  nothing on any device, and `RoomRow.muted`. `phones` (`PhoneAlert {
  Default, All, Mentions, Nothing }`) is the room's own
  `mobilePushNotifications`; `None` for a value this version does not know:
  show none as chosen. `phones_default` says what `Default` means now (the
  account's preference `pushNotifications`, else the server's default),
  `None` when not known. The room's settings for computers, sound and e-mail
  are not in the record.
- `Room.save_notifications(RoomNotificationsChanges)`: each field optional
  (`None`: keep). At its turn the call is compared with what the account
  holds, and one `rooms.saveNotification` names only the fields that differ;
  the server keeps every field not named (`saveNotificationSettings`), so
  the settings not shown, and a value not known here, stay as they are.
  Nothing that differs: `Ok` with nothing asked.
- A write in the room's queue as A room's settings' calls are: in the order
  made, sent once, answered after the publish that shows it (`details`, the
  row's `muted`), at the latest 5 seconds after the server's answer, when it
  is applied to the copy of the subscription the request started from; a
  newer copy stands and the call answers `Ok`. `NotConnected` with nothing
  asked while suspended; `Refused { NotAllowed }` in a room the user is not
  in, and for the server's `error-invalid-subscription`; `UnknownRoom` when
  the user left the room meanwhile; the other errors and what they say of the
  change as there.
- Changes for hosts: the call, the records and the field
  `RoomDetails.notifications` are new. The Android app shows them
  (`mobile/android/README.md`, Room notifications); the iPhone app has no
  screen for them yet.
- A push that was on its way when its room was muted is still shown:
  `push_note` reads a push by the config alone, without a session and
  without the account's rooms, so it does not know which are muted.

#### Discussions and a team's rooms

The desktop's lists (`crates/rustket/src/teams/discussions.rs`,
`channels.rs`) and its form (`dialogs/create_room.rs`). The reads are the
core's `rustket_core::room_details`, the rights its `permissions`; the
facade's part is `account/rooms/discussions.rs`, records in
`dto/discussions.rs`.

- What `details` says, with no request: `discussions` (the room has a list:
  `Discussion_enabled`, and it is neither a discussion nor an omnichannel
  room), `start_discussion` (the user is in it and may start one: the core's
  `can_create_discussion`), `team_channels` (a team's main room), `parent`
  (of a discussion: `ParentRoom { rid, name }`, the name `None` while the
  account does not know the room). Open any of these rooms with
  `Account.open_target(Room { rid })`: one the user is not in opens as a
  preview or says why not.
- `Room.discussions(RoomsQuery { text, offset }) -> DiscussionsPage { rows,
  total, next_offset }`: `chat.getDiscussions`, 25 a page, the newest
  discussion first; `Room.team_channels(RoomsQuery) -> TeamChannelsPage`:
  `teams.listRooms`, the public rooms of the team and the private ones the
  user is in (all with `view-all-team-channels`), without the main room.
  `text` filters by name on the server (trimmed, at most 256 characters; a
  name is not encrypted, so this holds in an encrypted room too). Reads with
  `members`' errors; pass `next_offset` on and drop a `rid` shown already. A
  room that disappears between two pages moves the others up: the page after
  it starts one row late, as with every list by offset; a new first page
  shows it.
- `MessageRow.discussion: Option<DiscussionStub { rid, messages, last_ms }>`:
  the discussion this message announces (the server's `drid`), how many
  messages it has and when the last one came.
- `Room.discussion_draft(message_id) -> DiscussionDraft { parent, name,
  encrypted, first_message }`, no request: the name is the start of the
  message (140 characters, as the desktop's), empty for an encrypted one. A
  discussion's name and a first message go to the server readable, so
  `first_message` is false where the parent is encrypted, was, or is not
  known not to be (`e2e::outgoing::takes_readable_text`): show no field
  and say why. The desktop drops the text there; `create_discussion` refuses
  it (`EncryptionRequired`), so that no words are lost unseen.
- `Room.create_discussion(NewDiscussion { message_id, name, members,
  first_message, again }) -> StartedDiscussion { rid, unsent, not_added }`:
  `rooms.createDiscussion` in the account's actor, answered and carried on as
  `create_room` (`NotConnected` when the request never left). The server
  makes a second discussion for the same call sent twice, also about the same
  message. So a same call (room, message, name) while one runs gets that
  one's discussion, and after `RateLimited`, `Network`, `Timeout`, `Server`
  or `Internal` the same call with `again` looks first: in
  `chat.getDiscussions` for one of exactly that name which this user started
  and was not in before the first try, and creates only when there is none.
  Without `again` (a new form) it looks only until the room list has the
  discussion of the lost call and for ten minutes at most: from then on it
  is another one of the name. So a form sets `again` from its first such
  answer on, whatever its later calls end with. Lost calls are remembered by
  the process only (the last eight, gone with the sign-out): after a restart,
  or with another name, a second one can be made.
  The server sends the first message after it made the room, so a refusal of
  a call with a first message may leave the discussion without it: it is
  looked for at once, and the refusal is the answer only when there is none.
  Nothing is sent or added a second time by itself. What of this call a
  discussion found (or the one of the call that ran) does not have is in the
  answer: `unsent`, the first message, when it was refused, the server counts
  no message there or the lost call had other words; `not_added`, the people the lost
  call did not name. Put `unsent` into the discussion's composer and say who
  was not added. An app of the server that swallows a first message without
  refusing it is not seen: the call answers as if it had been sent.
- Changes for hosts: the calls, the records, `MessageAction::StartDiscussion`,
  `MessageRow.discussion` and the four fields of `RoomDetails` are new. The
  Android app has the screens (`mobile/android/README.md`, Discussions and a
  team's rooms); the iPhone app has none yet.

#### Suggestions while typing

What the composer suggests while the user types, as the desktop's composer
does (`crates/rustket/src/room/composer/popup.rs`, `cache.rs`): people
after `@`, channels and private groups after `#`, emoji after `:`, slash
commands after a `/` at the very start of the text. The rules (the trigger
at the cursor, the matching and ranking, the merge, the completion) are the
core's `rustket_core::compose::suggest`; the facade's part is
`crates/rustket-ffi/src/account/rooms/suggest.rs`, records and the UTF-16
border in `dto/suggest.rs`.

- `Room.suggest(text, cursor, ask_server) -> Option<Suggestions>`, on a
  room's handle (a thread's handle suggests for its room). `cursor` is in
  UTF-16 code units, as Android's and iOS's text fields report it; one
  inside a surrogate pair or past the text is moved back to the
  character's start or to the end. `None`: nothing to suggest (no trigger
  at the cursor, a canned response's `!`, a token of more than 256
  characters, a text over 1 MiB of UTF-8, a composer that may not send
  here as `send` refuses it (read-only, not joined, archived, muted,
  blocked, an end-to-end encrypted room, which covers every room where
  slash commands are blocked). A text without a trigger answers `None` without reaching the
  account.
- The trigger: the word before the cursor (up to white space) starting
  with `@`, `#`, `:` followed by at least two characters of an emoji code
  (letters, digits, `_`, `-`, `+`, no second `:`), or `/` when the word is
  the very start of the text. The token to replace runs from the trigger
  character to the end of the word after the cursor: `Suggestions.start`
  and `end`, in UTF-16 units of the text passed.
- Two passes. With `ask_server` false the call answers at once from what
  the account holds, asking the server nothing for this answer: the room's
  members kept by the account (its first 100, from
  `rooms.membersOrderedByRole`, in a direct message `im.members`), the
  workspace's rooms, the emoji tables with the server's custom emoji, the
  server's commands kept by the account (`commands.list`). The first `@` in
  a room starts the load of its members and the first `/` the load of the
  commands, in the background; a call while a load runs does not start
  another. `pending` true says the server may add to the answer: a load
  this trigger needs is running, or the trigger is `@` or `#` (the server
  is asked for people and rooms the account does not hold). `pending` is
  false while the server cannot be asked (suspended, no client, a
  cleartext server not allowed).
- With `ask_server` true (the host's second call after the pause, for the
  same text and cursor) the call waits for the loads its trigger needs,
  asks the server for the token after `@` (`users.autocomplete`) or `#`
  (`rooms.autocomplete.channelAndPrivate`), one request, and answers the
  account's matches followed by the server's that are not listed yet, at
  most 10, with `pending` false. A load or a query that fails leaves out
  what it would have added (the answer is what there is, never an error).
  `:` asks the server nothing: the answer is the same as without
  `ask_server`.
- What is kept, per account, as the desktop keeps it: a room's members 5
  minutes (unlike the desktop, a failed load is tried again not before 15
  seconds, the commands' retry pause, so typing does not ask again and
  again and a load that failed at a network switch does not leave `@`
  without members for five minutes; an empty list the server answered is
  kept the 5 minutes), for at most 64 rooms (the oldest
  goes first: nothing is kept for a room after that); the commands 10
  minutes, a failed load (or an empty list: the server's Apps-Engine still
  starting) tried again not before 15 seconds. A sign-out and a new
  sign-in drop it all.
- A read: nothing on the server changes and nothing the snapshots show.
  Cancelling an `ask_server` call (Kotlin) ends its wait and drops its
  query; a load goes on and fills what is kept. A sign-out answers a
  waiting call `NotSignedIn`, a suspension `NotConnected` (the local
  answer keeps working while suspended), the account's end
  `AccountStopped`. Refused: `UnknownRoom` after `detach`;
  `NotSignedIn`; with `ask_server` only `NotConnected` (suspended or no
  client) and `CleartextNotAllowed`.
- `Suggestions { kind, start, end, items, pending }`, `kind` one of
  `User`, `Room`, `Emoji`, `Command`; `items` best first, in the core's
  order (people: `@all` and `@here` where the user may use them in this
  room (`mention-all`, `mention-here`, room roles counted), then the
  members ranked by user name or name: prefix, then word prefix, then
  anywhere; the user left out; then the server's. Rooms: by the same rank,
  then by name. Emoji: exact, prefix, then anywhere, the server's own first
  within a rank. Commands the user may run here, by name).
- `Suggestion { insert, title, subtitle, hint_key, subtitle_key, icon }`. `insert`: what replaces
  the token, `@username`, `@all`, `@here`, `#room`, `:code:`, `/command`
  (never cut: an item whose name is longer than 255 bytes is left out).
  `title`: a person's name as the room list names people (the real name
  when the account shows real names and the person has one, else the user
  name), `@all`/`@here`, a room's name, an emoji's `:code:`, a command's
  `/command`, followed by its parameters' hint when the hint is text (such
  as `#channel`); one line, at most 300 characters. `subtitle`: a person's
  `@username`; an emoji found by another of its names, that name
  (`:alias:`); a command's description when it is text (one line, at most
  1,000 characters). Rocket.Chat's own commands send i18n keys as their
  hint and description (`your_message_optional`,
  `Slash_Gimme_Description`), which the desktop translates
  (`room_composer.cmd.<key>`) or hides: the core's rule
  `compose::suggest::is_command_text_key` (one word with an underscore or
  of letters and digits only, not starting with `#` or `@`) tells a key
  from text, and a key goes to `hint_key` or `subtitle_key` instead (at
  most 128 bytes, else left out; `None` on every other row). The host
  shows its translation of `room_composer.cmd.<key>` when its strings have
  one (a translated hint after the title, a translated description as the
  second line; the generated mobile strings can take the desktop's) and
  nothing otherwise.
- `SuggestIcon`: `User { avatar_url, status }` (the avatar through
  `Account.fetch_asset`, a presence dot), `Broad` (`@all`, `@here`),
  `Room { kind, avatar_url }` (`kind` `Channel` or `Private`; `avatar_url`
  empty when the room is not known by id), `Emoji { glyph }` (show the
  glyph), `CustomEmoji { url }` (the server's picture through
  `Account.fetch_asset`, as the timeline's custom emoji), `Command`.
- `apply_suggestion(text, start, end, insert) -> TextEdit { text, cursor }`
  (a plain function, no account): replaces `start..end` (UTF-16 units)
  with `insert` and a space, unless a space follows already; `cursor` is
  after the space, in UTF-16 units. Offsets inside a surrogate pair or past
  the text are moved back or to the end. `suggest_delay_ms()` is the pause
  before the second pass: 250 ms, the desktop's.
- Left out: canned responses (`!`, omnichannel), mention groups and their
  "manage" row (the facade does not expand a group when it sends; they are
  left out before the list is cut to 10, so a people list is not shorter
  because groups matched), an emoji picker, and the commands of apps
  (`Room.run_command` does not run them). A suggested command is run with
  `Room.run_command` (below).
- Bounds: the text is read to the cursor once (to turn its offset into
  bytes) and then only the token around it; the members, the server's users
  (at most 50) and rooms (at most 50) and the commands (at most 500) are
  read through the gated list readers and kept bounded per record (ids and
  user names of at most 255 bytes, else the record is left out; names one
  line of at most 300 characters; a command's texts at most 1,000; a
  command with more than 32 permissions or one longer than 255 bytes is left
  out; so a command whose permission list the facade cannot read, not
  strings or more than 32 names, is unknown to it: not suggested, and
  `run_command` answers `Refused { UnknownCommand }`, though the desktop
  shows and runs it), and every string of an answer is cut where its row
  is built. A room whose name is longer than 255 bytes is skipped before
  it is ranked: it is neither shown nor takes one of the 10 places. The
  text, the token and the names reach no log line, no error text and no
  `Debug` output (the records' `Debug` shows kinds and counts).

#### Running a slash command

`Room.run_command(text)` runs a command the user typed on the server, as the
desktop's composer does (`crates/rustket/src/room/composer/send.rs`
`dispatch_text`, `crates/rustket/src/uikit/commands.rs`); the facade's part
is `crates/rustket-ffi/src/account/rooms/commands.rs`.

- The flow: the user sends the composer's text with `send`; a command text
  answers `Refused { CommandNotSent }` with nothing sent. When the message
  had no quotes, the host calls `run_command` with the same text and keeps
  the text in the field until it answers `Ok` (then clears it); otherwise it
  shows the refusal's sentence and keeps the text. A command with quotes is
  not run (the desktop does not run one either).
- The text is taken as `send` takes it (trimmed, an unclosed code block
  closed); `parse_slash` of the core gives the command's name and its
  parameters (trimmed). The request is the desktop's: `commands.run` with
  the command's name in lower case and without the slash (the server
  compares in lower case: `/Topic` from a phone's keyboard runs `topic`),
  the parameters, the room, on a thread's handle the thread (`tmid`), and a
  fresh trigger id (`rocketchat::ids::random_id`, as the desktop's
  `slash_command_trigger` makes it). The call answers `Ok` after the
  server's answer, which is not read further. What the command did comes as
  the session brings it (a message in the timeline, a room's new topic in
  `details` and the header); nothing is added locally. Some commands answer
  only with a message for this user alone (`/join` of a channel that does
  not exist, a `/kick` of an unknown user), which this version does not
  show yet: the call is `Ok` all the same.
- The command must be in the server's list (`commands.list`), the one
  `Room.suggest` keeps (10 minutes): when it is not there the call starts
  its load (also in the 15 seconds after a failed one: a user's command
  tries again at once) and waits for it; a failed load is the call's error
  (an empty list, which the server answers while its Apps-Engine starts:
  `Server`). A command the list marks `clientOnly` runs too, as on the
  desktop: Rocket.Chat 8.9.1's (`/shrug`, `/gimme`, `/lennyface`,
  `/tableflip`, `/unflip`) post their message on the server as the web
  client does itself. The server's setting
  `Message_AllowUnrecognizedSlashCommand` is not followed: a text with an
  unknown command is refused, never posted.
- Refused, with nothing run: `UnknownRoom` after `detach`; `NotSignedIn`;
  `InvalidArgument` (not a command text, or over 1 MiB of UTF-8);
  `MessageTooLong { max }` (over the server's limit of a message, as the
  desktop refuses it); `Refused { RoomNotWritable }` where the composer may
  not write (as `send`); on a thread's handle `Refused { ThreadsOff }` and
  `Refused { MessageGone }` as for a reply; `EncryptionRequired` in every
  end-to-end encrypted room, as `send` answers there (a command may post
  its parameters as a message, `/shrug x`, `/me x`, and this version sends
  no plain text into such a room, also where the server allows unencrypted
  messages; the desktop, which posts plain messages there, runs commands
  there too); `Refused { UnknownCommand }` (not
  in the server's list); `Refused { AppCommand }` (a command of an app: it
  may answer with a dialog, which this version cannot show yet);
  `Refused { NotAllowed }` (the user has none of the command's permissions
  here, by the rule of the suggestions); `NotConnected` (suspended, no
  client, or the first load is not in yet: saved rooms do not say whether
  the room was encrypted since); `CleartextNotAllowed`.
- The server's refusals, by their code (never the server's text, which may
  repeat the parameters): "The command provided does not exist (or is
  disabled)." is `Refused { UnknownCommand }`; `error-not-authorized` (the
  command's permission) and an HTTP 403 (no access to the room) are
  `Refused { NotAllowed }`; "Invalid thread." is `Refused { MessageGone }`;
  `invalid-params` and `invalid-command-usage` are `InvalidArgument`;
  `error-room-not-found` and `error-invalid-room` are `UnknownRoom`;
  `error-you-are-last-owner` (`/leave`) is `Refused { LastOwner }`; the
  others as for the other actions (`FfiError::of_action`: a 4xx with a code
  of no kind of its own is `Refused { Other }`, a 5xx `Server`). A
  connection to the server that could not be made (refused, unreachable,
  a name not resolved: nothing of the request was sent) is `NotConnected`,
  as the checks before it: the command did not run, the user may send it
  again. The same when the list of commands could not be loaded for a
  transport failure or a timeout (the call waits for that list; the
  command was not sent). After `RateLimited`, `Network` (any other transport failure,
  also one after the request was written), `Timeout` (also while
  connecting) or `Server` the command may have run all the same: say so,
  and let the timeline and the room tell (no automatic retry).
- A write, run to its end in the account's actor: the request runs in a
  task of its own, also when the caller stops waiting (Kotlin), and is not
  stopped by a sign-out. One command of a room at a time: a call while one
  runs waits and runs after the calls before it, in their order, its checks
  made again at its turn (the facade has no "busy" refusal; waiting keeps
  the user's order, as the room actions do). A call waiting for its turn
  still runs when its caller stopped waiting. A sign-out answers every call
  `NotSignedIn` at once (a request already sent may still run on the
  server); a suspension answers the calls not sent yet `NotConnected` (a
  request running answers as usual); the account's end `AccountStopped`.
- The text, the parameters and the server's answer reach no log line, no
  error text and no `Debug` output; a failure is logged by its kind.

#### Own status

The user's own status: presence (online, away, busy, invisible), a status
text, and "clear after": the desktop's status menu
(`crates/rustket/src/workspace/status_menu.rs`) without its widgets. The
rules are the core's `rustket_core::own_status` (`offered`,
`offered_custom`, `text_allowed`, `text_cut`, `keep_status_args`,
`remember`, `expiry_to_send`); the facade's part is
`crates/rustket-ffi/src/account/own.rs`, records in `dto/own.rs`.

- `Me` shows it (Account state, above): `status`, `status_text`,
  `status_expires_at_ms`, `status_text_cut`.
- `Account.status_options() -> StatusOptions { can_send, offered, chosen,
  custom, text_allowed, text_max, clear_after, recent_texts }`: read from
  what the account holds, nothing asked; `NotSignedIn` when signed out.
  `offered` is online, away, busy, and `Offline` ("Invisible") where
  `Accounts_AllowInvisibleStatusOption` allows it; `chosen` the status the
  user picked (the radio button that is on; `None` when it is not known);
  `custom` the server's custom statuses this user may pick
  (`CustomStatus { id, name, status }`, sorted by name: none without
  `text_allowed`, no invisible ones where invisible is off; a name is a
  label of at most 300 characters, an id longer than 255 bytes is left out,
  at most 100); `text_allowed` is `Accounts_AllowUserStatusMessageChange`,
  `text_max` 120 (UTF-16 code units, as the server
  counts: Kotlin's `String.length`, Swift's `utf16.count`); `clear_after` whether the server clears
  statuses itself (Rocket.Chat 8.6 or later): offer "Clear after" only
  then; `recent_texts` the texts used last on this device (all accounts,
  newest first, at most five, each at most 120 UTF-16 code units); `can_send`
  whether a write can go out now (signed in, the first load of this
  sign-in applied, a client, not suspended).
- `StatusClear` says when a status set now clears: `Never` (any expiry the
  status had goes), `After { after: ClearAfter, utc_offset_min }` (`Min30`,
  `Hour1`, `Hour4`, `Today`, `ThisWeek`: `Today` ends at the next midnight
  and `ThisWeek` at midnight before the next Monday, at `utc_offset_min`,
  the device's current offset from UTC in minutes, east positive; the
  facade uses no time zone of its own, and a daylight-saving change within
  the week moves "This week" by that hour), `At { at_ms }` (a time picked by
  the user, which must lie in the future), `Current` (the current expiry
  again, or none). Any value with a time where `clear_after` is false is
  `Unsupported`; a time not in the future, beyond the server's dates or a
  UTC offset beyond ±18 hours is `InvalidArgument`. `Never`, and `Current`
  without an expiry, work on every server.
- `Account.set_status(status, clear)`: a preset; sends the status with an
  empty text, which clears the text as the web client does (no text where
  texts are not allowed), and records it as the chosen status. A status
  not in `offered` is `Refused { NotAllowed }` with nothing sent. The server
  gives online without a text no expiry, whatever was sent
  (`own_status::is_cleared`): for `Online` `clear` is checked, but no time is
  sent and `Me` shows none. The same goes for an empty `set_status_text` while
  online is the chosen status.
- `Account.set_custom_status(id, clear)`: the custom status's status with
  its name as the text; the name is remembered among the recent texts. An
  id not offered now is `Refused { NotAllowed }`.
- `Account.set_status_text(text, clear)`: the text alone (trimmed; empty
  clears it), so the server keeps the status the user chose and a
  transient auto-away is not pinned. A non-empty text is remembered. More
  than 120 UTF-16 code units is `InvalidArgument`; without `text_allowed`
  `Refused { NotAllowed }`. The text `Me` shows with `status_text_cut`,
  passed back unchanged, answers `Ok` and sends nothing. Pass `Current`
  for a text change that keeps the current expiry: `Never` drops it.
- `Account.keep_status()`: "Keep this status" while `status_expires_at_ms`
  is set: the chosen status is sent again without an expiry (the text
  stays; with online it is sent along, since the server would clear it) and
  the expiry goes. Without an expiry it answers `Ok` and sends nothing;
  `Unsupported` in the rare case that the text would have to be sent (online,
  or no chosen status known) and cannot: it is cut, or texts are not allowed
  and the status is online.
- How every write behaves: an actor command that runs to its end when the
  caller stops waiting (a Kotlin cancellation stops only the wait). The
  account's own writes go through one queue: one is on the server at a
  time, the others wait in order and are checked at their turn; none is
  merged, dropped or sent twice, and the facade never repeats one. Checks
  before sending, in order: `NotSignedIn`; `NotConnected` while suspended,
  before the first load of this sign-in or without a client (nothing
  sent); `CleartextNotAllowed`; then the call's rules above. When the
  server took it, the change is applied to the account's state as the
  desktop applies it (the expiry sent, then the chosen status, or the
  shown status with the new text), the state is published, and then the
  call answers `Ok`: `state()` shows it. The stream's echo changes nothing
  further. A refusal of the server is `Refused` (`error-not-allowed`,
  `error-status-not-allowed`: `NotAllowed`; others `Other`, without their
  text) and `RateLimited` passes with its wait (`users.setStatus` takes five
  calls a minute): nothing was done. `Network`, `Timeout`, `Server` and
  `Internal` mean the answer is not known: nothing is applied here, the
  stream or the next sync shows what the server holds; say "may have been
  set" and do not send again by itself. A sign-out answers the running and
  the waiting writes `NotSignedIn` (a request already sent still reaches
  the server); the account's end answers them `AccountStopped`. No text of
  the user reaches a log line or an error text.
- For a host: a status sheet from `status_options()` (call it again when
  the sheet opens: it is not pushed), the selected button from `chosen`, a
  text field limited to `text_max` with the recent texts, "Clear after"
  only when `clear_after`, "Keep this status" while `Me.status_expires_at_ms`
  is set. A status pick defaults to `Never`, a text change to `Current`.
  Keep the user's choice on screen after an unknown answer. New records and
  enums: `StatusOptions`, `CustomStatus`, `StatusClear`, `ClearAfter`; `Me`
  has three new fields with defaults (a fixture that builds `Me` needs no
  change in Kotlin; Swift's memberwise initialiser gets them with their
  defaults).

#### Own profile

The user's own profile and avatar: the desktop's account screen
(`crates/rustket/src/screens/account/profile.rs`) without its widgets, its
user name, e-mail and password changes. The rules are the core's
`rustket_core::profile` (`Allowed`, `Fields`, `check_fields`, `changes`,
`factor`, `saved`, `MAX_NICKNAME`, `MAX_BIO`); the facade's part is
`crates/rustket-ffi/src/account/profile.rs`, records in `dto/own.rs`, the
queue in `account/own.rs`.

- `Account.profile() -> OwnProfile { can_send, name, nickname, bio,
  username, email, avatar, credentials, deletion }`: read from what the account
  holds, nothing asked; `NotSignedIn` signed out, `NotConnected` before the
  own record arrived. `name`, `nickname` and `bio` are
  `ProfileField { value, state, max_chars }`: `value` as shown (the name a
  label of at most 300 characters; the nickname on one line, at most 120;
  the bio with its line breaks, at most 260), `state` `Editable`, `Locked`
  (the server's settings: `Accounts_AllowUserProfileChange` for all three,
  `Accounts_AllowRealNameChange` for the name) or `Cut` (the stored value is
  longer than this version keeps, or a nickname or bio longer than the
  server's limit: shown cut, never sent back, and it cannot be replaced from
  here), `max_chars` the limit in UTF-16 code units (Kotlin's
  `String.length`; `None` for the name: none of its own).
  `username` is shown, never changed here (`None` when over 255 bytes);
  `email` is `OwnEmail { address, verified }` of the first address (`None`
  without one or over 255 bytes; never cut). `avatar` is `AvatarRights
  { change, max_bytes }`: `Accounts_AllowUserAvatarChange`, and the largest
  file `set_avatar` takes (`FileUpload_MaxFileSize`, at most 16 MiB: the
  facade reads the picture into memory, and a phone must not read the
  server's default 100 MiB; streaming it is a later change). `credentials` is `CredentialRights
  { email, password, factor }`, what `change_password` and `change_email`
  (Own password and e-mail, below) may change:
  `Locked` when the server does not allow it (the password also when the
  user has none on this server), and the second factor such a change needs
  (`CredentialFactor`: `None` when two-factor is off, else the server's first
  active method: `Totp` when the server's TOTP setting is on and the user
  has an authenticator, `Email` when the server's e-mail-code setting is on,
  the user has e-mail codes and a verified address (and, for an OAuth user,
  the server allows e-mail codes to them), else `Password`). `deletion` is
  `AccountDeletion { allowed, confirm }` (Deleting the own account, below).
  The `Debug` of `OwnProfile` and `ProfileEdits` prints
  lengths and states, never a value.
- `Account.check_profile(edits) -> ProfileCheck { name, nickname, bio,
  changes }`, synchronous: no request and no waiting on the account (it
  reads a copy the account keeps after each change of the own record or the
  settings); call it as the user types. `ProfileEdits { name, nickname,
  bio }`: `None`, the stored value or the shown `value` (each trimmed) is
  untouched. Per field a `FieldError`: `Required` (an empty name),
  `NameChars` (`<`, `>`, `\`, `/` in the name), `TooLong { max }` (nickname
  over 120, bio over 260), `Locked` (changed, but `Locked` or `Cut`).
  `changes`: a save would send something. The limits count UTF-16 code
  units (Kotlin's `String.length`) of the trimmed text, as the server
  does: white space around a value does not count, an emoji counts two.
  `NotSignedIn`, `NotConnected` as `profile()`.
- `Account.save_profile(edits) -> OwnProfile`: checked again as
  `check_profile` checks (any field error is `InvalidArgument` with nothing
  sent; nothing to send answers the current profile with nothing sent),
  then one `users.updateOwnBasicInfo` with only the fields that changed
  (trimmed; an empty nickname or bio clears it). Its answer is applied to
  the own record as the desktop applies it, the state is published
  (`Me.name` may change) and the new profile is returned. The server takes
  one save a minute: a second within the minute is `RateLimited` with its
  wait. The server's `error-nickname-size-exceeded` and
  `error-bio-size-exceeded` are `Refused { Other }`.
- `Account.set_avatar(file)`: `FileToSend` as for `Room.send_file`, sent as
  it is (no resizing). Refused before anything of the file is read, in this
  order: `Refused { NotAllowed }` without `avatar.change`;
  `InvalidArgument` for an empty or relative path, a path or name over
  4 KiB; then, looked at on a blocking thread: not a regular file the app
  can read `InvalidArgument`, size 0 `Refused { FileEmpty }`, over
  `avatar.max_bytes` `Refused { FileTooLarge }`, a type other than png,
  jpeg, gif or webp `Refused { FileTypeNotAllowed }` (`mime`, else the
  name's extension). The file is then read, never past `max_bytes` (a file
  that grew meanwhile is `FileTooLarge`), and sent as the `image` part of
  `users.setAvatar`, in a task of its own. `Account.reset_avatar()`: the
  default avatar (`users.resetAvatar` with the own id); `Refused
  { NotAllowed }` without `avatar.change`. On success both raise
  `AccountNotice::AvatarChanged` with the own user name and id (the
  picture's address does not change: drop the cached picture), then answer
  `Ok`; the stream's own event may follow.
- The three writes go through the own-status queue (Own status, "How every
  write behaves"): in order with the status writes, one on the server at a
  time, each sent once and checked at its turn, never repeated or merged;
  a cancelled caller does not stop one. `NotSignedIn`; `NotConnected`
  while suspended, before the first load or without a client (nothing
  sent); `CleartextNotAllowed`; then the rules above. A refusal of the
  server is `Refused` and `RateLimited` passes with its wait: nothing was
  done. `Network`, `Timeout`, `Server` and `Internal` mean the answer is
  not known: nothing is applied here; say "may have been saved" and do not
  send again by itself. A sign-out answers the running and the waiting
  writes `NotSignedIn`; a request already sent still reaches the server,
  an avatar not yet sent is not sent. No value of the profile, no path, file name or file
  content reaches a log line or an error text.
- For a host: a profile screen from `profile()` (call it again when the
  screen opens: it is not pushed; `Me` carries the name), fields limited
  by `max_chars`, read-only for `Locked` and `Cut`, errors from
  `check_profile`, "Save" while `changes` and no error. New records and
  enums: `OwnProfile`, `ProfileField`, `FieldState`, `OwnEmail`,
  `AvatarRights`, `CredentialRights`, `CredentialFactor`, `ProfileEdits`,
  `ProfileCheck`, `FieldError`; new calls `profile`, `check_profile`,
  `save_profile`, `set_avatar`, `reset_avatar` on `Account`.

#### Own password and e-mail

The change of the own password and e-mail address: the desktop's account
screen (`crates/rustket/src/screens/account.rs` `save_profile`,
`account/profile.rs`, `account/two_factor.rs`) for a phone. The rules are the
core's `rustket_core::profile` (`Allowed`, `valid_email`, `changes`,
`factor`, `saved`, `PasswordPolicy`); the facade's part is
`crates/rustket-ffi/src/account/credentials.rs`, records in `dto/own.rs`, the
queue in `account/own.rs`.

- `Account.password_policy() -> PasswordPolicy { rules }`: the server's
  policy (`pw.getPolicy`), `PasswordRule` per rule: `MinLength { min }`,
  `MaxLength { max }`, `MaxRepeating { max }` (no character more than `max`
  times in a row), `Lowercase`, `Uppercase`, `Number`, `Special`; none when
  the policy is off. Read once per sign-in and kept: a second call asks the
  server nothing; a sign-out and a sign-in (also of another user) drop it,
  and so does a change the server answers `Refused { PasswordRejected }`
  (its policy may have changed: call it again); a failed read is not kept
  (call it again). `NotSignedIn`; `NotConnected` while suspended or before
  the first load.
- `Account.check_password(new, confirm) -> PasswordCheck { policy_known,
  unmet, mismatch, empty, too_long }`, synchronous: no request and no
  waiting on the account; call it as the user types. `unmet` the rules of
  the kept policy the password does not meet (`policy_known` false and none
  before `password_policy` kept one), `mismatch` the confirmation differs,
  `empty`, `too_long` over 1024 bytes of UTF-8. Neither text is kept,
  copied beyond the check or logged.
- `Account.request_profile_code()`: when `credentials.factor` is `Email`,
  the server mails the user a code (`users.2fa.sendEmailCode` with the user
  name, as the desktop asks it); a new call mails a new one. Any other
  factor is `InvalidArgument` with nothing sent. The server mails codes only
  to a verified address: a user with e-mail codes but no verified address
  has the factor `Password`, so no code is asked that would never arrive.
  `RateLimited` with its wait.
- Two calls, one field each:
  `Account.change_password(new_password, factor, proof) -> OwnProfile` and
  `Account.change_email(address, factor, proof) -> OwnProfile`. A change
  carries one field because the server saves a new address before it checks
  a new password, with no way back: a request with both could change the
  address and answer the password's refusal.
  - `factor` is the `CredentialFactor` the host's prompt asked for, as
    `profile().credentials.factor` named it when the prompt opened;
    `proof` answers it: the current password for `Password` (sent only as
    its SHA-256 in `x-2fa-code` with `x-2fa-method: password`), the code
    for `Totp` and `Email` (trimmed). For `None` a proof is ignored and not
    sent. The facade compares `factor` with the factor the change needs
    now (the core's `factor`), at the call and again at its turn; when they
    differ it answers `Refused { SecondFactorRequired }` with nothing sent.
    So a current password never goes out as a code, whatever changed
    meanwhile.
  - Refused before anything is sent, in this order: `NotSignedIn`;
    `NotConnected` (suspended, before the first load, without a client);
    `CleartextNotAllowed`; `Refused { NotAllowed }` when the field's
    `credentials` state is `Locked`; `InvalidArgument` for the field: a new
    password that is empty, over 1024 bytes or misses a rule of the kept
    policy (without a kept policy the server decides); an address (trimmed)
    over 255 bytes, with a control character (U+0000 to U+001F, U+007F) or
    a line or paragraph separator (U+2028, U+2029), not valid, or the
    current one (compared trimmed, as the core compares it); then `Refused
    { SecondFactorRequired }` for another factor than `factor`; then
    `InvalidArgument` for a missing or empty proof or one over 1024 bytes.
- Each change is one write of the own-write queue (Own status, "How every
  write behaves"): checked when asked and again at its turn (a setting or
  the own record may have changed meanwhile), in order with the status and
  profile writes, one on the server at a time, sent as one
  `users.updateOwnBasicInfo` with the one field and its factor, never
  repeated by the facade (not after an error, a timeout, a reconnect or a
  rate limit); a cancelled caller does not stop it. A sign-out, a removal or
  the account's end answers a waiting change `NotSignedIn` (`AccountStopped`
  at the end) and it is never sent. A running one is answered the same way
  at once, and its request, sent already, still reaches the server (as a
  running `save_profile`): for this call `NotSignedIn` means its outcome is
  not known; whether it took effect shows at the next sign-in.
- On success the answer is applied to the own record as a profile save's
  (`profile::saved`), the state is published, and the new `OwnProfile` is
  returned: a new address shows with `verified` false (the server mails a
  link, and e-mail codes stop until it is verified: the factor turns
  `Password`). The server signs the user's other sessions out after a
  password change and keeps the token of the request that changed it: this
  session stays signed in (seen on Rocket.Chat 8.9.1 over REST, `live.rs`
  `live_password_change_keeps_this_session`); should a server end it, the
  account's usual path for a dead token runs. Say before the user confirms
  that other devices will be signed out.
- Errors and what a host does:
  - `TwoFactorInvalid`: a wrong code or current password for the factor
    sent (the server names that method). Nothing changed: keep the prompt
    and let the user type again. The server counts this refused call
    against its limit (below), so the next try within the minute is
    `RateLimited`: show its wait.
  - `Unauthorized { TwoFactorAttemptsExceeded }`: too many wrong codes;
    close the prompt.
  - `Refused { SecondFactorRequired }`: the change needs another factor
    than the one passed (the facade's check), or the server asked for
    another one (its wrong-code answer names another method, or it
    challenged a change sent without one): the user's factors or the
    server's settings changed. Nothing changed. On a server answer the
    facade has read the own record again before answering (a failure of
    that read is ignored; it is given up after 10 seconds, `ME_READ_BOUND`,
    since the answer and the own-write queue wait for it, and a late result
    is never applied). Read `profile()` again and open the prompt for
    the factor it names.
  - `Refused { PasswordRejected }` (`change_password`): the server refused
    the new password: `error-password-same-as-current`,
    `error-password-in-history` or `error-password-policy-not-met`. The
    kept policy is dropped: call `password_policy()` again and ask for
    another password.
  - `Refused { Other }` (`change_email`): the server refused the address
    (in use, a domain it does not take).
  - `RateLimited` with its wait: the server takes one
    `users.updateOwnBasicInfo` a minute where its rate limiter is on (the
    default; off on the dev server), refused calls included. A screen that
    changes the password and the address makes two calls a minute apart:
    send the second after the first has answered and its wait (if any) has
    passed.
  - `Network`, `Timeout`, `Server` and `Internal`: the answer is not known.
    Nothing is applied here; say "may have been changed" and do not send
    again by itself.
- Secrets: the new password, the proof (plain or hashed), a code and the
  typed address reach no snapshot, no state of the account, no config, no
  error text, no `Debug` output and no log line at any level. No record
  holds them: they are plain arguments of the two calls (a generated Kotlin
  `data class` or Swift struct would print every field). The queued write
  has no `Debug`. The password and the proof live in the queued write until
  its one request is built and are dropped then (also when the write is
  answered unsent); the request holds them until it ends, nothing keeps
  them for a retry. A failure is logged by its kind only.
- For a host: a password section and an e-mail section from
  `profile().credentials` (hidden or read-only when `Locked`), the policy's
  unmet rules under the field from `check_password` after
  `password_policy()`, the second-factor prompt by `factor` (the current
  password; an authenticator code; an e-mailed code, sent with
  `request_profile_code` when the prompt opens, and "Resend"); pass that
  `factor` with the proof. Disable the confirm button while a call runs: a
  second call is queued and sent afterwards with the same proof (wrong after
  a password change; "nothing to change" after an address change). Clear the
  password and code fields when the call returns, whatever it answered, and
  never keep them in a saved instance state. New records and enums:
  `PasswordPolicy`, `PasswordRule`, `PasswordCheck`; new refusal kinds
  `PasswordRejected` and `SecondFactorRequired` (a `when` over `Refusal`
  needs both); new calls `password_policy`, `check_password`,
  `request_profile_code`, `change_password`, `change_email` on `Account`.

#### Deleting the own account

The desktop's "Delete my account"
(`crates/rustket/src/screens/account/delete.rs`) for a phone; the facade's
part is `crates/rustket-ffi/src/account/deletion.rs`, records in
`dto/own.rs`. Google Play asks this of apps whose users have accounts.

- `OwnProfile.deletion` is `AccountDeletion { allowed, confirm }`. `allowed`:
  the server's `Accounts_AllowDeleteOwnAccount` (off by default). `confirm`:
  what the person types, `DeletionConfirm::Password`, or `Username` for a
  user without a password on this server (signed in only through another
  service: the core's `profile::has_local_password`, `/me`'s
  `services.password.exists`; `Password` while that is not known).
  `credentials.password` is `Locked` for such a user, and also while it is
  not known.
- `Account.delete_own_account(secret, relinquish) -> DeletionOutcome`: one
  `users.deleteOwnAccount` with the SHA-256 of `secret` (the password as
  typed, the user name trimmed), `confirmRelinquish` only when `relinquish`.
  No second factor: the server asks for none. The outcomes:
  - `LastOwner { new_owner, more_new_owner, removed, more_removed }`:
    nothing was deleted. The user is the last owner of rooms, which another
    member takes over (`new_owner`) or which are deleted with their messages
    (`removed`). Names are labels of at most 300 characters, at most 20 in
    each list; `more_new_owner` and `more_removed` count what their list
    leaves out (past the 20, or a name with nothing to show). A host always
    says that rooms are deleted when `removed` is not empty or
    `more_removed` is not 0. All empty and 0 when the server named none or
    its list was longer than an error answer is read (64 KiB): ask without a
    list. When the person agrees, call again with `relinquish` true and the
    secret.
  - `Deleted`: the account is gone on the server, and signed out here as by
    `logout(false)` without a request (the token is dead): the token, the
    E2E private key and a generated passphrase marked and purged, the
    downloads and the saved data deleted, the login options fetched. The
    server stays in the list. `state()` shows it when the call returns:
    `SignedOut` without a reason, or with one when the server's end of the
    session came first (its `SignedOut` notice was raised then); take
    either as the deletion's end. Signed in again meanwhile as the same
    user, that session is signed out too (its token is as dead); as another
    user, it is left as it is. The answer is `Deleted` in every case.
- Refused with nothing sent, in this order: `NotSignedIn`; `NotConnected`
  (suspended, before the first load); `CleartextNotAllowed`; `Refused
  { NotAllowed }` when not `allowed`; `Refused { Other }` while another
  deletion of this account runs; `InvalidArgument` for an empty secret or
  one over 1024 bytes. Nothing was sent either with `NotConnected` when no
  connection could be made (an attempt nobody answers ends after 20 s), and
  with `Certificate` (the server's was not accepted).
- From the server, nothing changed: `TwoFactorInvalid` (a wrong password or
  user name: keep the prompt), `Refused { NotAllowed }`, `RateLimited` with
  its wait, `Refused { Other }` (a 4xx page that is not Rocket.Chat's: a
  gateway in front of it refused the request).
- `Network`, `Timeout`, `Tls`, `Server` and `Internal`: the outcome is not
  known. Say "may have been deleted". `Server` is also any other refusal of
  Rocket.Chat's own: it answers whatever fails in the middle of a deletion
  (rooms given away or erased, perhaps the user too) with the same HTTP 400.
  A 2xx without `success: true` is `Internal` or `Server`, not a deletion.
  `Unauthorized`: the session's token is no longer valid, perhaps because an
  earlier deletion of unknown outcome happened, or a gateway in front of the
  server asked for a sign-in of its own (then the facade asks nothing: that
  401 says nothing about the token). After any of these the
  answer itself signs nothing out and the facade does not send again; a
  deletion that happened ends the session, with a reason (`Rejected` or
  `SessionExpired`): normally within seconds while connected, at the latest at
  the next reconnect, resume or sync. The server closes no socket of a user it
  deleted: the facade syncs once after any other such answer, and the session asks
  for a sync when the server refuses `/me` after its `userData` event (`Resync
  { TokenRefused }`, `docs/protocol.md`); the sync's own 401 signs out.
- What confirms the call can change under an open prompt (the saved data
  knows no `services`, so it says `Password` until `/me` arrives). Open the
  prompt only while `can_send`; after `TwoFactorInvalid` read `profile()`
  again and ask for what `confirm` names now.
- It runs to its end when the caller stops waiting. It is no write of the
  own-write queue: it waits for none and holds none back; a profile, status
  or password write running or waiting when the account goes answers
  `NotSignedIn`.
- The typed text is held in a zeroizing buffer until its one request ended,
  and it (and its hash) reaches no state, error text, `Debug` output or log
  line. Clear the field when the call returns, except after `LastOwner`,
  whose second call needs it; never keep it in a saved instance state.
- For a host: an entry in the account screen, also when `allowed` is false:
  then say that the workspace's administrators delete accounts, with no
  call. Otherwise a warning that it cannot be undone, the field `confirm`
  names, a button disabled while the call runs, the rooms of `LastOwner`
  with a second confirmation. New records and enums: `AccountDeletion`,
  `DeletionConfirm`, `DeletionOutcome`; new call `delete_own_account`; no
  new error or refusal kind.

#### End-to-end encryption

Each signed-in account runs the core's E2E manager (`rustket_core::e2e`,
the desktop's) for as long as its session runs: the facade makes it once
the session is up, the first load is in and the secret store is open, and
stops it wherever the session stops (suspension, sign-out, shutdown, a new
session); a resume makes a new one, which loads the keys again from the
device without asking. While suspended nothing of it runs. It loads or
creates the user's key pair, unlocks the server's key backup with the
person's encryption passphrase, keeps every room's keys and hands a room's
key to members who ask for it (`{rid}/e2e.keyRequest`). Messages are
decrypted on the device (Reading encrypted rooms, below) and texts are
encrypted on the device before they are sent (Writing into encrypted rooms,
below).

`AccountSnapshot.encryption` (`Encryption`):

| Value | Meaning | Screen |
|---|---|---|
| `Off` | the server has encryption off (`E2E_Enable`) or does not publish the setting (it answered the settings' fetch without it), or the account is not signed in | nothing |
| `Loading` | the keys are being loaded, the server's settings are not known yet (fetched again, 5 s doubling to 5 min), or no session runs | nothing, or a quiet progress mark |
| `PassphraseNeeded { last_wrong }` | the server holds a key backup this device cannot open alone | ask for the encryption passphrase, `encryption_unlock`; `last_wrong`: "Incorrect E2E password" under the field |
| `PassphraseToSave` | new keys were made on this device with a generated passphrase, the only way to open them on another device | show the passphrase (`encryption_passphrase`) until the person confirms (`encryption_passphrase_saved`); encrypted rooms work meanwhile |
| `Ready` | the keys are loaded | nothing |
| `ReadOnly` | the server turned encryption off while the device has the keys: old encrypted messages can be read, nothing is encrypted; a generated passphrase not saved yet is not offered meanwhile (the desktop's banner says "disabled") | nothing, or a note |
| `Failed { failure, retrying }` | the keys could not be loaded: `Network`, `Server`, `Storage` (the device's secure storage), `KeysUnusable`, `Internal`; `retrying`: another attempt is scheduled by itself (5 s, doubling to 5 min; a resync retries too) or that attempt runs: it stays true from one try to the next | a line with the kind; a retry button (`encryption_retry`), also while `retrying`: the pause can last minutes |

`insecure` is true while `encryption` is not `Off` and the server's address
is `http://` and not this device: the key backup and the room keys travel
unprotected. Warn; nothing is refused.

The calls on `Account` (each answers after a state that shows its outcome
is published; one with a key operation runs it to its end even when the
caller stops waiting; `NotSignedIn` signed out, `NotConnected` while no
session runs; `Refused { EncryptionNotWaiting }` when the snapshot's
`encryption` is not the one named: the calls agree with the snapshot):

- `encryption_unlock(passphrase)`, in `PassphraseNeeded`: unlocks the
  backup and caches the key on the device; `Ready` after it. A wrong
  passphrase is `Refused { EncryptionPassphraseWrong }` with the state
  already `PassphraseNeeded { last_wrong: true }`; when the session stops
  meanwhile (suspension, sign-out) the unlock is abandoned with its
  passphrase and the call answers `NotConnected` (`NotSignedIn` after a
  sign-out): ask again once it is back; `Network`, `Server`, `Internal`
  with fixed texts otherwise. The passphrase is never stored or logged.
- `encryption_passphrase()`, in `PassphraseToSave`: the generated
  passphrase (words separated by spaces). Keep it on screen only while it
  is shown; copy it only as sensitive.
- `encryption_passphrase_saved()`, in `PassphraseToSave`: the device
  forgets the passphrase; `Ready` after it. A local deletion: it completes
  and answers by its outcome also when the session stops meanwhile.
- `encryption_retry()`, in `Failed`: loads the keys again, at once in place of
  a scheduled attempt (one that already runs by itself is not doubled), and
  answers when that attempt ended (the state shows how); `Internal` at once when the
  keys' worker has ended (not expected).
- `encryption_pending_passphrase()`: whether a generated passphrase that
  the removal of the server would delete still waits to be saved; ask it
  before `logout` or `Rustket.remove_server` and warn that it is deleted
  with them (show it first while the state is `PassphraseToSave`). In every
  phase it covers everything a removal deletes: the signed-in or saved
  user's passphrase (from the keys in memory while signed in, else the
  device's storage) and those a sign-out the server ended or another user's
  sign-in kept (below); `false` when there is none. So before a plain
  sign-out it may be `true` for another, kept user, and after the sign-out
  it may still be `true`. Every read of the device's storage that fails
  answers `true`. Signed out it matters before `remove_server` (signing in
  again as a kept user offers that passphrase again; `logout` is refused
  signed out).

Secrets: the private key (`rustket-e2e:<server>:<user>:private_key`) and a
generated passphrase not saved yet (`…:pending_passphrase`) live in the
host's secret store, never in a file. New keys are uploaded only once the
passphrase made for them is stored: the manager that made it is gone with the
next suspension, and nobody could open the backup afterwards. A store that
refuses it leaves the account `Failed { Storage }`, the server without keys,
until `encryption_retry` or the next session (a resume, a start of the app).
A store in memory (`MemoryForced`) takes it, and it goes with the process. A
sign-out the person chooses and the
removal of the server delete both, with the token (the same pending
deletion and retry as the token's); a sign-out the server ended deletes the
key and keeps the passphrase, the only copy, for the next sign-in, and so
does another user's sign-in over a saved account for the user it replaces
(its token and key deleted). The config's server entry lists the users
whose passphrase is kept this way (`e2e_kept_passphrases`, the store
cannot list its entries): the removal of the server deletes theirs too; the
user's own sign-in, or explicit sign-out, takes them off the list. The user
is listed without reading the store; the purge that follows
(`signout::purge_once`: each of these sign-outs asks for one, and it looks
also when an earlier purge left it nothing to delete) looks up the entry of
every listed user, of all servers, and takes those out for whom the store
has none (encryption off, the passphrase saved before). A store that fails
or is not usable takes nobody out, and after a failed delete nothing is
looked up: the next purge that a sign-out asks for or that has something to
delete tries again (also for users an older version left listed; a start
with nothing to delete reads nothing). A user whose passphrase does exist stays listed, and
the passphrase stored, until that person signs in again, saves it, or
removes the server, also when their account was deleted meanwhile: the app
cannot tell, and it is the only copy. The lookup and the edit happen under
the lock of the passphrase's writes, and a sign-out is counted no later than
its user is listed, so no passphrase can be written for a user the edit
takes out. A
sign-out stops the keys' manager before it counts the sign-out, so a key
write it refuses is never followed by an upload of that key. A key write of
a manager made before a sign-out is refused (it takes the lock of the token
writes and compares the sign-out count). No passphrase, key or
server text reaches a snapshot, an error, a `Debug` output or a log line.

##### Reading encrypted rooms

After each batch of the account's inputs, before the offline cache saves
anything and before a snapshot is published, the encrypted messages of the
rooms the batch changed are decrypted in place with the account's own
`Shown` (the core's record of what it decrypted, kept for the account's
life): a message is decrypted once per version. Rooms whose keys changed,
rooms waiting for a quoted message and, after a change of the account's
key state, every room with encrypted messages are done again in the next
batch; nothing else is visited. Pages outside the room's timeline (a thread
list's page, `message_list`'s pages, a quoted message fetched for a quote)
are decrypted before their rows are built. A quote of a message found
nowhere is fetched as the desktop fetches it (at most 6 at once, an id not
asked again within a minute, at most 1024 and 16 MiB kept, the oldest
dropped), only while a session runs. The ids wait in a queue of at most 512;
an id that did not fit, or that failed (after its minute), is asked again
only once its message is processed again: after the next change of keys
(a successful quote fetch's revisit, a room key arriving, a new session)
and a visit of its room. A failed fetch changes nothing, and once the queue has drained the rooms quoting what was
fetched are done again once, so a room full of quotes costs one more pass,
not one per answer.
So a host that waits for the state after `encryption_unlock` then sees the
rows turn into text as each room's key arrives; nothing has to be asked.

What a host reads:

- `MessageBody::Encrypted { reason }` (`EncryptedReason`): `Locked` (the
  account's keys are not loaded: ask for the passphrase, or wait for
  `Loading`), `Waiting` (the room's key has not arrived yet), `NoKey` (no
  key of this device opens it), `KeyError` (the key does not open it),
  `Unsupported` (a format this version cannot read, or nothing to decrypt),
  `TooLarge` (its encrypted part was larger than the app keeps). Show a
  placeholder; `Waiting` and `Locked` change by themselves, and so may `NoKey`
  and `KeyError` while the keys are still to come: they are then the answer
  from before a return to the app (below). Name the
  passphrase only while the account's state is `PassphraseNeeded`, and the
  missing key only while the room's `key` is not `Establishing`; else the
  short `e2e.encrypted_message` (`placeholder` in Rule tables).
- `MessageRow.encrypted`: the mark of a decrypted row (a small lock). A
  decrypted message is bounded as a plain one (Sizes of a row); its
  encrypted files are `Image` and `File` attachments with
  `Attachment.encrypted` set and opaque addresses (Encrypted files below).
  A mention in it shows the name this account knows from its own lists or
  from the loaded messages of that person, else the typed one; its quotes
  are built from the quoted messages (at most 16 KiB of each, then "…"),
  never from what the sender put into the message (`docs/e2e.md` §7.7).
- `RoomHeader.encryption` (`RoomEncryption { encrypted, key, body, sending,
  can_toggle, can_reset_key, files_encrypted, marked, search }`; `search`: Words to search for, below; `can_toggle` and
  `can_reset_key`: Changing the keys, below; `files_encrypted`: Encrypted
  files, below):
  `encrypted` the room is end-to-end encrypted; `marked` show its key in the
  header (false while the question below is open, and after a yes to it);
  `key` (`RoomKeyState`): `Off` (not encrypted, or the server has
  encryption off), `Locked` (the account's keys are not loaded),
  `Establishing`, `WaitingKeys`, `Ready`, `Failed`; `body`
  (`EncryptedBody`), when set, what the room's body shows above its rows:
  `EnterPassphrase`, `SavePassphrase` (the account's state says the rest),
  `WaitingKeys`, also while a passphrase waits to be saved, for a `key` that
  is `WaitingKeys` or `Failed`: only a member can share the key, or the
  facade tries again, and the account's own banner asks for the saving.
  `WaitingKeys` is never said while the room's handshake runs
  (`Establishing`).
- The room list's preview, a thread list's row, a thread's title, a
  `tshow` row's excerpt and a `message_list` hit show a decrypted message's
  text, and the encrypted placeholder (`preview.encrypted`, an empty hit
  text) for one that is not. `search` and `search_all` hits of encrypted
  messages stay without text (the server cannot search them).

Words to search for: the text of `Room.search`, `Room.thread_list` and
`Room.files` goes to the server only where a new message would go out
readable (the core's `outgoing::room_search_block`), read at each request: a
later page and a retry too, and an answer that comes when the room is no
longer searched is refused instead of given. `RoomEncryption.search` says it
beforehand, in the timeline that shows the room's change: `Encrypted`, `Asks`
(it was or may have been encrypted; the question over the composer decides),
`AsksHere` (the same where the person may not write, so no composer asks) or
`Unknown` (also while only saved data is shown). Show the sentence in place of
the search field: `e2e.search_encrypted` (file names:
`e2e.search_encrypted_files`), `e2e.search_asks`, `e2e.search_asks_here` with
the button `e2e.search_allow` (it calls `Room.write_unencrypted(RoomOff)`; the
header's `search` is `None` once that returned), `e2e.search_unknown`. The
lists without a text work everywhere. The Android app forgets the words typed
when the reason comes; under `Unknown` they wait and are asked when it goes.
The handle's placeholder before the first timeline says nothing of it.

What was open stays open while the keys are away. A resume makes a new
manager, which opens nothing until its keys are loaded, and meanwhile the
catch-up brings some messages a second time (a reaction, a read mark, a
room's last message). The account's `Shown` therefore keeps the texts it
opened (`Shown::keeping_texts`; at most 2,000 and 8 MiB, the oldest go
first) and opens such a copy with them where the manager has no answer yet:
only for the same message of the same room with the same envelope (compared
by its SHA-256), so an edit is closed until the keys are there. Files deleted
since and the note of an unencrypted part are those of the new copy. Once the
keys are loaded the manager opens the row itself, and what it says it cannot
open is closed and forgotten: also a row that an earlier manager opened
itself, once a copy of it was opened with a kept text. What a manager could
not open (`NoKey`, `KeyError`) is remembered the same way (at most 2,000) and
keeps its reason, in place of `Locked` and `Waiting`, as long as the keys are
still to come: while there is no manager, the account's keys load or failed
to, or the room's handshake runs. A message that waits for a member to share
the key says `Waiting`, and its refusal is forgotten, so that later returns do
not show it again; an account that waits for its passphrase, or that has
encryption off and no key on the device, says `Locked` and forgets all
refusals, as the next keys may be others. A format that no key opens is
`Unsupported` also without a manager. Texts and refusals are in
memory only; they go with the workspace (a sign-in, a sign-out, the removal)
and with the process. The desktop keeps none: its one `Shown` serves all its
accounts.

A message is shown decrypted only when this account's `Shown` decrypted
that version of it: marker fields a server message carries (any member can
send them) and the marks of another account of the same process never
count. The offline cache saves the envelope, never the plaintext: a saved
room shows its rows `Locked` until the keys load, except what was refused
before in the same process (above) and a format that no key opens
(`Unsupported` at once).

##### Writing into encrypted rooms

`send`, `retry_send`, `edit` and a quote in an end-to-end encrypted room go
out encrypted, as the desktop sends them: the text is encrypted with the
room's key on the device and posted as `t: 'e2e'` with `content` (and the
mentions the desktop computes, `e2eMentions`), never as `msg`, `md` or
`text`. What the room allows is the core's decision (`e2e::outgoing::mode`),
read when the call is made:

- `RoomHeader.encryption.sending` (`SendEncryption`) says at each moment
  what a send would do: `Encrypted` (texts are encrypted), `NotEncrypted`
  (the server allows unencrypted messages, `E2E_Allow_Unencrypted_Messages`,
  the room's key is not usable and the person agreed: texts go as plain
  text; say so near the composer, and send nothing until it does),
  `Agreed` (plain text into a room that was encrypted, or whose server
  switched encryption off, because the person agreed: the empty field says
  `room_composer.placeholder_room_readable`) or
  `Off` (not an encrypted room, or nothing can be sent: `send` says why;
  also where the user may not post at all).
- `RoomHeader.send` is `Allowed` when a text can be sent, else
  `EncryptionRequired { block }` with what the room waits for, or
  `AskUnencrypted { why, key_locked }`: the question before unencrypted text
  goes into a room that was encrypted (the core's rule, `docs/e2e.md`
  §7.6.1). A call made then is refused `EncryptionRequired` with nothing
  sent.
- `KeysLoading`: the settings and the room are known, encryption is on, and
  the keys are on their way: the account's are being loaded, as after every
  return to the app, or they are there and the room's handshake has not ended
  (`RoomKeyState::Establishing`) or not begun, as right after encryption was
  switched on in the room. It is there also while the app is suspended
  or offline over saved data. It passes by itself, so a host keeps the message
  field with its text, cursor and keyboard, lets the person type on, and
  switches off whatever sends (the button, the keyboard's send key, files, a
  saved edit, "Retry" and "Send now"). `e2e.account_state_loading` stands over
  the field once this lasted a second, and the closed lock stays. What is typed
  is an encrypted room's text: in memory only. The first header that says
  something else ends it. `WaitingKeys` follows only when the handshake ended
  without a key; keys that failed or are disabled are `Unavailable`, and
  failed ones stay so while they are tried again. So does a room whose key
  could not be made: `WaitingKeys` until a later try worked.
- `SendOptions.only_encrypted` and the second argument of `retry_send` (both
  false by default) say that the person saw the closed lock at the tap
  (`sending` `Encrypted`, or `KeysLoading`). A text that would go out readable
  when its turn comes, because the room's or the server's encryption went off
  or its key cannot be used, and a yes was given before, is then
  `Refused { EncryptionChanged }`: nothing is made, a retried row stays as it
  was. Give the text back with `mobile.composer.less_secret`; the next tap is
  the person's word on what the room says by then. It changes nothing for a
  text that goes out encrypted: that one, a retried row too, is accepted for
  encryption with the call and stays so while it waits behind another message.
  `run_command` has no such argument: do not run a command that was typed under
  the closed lock.
- The question: `why` (`UnencryptedReason`) is `RoomOff` (`e2e.ask_room_off`),
  `ServerOff` (`e2e.ask_server_off`) or `NoKey` (`e2e.ask_no_key`, with
  `e2e.ask_key_password` where `key_locked`, else `e2e.ask_key_member`).
  Show it where the composer stands, with what is typed still in sight, and
  one button (`e2e.ask_agree`) that takes no tap in its first 800 ms in
  sight, nor in the 800 ms after something stood over it.
  `Room.write_unencrypted(why)`, of a room or a thread, is the yes. It names
  the reason the person saw: one that is not open any more is
  `Refused { EncryptionChanged }` and changes nothing. The answer comes with
  the header that allows sending. It holds for the room and all its threads
  and is remembered (below); encryption that comes back takes it back.
- The yes sends nothing that was accepted encrypted: such a row's
  `retry_send` stays `EncryptionRequired`, such a file stays `Failed`. A file
  accepted as it is that failed on the question (`UploadRow.asks`) starts
  again by itself. A message that waits and was not accepted
  encrypted goes out by itself then.
- The person's own `Room.set_encrypted(false)` is the answer for that
  switch-off once the server took it (its confirmation says what follows);
  `set_encrypted(true)` and a room created encrypted count as encrypted from
  the server's answer on.
- `NotEncrypted`, and the question `NoKey`, hold only once the device knows it has no key for the
  room: the account's keys wait for the passphrase, or they are loaded and
  the room's own handshake ended without a key (it waits for another
  member, or failed). While the app is suspended, after a session start
  until the account's keys are loaded, while loading them failed, and while
  the room's key is still being loaded, created (for the first time, not
  after a try that failed) or accepted, an encrypted room is refused
  (`EncryptionRequired { block }`, `sending: Off`), also
  where the server allows unencrypted messages: the key may be on the
  device, so nothing goes out as plain text (`dto::encryption::send_mode`).
- The pending row shows the typed text at once (a decrypted row's lock
  comes with the server's echo, which replaces it without a placeholder in
  between). A text whose envelope would be larger than a client keeps is
  refused `Refused { EncryptedTooLarge }` with nothing shown. A message
  whose encryption fails after the call (the keys went meanwhile: a
  suspension, a new session) is not sent: its row waits and is tried again
  by itself, with growing pauses, and is encrypted with the key of that
  moment; after the last try, and at once when its envelope would be too
  large, it is `Failed` with `EncryptionRequired`, and `retry_send` tries
  again once the header allows sending. A message accepted for
  encryption is only ever sent encrypted: its retry is refused
  `EncryptionRequired` while the room's key is not usable, also where the
  server allows unencrypted messages (a message accepted as plain text may
  be encrypted by a later retry, and is held to that from then on).
- An edit keeps what it began with. `edit_source` notes for the account
  whether the message was shown decrypted then (`account::actions::Edits`, the
  newest 64); if it was, `edit` encrypts or is
  refused `EditUnavailable`, whatever copy of the message the server sent
  since and whatever was agreed. Without a note (a host that kept its field
  over a restart, or never asked) an `edit` of a message that is not shown
  decrypted is refused `EditStartUnknown` in a room known to have been
  encrypted: the person copies the text, cancels and begins the edit again
  (`edit_source`). The host passes nothing and is not relied on.
- `edit` and `edit_source` of an encrypted message: only one's own message
  this account shows decrypted, in the room it belongs to; refused
  `EditUnreadable` (not decrypted here), `EditUnavailable` (the room's key
  is not usable), `EditPlaintextRefused` (a plaintext message where a new
  one would not go out unencrypted), `EncryptedTooLarge`,
  `EncryptionRequired` (the room waits for its keys). The new text is
  encrypted before anything is sent; the row shows the decrypted edit.
- A quote of a decrypted message travels inside the ciphertext; a quote of
  one that is not decrypted is `InvalidArgument`. `message_actions` offers
  edit and quote of decrypted messages where the call would go, never a
  link, a forward or a selection of an encrypted message.
- Slash commands and their suggestions are refused wherever messages go out
  encrypted, wait for a key or wait for the question (`EncryptionRequired`):
  they run only where a message would go out readable too, so also after a
  yes. Files follow the web's rule (Encrypted files below).

What is remembered (`account/kept.rs`): the core's memory of encrypted rooms
(`e2e::memory`) in `<HostDirs.config_dir>/encrypted-rooms/<server id>.json`,
in the desktop's format, for all accounts of the server. It is read when an
account signs in or is restored, on a blocking thread, and until that read
ended the actor takes nothing from its session and opens no offline cache, so
no room is shown or decided without it. A file that cannot be read now is
tried again every 5 s; every readable room asks meanwhile. Writes go to one
thread of the app (`rustket_core::e2e::keeper::Keeper`,
`AppShared::rooms_kept`), which `suspend` waits for beside the config's flush
and the end of the app finishes, at most 5 s. A sign-out and a purge keep the
file, `remove_server` deletes it (the next start, where the app ended before
that: files of servers not in the config go), and `encrypted_rooms_kept` in the config says that
there was one: missing then, it counts as lost and every room asks.
`clean_first_start` has nothing to do with it: the file goes with the app's
directory, and a server added again has a new id. The Android app takes part
in no backup and no transfer to another device (`allowBackup="false"` and the
extraction rules), so the file never reaches another installation without
the rest.

The typed text of an encrypted room is never written anywhere: a pending
or failed row lives in memory only (nothing of an encrypted room is kept
unsent), so a failed encrypted message is
gone after the app restarts; the text is in no request, error text or log
line.

##### Encrypted files

A file of an encrypted room travels as ciphertext (`docs/e2e.md` §3.8,
§7.8): AES-256-CTR with a key of its own, which only the encrypted message
carries, with the SHA-256 of the plaintext.

Received: when a pass decrypts a message, each encrypted attachment's key
goes into the account's file registry (the core's
`e2e::files::FileRegistry`, `AccountShared::e2e_files`: one per account,
at most 4096 keys, emptied when the workspace is replaced) and its
addresses are marked: `<address>#rustket-e2e-<token>`, the token a hash of
a random secret of the registry (a new one in every run, so nobody else can
name a token and an address does not outlive the process), the room, the
message and the attachment's place. One message has 32 places: a file
beyond them is marked, but its key is not kept. Only an `Image` or
`File` at the top of a message this account shows decrypted
(`AttachmentContext::decrypted`, where the decrypted payload's own
attachments are) and a decrypted entry of the files list give such an
address; a marked address anywhere else is dropped (`own_asset`): in a
plain message (anyone can post one), as a quote's avatar or a card's link,
nested in a decrypted message's quote, and an unencrypted attachment of a
decrypted payload loses its marker. The shown copy keeps no key and no
thumbnail.

- `Attachment.encrypted`: an `Image` or `File` of a decrypted message;
  name, type and size come from the decrypted message; show the file as
  encrypted. Its addresses open only through this account:
  `Account.download` fetches the ciphertext (the address without the
  marker), decrypts it as it arrives into the part file, checks the hash
  and only then puts the file in place (the type: the decrypted message's,
  else by the name's extension); `fetch_asset` decrypts a picture in
  memory, at most 8 MiB (`Refused { ImageTooLarge }` above, use
  `download`), and writes nothing. A file whose bytes do not match is
  `Refused { FileHashMismatch }` with nothing kept (a file whose sender put
  no `hashes.sha256` into the encrypted message is kept unverified, as on
  the desktop and the web: the sender's choice, which the server cannot
  make for it); a marked address whose
  key the account does not hold (another account's, a token changed, from
  before a sign-out) is `Refused { FileKeyMissing }` before any request.
  The same address and name answer from the disk, as any download; the
  disk's file is the plaintext, removed as every download is (sign-out,
  another user, 24 hours unused). Its directory is named from the address
  without the mark and an id of the file (the core's
  `FileRegistry::disk_id`), so it answers after a restart too.
- `Room.files`: an encrypted upload whose metadata decrypts here gets its
  name, type and a marked `url`; one that does not keeps `encrypted` with
  an empty `name`, no `mime` and no `url`.
- When the registry dropped the key of an address (its limit) and the
  address is asked for, the account's next pass marks that one message
  again.

Sent: `RoomEncryption.files_encrypted` says a file sent now goes out
encrypted; `RoomHeader.upload` follows the core's `e2e::outgoing::upload_mode`
under the facade's send mode (`dto::encryption::upload_mode`): `Encrypted`
where files may not go unencrypted and this device cannot encrypt them (the
server's `E2E_Enable_Encrypt_Files` off, or no usable key, with unencrypted
messages not allowed: `send_file` is `Refused { FilesMustBeEncrypted }`),
`Blocked` while the room waits for its keys (`EncryptionRequired`; a server
that takes no files says so first while they load, and one whose files could
not go with the keys either says `Encrypted`, so that a host keeps its attach
button, switched off, only where there was one; `send_file` is refused
`EncryptionRequired` then, whatever `upload` says),
`Allowed` otherwise; where the server keeps files unencrypted but allows
unencrypted messages, or the key is not usable and it allows them, files
go as they are (as the desktop and the web send them).

How a file goes out is read when `send_file` accepts it, at its start and at
each retry (`rooms::uploads`), and the stricter decision wins: a file accepted
encrypted is sealed from its registration, takes the room's key of that
moment, and at its start and every retry goes out encrypted or fails
(`EncryptionRequired`, or the room's refusal), never as it is, also when the
server came to keep files unencrypted, the key stopped being usable with
unencrypted messages allowed, or the room's encryption went off meanwhile
(`retry_upload` then answers `EncryptionRequired`, or the room's refusal, and
the row stays `Failed` with that refusal as its error); a file accepted
unencrypted goes out encrypted when its start finds the room asking for that.

A suspension stops the keys' manager, and the next session's manager loads its
keys anew; the uploads go on meanwhile. A waiting file starts with the room's
current key when the manager can give it; after a suspension, while it cannot,
with the key the file holds: the one it took when it was accepted, or the
room's current one, which it was given just before the suspension stopped the
manager (a file accepted unencrypted is sealed by that). The held key stands
in for the manager only, never for the decision (`outgoing::kept_key_serves`):
the encryption, the server's encryption of files and the room's must be on,
and no manager may have found the keys locked, unusable or missing. The key
goes with the file's start, its failure, a cancel, a sign-out and every other
end; a retry takes a new one from the manager and so is refused
`EncryptionRequired` while the app is suspended.

Once the file is at the server, the attempt asks the account's actor for the
key of its confirm (`outgoing::confirm_key`), and the metadata, the text and
the message go out under it, as from the web client: the room's current key (a
new one after a reset), or, after a suspension and while the manager is
missing or loading, the one the attempt began with. It fails
`EncryptionRequired`, with nothing posted, when encryption or the room's went
off meanwhile, or the key is not usable (locked, unreadable, missing, or its
load failed). No start and no confirm uses a key other than the room's
`e2eKeyId` as the account knows it, also one the manager still gives, with one
exception: right after this device reset the key itself, the manager's new key
serves although the account still knows the one it replaced. A reset that happens while the app is suspended is not known to
it: such a file goes out under the key before the reset, which the room's
members keep (`oldRoomKeys`), as does one who left before it.

What the host shows (from `RoomHeader`, before a file is picked):

| header | a file sent now | show |
|---|---|---|
| `encryption.encrypted` false | as it is (not an encrypted room) | nothing; after a yes (`sending` `Agreed`) the warning below |
| encrypted, `upload` `Allowed`, `files_encrypted` true | encrypted | "files are sent encrypted" |
| encrypted, `upload` `Allowed`, `files_encrypted` false | **as it is**: the server keeps files unencrypted and allows unencrypted messages (texts may still go encrypted, `sending` `Encrypted`), or the key is not usable here (`sending` `NotEncrypted`), or encryption is off on the server (`sending` `Agreed`). In the first two cases refused `EncryptionChanged` without `FileOptions.readable` | a warning before a file is picked and beside each file in the confirmation: "files, and the message sent with them, are sent unencrypted in this room"; the confirmation's button says "Send unencrypted" (`room_composer.upload.send_readable`), takes a tap only once it was in sight, and alone passes `readable` |
| encrypted, `upload` `Encrypted` | refused `FilesMustBeEncrypted` | no attach; `e2e.files_unencrypted_refused` |
| `send` `AskUnencrypted`, `upload` `Blocked` | refused `EncryptionRequired` | no attach; an open confirmation shows the question, and its button ("Send unencrypted") is the yes and sends |
| encrypted, `upload` `Blocked` | refused (`send` says why: `EncryptionRequired { block }`, or the room's own refusal) | no attach; the composer's notice. Under `KeysLoading` the attach button stays, switched off |
| `upload` `Off`, `OffInDirectMessages` | refused `UploadsOff` | no attach |

The desktop's upload dialog warns and has such a button where a file goes
readable although the room encrypts or this device has no key
(`outgoing::file_goes_readable`); where texts go unencrypted (`sending`
`NotEncrypted`) its composer shows "Messages are sent unencrypted until the room key is
available" (`e2e.composer_unencrypted`, above the editor, `e2e::room::composer_hint`).
The header and the decision are read from one state, so the header the
host last got matches what `send_file` does then. A setting that changes
between the host's reading and its call is caught by `FileOptions.readable`
(default false), which a host passes only from the button "Send
unencrypted": without it a file that would go out readable by the same rule
(`UploadMode::Readable`) is `Refused { EncryptionChanged }` when it is
accepted, at its start and at a retry, its texts with it. Each of these reads the mode
once and goes by that value alone: the keys' manager changes beside the account's
actor, so a second look may tell another moment. A file that goes as it
is is decided on twice more (`uploads::goes_plain`): before its first byte leaves
the device, and when it is at the server, before `rooms.mediaConfirm` posts it with
its texts. In a room that encrypts files by then (a retry goes encrypted), or where
it would go out readable unasked, nothing is sent, or confirmed, and the upload fails
`Refused { EncryptionChanged }`; in one that is blocked or asks first,
`EncryptionRequired`. While no live session keeps the room current (suspended,
reconnecting, not caught up yet) the upload reads the room first (`rooms.info`),
and one the server says is encrypted by then refuses the file the same way
(`EncryptionChanged`), a retry too until the account has caught up; a room that cannot
be read fails it as a failed confirm does. The server allows few of these reads
(`docs/protocol.md`, Uploads and downloads), so by `outgoing::plain_next` its answer
serves the question before a file leaves for 10 s (by the wall clock too, for a device
that slept), whichever file of the room asked, until
the next session is ready: a room encrypted within that time may still get the bytes of
a readable file, never its confirm, which always reads anew. Of two answers the one
requested later is kept; the file the older was read for goes by the stricter of the two.
A read the server limits
waits as long as that says, at most 120 s in all, in the upload's own task: the row
stays `Uploading`, and a cancel, a sign-out and leaving the room end it. Every 2 s it
asks the account's actor again: the file goes on once the account is live, and fails
once the room refuses it. A file that waits so keeps its place among the uploads that
run. The yes stays with
the upload: a retry of an agreed file goes on, one that was not agreed to is
discarded and sent anew from the confirmation. `Room.write_unencrypted` agrees
for the files its question stopped (`UploadRow.asks`), and after a yes to a
switched-off encryption (`sending` `Agreed`) files go as texts do, with or
without `readable`: that question names them. Send those without it: that yes
ends when encryption is back, and a file still waiting then is asked about anew.
`readable` never makes a file go out readable that can go encrypted.

The iPhone app shows the warning and its own button by this table too, with the
time the question's button takes, and sends with `readable` from there only.

An encrypted upload (`e2e::files::upload`):

- holds one permit of the account's download gate from its start to its
  end (so neither the sign-out's removal nor the start's sweep runs beside
  it); in one blocking step it reads the file 64 KiB at a time, hashes and
  encrypts each chunk and writes it to a new part file in the account's
  download directory (ciphertext only; the plaintext is in memory one
  chunk at a time);
- seals the metadata (name, type, key, hash, the description as `altText`)
  with the room key its start gave it (`E2eManager::upload_sealer`), refuses a
  message too large to keep before anything is sent (`EncryptedTooLarge`),
  uploads the part file as a stream under a random name (64 hex characters,
  `application/octet-stream`) with `content` (the encrypted metadata) only,
  then confirms with `t: 'e2e'`, under the key of that moment, the encrypted
  message (the text inside, the attachment the web makes, no picture size) and
  `fileContent`, never `description`, `fileName` or `e2eMentions`;
- removes the part file on every end (success, failure, a cancel, the
  account's end; a crash leaves it to the next start's sweep); a cancel, a
  sign-out or the account's end stops its encryption step before the next
  chunk, which then lets the gate's permit go;
- fails closed: a start without a usable key fails the upload
  `EncryptionRequired`, and nothing is sent plain; a retry encrypts it again
  with a new file key, never sends it as it is. A suspension does not stop an
  attempt that runs, nor does a reset whose new key is here when it confirms.

Not built yet: read receipts of encrypted rooms, search in encrypted rooms.
### Changing the keys

What a person does with the keys themselves (`account/e2e/keys.rs`; the
desktop's account security and room menu, with the same core rules). Each
call answers after the state that shows its outcome is published, and runs
to its end when the caller stops waiting.

- `Account.encryption_passphrase_rules(candidate) -> PassphraseRules {
  rules, all_met }`: synchronous, for the field as the person types. Six
  `PassphraseRuleCheck { rule, met }` in the order to list them
  (`PassphraseRuleKind`: `Length` 30 characters, `Lowercase`,
  `Uppercase`, `Digit`, `Special`, `Ascii`; sentences: the desktop's
  `e2e.account_rule_*`), from the core's `e2e::passphrase` (the rules of
  `validate_new_passphrase`). Letters are ASCII letters only.
- `Account.encryption_change_passphrase(new_passphrase)`: while
  `encryption` is `Ready` or `PassphraseToSave` (the keys are loaded); the
  key backup is uploaded again with `force` under the new passphrase
  (`E2eManager::change_passphrase`). A generated passphrase that waited to
  be saved is deleted and the state is `Ready` at the answer. Other devices
  keep their keys; a new one unlocks with the new passphrase only.
  Refused with nothing sent: `EncryptionNotWaiting` in another state or
  while a change runs, `EncryptionPassphraseWeak` when a rule is not met,
  `NotConnected`, `NotSignedIn`. A session that stops during the upload
  answers `NotConnected`; a manager that started meanwhile starts again when
  the change ends and reads the store again. After a change that ended well
  the pending passphrase's entry is also marked for deletion (a failed
  delete is retried by the purge). A change that ends `Network` or `Server`
  while a generated passphrase waits to be saved starts the keys again too
  (`Loading`, then the state the start finds): the server may have taken
  the new backup although its answer was lost. A start with the cached key
  offers a pending passphrase only while it opens the server's backup and
  deletes it when it definitely does not (a wrong passphrase); a backup that
  cannot be fetched or read keeps it. So after a lost answer the host sees
  `Ready` with nothing pending when the change reached the server, and
  `PassphraseToSave` with the same passphrase when it did not. Open: until
  that start has ended (one request and one key derivation, normally under
  a second) the old passphrase is still offered; if the start fails
  (`Failed`), the retry's start decides.
- `Account.encryption_reset_keys(factor, proof)`: for a forgotten
  passphrase (`users.resetE2EKey`); offered in any encryption state but
  `Off` and `ReadOnly`, `PassphraseNeeded` included. Warn first: every
  message encrypted before stays unreadable for the person until others
  share the rooms' keys again, and the server signs the person out on every
  device. The second factor travels as for `change_password`
  (`profile().credentials.factor`; a password only as its SHA-256); the
  server decides whether it wants one, so a host may call with `None`
  first and ask on `Refused { SecondFactorRequired }`. `TwoFactorInvalid`,
  `Unauthorized { TwoFactorAttemptsExceeded }` change nothing. On success
  the server has revoked every token: the account signs out on this device
  as `logout(false)` does but sends nothing with the dead token
  (`signout::keys_reset`), and its token, cached private key and generated
  passphrase are marked and deleted; the answer comes with `SignedOut`
  (no reason) published. When the server's own end of the session came
  first (`SignedOut` with its reason, `SessionExpired`, `ForceLogout` or
  `Rejected`, after an `AccountNotice::SignedOut`; it keeps a generated
  passphrase), the reset's answer deletes that passphrase and takes it off
  the kept list. Signed in as the same user again before the answer came,
  nothing of the new session is touched: the manager of the old session
  deletes nothing once the account signed out (`GuardedStore`), the
  sign-outs' marks delete what they must.
- `RoomEncryption.can_toggle` and `Room.set_encrypted(on)`: switch a
  private group's or a direct message's encryption (the core's
  `room_menu::toggle_offered`: `E2E_Enable`, the permissions `edit-room` and
  `toggle-room-e2e-encryption` in a group, the keys loaded unless the room
  is encrypted already, and not a federated room: the desktop shows the
  item disabled there, the web says `E2E_unavailable_for_federation`). Through the room's queue as `set_archived`
  (`rooms.saveRoomSettings {rid, encrypted}`, the wait for the change,
  applied when it does not come). Switched on with the keys loaded, the
  device makes the room's first key. `Refused { NotAllowed }` where not
  offered, with nothing sent. Confirm first (`e2e.enable_room_body`,
  `e2e.disable_room_body`).
- `RoomEncryption.can_reset_key` and `Room.reset_encryption_key()`: a new
  room key (`e2e.resetRoomKey`) where the room is encrypted with a key id
  this device does not hold usable (`room_menu::can_reset`: keys loaded,
  the permission, the room's key `WaitingKeys`, failed or not started).
  The answer comes with the key `Ready`. Offered in a federated room too,
  as on the desktop (the web reaches it only from the switch, which it
  disables there). Refused with nothing sent:
  `EncryptionNotWaiting` (keys not loaded, or a reset of this room's key
  runs), `EncryptionRoomNoKey` (no key
  yet, `e2e.reset_no_key`), `NotAllowed`. Confirm first
  (`e2e.reset_room_key_body`).
- A new private group: `NewRoom.encrypted` (Find and create, above). A
  direct message a server encrypts by default gets its first key from this
  device and is written and read encrypted like any encrypted room.

Not built yet: read receipts of
encrypted rooms, search in encrypted rooms. On Android the account
screen offers the passphrase change and the own keys' reset (through the
profile screen's second factor), the room details a room's switch and its
key reset, and a new private group's form the "Encrypted" switch
(`mobile/android/README.md`, End-to-end encryption, Room details and
Finding and starting conversations).

On Android (`mobile/android/README.md`, End-to-end encryption) the app
shows what the snapshots say and decides nothing of it: a banner above the
room list per `AccountSnapshot.encryption`, the passphrase sheet
(`encryption_unlock`), a full-screen, secure window for a generated
passphrase (`encryption_passphrase`, `encryption_passphrase_saved`), the
key mark and the body of an encrypted room, the lock of a decrypted row and
a placeholder per reason, the composer's line per `EncryptionBlock` (the
field itself under `KeysLoading`), the
composer's lock (`SendEncryption::Encrypted`) or the desktop's line that
messages go unencrypted (`NotEncrypted`), no attach button on
`UploadAvailability::Encrypted`, and
`encryption_pending_passphrase` asked before a sign-out and before a
server's removal (a failed or slow ask counts as `true`). `Loading` is no
change of state for these screens: every suspension and session restart
passes through it. `SearchHit` and the thread list's rows carry no
decrypted mark, so the message lists show no lock.
The question stands in the composer's place (`QuestionPanel`) and in the send
sheet, and an open lock beside the time of a row with `open_lock`.

#### Refusals

`FfiError::Refused { refusal }` (inside records `ErrorKind::Refused`): the
server or one of the facade's rules refused an action and nothing was done.
It carries no text: the server's sentence can repeat what the user typed (a
room name, a command's parameters), so the facade passes none, and the kind
chooses the sentence: on iOS through `ErrorInfo.text()`, on Android in
`ErrorText` (Sentences of errors, under Localisation). Later versions add
kinds: each gets its own sentence in both tables, whose `match` and `when`
have no default branch that would hide one. `Refusal`, with the sentence each wants:

| Kind | When | Sentence |
|---|---|---|
| `NotAllowed` | a permission is missing or a server rule forbids it: `error-not-allowed`, `error-action-not-allowed`, `error-not-authorized`, `[error-unauthorized]`, an HTTP 403, an HTTP 401 that is not about the session; the own status: a status, custom status or text the server does not offer (checked first by the facade, then `error-status-not-allowed`); the own profile: `set_avatar`, `reset_avatar` without `Accounts_AllowUserAvatarChange`; `delete_own_account` without `Accounts_AllowDeleteOwnAccount` | "You are not allowed to do this here." |
| `MessageLocked` | the edit time limit passed (`error-message-editing-blocked`); a delete past it is answered as `NotAllowed` (the server does not tell them apart) | "This message can no longer be changed." |
| `RoomNotWritable` | the room does not take the user's messages: refused by the facade from the room's state (also when the user is not a member), or by the server (read-only, archived, muted, blocked; the server answers a send of a non-member with `error-not-allowed`, which is `NotAllowed`) | the header's `send` reason, else "You cannot write in this room." |
| `CommandNotSent` | the text is a slash command (`send`, `retry_send`, `edit`) | none for a `send` without quotes: run it with `Room.run_command`; else "Commands cannot be sent as a message." (keep the text) |
| `MessageGone` | the message is not a row of this room (deleted meanwhile, never loaded, an id of another room), or the server no longer has it (`error-message-not-found`, `error-invalid-message`, "No message found"); `Room.locate`: a message of another room or one the user may not read (`error-not-allowed`) | "This message no longer exists." (refresh the menu) |
| `NotSent` | the message is not on the server yet: `Sending`, `Failed`, or `ephemeral` | "This message has not been sent." (offer retry or discard for a failed one) |
| `Encrypted` | the message is end-to-end encrypted and this version does not give its link; `Room.search`, `Room.thread_list` and `Room.files` with a text in an encrypted room (the server cannot search it) | "Not available for encrypted messages." (for a search: "Messages of encrypted rooms cannot be searched.") |
| `MaybeEncrypted` | the same calls in a room that was or may have been encrypted, before the person agreed to readable text in it | the desktop's `e2e.search_asks` |
| `EncryptionUnknown` | the same calls while it is not known whether the room is encrypted | the desktop's `e2e.search_unknown` |
| `EncryptedTooLarge` | `send`, `retry_send`, `edit` in an encrypted room: the encrypted message would be larger than a client keeps | "This message is too long to send." |
| `EditUnreadable` | `edit`, `edit_source`: the encrypted message is not decrypted on this device | the desktop's "This encrypted message cannot be edited here" |
| `EditUnavailable` | `edit`, `edit_source`: the room's key is not usable for an edit; `edit` of a message that was shown decrypted when its edit began and is not any more | the desktop's "Encrypted messages can't be edited until the room's encryption key is available" |
| `EditStartUnknown` | `edit` of a message that is not shown decrypted, whose beginning is not known (the app was restarted under it), in a room that was encrypted | "The app was restarted during this edit. Copy your text, cancel, and edit the message again." |
| `EncryptionChanged` | `send`, `retry_send` with `only_encrypted`: the text would go out readable (its sentence there: `mobile.composer.less_secret`); `Room.write_unencrypted`: the question the person answered is not the open one any more; `send_file`, `retry_upload`, an upload's start: the file would go out readable in an encrypted room and `FileOptions.readable` was not set; before the confirm of a file that went as it is: the room encrypts by then (`retry_upload` sends it encrypted) | "The encryption has just changed. Look at what the room says now." |
| `ChangedMeanwhile` | `edit` alone: the message's text is another than `base` says | "This message was changed elsewhere meanwhile. Saving again replaces that text." (then call without `base`) |
| `CatchingUp` | `edit` alone: connected, but the newest messages are still on their way, so the edit cannot be judged yet | "The newest messages are still being loaded: nothing was changed. Save again in a moment." (keep the text and the `base`) |
| `EditPlaintextRefused` | `edit`, `edit_source`: a plaintext message in an encrypted room where new messages do not go out unencrypted | the desktop's "This message was sent unencrypted and cannot be edited in an encrypted room" |
| `FileHashMismatch` | `download`, `fetch_asset`: a decrypted encrypted file does not match its hash; nothing kept | the desktop's "The decrypted file does not match its checksum" |
| `FileKeyMissing` | `download`, `fetch_asset`: an encrypted file's address whose key this account does not hold; no request | the desktop's "The key of this encrypted file is not available" |
| `ImageTooLarge` | `fetch_asset`: an encrypted picture over 8 MiB (use `download`) | the desktop's "The image is too large" |
| `FilesMustBeEncrypted` | `send_file`, `retry_upload`: files may not go unencrypted into this encrypted room and this device cannot encrypt them now (`RoomHeader.upload` `Encrypted`) | the desktop's "Files cannot be sent unencrypted in an encrypted room" |
| `ThreadsOff` | threads are turned off on the server (`Threads_enabled`): `open_thread`, a reply, a thread page, `follow_thread`, `thread_list` | "Threads are turned off on this server." |
| `UnknownEmoji` | `react` with a reaction that is neither a key of the message nor an emoji of the server | "This emoji is not available on this server." |
| `FileTooLarge` | `download`: the file is larger than the `max_bytes` the host passed; `send_file`: larger than `FileUpload_MaxFileSize` (`error-file-too-large`); `set_avatar`: larger than `OwnProfile.avatar.max_bytes` | "This file is too large." |
| `UploadsOff` | `send_file`, `retry_upload`: the server takes no files here (`FileUpload_Enabled`, or `FileUpload_Enabled_Direct` in a direct message; `RoomHeader.upload`) | "Files cannot be sent here." |
| `FileEmpty` | `send_file`, `set_avatar`: the file is empty | "This file is empty." |
| `FileTypeNotAllowed` | `send_file`: the server does not take files of this type (`error-invalid-file-type`); `set_avatar`: not png, jpeg, gif or webp | "Files of this type cannot be sent here." |
| `TooManyUploads` | `send_file`: the account has 50 uploads waiting, running or failed | "Too many files are waiting to be sent." |
| `NameTaken` | `create_room`: a room of that name exists, possibly archived (`error-duplicate-channel-name`, `error-archived-duplicate-name`) | "This name is taken." |
| `NameInvalid` | `create_room`: the server's name rules refuse the name (checked first by the facade, then `error-invalid-room-name`) | "This name cannot be used." |
| `WrongJoinCode` | `Room.join`: the room asks for a code and it was missing or wrong (`error-code-required`, `error-code-invalid`) | "The code is wrong." (keep the field, ask again) |
| `UnknownUser` | `Account.user_card`: the server knows no user of that name or does not show them ("User not found."); `Room.member_action` and a name of `Room.invite` (`error-invalid-user`, `error-user-not-found`, `invalid-user`) | "This user was not found." |
| `LastOwner` | the room would be left without an owner: `Room.leave`, `/leave` through `Room.run_command` (the user is the room's last owner, `error-you-are-last-owner`); `Room.member_action` taking the owner role from the last owner or removing them (`error-remove-last-owner`, `error-you-are-last-owner`) | leaving: "You are the last owner of this room. Name another owner before leaving it."; a member action: "This member is the room's last owner. Name another owner first." |
| `UnknownCommand` | `Room.run_command`: the server has no such command (not in `commands.list`, or its "The command provided does not exist (or is disabled).") | "There is no such command." (keep the text) |
| `AppCommand` | `Room.run_command`: the command belongs to an app installed on the server (it may answer with a dialog this app cannot show yet) | "This command cannot be run in this app yet." (keep the text) |
| `PasswordRejected` | `change_password`: the server refused the new password: the current one (`error-password-same-as-current`), one used before (`error-password-in-history`), or against its policy (`error-password-policy-not-met`); the kept policy is dropped | "This password cannot be used. Choose another one." |
| `SecondFactorRequired` | `change_password`, `change_email`: the change needs another second factor than the one passed (checked before sending), or the server asked for another one than the one sent (the user's factors or the server's settings changed meanwhile): read `profile()` again and ask for its factor | "Confirm the change again." |
| `EncryptionNotWaiting` | an encryption call that does not fit `AccountSnapshot.encryption` (End-to-end encryption) | "Your encryption keys are not loaded" (follow the state) |
| `EncryptionPassphraseWrong` | `encryption_unlock`: the passphrase is wrong | "Incorrect E2E password" |
| `CallsNoProvider` | `video_call_options`, `start_video_call`, `join_video_call`: the server has no app for video calls (`no-videoconf-provider-app`; a server that has just started says so too, until its apps run); nothing was started | the desktop's "Conference call apps can be installed in the Rocket.Chat marketplace by a workspace admin." (`videoconf.no_provider_body`) |
| `CallsNotEnabled` | the same calls: the server's call app is not chosen, not configured or not available (`no-active-video-conf-provider`, `video-conf-provider-not-configured`, `video-conf-provider-unavailable`), or, for a join, its apps are still starting (`apps-engine-not-loaded`); nothing was started | the desktop's "A workspace admin needs to enable the conference call feature first." (`videoconf.not_configured_body`) |
| `CallOver` | `join_video_call`: the call ended, or the server does not know it or does not show it to the user (`invalid-params`) | "This call has ended or is no longer available." |
| `CallLinkRefused` | `join_video_call`: the provider's address is not one this app opens | the desktop's "The call link is not a secure web address." (`videoconf.bad_url`) |
| `ForwardRefused` | `open_target_for` with `Forward`, `send` with `forwarding`: the room takes no forwarded message (read-only for the user, encrypted, an omnichannel conversation) | the desktop's `quick_switcher.forward_refused` |
| `MessageIdRefused` | `send` with `SendOptions.id`: not an id of `new_message_id`, or one of a message of somebody else or in another room; nothing was made | "The message was not sent. Send it again." (with a new id) |
| `Other` | any other refusal of the server (a code without a kind of its own); `open_target`: a user name nobody has; `delete_own_account` while another deletion of the account runs | "The server refused this." |

Where it applies: the errors of a send (`Delivery::Failed`), of an upload
(`UploadState::Failed`), of a history
page (`history_error`, `load_older`), of `mark_read` and of the message
actions (`FfiError::of_action` in `error.rs`; `FfiError::of_write` for the
writes that `may_have_happened` speaks of: the changes of a message, the
member actions, blocking a person and the reports. It differs only where the
request is known not to have arrived: `NotConnected` or `Refused { Other }`,
never a transport error). An answer of the server with an error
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
   a.title)` and its definition), `Timeline.kt` (`RowTexts.attachment`)
   and `RoomTimelineTest.kt` (their asserts).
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
9. When a change of a message fails, ask `FfiError.may_have_happened()` first
   and then say `mobile.action.maybe_done`, never "couldn't"; the edit keeps
   its text and the delete its question (an edit may say
   `mobile.composer.edit_maybe_saved`). After `mark_unread` the room is left
   already: say `mobile.action.maybe_unread`, with the room's name. A delete
   tried again may answer `MessageGone`: the message is gone, so the question
   closes.
10. `edit` takes `base`, what `edit_source` gave (`None` by default: as
    before). Keep it with the edit, also where the edit is saved over the end
    of the process, and drop it after `Refused { ChangedMeanwhile }` (new),
    which exhaustive `when`/`switch` need a branch for.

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
   `MessageRow.thread_unsent` (an `UnsentMark`, as `RoomRow.unsent`): the
   thread holds a reply of the user's that was not sent and has no row in the
   room (one also sent to the room says it itself there). Say it beside the
   count, beside "0 replies" where `thread` is `None` (the reply would be the
   thread's first): alone it would read as if the message itself was not sent.
   `None` inside a thread and while threads are off.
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
   `RoomSession.beginJump` before the first layout, `endJump` once the list
   landed), so that the newest replies laid out first do not
   mark the thread read (item 9). Wait for `first_page_loaded`, call
   `load_older` while the row is not in `rows` and `has_more_before` is
   true, stop on an error (`RateLimited` included) and show the thread at
   its newest reply, as when the row is never found.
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
   stops doing so; the call still works, for an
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
    "Retry", which calls `load_older`; one on its way
    (`thread.parent_loading`): a progress line.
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
   confirmation does not say it; the iPhone tells it by ear alone).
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

#### Changes for hosts in the files slice

What a host adapts to after the slice that added files (downloads, then
sending files):

1. New call `Account.download(url, name, max_bytes, listener)` answering
   `DownloadedFile { path, content_type, size }` (Downloads, above). Kotlin
   `account.download(url, name, maxBytes, listener)` with nullable `name`,
   `maxBytes` and `listener`; Swift `download(url:name:maxBytes:listener:)`.
   Pass an attachment's `full_url` (else `url`) and its `name`.
2. New foreign trait `TransferListener` with one method,
   `on_progress(done, total) -> Result`; an error from it cancels the
   download (Swift's way to cancel).
3. `FfiError` and `ErrorKind` have a new variant `Storage { failure }` with
   the new enum `StorageFailure` (`Full`, `Denied`, `Other`); `Refusal` has
   a new kind `FileTooLarge`. An exhaustive `when`/`switch` over them breaks
   until each has its sentence.
4. Where a downloaded file may be opened from: `path` is inside
   `HostDirs.cache_dir`, private to the app. Open it for reading, or hand
   it to another app through the platform's sharing (Android: a
   `FileProvider` URI for that path, read permission granted; iOS: the
   share sheet or a document interaction with the URL). To save it where
   the user picks, copy it. Never write to it, never keep the path for
   later: the facade removes the file at a sign-out and, unused for 24
   hours, at the next `start`; ask `download` again (it answers from the
   disk while the file is there).
5. Choose the viewer or decoder by `content_type`, never by the name's
   extension; never hand an SVG to a decoder that renders it (as for
   `fetch_asset`).
6. The Android app keeps `fetch_asset` for thumbnails, avatars and emoji;
   it must not open or share a file from bytes of `fetch_asset` (8 MiB at
   most) any more.
7. New calls of `Room` (Sending files, above): `send_file(file, options)`
   answering the upload's id (Kotlin `room.sendFile(file, options)`, Swift
   `sendFile(file:options:)`), `uploads()` (synchronous),
   `cancel_upload(id)`, `retry_upload(id)` (both async), `discard_upload(id)`
   (returns at once). New records `FileToSend { path, name, mime, width, height }` (all
   but `path` and `name` default to null), `FileOptions { text, description }` (both default to
   null), `UploadRow { id, name, size, sent, state, asks, maybe_sent }` (`maybe_sent`
   default false), enum `UploadState`
   (`Waiting`, `Uploading`, `Failed { error }`).
8. `RoomObserver` has a new method `on_uploads(uploads) -> Result`: every
   implementation must add it (Kotlin and Swift fail to compile until then).
   Each handle gets a first list (possibly empty) once open.
9. `RoomHeader` has two new fields: `upload` (enum `UploadAvailability`:
   `Allowed`, `Off`, `OffInDirectMessages`, `Blocked`) and
   `upload_max_bytes` (nullable). Show the attach button only for `Allowed`
   (for `Blocked` the composer is disabled anyway); refuse a picked file over
   `upload_max_bytes` before copying it.
10. `Refusal` has four more kinds: `UploadsOff`, `FileEmpty`,
    `FileTypeNotAllowed`, `TooManyUploads` (and `FileTooLarge` now also
    comes from `send_file` and from a failed upload's error). An exhaustive
    `when`/`switch` breaks until each has its sentence (Refusals, above).
11. `AccountNotice` has a new variant `UploadFailed { rid, tmid }`: tell the
    user a file of that room (thread) was not sent; its row waits, failed,
    in that room's uploads.
12. What the host does with the file: pass a path it may read for as long
    as the upload is listed (a copy of the picked document in its cache;
    the facade never deletes it), delete the copy once the row has left the
    list or the account signed out, and keep it for a failed row (a retry
    reads it again). No "also to the room" for a thread's file.
13. Uploads go on across `suspend`, the encrypted ones too; a host that
    wants them to finish in the background keeps the process alive its own
    way (Lifecycle) for as long as `uploads_active` is above 0, and shows
    `uploads_summary()` meanwhile. Android does from version 14 on
    (Uploads in the background); the iPhone app asks iOS for the time it gives
    an app that leaves the screen, some tens of seconds.
14. A waiting upload is checked again when its turn comes (and a retry
    too): a room that turned encrypted, read-only or without uploads
    meanwhile, or a file that is no longer a regular file, turns the row
    `Failed` with that error (`EncryptionRequired`, `Refused { ... }`,
    `InvalidArgument`) without sending; show it as any failed row.
15. The uploads of a room the account no longer has leave the lists
    without a notice (the handle gets `on_closed(Gone)` after an empty
    list); the host drops its copies of those files as for a cancelled
    row.
16. `FileToSend.path` must be absolute: a relative path is
    `InvalidArgument`.
17. A row `Failed` with `Network` or `Timeout` may already be posted (the
    confirm's answer was lost): a retry looks for it first and never posts a
    file again unseen (`maybe_sent`).
18. A downloaded file is keyed by the signed-in user too: after another
    user signed in on the account, the same address is downloaded again
    (the earlier user's files are removed anyway).

#### Changes for hosts in the find slice

The reads (the writes add their own items):

1. New calls of `Account` (Finding and starting conversations, above):
   `find(text)` (Kotlin `account.find(text)`, Swift `find(text:)`),
   `directory(query)`, `check_room_name(name)`, all async.
2. New records `FindResults`, `FoundRoom`, `FoundPerson`, `UserRow`,
   `DirectoryQuery`, `DirectoryPage`, `DirectoryRow`, `Abilities`; new
   enums `DirectoryKind`, `DirectorySort`, `DirectoryRowKind`, `NameCheck`.
3. `AccountSnapshot` has a new field `abilities` (code that builds an
   `AccountSnapshot` positionally, such as fakes, adds it): show the "new
   channel", "new private group", "new direct message" and directory
   entries by it.
4. A `FindResults` with `complete` false is a partial answer, not an error:
   show the rooms and say that the server's part is missing (after
   `retry_after_ms` when set). A find replaced by a newer one ends
   `Cancelled`: ignore it.
4a. Page the directory by `DirectoryPage.next_offset` (start at 0, stop
   when it is `None`), never by the number of rows shown (code that builds
   a `DirectoryPage` positionally, such as fakes, adds `next_offset`).

The writes:

5. New calls: `Account.open_target(target, observer) -> Room` (Kotlin
   `account.openTarget(target, observer)`), `Account.create_room(room) ->
   String` (`createRoom`), `Room.join(code)` (`room.join(code)`), all async.
6. New types: the enum `RoomTarget` (`Room { rid }`, `Name { name }`,
   `User { username }`, `Users { usernames }`), the records `NewRoom
   { private, name, topic, members, read_only, broadcast }` and `JoinOffer
   { code_required }`.
7. `RoomHeader` has a new field `join: JoinOffer?` (code that builds a
   `RoomHeader` positionally, such as previews and fakes, adds it): show a
   "Join" button in place of the composer when it is set, with a code field
   when `code_required`.
8. New refusal kinds `NameTaken`, `NameInvalid`, `WrongJoinCode` (an
   exhaustive `when` over `Refusal` needs a sentence for each; Refusals,
   above).
9. What can now be opened that could not before: a row of `find` or of the
   directory that the user has not joined (a preview), a person (their
   direct room, made when needed), a mention's `@user` target
   (`MentionRef` of kind `User`: `User { username: target }`) or `#room`
   target (kind `Room`: `Name { name: target }`),
   and a permalink's room (`Room { rid }`) that is not in the room list.
   `open_room` still opens only the account's own rooms.
10. A preview leaves no trace: once its handle is detached the room is not
    kept; do not cache its id as one of the account's rooms. After a
    successful `join` the same handle goes on as a member's. A preview the
    server does not let the user read (not loaded, not loading, no error)
    asks to join, not to wait. A thread header has no `join`.
10a. `RateLimited`, `Network`, `Timeout` or `Server` from `create_room`
    or `join` may follow a write the server carried out: say so ("the room
    may have been created; it appears in your list"), do not offer a blind
    retry of a creation. Both calls can take up to 10 seconds when the
    server made the room or joined the user but the subscription could not
    be read at once: keep the progress shown, with no shorter timeout of
    your own. The same errors from `open_target` with `User` or `Users` may
    follow a direct message the server made: a retry finds it.
11. The Android app must add: the targets for found rows, directory rows,
    people, mentions and permalinks (through `open_target` in place of
    `open_room` where the room may be missing); the "new channel" and
    "new private group" form (name field with `check_room_name`, topic,
    members, read-only, broadcast) by `Abilities`; a "new direct message"
    entry by `Abilities.create_direct`; the Join button and code prompt by
    `RoomHeader.join`; sentences for the three new refusals.

#### Changes for hosts in the search slice

1. New call `Room.search(text, offset) -> SearchPage` (Kotlin
   `room.search(text, offset.toUInt())`, Swift `search(text:offset:)`),
   async, on a room's handle (Searching a room and showing a message,
   above).
2. New records `SearchPage { hits, next_offset }` and `SearchHit
   { message_id, thread_id, ts_ms, author, text, files, edited }`.
3. Page by `next_offset` (start at 0, stop when it is `None`), never by
   the number of hits. A blank text needs no call: it answers an empty page.
4. Debounce the typing: the server allows about 10 searches a minute; on
   `RateLimited` say so and offer the search again after `retry_after_ms`.
   `InvalidArgument` from the server's side means the pattern (a
   `/regex/`) could not be run: say so, keep the text. A cancelled search
   (the user typed on) is simply dropped by cancelling its coroutine.
5. A hit with `thread_id` is a thread's reply: show it by opening that
   thread (`Account.open_thread(rid, thread_id)`) and calling
   `reveal(message_id, ts_ms)` on that handle; a hit without it is shown
   with `reveal` on the room's handle.
6. The Android app must add: a search field in the room (from the room's
   top bar), the hits as a list (author, time, the one-line text, a file
   mark, an edited mark), paging at the end of the list, a sentence for
   `Refused { Encrypted }` and for `Refused { NotAllowed }`, and opening a
   hit as item 5 says.
7. New call `Room.reveal(message_id, ts_ms) -> Reveal` (Kotlin
   `room.reveal(id, tsMs)`, Swift `reveal(messageId:tsMs:)`), async, on a
   room's or a thread's handle, and the new enum `Reveal { Shown,
   NotLoaded, Gone }` (Searching a room and showing a message, above). On
   `Shown` scroll to the row of `message_id` in the snapshot the handle
   already has and highlight it for a few seconds; the call may take
   several pages, so show that it is loading (the timeline's
   `loading_before`) and let the user cancel it by leaving.
8. A quoted message and a link to a message (a server permalink with
   `?msg=`) can use `reveal` in place of the host's own paging with
   `load_older`: a quote's id and time, a link's id alone (`ts_ms`
   `None`). "Jump to the first unread" needs it only for the scroll:
   `first_unread_id` is always a loaded row (`Shown` at once); while the
   reading state is `OlderMessages` the facade names no message to seek,
   so the host pages with `load_older` until `first_unread_id` is set, as
   before.
9. `NotLoaded` means the message could not be brought into view: more
   than 20 pages back that the seek asked for (about 1,000 shown messages;
   pages that followed by themselves do not count: after 200 of them in a
   row the seek asks the next itself, and that one counts) or more than
   100 history requests in all while it ran, not where its time says
   (deleted, or a reply only its thread shows), or a message the timeline
   does not show. Say so ("The message is not loaded", the desktop's
   `room_timeline.jump_not_loaded`); `Gone` ("The message was deleted").
   A host that wants to go further back can call `load_older` and
   `reveal` again (each call starts new counts). `Cancelled`: a newer
   `reveal` on the handle replaced this one; ignore it. `NotConnected`
   after a suspension: the app went to the background mid-seek; say
   nothing, the call may be made again when the app is in front. A page's
   error ends the seek with that error, which the timeline also shows as
   `history_error`: say it as for `load_older`; a new call retries.
   `UnknownRoom`: the handle was detached or its room or thread ended (its
   `on_closed` says why); say nothing more.
10. New call `Account.link_target(url) -> LinkTarget?` (Kotlin
    `account.linkTarget(url)`, Swift `linkTarget(url:)`), async, and the
    record `LinkTarget { target: RoomTarget, message_id }`; new call
    `Room.locate(message_id) -> MessagePlace` (Kotlin `room.locate(id)`,
    Swift `locate(messageId:)`), async, and the record `MessagePlace
    { thread_id, ts_ms }` (Searching a room and showing a message, above).
11. On a tap on a link in a message, ask `link_target` first. With an
    answer: open its `target` with `open_target`, call `locate(message_id)`
    on the room's handle, then open the thread when `thread_id` is set and
    call `reveal(message_id, ts_ms)` on that handle, else `reveal` on the
    room's handle. Without an answer the link goes to the browser as
    before. Never decide by yourself which link is a permalink: that is the
    core's rule. `Refused { MessageGone }` from `locate`: say the message
    was not found ("deleted or not visible to you"); `NotLoaded` from
    `reveal` as in item 9.
12. A quote's tap uses the same two steps (`locate`, then `reveal` on the
    right handle) when the quote does not say whether it is a thread reply;
    a search hit already carries `thread_id` and `ts_ms` (item 5) and needs
    no `locate`.
13. `load_older` (room and thread handles) may answer `true` with nothing
    new shown: pages that show nothing (hidden thread replies, hidden
    system and `command` messages) follow by themselves at most 200 in a
    row, also after a room's first page (a room whose newest messages are
    all hidden may open with no rows and `has_more_before`), and a thread
    page that added no reply asks nothing more by itself. While
    `has_more_before` is `true`, the top of the list is on screen and no
    page is loading, a host offers to load again (a row "Load older
    messages" the user taps, or its own trigger): it never decides
    "already asked for this reach of the top" by the oldest row alone, or
    a room whose newest messages are all hidden stays empty. Loops of a
    host that page (a jump to the first unread, a quote) go on after a
    `true` without waiting for the list to move.
14. New call `Room.quote_target(message_id, quoted_message_id) ->
    LinkTarget?` (Kotlin `room.quoteTarget(id, quotedId)`, Swift
    `quoteTarget(messageId:quotedMessageId:)`), async, on the handle that
    shows the row. A quote's tap asks it first: with an answer open the
    target as a link's (item 11); without one locate the message in this
    room (item 12).
15. `LinkOutcome.OpenRoom` gains `message_id` (Kotlin `messageId`): with
    one, once the room is open, go on with `locate` and `reveal` as for a
    link's target (item 11).
16. `SearchHit.text` (also of `Room.message_list`) no longer starts with
    the address of a quoted message: the leading quote links are left out
    as in the timeline; a message that is only quotes has an empty text.
    A thread list row's and a `tshow` row's text change the same way.

#### Changes for hosts in the search-all slice

1. New call `Account.open_message_search(observer) -> MessageSearch`
   (Kotlin `account.openMessageSearch(observer)`, Swift
   `openMessageSearch(observer:)`), async, and the foreign trait
   `MessageSearchObserver { on_search(snapshot), on_closed(reason) }`
   (Searching all rooms, above). Open it when the search screen opens and
   end it when the screen goes for good (Kotlin `use {}` or `detach()`,
   Swift `detach()`); one per account: opening a second ends the first
   with `on_closed(Replaced)`.
2. Call `set_query(text)` after a pause in typing (about half a second),
   not at every key stroke; a blank text clears the screen. Keep the
   returned serial and show a snapshot only when its `serial` is the
   newest one asked (an older query's snapshot may still arrive between).
   On `NotConnected` show the offline sentence and call it again once the
   account is online; `InvalidArgument` means the text is too long.
3. Show `groups` as sections: the room's avatar, `name` and kind, its
   five `hits` (author, time, the one-line text, a file mark, an edited
   mark), and "show all `count`" when `count` is over five, which lists
   `room_hits(rid, serial)` with the `serial` of the snapshot on screen
   (an empty answer: a newer snapshot is coming; show it when it does).
   When `cut` is set, add "more in this room", which
   opens the room and its own search (`Room.search`) with the same text.
   After the hundredth group say how many rooms more (`groups_more`).
4. Open a hit by the room's id (`Account.open_room(rid, observer)`), or
   for a reply by its thread (`Account.open_thread(rid, thread_id)`), then
   `reveal(message_id, ts_ms)` on that handle, as for the room search.
5. A status line for the phase and the counters: "Searching N of M
   rooms" (`rooms_done`, `rooms_total`; without numbers while
   `rooms_total` is 0), with the account's connection
   when it is not `Online` (the search waits for it); "Waiting for the
   server" (`Waiting`); on `Done` and `Stopped` the found count, then,
   when not zero, "N rooms could not be searched" (`rooms_failed`), on
   `Stopped` the reason (as in the section above; `TooMany`: "Too many
   results: narrow the search") and "N rooms were not searched"
   (`rooms_total - rooms_done`), "N rooms that are, were or may have been encrypted are not searched"
   (`rooms_encrypted`), "N less active rooms are not searched"
   (`rooms_skipped`).
6. On `on_closed(SignedOut)` leave the screen; on `on_closed(Replaced)`
   nothing (another screen took the search).
7. The Android app must add: a search of all rooms (from the room list's
   top bar) built from items 1 to 6, its strings in the mobile locales.

#### Changes for hosts in the details slice

1. New calls on a room's handle, all async (Room details, above):
   `Room.details() -> RoomDetails` (Kotlin `room.details()`, Swift
   `details()`), `Room.members(query) -> MembersPage`,
   `Room.message_list(kind, offset) -> SearchPage` (Kotlin
   `room.messageList(kind, offset.toUInt())`), `Room.files(query) ->
   FilesPage`; on the account `Account.user_card(who, rid) -> UserCard`
   (Kotlin `account.userCard(who, rid)`, Swift `userCard(who:rid:)`), `who`
   a `UserRef` (Kotlin `UserRef.Id(userId)` or
   `UserRef.Username(username)`).
2. New records and enums: `RoomDetails`, `RoomActions`, `MembersQuery`,
   `MembersPage`, `MemberRow`, `MessageListKind`, `FilesQuery`,
   `FilesPage`, `FileRow`, `FileKind`, `FileShape`, `UserCard`, `UserRef`.
3. `RoomHeader` has a new field `details_digest` (Kotlin `detailsDigest`):
   the Android app's `RoomFixtures.kt` and every other `RoomHeader` it
   builds must pass it (0 will do in a fixture). `Refusal` has a new kind
   `UnknownUser`: give it its own sentence (`mobile.refusal.unknown_user`,
   "This user was not found.") in the exhaustive `when`.
4. The Android app must add: a details screen opened from the room's top
   bar (the avatar, name, kind and marks, the topic, announcement and
   description with their line breaks, the member count, entries to the
   lists below, the actions `RoomActions` offers, which the writes of this
   slice carry out); it calls `details()` when it opens and again when the
   room handle's `on_timeline` brings another `header.details_digest`.
5. The members: a list with a search field (debounce the typing, as for
   search) and an "online only" switch, paging by `next_offset` at the end
   of the list (never by the number of rows), the row's name, `@username`,
   presence dot and role chips (`owner`, `moderator`, `leader` with the
   host's own labels), "Showing n of `total`"; a tap opens the user's
   card. `Refused { NotAllowed }`: "You are not allowed to see the
   members of this room."
6. The three message lists (pinned, starred, mentions): as the search's hit
   list, and a hit opens as a search hit does (`reveal` on the room's
   handle, or in its thread when `thread_id` is set).
7. The files: the type chips (`FileKind`), a name filter, the row's name,
   size, uploader and time, an icon by `shape`; a tap saves the file with
   `Account.download(url, name, …)` and offers to open or share it (a
   picture may be shown first with `fetch_asset(url)`); a row with an
   empty `url` (an encrypted upload not readable here) cannot be opened:
   say so.
8. A user's card, from a member row or a message's avatar or author name
   (by id: `UserRef.Id(row.userId)`, `UserRef.Id(author.userId)`), or a
   mention or a direct room's partner (by name: `UserRef.Username(…)`),
   with the room's `rid` when opened from a room: the
   avatar, name, `@username`, presence and status text, the role chips
   (`room_roles` first, then `roles`), the bio, the local time from
   `utc_offset_min`, and "Message" when `can_message` (`open_target(Room
   { rid: direct_rid })` when it is set, else `open_target(User
   { username })`). `Refused { UnknownUser }`: say the user was not found.
9. All four requests are cancelled with their coroutine; `RateLimited`:
   say so and offer the call again after `retry_after_ms`.
10. New calls on a room's handle for the actions the details screen offers
    (`RoomDetails.actions`): `Room.set_favorite(on)` (Kotlin
    `room.setFavorite(on)`, Swift `setFavorite(on:)`), `Room.hide()`,
    `Room.leave()`. Show only the actions offered; ask for a confirmation
    before Hide and Leave, as the desktop does (Leave as a dangerous
    action). Keep a busy mark on the action until the call returns (a call
    waits up to about 5 seconds after the server's answer for the room
    list to show it); cancelling the coroutine does not undo the action.
    Calls on one room run in the order they were made (quick taps on the
    star end as the last tap asked); one whose room is gone by its turn
    answers `UnknownRoom`.
    After `leave` the room's screens close by their `on_closed(Gone)`;
    after `hide` the room's screen may stay open (go back to the room list
    as the desktop does) and the room comes back to the list by itself
    with its next message.
11. `Refusal` has a new kind `LastOwner`: give it its own sentence
    (`mobile.refusal.last_owner`, "You are the last owner of this room. Name
    another owner before leaving it.") in the exhaustive `when`. After
    `RateLimited`, `Network`, `Timeout` or `Server` say the action may not
    have happened and let the room list tell (no automatic retry).

#### Changes for hosts in the people slice

1. New calls on a room's handle (Managing a room's people, above), all
   async: `Room.member_action(user_id, username, action)` (Kotlin
   `room.memberAction(userId, username, action)`, Swift
   `memberAction(userId:username:action:)`), `Room.invite(usernames) ->
   InviteOutcome`, `Room.invite_link() -> InviteLink` (Kotlin
   `room.inviteLink()`). An invite takes at most 50 names (`MAX_INVITES`
   of the Rust code is not in the bindings: use the number).
2. New records and enums: `MemberActions`, `RoleAction`, `MuteAction`,
   `IgnoreAction`, `MemberAction`, `InviteOutcome`, `InviteFailure`,
   `InviteStop`, `InviteLink`.
3. `RoomActions` has two new fields `invite` and `invite_link` (Kotlin
   `inviteLink`), `UserCard` a new field `member` (`MemberActions?`): the
   Android app's fixtures that build them must pass them (`false`,
   `false` and `null` will do). `Refusal` has two new kinds: `NotInRoom`
   (`mobile.refusal.not_in_room`, "This user is not a member of this
   room.") and `NoChange` (`mobile.refusal.no_change`, "Nothing changed:
   the member's roles are already so."): give each its own sentence in
   the exhaustive `when`.
4. The user's card opened from a room shows the actions `member` offers
   (none when it is `null`): the three roles as "Set as owner" / "Remove
   as owner" and so on by `RoleAction`, "Mute" or "Unmute" by
   `MuteAction` (both for `Either`), "Remove from room", "Ignore" or
   "Unignore". Ask for a confirmation before muting and before removing a
   member, as the desktop does, and before making an owner, which the
   desktop does not (`mobile.member.confirm_owner`: the row stands first,
   and a slip gives the room away). Keep a busy mark on the action until the
   call returns, then call `user_card` again: it shows the change (but see
   the read-only exception under `member_action`; the roles come from the
   server, the muted and ignored marks from the account's copy, which the
   call waited for). Read the card again
   whenever it opens: a mute or an ignore made from another client shows
   at its next read. After `Refused { NotInRoom }` close the card's
   actions; after `Refused { NoChange }` read the card again. Give
   `Refused { LastOwner }` after a member action its own sentence: "This
   member is the room's last owner. Name another owner first."
5. The members screen offers "Add people" when `RoomDetails.actions.invite`
   (a user search, up to 50 names: `Account.find` or
   `Room.suggest` with `@` give the user names) and calls `invite`; show
   who was added, each name in `failed` with its refusal's sentence, and
   when `stopped` is set its error's sentence, the `unsure` name as "may
   have been added" and the `not_tried` names as not added (offer them
   again). A server's default rate limit is ten calls a minute for an
   endpoint and an invite makes one call a name: an invite of more names
   stops with `RateLimited` and its `not_tried` list; offer that list again
   after the wait the error carries. It offers "Invite link" when `actions.invite_link`: call
   `invite_link()`, show the link with its expiry (`expires_ms`, "never"
   when `null`) and uses left, and offer to copy or share it. The link
   lets anyone join: never log it, never put it in a crash report or an
   analytics event, keep it out of saved UI state.
6. All three are writes: cancelling the coroutine or closing the screen
   (detaching the handle) stops only the wait (an invite goes on to its
   last name). When a member action fails ask
   `FfiError.may_have_happened()`: with `true` say
   `mobile.member.may_have_happened` and let the card or the members list
   tell (no automatic retry); with `false` nothing was done, so say why (a
   rate limit with its wait).

#### Changes for hosts in the settings slice

1. New calls on a room's handle (A room's settings, above), all async:
   `Room.settings() -> RoomSettings`, `Room.save_settings(changes)`
   (Kotlin `room.saveSettings(changes)`, Swift `saveSettings(changes:)`),
   `Room.set_archived(archived)` (Kotlin `room.setArchived(archived)`),
   `Room.delete()`.
2. New records and enums: `RoomSettings`, `SettingLocks`,
   `RoomSettingsChanges` (every field defaults to `null`/`nil`),
   `ArchiveAction`.
3. `RoomActions` has three new fields `edit`, `archive` (`ArchiveAction`)
   and `delete`: the Android app's fixtures that build them must pass them
   (`false`, `ArchiveAction.NOT_OFFERED`, `false` will do).
4. The room's info screen offers "Edit" when `actions.edit`: a form filled
   from `settings()`, each locked field shown and not editable, saving only
   the fields the user touched (or all: unchanged ones are not sent). Keep
   a busy mark until the call returns, then read `settings()` again. Give
   `Refused { NameTaken }` and `Refused { NameInvalid }` their sentences
   next to the name field.
5. "Archive" or "Unarchive" by `actions.archive`, and "Delete" when
   `actions.delete`, each after a confirmation as on the desktop (delete:
   "the room and all its messages are deleted for everyone"). After a
   delete the room's handles end with `Gone`: close the room's screens as
   after a leave.
6. All are writes: cancelling the coroutine stops only the wait. After
   `RateLimited`, `Network`, `Timeout`, `Server` or `Internal` say the
   change may have happened and read `settings()` or `details()` (no
   automatic retry); only `NotConnected`, a refusal and the argument
   errors mean it did not. After a refused save read `settings()` again:
   a refused save of several fields may have saved some of them, and
   `settings()` shows what the room holds.
7. A text field of the form is the room's own text when it is editable
   (prefill the editor with it as it is); a locked one shows its display
   form. Do not rework an editable text before saving it.

#### Changes for hosts in the input slice

1. New call on a room's handle (Suggestions while typing, above):
   `Room.suggest(text, cursor, ask_server) -> Suggestions?` (Kotlin
   `room.suggest(text, cursor.toUInt(), askServer)`, Swift
   `suggest(text:cursor:askServer:)`), and two plain functions:
   `apply_suggestion(text, start, end, insert) -> TextEdit` (Kotlin
   `applySuggestion(...)`) and `suggest_delay_ms() -> u32` (Kotlin
   `suggestDelayMs()`).
2. New records and enums: `Suggestions`, `Suggestion` (with
   `hint_key` and `subtitle_key`, item 6), `SuggestKind`, `SuggestIcon`,
   `TextEdit`.
3. Call `suggest(text, cursor, false)` at every change of the composer's
   text or cursor while the selection is empty (with a selection, show no
   list). Each call makes the one before moot: cancel the older coroutine
   (only the newest answer is shown). `None` hides the list; an empty
   `items` shows nothing either (keep the list hidden, or a quiet "no
   match" row for `@` once `pending` is false).
4. When the answer's `pending` is true, wait `suggest_delay_ms()` (250 ms)
   with no further change of the text or the cursor, then call
   `suggest(text, cursor, true)` for the same text and cursor and replace
   the list with its answer; a change meanwhile cancels the wait and the
   call (step 3 starts again).
5. A tapped item is applied only through `apply_suggestion(text,
   suggestions.start, suggestions.end, item.insert)`: set the field's text
   to `TextEdit.text` and its cursor to `TextEdit.cursor` (UTF-16 units),
   never by the host's own string edits. Hide the list after it.
6. Rows: `icon` first (`User`: the avatar from `fetch_asset(avatar_url)`
   with the presence dot; `Broad`: a group icon and the host's own hint,
   "notify everyone in the room" for `@all`, "notify the members online"
   for `@here`; `Room`: the avatar when `avatar_url` is not empty, else a
   `#` or a lock by `kind`; `Emoji`: the glyph; `CustomEmoji`: the picture
   from `fetch_asset(url)`; `Command`: a slash icon), then `title` and,
   when set, `subtitle` on a second, quieter line. A section title by
   `kind` (People, Rooms, Emoji, Commands) as the desktop's popup. A
   command's row may carry the server's i18n keys instead of texts:
   `hint_key` (show the host's translation of `room_composer.cmd.<key>`
   after the title) and `subtitle_key` (its translation as the second
   line), each only when the host's strings have that key (the desktop
   translates 28 of them: the mobile strings take its
   `room_composer.cmd.*` keys through `mobile/locales/allowlist.txt`,
   Localisation below), and nothing otherwise: never the key itself.
7. A slash command runs with the new `Room.run_command(text)` (Kotlin
   `room.runCommand(text)`, Swift `runCommand(text:)`; Running a slash
   command, above). When `send` answers `Refused { CommandNotSent }` and
   the message had no quotes, call `run_command` with the same text; keep
   the text in the field (and the send button busy) until it answers, clear
   it on `Ok`, show the refusal's sentence and keep the text otherwise.
   `NotConnected` means nothing was sent (also a connection that could not
   be made): say so and keep the text. After `RateLimited`, `Network`,
   `Timeout`, `Server` or `Internal` say that the command may have run (no
   automatic retry). Do not cancel the call when
   the user types on: it runs anyway. Run the call in a scope that outlives
   the screen (as an upload), not in the composer's own: a cancelled
   coroutine leaves the text in the field while the command still runs, so
   a second send would run it twice.
8. `Refusal` has two new kinds: `UnknownCommand` ("There is no such
   command.") and `AppCommand` ("This command cannot be run in this app
   yet.": commands of apps, which may answer with a dialog, are not there
   yet); give each its own sentence in the exhaustive `when`. The Android
   app does not compile against these bindings until it has them.
   `CommandNotSent` now means "run it with `run_command`" for a plain
   `send` (its sentence stays for `edit_message`, `retry_send` and a send
   with quotes).
9. Errors of `suggest`: `UnknownRoom` and `NotSignedIn` end the list;
   `NotConnected` and `CleartextNotAllowed` of the second pass keep the
   first pass's list as it was (with no "loading" mark). Commands of apps
   are not suggested.

#### Changes for hosts in the encrypted-files slice

1. `Attachment.encrypted` (default `false`): an encrypted file of a
   decrypted message; its `url` (and an image's `full_url`) opens only
   through this account's `download` and `fetch_asset`. Show it as
   encrypted; a tap saves it with `download(url, name, …)` as any file.
2. `RoomEncryption.files_encrypted` (default `false`): a file sent now goes
   out encrypted; say so near the attach button.
3. `UploadAvailability::Encrypted` now means "files may not go unencrypted
   here and this device cannot encrypt them": `send_file` answers
   `Refused { FilesMustBeEncrypted }`. A keyed encrypted room is `Allowed`.
4. New refusals: `FileHashMismatch`, `FileKeyMissing`, `ImageTooLarge`,
   `FilesMustBeEncrypted` (Refusals).
5. `FileRow` of an encrypted upload that decrypts: its decrypted `name`,
   `mime`, `shape` and a marked `url`; one that does not: empty `name` and
   `url`, `mime` `None`.

#### Reports and blocks

The desktop's reports (`crates/rustket/src/room/timeline/interact.rs`, the
user panel's report form) without their dialogs. The rules are the core's
`rustket_core::moderation` (`report_description`, `MAX_REPORT_CHARS`,
`can_report`, `block_offer`, `author_mark`); the facade's part is
`crates/rustket-ffi/src/account/rooms/reports.rs`.

- `Room.report_message(message_id, description)`: `chat.reportMessage`
  with the message's id, offered where `message_actions` lists `Report`
  (a sent message of someone else, not a system message, in a room the
  user is in). `Room.report_author(message_id, description)`:
  `moderation.reportUser` with the author of that message, where the
  list has `ReportUser` (the host passes the message, the facade takes its
  author's id). `Account.report_user(user_id, description)`: the same
  from the user's card (`UserCard.can_report`, `UserCard.user_id`; no room
  needed). Each sends one request and answers when the server did; nothing
  is published (the server keeps the report for its moderators: no row,
  no mark changes).
- The description is trimmed; empty after trimming is refused with
  `InvalidArgument` and nothing sent, and so is one over
  `report_max_chars()` characters (2,000 Unicode scalar values; a host
  that counts UTF-16 units stays within it at the same number): limit the
  field to it, nothing is cut.
- One report of a target at a time: a second call for the same message,
  or for the same user (from a message or from the card: one target),
  while the first is out is refused with `InvalidArgument` and sends
  nothing (it is not joined: its own text would be dropped). Keep the
  form busy until the call returns. A form closed while its call was out
  and sent again meets the first one still running: show that
  `InvalidArgument` as "a report is being sent" (its reason is a fixed
  English sentence), not as a wrong text.
- Refused with nothing sent: `NotSignedIn`; `Refused { NotAllowed }` where
  the menu or the card does not offer it (the user's own message or id, a
  system message); `Refused { NotSent }` for a pending or failed row;
  `Refused { MessageGone }` for a row the handle does not have (another
  room's message, a room message on a thread's handle outside the thread); `InvalidArgument` for an empty user id or one over
  255 bytes; `NotConnected` while suspended or without a client;
  `CleartextNotAllowed`. From the server: `Refused { MessageGone }` (it
  does not know the message), `Refused { UnknownUser }` (it does not know
  the user), `RateLimited`, the rest by `FfiError::of_write`.
  `FfiError.may_have_happened()` says whether the report may be filed all
  the same: with `true` say so and leave a second try to the person (it may
  report twice); with `false` nothing was filed.
- A report is a write: it runs in a task of its own that ends whatever the
  caller does (cancelling the coroutine stops only the wait); after a
  sign-out the caller still gets the server's answer to it.
- The description may name people: it reaches no log line, no error
  text, no snapshot and no `Debug` output. It is held only by the command
  and the request's task until the request ends.

#### Changes for hosts in the reports slice

1. New calls: `Room.report_message(message_id, description)` and
   `Room.report_author(message_id, description)` (Kotlin
   `room.reportMessage(messageId, description)`,
   `room.reportAuthor(messageId, description)`),
   `Account.report_user(user_id, description)` (Kotlin
   `account.reportUser(userId, description)`), all async; the free
   function `report_max_chars() -> u32` (Kotlin `reportMaxChars()`).
2. New enum entries: `MessageAction::Report`, `MessageAction::ReportUser`
   (listed after `Follow`/`Unfollow`, before `Delete`), `MemberAction::Block`,
   `MemberAction::Unblock`. New enums `BlockAction` and `Collapsed`. An
   exhaustive `when` over `MessageAction` or `MemberAction` needs the new
   entries. `Block` and `Unblock` are never in a `MemberActions` list: the
   card offers them by `UserCard.block`.
3. `UserCard` has two new fields at its end, `block` (`BlockAction`) and
   `can_report` (Kotlin `canReport`): a fixture that builds it
   positionally must pass them (`BlockAction.NOT_OFFERED`, `false` will
   do). `MessageRow` has a new field `collapsed` (`Collapsed?`, default
   `null`).
4. The menu offers "Report" (`room_timeline.act_report`) and "Report user"
   (`moderation.act_report_user`) by the list; each opens a form with a
   text field bounded by `report_max_chars()` (the desktop's
   `room_timeline.report_title`, `report_body`, `report_send`;
   `moderation.report_user_title`, `report_user_body`) and says
   `room_timeline.reported` or `moderation.user_reported` after `Ok`,
   `moderation.report_user_failed` or the error's sentence otherwise. The
   card offers "Report user" when `can_report`, and "Block" or "Unblock"
   by `block` (`moderation.block`, `moderation.unblock`; ask first before
   blocking, `moderation.confirm_block`; then `moderation.done_blocked`,
   `moderation.done_unblocked`).
5. A row with `collapsed` is drawn as one line until tapped
   (`room_timeline.message_ignored`, `moderation.message_blocked`).
6. Blocking from any room (later than the rest of the slice):
   `Account.block_person` (Kotlin `account.blockPerson(userId, username,
   rid, block)`) with `BlockOutcome` and `BlockIgnore`, and `UserCard` has
   `blocking` (`Blocking`) at its end: a fixture that builds it
   positionally passes `Blocking(BlockAction.NOT_OFFERED, false)`. In the
   direct room itself `block` stays the offer; from another room ask with
   `mobile.block.confirm_here` (`ignores`) or `mobile.block.confirm`, and
   say `mobile.block.done_here` (`Ignored`), `mobile.block.done_not_here`
   (`Refused`), `moderation.done_blocked` (`NotAsked`) or, with `failed`,
   `mobile.block.half`. Where `may_have_happened()` is `true` the outcome is
   not known: `mobile.block.half_unknown` (of `failed`:
   `ErrorInfo.may_have_happened()`) or `mobile.block.unknown` (of the
   call's error), until the card read again shows the change. A card
   without a room offers it too (`rid: None`: nothing is ignored).

#### Video calls

The server's video conferences (`docs/teams-videoconf.md`): a call's card in
the timeline, starting one and joining one. A call opens outside the app, in
the browser or in the provider's own app. The rules are the core's
(`rustket_core::videoconf`, `teams::video_call_button`); the facade's part is
`crates/rustket-ffi/src/account/calls.rs` and `calls/cards.rs`.

- **The card.** `MessageRow.call` is set on a system message that announces a
  call (its body, the system line, stays) and `None` on every other row, in a
  room and in a thread (its parent included). `VideoCallCard.state`:

  | State | Meaning | Draws |
  |---|---|---|
  | `Loading` | the server has not answered yet | a placeholder |
  | `Unavailable` | the server does not know the call or does not show it, or the message names a call of another room (anybody can post a message that names any call) | no buttons |
  | `Calling` | a direct call rings | "Join" when `can_join` (the user's own ringing call has none) |
  | `Ongoing` | the call goes on | "Join", the faces, `joined` people |
  | `Ended { not_answered }` | over; `not_answered` only for a direct call nobody took | `again` under a direct call (one that rang) while the room takes calls; under any other call the faces, in a direct room too |

  `faces` are at most three people, `joined` counts those who joined among
  the call's newest 1,000 members, the most this client reads.
- **When the server is asked.** Nothing is asked for a row until it is
  reported with `Room.message_shown` in a way that counts (a visible handle,
  the current `viewing`, no saved rows). The same reports as for reading
  serve: a host reports every row that comes on screen, and again when it
  comes back. In a room that is read along each new message reports the rows
  on screen again, so a card that has not ended is asked about at most every
  15 seconds while messages come. An answer older
  than 15 seconds, from before a room was closed, or that came while the
  call's own room was closed, is asked for again at the next report; an ended
  call never.
  A room's `videoconf` event, a reconnect and a resume ask again about the
  calls on screen lately (the last 32). At most 12 requests go out in
  3 seconds for the whole account, the newest reports first; a passing
  failure is repeated after 5, 20 and 60 seconds. Without a session nothing
  is asked, and the card keeps what it had. Nothing is saved on the disk.
- **The button.** `RoomHeader.video_call`: `None` no button, `Unavailable` a
  greyed one, `Available`. It follows the server's settings per room kind,
  the permission `call-management`, the room's state (read-only, archived,
  federated, muted) and both sides of a block. Always `None` on a thread's
  handle. A room the user has not joined offers it too, as the server does.
- **Starting.** In this order: `Account.video_call_options(rid)` when the
  button is tapped (its refusals say why the server has no calls, and are
  asked for at every tap; a usable provider's answer is kept for five
  minutes, until the server's apps change or a session starts or reconnects),
  the sheet with the switches the options name,
  `Account.start_video_call(rid)`, then
  `Account.join_video_call(call_id, mic, cam)` with the id it answered. A
  start posts a message everybody in the room sees and rings nobody. The
  facade asks for the provider before every start whose answer it does not
  keep: a server without one would show the user a message about it in the
  room.
  One start per room at a time.
- **After a start that failed.** `NotConnected` and every `Refused` but
  `Other` mean that no call was started. After `Refused { Other }`,
  `Network`, `Timeout`, `Server` or `Internal` it may have been: never repeat
  it automatically, the room's rows show it. A start that
  went out runs to its end when the caller leaves or the app is suspended;
  one that still waits for the provider's answer ends then with nothing sent
  (`NotConnected`; `NotSignedIn` after a sign-out).
- **Joining.** `join_video_call` answers `VideoCallLink { url, embedded }`,
  a new address for every join. It needs no open room, only the call's id.
  `Refused { CallOver }` means that the call ended or cannot be seen, and
  its row says so when the join answers. The server refuses the join of an
  ended call without a reason, as it does any failure of its own; the facade
  then asks for the call itself: `CallOver` when it ended, else
  `Refused { Other }` (also when that question failed). A provider that made
  no address has a code of its own (`failed-to-get-url`): `Refused { Other }`
  with nothing asked. Joining somebody else's ringing direct call answers it.
- **The address is a secret.** With most providers it lets whoever holds it
  into the call under the user's name. Open it at once with the system's
  "view" intent and forget it: not in saved state, a log, a crash report or
  a clipboard (the bindings' text form of `VideoCallLink` prints it, the Rust
  `Debug` does not). It goes to whatever app the system hands it to: on
  Android 8 to 11 any installed app that claims all `https` addresses may be
  offered it, from Android 12 on only the browser and the site's own verified
  app. The facade answers only `https://` addresses (`http://` too for an
  account whose own server is `http://`) of at most 8 KiB, everything else is
  `Refused { CallLinkRefused }`. `embedded`: the call has no address of its
  own and runs in the server's web page, where the browser asks for a sign-in
  if it has none.
- **What a host cannot see.** A call everybody left can stand as `Ongoing`
  for up to about 27 hours: the server ends one that is a day old, and looks
  every three hours. A second call can be started beside a running one. On a
  server that uses ringing calls (an experimental setting, off by default) a
  call started from the phone in a direct room reaches the other person
  without a push, because the server expects it to ring.
- **Not there yet:** ringing (incoming and outgoing), call pushes (Push
  notifications), a call's information (its title, everybody in it) and its
  discussion.

#### Changes for hosts in the video slice

1. New calls on `Account`, all async: `video_call_options(rid)`,
   `start_video_call(rid)`, `join_video_call(call_id, mic, cam)` (Kotlin
   `videoCallOptions(rid)`, `startVideoCall(rid)`,
   `joinVideoCall(callId, mic, cam)`).
2. New records `VideoCallCard`, `VideoCallFace`, `VideoCallOptions`,
   `VideoCallLink` and enums `VideoCallState`, `VideoCallAgain`,
   `VideoCallOffer`.
3. `MessageRow` has a new field `call` (`VideoCallCard?`, default `null`) and
   `RoomHeader` a new field `video_call` (Kotlin `videoCall`,
   `VideoCallOffer?`, default `null`).
4. `Refusal` has four new kinds: `CallsNoProvider`, `CallsNotEnabled`,
   `CallOver`, `CallLinkRefused` (Refusals). An exhaustive `when` over
   `Refusal` needs them: the Android app does not compile against these
   bindings until it has them.
5. A row that is not reported with `message_shown` keeps its card at
   `Loading`: report rows with a call as every other row, in threads too.
6. The desktop's texts for all of it are under `videoconf.*` in the locale
   files. "This call has ended or is no longer available." has no key yet.
7. `push_note` answers `None` for a push that says a call stopped ringing.

#### Changes for hosts in the viewing slice

1. `TimelineSnapshot.viewing` (new, rooms and threads) and
   `Room.message_shown(message_id, viewing)` (a new argument): a report
   carries the number of the snapshot the row was laid out from, not of the
   newest one received. Keep the number with the layout.
2. When the snapshot laid out has another number than the one before, forget
   what was reported and report the rows on screen of this layout (what a
   gap rule of the host's own remembers stays: Marking read, above). This
   replaces the rules "right after `set_visible(true)`", "after the next
   snapshot", "when `sync` is `Idle` again" and "when `saved_rows` turns
   false": a host drops what it watched for them. A list whose rows did not
   move lays nothing out by itself, so the new number is what asks for the
   reports.
   In a visible room that is read along the number is another one with each
   new message: that is the usual case, not an error.
3. A jump the host makes (to the newest row, to a quoted message) stays as
   it was: report nothing while the list moves, then `set_visible(false)`
   and `set_visible(true)`; the rows where it landed are reported with the
   snapshot that follows. A list that stays at its end while new rows come
   makes no jump, however many they are.
4. After a failed `mark_read`, messages that come later wait for their
   reports as usual, and `reading` and `first_unread_id` say so (Marking
   read, above).

#### Changes for hosts in the question slice

1. `SendAvailability.AskUnencrypted { why, key_locked }` (new): the question
   before unencrypted text goes into a room that was encrypted. A host whose
   `when` or `switch` has a default would show no reason and no way out: show
   the question and call `Room.write_unencrypted(why)` (new) on its button.
2. `SendEncryption.Agreed` (new) and `RoomEncryption.marked` (new; draw the
   header's key by it, no longer by `encrypted`).
3. `Refusal.EncryptionChanged` (new), `UploadRow.asks` (new: say that the file
   goes out after the yes) and `MessageRow.open_lock` (new).
4. `edit` of an unencrypted message may be refused `EditUnavailable`, or
   `EditStartUnknown` (new), where it went out before: `edit_source` begins
   every edit.
5. `FileOptions.readable` (new, default false): a file that goes out readable
   although the room is encrypted is refused `EncryptionChanged` without it.
   Set it only from a button that says so (Encrypted files, above).

#### Signing out and removing a server

- `logout(everywhere)`: allowed while `SignedIn`, `Suspended`, `Restoring`
  and `WaitingForSecrets`; `NotSignedIn` otherwise. The local part happens
  at once: the session ends, the account's secret keys are marked for
  deletion in the config (`pending_secret_deletions`) and the saved user is
  forgotten, the downloads in flight stop and the account's download
  directory is removed (Downloads, above), the uploads stop and their lists
  empty (Sending files, above), the data saved for offline reading is
  deleted (Offline cache, above), open rooms end with
  `on_closed(SignedOut)`, the state becomes
  `SignedOut` with no reason (no `SignedOut` notice) and the login options
  are fetched again. The token is revoked on the server when `everywhere` is
  true or it came from a login (otherwise, as for a personal access token,
  it is only forgotten),
  through the session or over REST without one, within 10 s; while
  `Restoring` or `WaitingForSecrets` it is unknown and nothing is revoked.
  The call returns `Ok` when the token was revoked, was already invalid (by
  Rocket.Chat's own word, not by a gateway's 401) or
  there was nothing to revoke, otherwise the error, which only means the
  server did not confirm. It returns once the download directory and the
  saved data are gone too (each wait at most 10 s, beside the revoke).
  Either way `state()` shows `SignedOut` when it returns.
- A session the server ends (a token rejected at start or by a sync, a
  forced logout, an expiry) does the same local part without a revoke and
  raises the `SignedOut { reason }` notice, once `state()` shows it.
- A deletion of the own account and a reset of the own encryption keys do
  the local part of `logout` once the server confirmed them, without a
  revoke (the server dropped every token) and without a notice.
- The purge deletes the marked keys from the secret store. When the store
  fails, the keys stay marked, the account whose keys remain gets
  `SecretsNotDeleted`, and the purge runs again at every `start` and whenever
  `secrets_status()` finds the platform store usable. A marked key is never
  used to restore an account.
- `remove_server(server_id)` signs the account out as `logout(false)` does
  (the revoke is not waited for), ends its actor, drops its pending browser
  login, deletes the server entry and purges; the account's download
  directory and its saved data are deleted before it returns (the two waits
  run side by side, each at most about 10 s; when a bound passes the call
  returns all the same, the files may still be there, and the next start's
  sweep removes them). Its observer's last state is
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
| Android | `<filesDir>/config` | `<filesDir>/data` | `<cacheDir>/rustket` (the system may clear it; the provider serves its `downloads` and the app's own `outgoing`, the copies of files being sent) |
| iOS | `<Application Support>/rustket` | `<Application Support>/rustket` | `<Caches>/rustket` |

Config holds `config.toml`, data the per-server cache databases
(`<data_dir>/offline/<server>`, Offline cache), cache what can be rebuilt.
On iOS the data directory is in Application Support, which the system backs
up by default: the app excludes `<data_dir>/offline` from backups
(`isExcludedFromBackup`) at every start, before the core starts; the core
deletes only the servers' own directories below it, so the mark stays. Config and data may later be shared with an app extension
(an App Group container on iOS; `config.toml` moves first, see "Clean first
start" below); the cache stays private to the app. The apps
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
  passes no access group: a new item goes into the first group of the
  entitlement `keychain-access-groups`, `<team>.io.github.sokolcloud.rustket.shared`,
  which an extension can share, and a search looks into all groups. An app built
  before that entitlement kept its items in the app's own group (Releasing for
  iOS, The first signed build). An entry keeps the group it was made in, so the
  shared group is in the first signed build, and it stays the first group in every
  later one: a build without it would not find the entries, and everybody would be
  signed out (this way back was not tried). Tried on a simulator (iOS 27.3): with the
  group added over an installed app the account stays signed in, a new sign-in's entry
  lies in the shared group, and the clean first start deletes the entries of both.
- **Clean first start (iOS).** The keychain may keep the entries of a deleted
  app. `Rustket.clean_first_start()`, called before `start`, deletes them
  when `start` finds no config file; without the call nothing goes. It is not
  part of `start`, since a core with directories of its own (a test, a
  preview) uses the same keychain and would sign the app out: such a host
  does not call it. In detail (`first_start.rs`):
  - A first start means neither `config.toml` nor a `config.toml.broken-*` in
    the config directory (`AppConfig::never_saved`). A file that cannot be
    read, or a directory that cannot be listed, is none.
  - The load of the config records the duty in it
    (`secret_leftovers_pending`), so the first start writes the file. The
    duty is done before the accounts start, or, while the platform store
    cannot be used, at the first `secrets_status` (also of a later process,
    whether it calls `clean_first_start` or not) that finds it usable, before
    the entries kept in memory move into it. The store is probed first: a
    locked keychain may list nothing without an error.
  - Every entry of the service `rustket` goes, the encryption ones too, but
    those of the servers in the config. Their random ids are in the entries'
    keys, so an account added and signed in meanwhile keeps its secrets.
    `secret_writes` is held from before the servers are read until the duty is
    out of the config. The job that answers `Secrets::status` takes it, so no
    code of the facade awaits a status with that lock held: both would wait
    for ever, and every later status, login and purge with them.
  - Search and deletes are one job of the keyring thread, waited for at most
    5 s. One that ends later spares what is written after the wait, since the
    write queues behind it.
  - A failure is one log line without a name. `start` goes on, the platform
    store is used, and each later `secrets_status` and token write tries
    again.
  - A host that changes its config directory (an App Group container) moves
    `config.toml` there before `start`, and does not call `clean_first_start`
    while the old directory still has one: an empty new directory looks like
    a first start, and the secrets of every account would go.
  - A host that calls it keeps one `Rustket` at a time over its directories:
    while the deletion is pending each one, also one made later without the
    call, spares only the servers of the config it holds in memory. One that
    was dropped deletes nothing more, unless its deletion had begun.
  - A second call, and one after `start` has loaded the config, does nothing.
    A host store (Android) cannot list its entries and memory has no platform
    store: nothing is deleted, no error. The desktop never sets the duty, and
    its platform store is never searched.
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
  `server_info`, `ping`, `fetch_asset` and `download`, whose transfer
  stops; `download` removes its part file) and for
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
  `set_visible`, `renew_viewing`, `message_shown`, `detach`, …) never wait
  for the actor and may be called from any thread, a callback included. Those that change
  something (`cancel_login`, `set_visible`, `renew_viewing`,
  `message_shown`, `discard`, `set_room_filter`, and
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
  command in time (2.7 s) shows `Suspended`, and what its offline cache had
  collected is on disk unless a debug line says the data may not be saved
  (the 1 s flush ran out, or the account answered too late; the pause
  after a failed write and threads: Offline cache). The token of a sign-in
  it shows is then in the secret store too, or its write failed
  (`TokenNotSaved`) or passed the bound (Lifecycle).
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
  Rust threads, also never the UI thread: `TransferListener` on
  `rustket-cb` too, through a slot (coalesced), never on a runtime worker
  inside the transfer; `ConnectionListener` on a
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
  (`AccountObserver`, `RoomObserver`, `TransferListener`, `ConnectionListener`, `LogSink`,
  `HostSecretStore`) returns a `Result`; with a unit return a throwing host
  implementation panics the Rust side.
- **No synchronous lock held across a callback.** Observers and listeners are cloned out
  of their mutex before they are called, and a replaced one is dropped after
  the lock is released (its deinit or finalizer may call back in).
  Synchronous locks guard only short sections: no `.await`, no logging (the
  sink itself runs on `rustket-log`; the rule keeps the sections short) and
  no host call inside them. The async lock `secret_writes`
  serialises a token write and the purge around their secret-store calls
  (the purge until its config edit is done), and the deletion of an earlier
  installation's secrets (`first_start`), also until its config edit. That
  deletion runs in the secret store's status job, so `Secrets::status` is
  never awaited with `secret_writes` held;
  the async lock `terms_accept` serialises `accept_terms` from its first
  read of the config until its save is confirmed or reverted (taken with no
  other lock held, the config only inside it, never together with
  `secret_writes`); besides them, each account's download gate (an async
  semaphore, Downloads) orders the disk work of its downloads, taken with
  no other lock held.
  The offline cache's list of directories busy with a deletion
  (`OfflineShared`) is a leaf lock, held only for the list's own short
  operations: nothing else is taken under it, and nothing under it awaits,
  logs, calls the host or drops a foreign object. A saved state is applied
  to the workspace without it. The copy of the own profile that
  `Account.check_profile` reads (`AccountShared`'s `profile`) is a leaf lock
  too: the actor replaces an `Arc` under it, the call clones the `Arc`, and
  the old copy is dropped after the lock. The password policy that
  `Account.check_password` reads (`AccountShared`'s `password_policy`) is
  such a leaf lock as well, and so is what `kept_messages` names
  (`AccountShared`'s `named`: ids are compared and copied under it). The writer
  of the encrypted rooms' memory
  (`AppShared::rooms_kept`) has no lock: it is fed through a channel, which a
  caller may do under any lock. Its file is read and its flush waited for on a
  blocking thread with no lock held.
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
  in Rust. The exceptions are `BrowserLoginRequest.url` and the
  address of a call (`VideoCallLink.url`), which the host must open: their
  Rust `Debug` omits them, the bindings' text forms do not.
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
that logged. Debug builds pass `Debug`, release builds less, because decode
errors of malformed server payloads may quote payload values (message text,
personal data), mostly at debug: `Info` on iOS, `Warn` on Android, whose
release log therefore has no line about connections coming and going, session
starts and their retries, sign-outs and removed servers. To see them, take
the log of a debug build. The sink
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
Control characters except tab, line separators and bidi controls are written
out (`\n`, `\u{1b}`), so a message id or a server's error text stays on its
line: a log line needs no `?` for that.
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
- Both `build-rust.sh` build with `cargo rustc --crate-type` (Android `cdylib`,
  iOS `staticlib`), never with `cargo build`: cargo applies link-time
  optimisation only when all crate types it builds allow it, and the `lib` in
  the manifest does not. A library built with it has symbols with an `.llvm.`
  suffix (`llvm-nm librustket_ffi.so | grep -c '\.llvm\.'`), one without has none.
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
mobile/ios/walks.sh build         # xcodegen generate, the app and its tests for the simulator
mobile/ios/walks.sh tests         # the tests of RustketKit and of the app, about 40 minutes
mobile/ios/walks.sh pass 1        # one walk through the screens (1, 2 or 3)
mobile/ios/walks.sh all           # all of it
```

- `RUSTKET_IOS_SLICES=sim` builds the library for the simulator only.
- `RustketTests` covers the bindings, the secret stores and, for the M2 API, a
  workspace without servers and an account of a REST stub the test runs itself
  with Network.framework: an observer called from Rust, a wrong password,
  removing the server. It needs no server.
- The walks (`RustketUITests`) start the app as a person does, against
  `crates/rustket-mock-rc`, and leave a picture and the accessibility tree of
  every screen: light in English, dark in Russian, and in Thai with the
  largest text. The script picks the simulator (`pick-simulator.sh`) and starts
  and ends the mock server ([README](../mobile/ios/README.md)).
- `dev/ios_sheet.py DIR` puts the pictures of each folder below `DIR` on one
  sheet, four in a row (needs Pillow).
- `dev/ios-ci.sh <commit>` waits for the run of `ios.yml` on a commit, starts a
  job again that got no runner (at most three times; one that failed never)
  and fetches the pictures with their sheets, the logs and the time of each
  step into a folder it prints. It needs `gh` with a login that may read the
  logs and start jobs.
- All of it but the two scripts in `dev` needs a Mac.

**The iOS app's logic** is the Swift package `RustketKit`
(`mobile/ios/Package.swift`), everything but the views. It runs on the host's
build of the facade, on a Mac and on Linux:

```sh
dev/ios-kit.sh test               # cargo build, the Swift bindings, the mock server, swift test
dev/ios-kit.sh test --filter TextsTests   # arguments go to swift test
dev/ios-kit.sh lint               # swift format lint
dev/ios-kit.sh ios                # compiles the package for iOS 17 (macOS with Xcode only)
```

- On a Mac it uses the `swift` on `PATH`. On Linux Swift runs in the container
  image `swift:6.3.3-noble`, named in the script by digest
  (`RUSTKET_SWIFT_IMAGE` names another) and downloaded by the first run; with
  `RUSTKET_SWIFT_HOST=1` the `swift` on `PATH` is used there too. Cargo and the
  mock server run on the host, whose glibc must not be newer than the image's
  (2.39, Ubuntu 24.04).
- The flow tests run against `crates/rustket-mock-rc`: `mock_rc.rs` (Facade
  tests, below) as a program with a control server, from which each test gets a
  server of its own with a named scene (`rustket-mock-rc --help`). The script
  starts it, gives its address in `RUSTKET_MOCK` and ends it.
- **The mock's scenes** (`crates/rustket-mock-rc/src/scenes.rs`; the table at
  its head says what each request is answered): `fixtures`, `empty` and
  `wrong-password` with the facade tests' defaults; `demo`, the invented
  workspace of the pictures, where every login succeeds; and on top of `demo`
  the scenes of the sign-in: `sign-in`, `two-factor-app`, `two-factor-mail`,
  `two-factor-mail-old`, `two-factor-mail-expired`, `two-factor-password` and
  `new-keys` (encryption on, a user without keys). In these any user name goes,
  the password `wrong` is refused, the code `123456` is right. They answer in
  the server's shapes and by its rules: the answer that says a code was mailed
  names no expiry; the first request that meets an expired code is refused with
  the past expiry, also with the right code, and the next one is refused with a
  new mail, whose code is right after that; the fifth wrong code of a mail is
  `totp-max-attempts`, and the next code only brings the next mail. Each login
  of Maya's workspace gets a token of its own, and a logout revokes that one.
  Such a token is refused by every other server. No login service and no page
  names an address outside 127.0.0.1 (a test goes over every service of every
  scene); for that `fixtures`, `empty` and `wrong-password` have the modern
  OAuth flow on. Their captured messages, rooms and profile do name others
  (`example.com`, `rocket.chat`, `localhost:3000`): a test must not open a link
  of theirs. The same goes for the messages of `demo-blocks` in `reading`,
  `changes`, `threads`, `people`, `files`, `details`, `search`, `manage`, `keys`,
  `keys-new` and `keys-manage` (`example.com`, `example.org`), and for what
  `demo-mill` in `details`, `search` and `manage` says of itself.
- **The mock's scenes with a history** (`reading.rs`, `blocks.json`; every room
  and message stands at the head of `scenes.rs`): `reading` has a room for each
  way a room can be unread (more than a page, less than a screen, a number, no
  last seen time, only a hidden system row, only threads), one with every kind
  of message and block (`demo-blocks`, ids `demo-blocks-<word>`), an empty, a
  read-only and an encrypted one, and two the user is not in: a channel to
  preview and a private room that refuses. `many-messages` has a room of 3,000
  messages, `changes` is `reading` with six rooms more, `threads` is
  `changes` with another room of threads, `people` is `threads` with four
  rooms more, `files` is `people` with four more, `details` is `files` with six
  more, `search` is `details` with rooms to search and to list, `manage` is
  `details` with rooms to change and people to add, and `keys`, `keys-new` and
  `keys-manage` are `files` with four encrypted ones (all below). All of them have a clock that shows 21 December 2026 12:00 UTC when the
  server starts and runs on: every date of a change is of it, and the
  presence goes by it too, since the `from` the app sends is the newest
  `_updatedAt` of its last sync, less 30 seconds. The trees of `blocks.json`
  are the output of the server's own parser (`packages/message-parser`) for
  the text beside them: a new text needs its tree from there, not from hand.
- **The mock's scenes with login services** (`services.rs`, `pages.rs`):
  `services` (the form through LDAP, custom OAuth in the legacy flow, SAML that
  is flagged `offer_browser_continue`, CAS, GitLab, a long label, a service
  without a client id, a hidden one), `services-modern` (the same with
  `Accounts_OAuth_Use_Modern_Flow` on, and a custom service in `popup` style)
  and `services-only` (`services` without the form). The server is its own
  identity provider: plain HTML pages with links that a UI test finds by their
  text and that a real browser runs, from the address `begin_browser_login`
  gives to the return of Rocket.Chat 8.9.1 (a link opened by a script, a `302`,
  or a page that closes itself while the app polls). The web app
  (`/home?loginClient=desktop`) keeps its session in the browser's
  `localStorage` and hands it over without a tap the next time; that session is
  the token of the link, so a sign-out in the app ends it. `localStorage`
  belongs to the server's port, and a new server refuses the sessions of an
  earlier one on the same port: it has a browser that never signed in. The
  paths and texts stand at the head of `scenes.rs`. Most tests only read the
  pages' scripts; `the_pages_work_in_a_real_browser` runs them in a headless
  Chrome or Chromium and skips itself where none is installed and on every
  system but Linux: a change of `pages.rs` needs a run where it does not skip.
  It starts the browser without a `PATH`, a display or a session bus, so that
  no link reaches an app of the desktop. A real browser started by hand on a
  desktop where an app has the scheme `rocketchat` hands it the links.
- **The mock's controls** (`rustket-mock-rc --help`): `start` answers the
  server's `id` and `url`, and `user` and `token` for a token link of a test
  (the token is good until a session made from it signs out: a test that
  needs it after that starts a new server);
  `requests`, `sockets`, `kill`, `refuse`; `port?open=0` closes the port and
  ends the live sockets, so that a connection cannot be made (`refuse` takes it
  and drops it, which reads as a lost answer), `open=1` opens the same port
  again; `revoke` ends every token,
  `force-logout` does so and tells the live sessions
  (`<uid>/force_logout` on `stream-notify-user`: wait until the app is online,
  an event before is lost); `answer?on=options|login|code|mail|me|rooms|avatars|history|read|sync|info|message|thread|threads|send|change|react|edit|delete|pin|star|unread|follow|people|roles|member|role|mute|remove|ignore|block|create|hide|report|file|media|confirm|fetch-keys|save-keys|reset-keys|room-keys|favorite|leave|notify|status|statuses|search|provider|pinned|starred|mentioned|room-files|discussions|team-rooms|invite|invite-link|room-settings|archive|delete-room|reset-room-key|profile|avatar|policy|delete-account`
  with `&how=ok|hold|cut|not-found|error|limit` (for the writes, `people` and
  `roles` also `lost` and `refused`) sets how these requests are
  answered from then on. A held request is in `requests` at once and gets its
  answer with `ok`; let it go within 60 seconds, then the app gives up and the call fails. One that is cut or not
  found changes nothing on the server (no code is counted, no mail goes out).
  `me` is the look-up of a token link's account, but a session asks it too.
  `login` covers the login of a browser's return and the polls as well.
  `rooms` are `rooms.get` and `subscriptions.get`, of the first load and of every
  catch-up; `avatars` everything below `/avatar/`, `history` `rooms.history`,
  `read` `subscriptions.read` and `chat.readThread`, `sync` `chat.syncMessages`,
  `info` `rooms.info`, `message` `chat.getMessage`, `thread`
  `chat.getThreadMessages`, `threads` `chat.getThreadsList` and `send`
  `chat.sendMessage`. `limit` refuses the
  next request only, for 2 seconds; `not-found` is refused for `history`, since
  the client then asks an older method, and for the writes but `media`,
  `confirm` and those from `invite` on. A held `read` marks
  the room at once, only its answer waits.
  `reads` lists the `subscriptions.read` and `chat.readThread` that reached the
  server, with the newest message of the room then and the machine's time; the
  reading of a thread has its `tmid` too and its newest reply. What is held is
  answered as it was when it was asked for.
- **Files against the mock** (`files.rs`, `world/files.rs`; the scene `files`,
  its table at the head of `scenes.rs`). `demo-pictures` has a picture of every
  shape and kind and the ones that go wrong (broken, an SVG that says PNG, over
  8 MiB, missing), `demo-files` the documents, a sound and a film,
  `demo-inbox` is for sending into and `demo-no-uploads` is a direct message
  that takes no file (`FileUpload_Enabled_Direct` is off: the server has no
  such setting for one room). In every scene with rows `rooms.media` keeps up
  to 64 MiB of files in memory and refuses in the server's order and words, and
  `rooms.mediaConfirm` makes the message; a second confirm of a file makes a
  second message, as on the server. `answer` has `file`, `media` and `confirm`;
  a held `file` sends the first half of its bytes. The real server's default
  storage compresses files and so says no length: `setting` with
  `FileUpload_Storage_Type=GridFS` does the same, and a progress then has no
  total. `uploads` lists the files that came with their SHA-256 and the lengths
  of their names and texts, never these themselves; `downloads` counts the
  requests for each file.
- **Sending against the mock** (`world/sending.rs`). In every scene with rows
  `chat.sendMessage` keeps the message under the client's id, reads the room for
  the user and refuses in the order and words of the server's `canSendMessage`,
  each time with the private notice of `rocket.cat` (none for a reply while
  threads are off and for a text that is too long, which are refused before all
  else). An id that is there already gets
  the server's 400 with the "starred" text, and nothing changes. A line
  `[ ](<address of a message>)` at the start becomes a quote; other markup stays
  text. A thread reply shown in the room too (`tshow`) does not read the room.
  The real server takes five messages a second, the mock any number.
  - `echo?how=after|before|never`: when the sockets hear of a sent message. The
    app takes their copy as the server's word, so with `before` a held send is
    `Sent` at once; `after` (the default) tells once the answer is written or
    broken off, so a held one stays `Sending`. What is told late is told as it
    is by then. A reconnect meanwhile syncs the room and brings the message.
  - `answer?on=send`: `hold` and `lost` keep the message, `cut`, `error`,
    `limit` and `refused` do not. `lost` with `echo=never` is the case of
    `maybe_sent` that only a retry or a sync settles. Set while a send is
    held, `lost` and `cut` break that one off too: a row that was `Sending`
    for as long as the test wanted then fails with `maybe_sent`.
  - `sent` lists every request that came in whole, with `stored` for the one
    that put the message into the room, and with `tmid` and `tshow` for a reply.
  - `rooms?do=state&rid=…` with one of `ro`, `archived`, `muted`, `blocked`,
    `blocker` and `encrypted` as `=1` or `=0` changes who may write (`blocked`:
    the partner blocked the user, `blocker`: the user the partner), without the
    system line a real server writes. `setting?key=…&value=…` changes
    `Message_MaxAllowedSize` or one of the settings below.
- **Changing messages against the mock** (`world/changes.rs`, `changeable.rs`).
  In every scene with rows `chat.react`, `chat.update`, `chat.delete`,
  `chat.pinMessage`, `chat.unPinMessage`, `chat.starMessage`,
  `chat.unStarMessage` and `subscriptions.unread` change the message, the room
  and the subscription as Rocket.Chat 8.9.1 does and refuse in its order, words
  and codes; what they did is in `rooms.history`, `chat.syncMessages` and
  `chat.getMessage`. The permissions are those that `permissions.listAll`
  tells the app. Only `changes` and the scenes on top of it have the server's
  defaults for messages: elsewhere nobody may pin or delete. The rooms of `changes` (the
  table at the head of `scenes.rs`) differ in what the user may do: owner, no
  role, too late to edit and delete, read-only with and without reactions, a
  direct message; the ids of their messages are `<rid>-<word>`.
  - As on the server the sockets do not hear of a pinned message itself, only of
    the line about it; and a room with a time limit for deleting lets the user
    delete an own message also while it is read-only.
  - The time limit of `changes` is ten years: the app measures it by the
    machine's clock, not by the scene's. A `setting` with a shorter one makes
    the scene's December look too old to an app that runs after it.
  - `echo` holds for the changes as for a send, and `answer?on=change` for all
    of them, `react`, `edit`, `delete`, `pin`, `star`, `unread` and `follow` for
    one kind, which goes before `change`. `hold` and `lost` do the change, `cut`, `error`,
    `limit` and `refused` do not.
  - `changes` lists the requests with the ids and `done`; of an edit the length
    and a digest of the text, of a reaction only whether it was given or taken
    back.
  - `setting?key=…` switches editing, deleting, pinning and starring off
    (`Message_AllowEditing`, …), sets the two time limits in minutes and
    `Message_ShowDeletedStatus`.
  - The emoji that the server knows are those of the apps' small picker with
    their other names, `:tea_time:` of its own (`changes` tells the app of it)
    and those a message has already.
- **Threads against the mock** (`world/threads.rs`, `threaded.rs`). In every
  scene with rows `chat.getThreadMessages`, `chat.getThreadsList` (`type`,
  `text`, pages and `total`), `chat.readThread`, `chat.followMessage` and
  `chat.unfollowMessage` answer and refuse as Rocket.Chat 8.9.1 does. The core
  asks neither `chat.syncThreadMessages` nor `chat.syncThreadsList`: they are
  not there. A reply does what the server's `processThreads` does: the count,
  the time and the followers of its parent; for a user who follows, wrote the
  parent or is mentioned, `tunread` with `tunreadUser` or `tunreadGroup` and
  the room's mark, never its number; for anybody else nothing. An own reply
  makes the user a follower and reads neither the room nor the thread.
  - The scene `threads` has the room `demo-threads` with a thread of every kind,
    ids `demo-threads-<word>` (the table at the head of `scenes.rs`), and 38 in
    all, more than a page of the list. It stands on `changes`, whose
    permissions, settings and rooms a changed or deleted message of a thread
    needs, and takes the place of the smaller `demo-threads` of `reading`.
  - `rooms?do=reply&rid=…&tmid=…&from=…&text=…` is a reply of somebody else, with
    `&mention=me|all` and with `&shown=1` when the room shows it too. The `tmid`
    may be a reply's: its parent is taken. `rooms?do=delete` takes a reply and a
    parent as well: the parent keeps its place as "message removed".
  - `setting?key=Threads_enabled&value=false` switches threads off, for the whole
    server as the real one does and not for one room: every request about them
    and a send with a `tmid` are refused, and the sockets hear of the setting.
  - `preference?key=alsoSendThreadToChannel&value=default|always|never` is the
    user's choice made in another client. The sockets hear `userData`, and the
    app asks `/api/v1/me`, where it stands from then on.
  - `answer?on=thread` and `on=threads` hold back or fail the replies and the
    list; `on=follow` is one of the changes, and `changes` lists it as
    `followMessage` or `unfollowMessage`. The reading of a thread is `on=read`.
- **People and reports against the mock** (`world/people.rs`, `crew.rs`). In
  every scene with rows the requests of a person's card (`users.info`,
  `channels.roles`, `groups.roles`), the lists of members, the member actions
  (roles, mute, removing, also from a team), `chat.ignoreUser`, `im.create`,
  `im.blockUser`, `rooms.hide` and both reports answer, refuse and tell the
  sockets as Rocket.Chat 8.9.1 does. What the people say of themselves (status
  text, bio, time zone) is the same in every scene. The mock tells of a room
  once where the server does so twice.
  - The scene `people` stands on `threads` and has the server's defaults for
    member actions and direct messages; elsewhere nobody may but ignore, block
    where a direct message is there, and report. Its rooms `demo-people`
    (Maya an owner among members of every kind), `demo-moderated` (she is a
    moderator), `demo-alone` (the last owner) and `demo-crew` (a team's) have a
    message `<rid>-<username>` by each member (the tables at the head of
    `scenes.rs`). Nils, who has no name but the user name, is only there. A
    direct message exists with Priya and Leo alone.
  - `answer?on=people` holds back or fails the card, `on=roles` the roles alone:
    the card then comes without the actions that need them. `on=member` is for
    all that is done to a member, `role`, `mute`, `remove`, `ignore` and
    `block` for one kind, which goes before it.
  - A block has up to four steps, `ignoreUser`, `create`, `blockUser` and `hide`,
    each with its own name in `answer`: with `on=block` alone the first half
    stays done. The direct message made for the block is hidden only once the
    person is blocked.
  - `members` lists these requests with the room, the person and `done`;
    `reports` the reports with what they are about and the length of the words,
    never the words. `answer?on=report` gives a report each of its ends; with
    `lost` it is with the server all the same.
  - `version?value=8.5.0` changes only what `/api/info` says: before 8.6 the core
    blocks by the methods `blockUser` and `unblockUser`. Set it before the app
    signs in.
- **Room details and the own status against the mock** (`world/details.rs`,
  `world/own.rs`, `detailed.rs`). In every scene with rows `rooms.favorite`,
  `rooms.leave`, `rooms.saveNotification`, `users.setStatus` and
  `custom-user-status.list` answer, refuse and tell the sockets as Rocket.Chat
  8.9.1 does, but for what the two modules name under "Left out" and what stands
  here.
  - The scene `details` stands on `files` and has the permissions to leave a
    room and to find a channel, look at it and join it again. `demo-mill` has a
    long topic, announcement and description with links, `demo-ovens` is a
    discussion in it (`demo-mill-discussion` is its message in the mill, which
    counts who joins and leaves but no message written later), `demo-dm-leo-priya` a group direct message, `demo-rota`
    has notification settings of its own, `demo-night-shift` has them off and
    `demo-recipes` is a favourite. `demo-alone` has the user for its last owner.
  - The lists behind a room's page are short here (one discussion in
    `demo-mill`, no room of the team `demo-crew`); the scene `search`, below,
    has long ones.
  - A channel that was left is previewed and joined again; a private group is
    gone. The subscription stands in `remove` of `subscriptions.get`, the room
    is only missing in `rooms.get`. The sockets hear of the room with its new
    line, of the line, and then that the subscription went.
  - The sockets hear of each setting of a `rooms.saveNotification` by itself: an
    app that sends several sees half-saved sets on the way, as on a server. The
    server's order is not certain; here it is that of their names.
  - `online` without a text, or with an empty one, keeps neither text nor end,
    also an end sent with it (the facade sends none then, and `keep_status`
    while online sends the text along).
  - `answer?on=favorite`, `leave`, `notify` and `status` are writes: `hold` and
    `lost` do what is asked, `cut`, `error`, `limit` and `refused` do not.
    `statuses` is the list of the workspace's own statuses, a read.
  - `writes` lists the four writes with `value` and `done`, and those of the next
    item but one; of a status text only its length. `setting?key=…` takes `Favorite_Rooms` (the app alone goes
    by it: the server takes a favourite all the same),
    `Accounts_AllowInvisibleStatusOption` and
    `Accounts_AllowUserStatusMessageChange`.
  - The end of a status is compared with the machine's clock. Nothing happens
    when it comes: another client's change is
    `presence?user=maya&status=online`, which takes text and end away. The
    server's limit of five `users.setStatus` a minute is not kept.
- **Searching and the lists against the mock** (`world/searching.rs`,
  `world/query.rs`, `world/lists.rs`, `searched.rs`). In every scene with rows
  `chat.search`, the methods `rocketchatSearch.getProvider` and
  `rocketchatSearch.search`, `chat.getPinnedMessages`,
  `chat.getStarredMessages`, `chat.getMentionedMessages`, `chat.getDiscussions`,
  `channels.files`, `groups.files`, `im.files` and `teams.listRooms` answer and
  refuse as Rocket.Chat 8.9 does, over what the rooms hold at that moment: a
  pin, a star, a sent file and a removed message change them.
  - The scene `search` stands on `details`; its rooms stand at the head of
    `scenes.rs`. `demo-noticeboard` has 32 pinned, starred and mentioning
    messages each, `demo-recipes` none of any; `demo-storehouse` 27 files of each
    kind, four of them named oddly; `demo-forum` 30 discussions, five of them
    joined; the team `demo-guild` 30 rooms, nine of them not joined and one
    private.
  - The words of the scene, which no other message has:

    | Text | Found |
    |---|---|
    | `marrowick` | 66 messages of `demo-boathouse` |
    | `copperwick` | 49 messages of 14 rooms: 30 of `demo-boathouse`, 6 of `demo-noticeboard`, 2 of the direct message `demo-dm-ines`, 1 each of the private `demo-storehouse`, the discussion `demo-forum-01`, the team `demo-guild` and eight of its rooms |
    | `tindleby`, `quorley` | `demo-boathouse-h395` on the newest page, `demo-boathouse-h140` five pages back |
    | `fennimore` | the reply `demo-boathouse-h382-r1` in the thread of `demo-boathouse-h382` |
    | `pellowe`, `grindlow`, `larkspire`, `thrumble` | `demo-boathouse-h386` (edited), `-h391` (the user's), `-h388` (emoji and Hebrew), `-h370` (the end of over 1,000 characters) |
    | `file-desc:sedgeling`, `file-title:ormolute` | `demo-boathouse-h376` and `-h379`: a file without a text |
    | `dunmallow` | one room alone, `demo-guild-forge-12` |
    | `wexcombe` | `demo-attic-h001`, in an encrypted room: the app asks nothing |
    | `hazelwort` | two messages of `demo-lookout`, a channel the user only looks at; no search of every room has them |
    | `ironquill` | `demo-strongroom`, which the user may not read |
    | `zorrowby` | nowhere |

  - The server finds no file by plain words, only by `file-title:` and
    `file-desc:`, and knows neither `has:file` nor `in:` (the core reads `in:`
    itself). Its pinned messages come oldest first. The provider's search of a
    room that the user may not read, or with a pattern that the database cannot
    run, is never answered. All this is so here too. The mock does not find a
    word by its stem ("lantern" for "lanterns"), and of the patterns it runs only
    letters, the dot and `[ab]`, each also with `?`, `*` or `+`, brackets `(…)`
    around some of them, and the flags `i` and `s`; another one is a 400 that says
    so. `/(?<=a+)b/` is one that the database cannot run (`InvalidArgument`),
    `/[/` one that JavaScript cannot read (an empty page).
  - The `name` of `channels.files`, `groups.files` and `im.files` is such a
    pattern for the database too, with the same limits: "photo (1)" finds
    `photo 1.jpg` and not `photo (1).jpg`, and "(1" is refused, as on the server.
    What is typed over a room's files (`FilesQuery.text`) goes out escaped and
    finds itself.
  - A removed message with replies stays as a row. It is in the starred list
    still, with the type `rm` and no text, and in no other list; its file is in
    none.
  - A search of every room asks the 62 readable rooms of the scene one by one,
    for more than a minute; `copperwick in:boathouse in:noticeboard` is short.
    With `setting?key=Search.defaultProvider.GlobalSearchEnabled&value=true`,
    set before the sign-in, one request answers for all. With
    `key=Search.Provider&value=chatpalProvider`, as an older server may have it,
    or while `answer?on=provider` fails, the app asks `chat.search`.
    `key=Message_AlwaysSearchRegExp` makes every text a pattern.
  - `answer?on=search` is about `chat.search` and the provider's search,
    `provider` about its look-up; all eight are reads. `&rid=<rid>` with `search`,
    `pinned`, `starred`, `mentioned`, `room-files` or `discussions` is about that
    room alone and goes first: with `not-found` a room fails at once in a search
    of every room, with `error` after its tries; `limit` makes the run wait
    (`Waiting`) and go on by itself.
  - `searches` lists every search that came in whole: `what` (`chat.search` or
    `provider`), `rid` (`null` for one of every room), `offset`, `length` in
    Unicode code points, `done` and `atMs`. The text stands in no list, and
    `requests` leaves `searchText` out.
- **Rooms, people to add and the own account against the mock**
  (`world/inviting.rs`, `world/settings.rs`, `world/profile.rs`,
  `world/deletion.rs`, `managed.rs`). In every scene with rows `channels.invite`,
  `groups.invite`, `findOrCreateInvite`, `rooms.saveRoomSettings`,
  `rooms.changeArchivationState`, `rooms.delete`, `users.updateOwnBasicInfo`,
  `users.setAvatar`, `users.resetAvatar`, `pw.getPolicy` and
  `users.deleteOwnAccount` answer, refuse and tell the sockets as Rocket.Chat
  8.9.1 does, but for what the modules name under "Left out".
  - The scene `manage` stands on `details` and has the permissions and settings
    for all of it; its rooms and people stand at the head of `scenes.rs`.
    `demo-allotment` has 60 members and everything allowed, in `demo-toolshed`
    the user is a moderator only, in `demo-fountain` nothing may be changed,
    `demo-square` is a default channel, `demo-rulebook` read-only, `demo-winter`
    archived, `demo-council` a team's main room with the channel
    `demo-council-seeds`, and of `demo-potting` the user is the last owner. To
    add there are `guest-01` to `guest-64`, ten of them in each search; `rufus` is
    refused by the allotment, `wanda` is found and exists no more. An owner may
    bring an archived room back there, which the server allows its administrators
    alone by default.
  - The server saves the fields of a form one after the other. Here that is the
    order of their names, as the app sends them: with a name that is taken the
    announcement and the description are saved, the topic, the type and the
    hidden messages are not. It does not keep a default channel from being made
    private; only the app does.
  - Of a deleted room the sockets hear only that the subscription went
    (`docs/protocol.md`); `remove` of `rooms.get` has it. Its discussions go with
    it, each with the same event. The message that stood for a deleted discussion
    stays and links to none, of which the server tells nobody.
  - `factor` sets the second factor for a new address and a new password in
    these scenes too. Until a password was chosen every one but `wrong` is
    right, and the one of the last sign-in counts as the current one. A new
    address is not verified. While none is, the server asks for no code by mail,
    and the password is the factor; `own?do=verified` brings the code back. A new
    password ends the other logins, a deletion all of them: the server closes no socket
    for either, so the app hears of a password changed elsewhere with its next
    request or session (`kill` makes one).
  - `own?do=name|username|nickname|bio|email|password&value=…`, `own?do=verified`
    and `own?do=no-password` change the record in another client; without a
    password none is right until `do=password` sets one;
    `rooms?do=topic`, `private`, `invite`, `role` and `delete-room` change a room
    as Tomás does. `setting?key=…` takes `Accounts_Allow…Change`,
    `Accounts_AllowDeleteOwnAccount`, `Accounts_Password_Policy_…` and
    `Accounts_Password_History_Enabled`.
  - `answer?on=invite`, `invite-link`, `room-settings`, `archive`, `delete-room`,
    `reset-room-key`, `profile`, `avatar` and `delete-account` are writes:
    `hold` and `lost` do what is asked, `cut`, `not-found`, `error`, `limit` and
    `refused` do not. `policy` is a read. `how=limit&after=30` lets 30 requests
    pass before the limit: an invitation of 50 people stops in the middle.
  - `writes` lists them: of a form the names of its fields and of those that were
    saved, of an invitation the number of people, of a picture its bytes. No
    list, no line of the program and no error has a password, its digest, a
    code, an address, a text or a picture (`nothing_personal_is_listed_or_printed`);
    the refusal of an address repeats it to the client, as the server's does.
  - `keys` has no permission to edit a group: encryption is switched there in a
    direct message, and a key made anew in `demo-alone` once
    `rooms?do=state&encrypted=1` gave it a key that nobody has. `keys-manage` is
    `keys` where owners and moderators may edit a group: there `demo-alone` is
    switched on and off.
- **Encryption against the mock** (`keys.rs`, `world/keys.rs`; the scenes `keys`,
  `keys-new` and `keys-manage`, their tables at the head of `scenes.rs`). In `keys` the server
  holds the user's pair and its backup, with the password
  `interop pass phrase words here`; in `keys-new` it keeps the pair that the app
  makes. `demo-party` has a sealed message of every kind and more than a page of
  them, `demo-dm-ines` is a short direct message, `demo-gifts` waits for its key
  and `demo-choir` has none until the app makes it. All requests of `e2e.*` and
  `users.resetE2EKey` answer, refuse and tell the sockets as Rocket.Chat 8.9.1
  does. A reset ends the sessions before its answer: the sockets close without
  a `force_logout`, and the app finds its token refused (`SessionExpired`, also
  while the answer is held), unless the answer comes first.
  - What the app sends is opened. `sent`, `changes` and `uploads` say
    `encrypted`, `kid`, `current` and `opened` (`true`; `false`: the key does not open it;
    `null`: the mock does not have the key, which is so for a key that the app
    of `keys-new` makes), with the opened text, and for a file `inside`: name,
    type, size, description and the SHA-256 of the opened bytes. `current` says
    that the key was the room's at that moment: a walk checks it beside
    `opened`, since an earlier key opens too and nothing may go out under it.
    `plain?id=1` answers `{"sends":0,"edits":0,"files":0}`, what came readable
    into a room that was encrypted then, refused or not: every walk through an
    encrypted room ends with a look that it is all 0. A room that a walk has
    switched to readable is not encrypted, and nothing of it counts; files sent
    readable while `E2E_Enable_Encrypt_Files` is off do count. A sealed message
    with anything readable beside its content counts, and so does a file whose
    bytes came as they are or without a SHA-256 to check them by, and an upload
    that broke off after a readable name, type or description.
  - Others write sealed: `rooms?do=message|reply|edit` seal the text in a room
    whose key the mock has, `&plain=1` sends it readable. A file message of
    somebody else cannot be made, as in a plain room.
  - `roomKey?how=offer|set[&rid=…]` brings the key of one room or of all,
    `how=change&rid=…` is a new key by another member, for which the user waits
    until the next `offer` or `set`. `keys?do=password&value=…`, `do=reset` and
    `do=pair` are what the user did in another client; the last two end every
    session, and `pair` answers the new password.
  - `factor?value=none|password|app|mail` is what a reset asks for. The app sees
    it in its profile once it has read `/api/v1/me` again. With `app` and `mail`
    the logins ask too.
  - `setting?key=E2E_Enable`, `E2E_Allow_Unencrypted_Messages` and
    `E2E_Enable_Encrypt_Files` with `true` or `false`.
  - `answer?on=fetch-keys`, `save-keys`, `reset-keys` and `room-keys` (the
    requests about rooms' keys as one); the last three are writes, so `lost`
    does what is asked and breaks off.
- **The mock's rooms and people** (`rows.rs`, `world.rs`, `avatars.rs`). Every
  scene but `fixtures` and `wrong-password` has one state of rooms,
  subscriptions and people. `rooms` has one room of every kind and mark (the
  table at the head of `scenes.rs`), `many-rooms` 300 channels and 60 direct
  messages. The requests read that state by the server's rules:
  `updatedSince` brings only rows with a greater `_updatedAt`; a room the user
  was removed from stands in `remove` of `subscriptions.get` with the id of the
  subscription, and in `rooms.get` it is only missing; `users.presence` has its
  three forms (`ids`: without the offline; a `from` of less than 10 minutes
  ago: who changed, the offline too; else everybody who is not offline, with
  `full`). A user without a picture has the server's SVG with one letter; Leo
  has a PNG, Sam a 404 (in `empty` letters only).
- **The controls of that state** change it and send the events of the server to
  the live sockets (`rooms-changed`, `subscriptions-changed`,
  `__my_messages__`, `deleteMessage`, `user-activity`, `user-status`,
  `updateAvatar`):
  `rooms?do=message|reply|edit|delete|react|typing|read|unread|state|remove|add|rename|favorite|leave|notify|topic|private|invite|role|delete-room`,
  `presence?user=…&status=…` (for the user also `&text=…&expires=…`),
  `own?do=…` (the user's record, above), `avatar?user=…&how=letter|png|not-found`. A change made while the app is
  suspended reaches it only by its catch-up. Unread numbers follow the server's
  defaults: a direct message counts, in a channel only a mention does
  (`&mention=me|all`). Changes are stamped with the real clock (in `reading`,
  `changes` and the scenes on top of it, and `many-messages` with the scene's), the scenes' rows with days in December
  2026; `&at=…` sets only the time a message shows (refused in a scene with a
  clock). The text of `message` and `edit` is taken as it is, a paragraph for
  each line, without markup or mentions, where a real server parses it: only
  `&mention=` makes a mention. `message` answers the id of the message;
  `edit`, `delete` and `unread` (the first unread message from then on, as
  "mark unread" in another client) take it as a second `id` after the server's.
  `react` (`&from=…&emoji=…`, `&on=0` takes it back) is a reaction of somebody
  else. `reply` is described with the threads above.
  A rename marks the room unread, as on the server.
- **The mock's push notifications** (`push.rs`, `world/pushing.rs`).
  `pushTokens` lists the tokens the server holds, `pushServer?state=on|off|official|broken`
  says how it sends, and
  `push?kind=message|thread|encrypted|idOnly|call|test&room=…&from=…&text=…`
  makes something happen in a room and answers with the notification the push
  gateway makes of it for Apple, for `simctl push`; nothing is sent. The
  `thread` takes `&tmid=…`, a thread that is there (without: that of the room's
  newest message), and makes the user follow it. The
  message is in the room afterwards, but `call` and `test` post none. `idOnly`
  is what a server sends that keeps texts to itself; with `&by=gateway` it is
  the gateway's for a push too large for Apple, which names the room too. Names,
  numbers and lengths are the server's; `badge` stays the number of the
  gateway's fixture and does not follow the mock's unread rooms. `broken` shows
  as `Failed` only where a registration is due: with another token (not after
  `official`) or after a new sign-in.
- With `RUSTKET_TEST_SERVER=http://localhost:3000` one more flow signs in to
  the dev server.
- The proxy variables are unset for `swift test`: a proxy would carry away the
  requests to 127.0.0.1 that the tests make themselves (`URLSession`). The
  library reaches this device without it.

**The Rust code for iOS** can be type-checked on Linux without a Mac, with the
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
| `restore.rs` | Restoring at start, a token missing or unreadable (`WaitingForSecrets`), a rejected token, a login racing a token read, no login options asked for while suspended, two running fetches of the options with one losing its connection halfway |
| `browser_login.rs` | OAuth, SAML, CAS and the web-app login, every `LinkOutcome`, confirmations (also as `LoginScreen.confirmation`), polls (also across a suspension), no link or token in snapshots or logs |
| `rooms.rs` | Opening, live messages, paging, sending, retry and discard, `maybe_sent` (which ends of a send leave it open; a lost answer and then the stream's copy, a refused retry that finds the message, finds it deleted, finds none, gets an unclear answer or none within 10 s, a retry refused by a filter's page, a deletion heard by an event, a list of ids or a sync, a certain failure, other rows published during the retry, a discard in each state, a sign-out; in a thread), reading (rule A), groups (`follows_previous` after a page above and after a changed `Message_GroupingPeriod`, a new `revision` on the changed rows only), room ends, two handles on a room, assets, what a resync's room sync asks from (messages written while the session was down or the app suspended, with a live message or an own send before the resync; a quiet reconnect asks from the last live message); pages that show nothing asked by themselves at most 200 in a row (a history of thread replies only, after a `load_older` and after the first page), each call answered, and runs of 60 such pages passed as before the bound (a room whose newest 60 pages are hidden opens with rows; one `load_older` passes 60 hidden pages under ten rows) |
| `reading.rs` | Rule B of reading: the wait for the first unread message (forty unread in a list that opens at the bottom, rows on both sides of it, unread older than the page until `load_older` brought it, a hidden or deleted first unread), reports (pending rows, hidden handles, older rows), when the range starts over (hiding, a changed first unread, a suspension, a reconnect, a resync that filled in messages or replaced the timeline, also on both sides of the newest report, after it, and with an older first unread that stays, reports handled before and after it, a reconnect while a resume is caught up; not for a second handle, at the end of a resync that brought nothing, nor at the ready event after a resume; a first unread seen before a gap was filled stays seen; a "mark unread" made elsewhere over rows reported or on screen), the snapshot's `viewing` (a layout from before a resync reported after it, also with the user's own message and in a read room, an unknown number, a reconnect that missed nothing or one message, the first reports of a viewing handled after its resync or after a live burst, a message sent late above a row on screen, an older page that keeps the number, a jump beside a second handle, two messages of one millisecond), a failed explicit mark (tried again by itself, not over messages that came later), a mark in flight across a restart that fails, a failed mark tried again after an unrelated subscription change or before the earlier mark's last seen time came, a "mark unread" made elsewhere (also from a first unread seen before), new messages (also during a mark, and a subscription change that comes before its message, as Rocket.Chat sends it, also after a mark that failed), the wait while the room catches up after a reconnect or a resume (also for a room opened meanwhile, a first page in flight across it, a catch-up started during a sync, a `load_older` page meanwhile, an import during the reload after a failed message sync), a failed message sync (the timeline loaded again), the question to the server about an unread state no loaded row explains (a message deleted before the room was opened, an unread count with nothing behind it, the user's own rename, the message the answer brings, a failed question asked again at the next sync and not before, a second unread state while a question runs, the room hidden meanwhile, none for a mark sent from here, the user's own messages explaining nothing, an unread count answered with nothing and marked later (its message deleted after the answer, answered while hidden, during a catch-up or with a replaced timeline), a failed question asked again when shown and for a later state, none while hidden, an answer filling in below the newest report, an old answer after a reopen, a favourite toggled meanwhile; the three-second wait before it, with the tests' clock: a message within it, its end, a second state, hiding the room, a favourite, a busy room the user reads along), a resume, an explicit mark, rooms without a last seen time (also with a first page that is slow or failed) or a shown unread message, an empty open room in the resync's room syncs, the rule switched while a room is open, rule A not waiting for a catch-up |
| `waiting.rs` | Sent by itself: written offline in two rooms and a thread, one of a room at a time (a retry behind a newer one too, also when the app is suspended meanwhile and the room encrypted; one written behind another across a suspension), an answer lost, refused, suspended before the reconnect, a room encrypted meanwhile, a rate limit, discarded while waiting and while looked for, suspended while looked for (the answer before the resume or before its sync, the room plain or encrypted meanwhile, found, suspended twice, retried or discarded before the sync), a sign-out; what a message sent by itself leaves unread: one request after the last, from the first message nobody saw, never shown as read meanwhile, also when an answer takes longer than the hold, a failure, too many requests (twelve rooms, a few at once afterwards, a server that says so again, a read mark, a suspension, a reconnect, a refused "mark unread" and a favourite during the wait), a read mark during the request, before the answer and one that fails, "Mark as read" of a notification after, before and during the request (`unsent.rs`: over the end of the process) |
| `messages.rs` | What a row carries and how a message is sent: every attachment kind the dev server produced (`tests/fixtures/f1/`, over REST and over the room stream: images with and without a caption (its markdown parsed), a file, audio, video, quotes, a quote of a quote and of a picture, a link preview, a removed file; addresses absolute, of this server and without credentials, no inline preview), reaction keys and a custom emoji's picture, `can_react`, the ephemeral mark, `first_page_loaded` under an own send, slash commands never posted (also with quotes, before the room's rules), escaped slashes and closed code blocks, the limit on the final text, quote replies as the server gets them (one and two quotes, a channel and a direct message, with and without `Site_Url`, a `Site_Url` without a scheme ignored), quotes refused (an unknown id, another open room's message, a pending one, this room's system, removed, undecrypted and ephemeral rows), a failed quote reply retried with the same text, server refusals without text (send and history page, also in their log lines; the account stays signed in) |
| `host_fields.rs` | What the first Android screens had to guess: the list's `loaded` (a held load, a server without rooms, a reconnect, a sign-out), folded marks under both schemes (a room that hides its unread state), `room_name` (a channel and a direct message shown by their full names), `AccountInfo.server_version` (probe, the first load, session, sign-out), the reading state and `first_unread_id` (each row, a mark, a new message, a state changed after a mark, a room unread by its threads, rule A also hidden), drafts, `AvatarChanged.discussions` (also by a subscription's `prid`), the debug lines of automatic marks, no address in a network or history error |
| `threads.rs` | Threads (F4 part 1): opening by a parent, by a reply (the parent fetched after the answer) and by an unknown id (fetched before it), the refusals in their order (a 300-byte id or `tmid`, Rocket.Chat's bare 400, another room, `error-not-allowed`, a proxy's 403, a rate limit, a failed own message, an unknown room, threads off), the checks again after the fetch (threads turned off, the room removed, a sign-out), a cancelled open, the room kept open under a thread and after its last room handle, pages and their retry, parent fetch errors that keep the thread and the answers that end it, `load_older` retrying the parent, a live reply in the thread and the room row's summary, replies with and without `also_to_room` (and a quote of the parent), a failed reply retried from either handle and discarded, a deleted reply and a removed parent, L13b (an own parent kept when the delete's read-back fails), room ends and sign-outs ending threads, two handles on one thread, `mark_read` (one `chat.readThread` at a time), the read rule (each of rows (a) to (e), the state armed on a listing and re-armed on an `lr` move, accounted for only by a read sent after it: an ordinary reply costs one question and one mark, an unread thread opened costs only its first page (also with the parent's `tlm` ahead), a first page asked before the listing does not count, a reply with or before its listing and after a resume, a reply held back by the preview parser and overtaken by a later one, the own reply or live, the replies a question fills in below the report waiting for their report (each of two; not the user's own, one above the report, any with nothing reported; not settled by a hidden handle; dropped when deleted, when the thread is unlisted, at a suspension and at a new viewing), a first page below a live report not waited for, a `load_older` page no read, an answer before a re-arm, a pending reply's report, a parent's `tlm` ahead asked about once (also after the guard), the question: its spacing (a whole grace period, also after a failed one and after one its timer sent), at once when explained, one at a time, none while a mark is in flight, its grace period kept across re-arms, ended by its own timer, none while hidden or catching up, its answer kept to its thread, a failed one retried only at an occasion, the guard until the subscription changes, the retries of a failed mark, viewings that start over when shown again, at a reconnect and a suspension, the snapshot's `viewing` across a reconnect with and without a missed reply, reports of hidden handles, no room mark from a thread), the dev server's payloads (`tests/fixtures/f4/`), no reply text or name in logs (the rule's lines included) or errors; a page that added no reply (a server that repeats a page) asking nothing by itself, a page the core dropped (a loaded reply deleted while it was out, also the first page) asked again, and hidden replies asked at most 200 in a row, each call answered |
| `thread_list.rs` | Following and the thread list (F4 part 2): `follow_thread` from a room, a thread and a list handle (one request, no read-back, the new state in every copy when it returns, also with the server's re-broadcast first; a reply's id; a removed parent, refused on a room or thread handle and followed from a list row whether the room holds its copy or not; an unlisted or over-long id, a rate limit; an open thread whose parent the room's page lacks shows the new state), a parent with its followers cut (`Unknown`: follow and unfollow), `Follow`/`Unfollow` in the message actions by state, the list's filters, search text, pages, end and its 500-row cap (a message of another room, a hidden type and a 300-byte id in an answer left out; a page that crosses 500 cut; a thread bumped between two pages listed once; a page that adds no row answered `true` with `has_more`; `load_more` with threads off refused before a request), rows kept live by parent changes, the subscription's marks and the real-names setting with no insertion, a listed thread opened with no request before the answer, the search text, a parent's text and its author's name never in a log line or an error (over 1,000 characters `InvalidArgument`), lists ended by detach, the room's end, a sign-out and a held page, the dev server's payloads (`tests/fixtures/f4b/`) |
| `cleartext.rs` | `http://` refused except loopback unless allowed: the probe, configured and restored accounts, the switch turned off during a session (the client dropped by a suspension or a refused start, a sign-out's revoke; `Room.search`, `Room.locate`, `Room.thread_is_gone`, the people's writes, the settings' writes and the video calls sending nothing), a download's redirect; the switch turned off while files are sent, then a suspension (the waiting one fails `CleartextNotAllowed`) |
| `lifecycle.rs` | Suspend, a sign-in's token stored before it returns (a store that hangs costs its bound only), resume with a delta, re-watching, the missed messages beside optional parts that hang, the room syncs behind the watches (and one refused before, and one that stays silent), a failed part asked again alone, late results, network changes; the away said before a suspension's close (online only, not for a chosen status, a session not ready, a reconnect, a sign-out or the end; none while the socket reconnects, also when the account has not seen it leave yet; an unanswered away within its bound; each account its own); `live.rs` `live_suspend_says_away` (a throwaway user's `statusConnection` turns `away` after `suspend`, `online` after `resume`) |
| `log_helper.rs` | The tests' log helper: a reading after the sink dropped lines fails and says so (a binary of its own: it drops lines on purpose) |
| `stuck_writer.rs` | Suspend and resume with a close that hangs behind a DDP writer blocked on a full socket (8 MiB frames: a binary of its own, so that they do not slow the others) |
| `signout.rs` | Logout and revoking, the purge with a failing store, removing a server |
| `files.rs` | `Account.download`: the path's layout and modes (Unix), the account's credentials and not the address's, an answer from the disk (no request, the same type, the file marked as used), hostile names (separators, `..`, a bidi override, 300 Cyrillic letters cut with the extension, an empty name, over 4 KiB refused), foreign addresses (no request, no address in the error), signed out, `max_bytes` by `Content-Length`, by the body and on the disk, progress (`(0, total)` first, the final count last, before the answer), a refusing listener (`Cancelled`), a Kotlin cancellation and a body cut short (no part file), an unwritable directory (`Storage { Denied }`, Unix), four at once (the fifth asks once one ended; a sixth cancelled while it waits never asks), a sign-out during a transfer (`NotSignedIn`, no file left), the account stopping (`AccountStopped`), `remove_server`, the start's sweep |
| `uploads.rs` | `Room.send_file`: every refusal with nothing registered (no request, no row; no path or name in an error), uploads off and off in a direct message (the header agrees), a file's row listed before the answer and showing the whole file sent while the server holds its answer, then gone, `msg` and `description` in the confirm body and no `tmid` or `tshow`, the message shown once (also when the stream brings it), a thread's file with `tmid` and only in the thread's list, failures of step 1 and step 2 (the row stays, a retry sends both steps, discard), the server's refusal codes as kinds, a file removed before a retry (`InvalidArgument`, no request; the host's file untouched), two at once (the others wait, start once one ends), cancel while waiting and while running (no request, nothing posted), a handle opened later lists the upload, `UploadFailed` once with no handle open, a sign-out stops the uploads (nothing posted after it, an empty list after the next sign-in), at most 50 unfinished, nothing of the file in a log line; `uploads_active` and `uploads_summary` through every end (posted, failed, a retry, cancels, a room that went, a sign-out, a removed server), which name nothing; `cancel_uploads` (the waiting one does not start, the failed one stays), also beside sends and a retry; plain files that finish while suspended with no session opened; a confirm without an answer: `maybe_sent`, a retry that looks first (there, not there, somebody else's message of the same file, in a thread, a look that fails, a room that became read-only), a clear refusal that looks for nothing, the message that comes by itself, also while the file goes out again (told by the stream, or found by the look before the second confirm), a second attempt whose answer is lost too, a room whose last message is ahead of the server's clock, looks that count as running and end with a cancel |
| `encryption.rs`, the question | The room's switch-off, the server's and a missing key: nothing goes out before the yes, a yes to another or an old reason refused, what was accepted encrypted never follows; its memory over a restart, a suspension, a sign-out and a second person, gone with the server; an edit whose message was replaced by an unencrypted copy refused; `MessageRow.open_lock` per row |
| `encryption_files.rs` | Encrypted files (Encrypted files): a received file's row (decrypted name, type, size, an opaque address with no key in its `Debug`), its download decrypted into the cache with its type and answered again from the disk, no ciphertext kept; a hash mismatch, a body cut short and a refused transfer keep nothing; a changed token and another account's address refused `FileKeyMissing` with no request; a cancel and a sign-out mid-download keep no part file; no file from a message not decrypted or from a plain message naming a marked address; a picture previewed in memory and one over 8 MiB `ImageTooLarge`; the files list's readable, unreadable and plain uploads; an encrypted upload whose requests, log and files hold no name, text, description or plaintext byte, with the confirm's fields and the posted row decrypted; the temporary file gone after a failure, a retry (new key) and a cancel; a left temporary file swept at the next start; `FilesMustBeEncrypted`, locked keys and the unencrypted-files mode sending nothing; a file accepted encrypted that waits while files turn plain failing `EncryptionRequired` with nothing sent, one accepted plain going encrypted when files turn encrypted before its start, a sealed retry refused; marked addresses only at the top of decrypted messages (not a plain quote's avatar, not nested, no marker kept on an unencrypted payload attachment, none for an unreadable key); file keys forgotten at a sign-out; a tampered picture not previewed; the header's three cases of an encrypted room against what `send_file` does; a suspension: the running upload posts encrypted, a waiting one starts under the key it holds (also with unencrypted messages allowed, and while a resume still loads the keys), a retry is refused until the resume, a server that came to keep files unencrypted fails the sealed file, a file accepted plain goes out encrypted when the room asks for it, a sign-out leaves nothing; the question: a file accepted encrypted stays failed also after the yes, one accepted as it is waits with it and goes by itself; one whose confirm got no answer found by the look, also by the one before a second confirm; a look over a suspension, after which the file goes out encrypted under the key it took, one accepted plain too |
| `find.rs` | The find slice's reads: `find` (an empty text with no request, the own rooms merged with the server's rows in the switcher's order, hidden and archived rooms marked, a person whose direct room is hidden, a failed, refused or rate-limited server part keeping the own rooms, one request at a time with a newer call replacing the waiting one, a Kotlin cancellation freeing the search, two accounts searching on their own), `directory` (each kind against the dev server's payloads in `tests/fixtures/f7/`, the ability gate with no request, joined rows, the service room left out, rows over the bounds), `check_room_name` (each answer, `rooms.nameExists` only for a valid name), `abilities` following the permissions stream, the refusals before a request (long texts, sorts a kind does not offer, signed out, cleartext refused while the session runs), no search text in a log line; the writes: `open_target` of a known room and by name with no request, an unjoined room as a preview (its header's `join` with a code, not listed, its history, forgotten once detached), a hidden room shown again (`rooms.open`), a person's hidden direct room shown again and a new one made after `users.info` (`im.create` once), the refusals (an unknown room and name, an over-long id with no request, empty targets, a user nobody has with no `im.create`, the server refusing `im.create`, `create-d` missing with no request), a Kotlin cancellation leaving no handle (a preview not kept, a direct room made kept), `create_room` of both kinds as the server gets them (a group not asked to be encrypted says `encrypted: false`) and in the room list and openable at the answer, its refusals (the local name rule and the bounds with no request, `NameTaken` and `NameInvalid` from the dev server's answers without their text, `create-c` missing), `join` (a missing code with no request, a wrong one, the right one trimmed, the header turned at the answer, no code in a log line, a channel with no code, after `detach`), a sign-out answering a creation and an open in flight `NotSignedIn`; and: the directory's `next_offset` counted from the rows the server sent (the service room in the middle of a page, the last page, an empty one) and `NotConnected` before the first load, a hostile search answer capped at 50 and 50, a sign-out and a suspension answering a running and a waiting `find` at once, a failed subscription read never taken for "not joined" (an unjoined room, a hidden room with no `rooms.open`, a person's new direct room), a creation and a join waiting for the subscription the stream brings (and a join asked meanwhile answered with it), ending with the read's error, a suspension and a sign-out during the wait, `join` and `create_room` read in the reply's continuation, two joins with different codes, a room that cannot be joined (no offer, no request), a preview the server does not let the user read, a thread's header with no join, a name never opening a direct room, the `Users` rules (own name, repeats, the limit by default and by the server's setting, the exact user name, a rate-limited lookup), the bounds of a code, a member and a user name, the writes' cleartext check |
| `links.rs` | `Account.link_target` and `Room.locate` (the search slice): permalinks on the server's address and on `Site_Url` of a room the account has (by name, by id, a `direct` path of a known room) and of a channel or group it does not have (by name, percent-decoded), with no request; `None` for a `direct` path of an unknown room, a foreign host, a host that only starts like the server's, no or an empty `msg`, another path kind, a `rocketchat://` link, an empty text and a link over 8 KiB (8 KiB read), before the first sign-in and after a sign-out; `locate` of a room's message (time, no thread, the request's `msgId`), of a thread reply on the room's and on the thread's handle, of the thread's parent, of a reply also sent to the room (its thread); an empty `tmid` and the message's own id as no thread; a group name over 255 bytes answering `None` (255 read); `MessageGone` for another room's message, a missing one, a removed one, an answer about another message and one the server refuses (without its text), `RateLimited` with its wait; ids empty or over 255 bytes refused with no request, `UnknownRoom` after `detach`, a signed-out account; a Kotlin cancellation of a held request and the next call answered; no link or id in a log line or an error; `Room.thread_is_gone`: `true` for a missing first message and one of another room, `false` for one that is there or removed, an error for a refused one, a proxy's pages, a 500, an answer about another message and a rate limit; one that the room's timeline or its open thread holds with no request, a deleted one asked for again |
| `reveal.rs` | `Room.reveal` (the search slice), each history page held behind the mock's gate: a loaded message shown at once with no request; the first of 120 messages found on the third page, the pages asked one at a time and the row in the snapshot at the answer; `ts_ms` reached without the message (at once, and after one page); no more history without `ts_ms`; the cap (2,000 messages: 20 pages, then nothing more asked); pages that show nothing (3,000 thread replies) waited for without counting toward the 20, and a message behind 40 such pages shown; the bound of 100 requests in all on a room and on a thread (hidden replies); the thread's own cap of 20 pages, a failed thread page ending the seek; a loaded message the timeline does not show `NotLoaded`; a time equal to the oldest loaded message's reached with no page; a thread's parent whose fetch is in flight waited for (`Shown`; `NotLoaded` when it fails); a seek through an endless history of thread replies (ended at 100 requests, its chain at 200 pages, nothing more asked), a seek started in the middle of a chain going over the chain's end and on a thread that repeats a page (20 pages of its own); a failed page ending it with its error and a retry; a newer reveal answering the running one `Cancelled` (and no further page); a `load_older` during a seek (answered `false`, one request a page); `detach` of one of two handles, a sign-out and a suspension during a seek; a Kotlin cancellation asking no further page; a reveal before the first page waiting for it (a live message older than the page's window not taken for loaded), a removed message `Gone`; a thread handle (the parent by the thread's id, a reply two pages back) and a reply that is no row of the room; ids empty or over 255 bytes refused without echo, and `UnknownRoom` after `detach` |
| `search.rs` | `Room.search` (the search slice): a page of the dev server's answer (`tests/fixtures/f7b/chat_search.json`) as hits (the request's text trimmed, its room, offset and count; a thread reply's `thread_id`; markup not rendered; the author as the timeline names it), the second page by `next_offset` and the end, a blank text with no request, a text over 256 characters refused before any request (256 pass), a hostile answer (10,000 hits, a megabyte of text, an id and a thread id over 255 bytes, a hit of another room, system and `command` messages, an empty `tmid`: 25 hits, none of these but the last as no thread, one line of at most 1,000 characters), the count of files and the edited mark, `next_offset` counting the hits left out, an encrypted message's hit without text, the refusals with no request (an encrypted room, a thread's handle, after `detach`), the server's refusals (its bare failure and a 403 as `NotAllowed`, a bad pattern in both forms as `InvalidArgument` without its text, a rate limit with its wait), a Kotlin cancellation of a request that never answers (the client closes it), a sign-out answering a search in flight at once, a held page answered when it arrives, no search text or hit text in a log line, an error or a page's `Debug` |
| `encrypted_search.rs` | Words to search for: each reason (`Encrypted`, `Asks`, `Unknown`) in the header and as the refusal of `Room.search`, `Room.thread_list` and `Room.files` with no request, the lists without a text asked as anywhere, all three asked after the yes; a read-only room (`AsksHere`, the yes given there); a later page, a retry and an answer under way when the room becomes encrypted; no word in a log line or an error |
| `search_all.rs` | `Account.open_message_search` and `MessageSearch` (the search-all slice), on the mock's `rocketchatSearch.getProvider`, `rocketchatSearch.search` (over `method.call`) and `chat.search`: a server-wide search in one request (groups by their newest hit, five hits each, `cut` at the limit, `room_hits` newest first); rooms one by one, the most recently active first, at most two in flight, the provider's interval measured on the mock's read times, the counters; `chat.search` for another provider with an `in:` filter of two rooms; a failed provider lookup (`chat.search` meanwhile, no lookup again before its back-off); a rate limit (`Waiting`, then on); a room failing three times (counted, the search goes on); three rejections in a row (`Stopped { Rejected }`); a new query with a request in flight (dropped, the serial); a blank query; the 200 rooms and the hits' bound (`Stopped { TooMany }`); a second search (`Replaced`); `detach` and dropping the handle with a request in flight (the observer released); a suspension (`Stopped { NotConnected }`, refused, the provider looked up again after the resume, a new query); no request while suspended or while the session is not connected (the provider's lookup included), nor one with the words before the sync after a reconnect (a room encrypted during an outage), a stream that stays down holding nothing back; a query before the rooms are loaded; a sign-out and a session the server ended (`SignedOut`); a caller of `set_query` that stops waiting; `room_hits` of the query on screen; the bound reached exactly and the request it drops; the pacing outliving a run (also after a rate limit); a message brought again changed; a renamed room's group; at most 100 groups; a long room name in a group; answers racing new queries; a service room's hit; hostile answers (a megabyte text, 10,000 hits, a hit of another room, of a room the user is not in, without an id, an encrypted one); a text over 256 characters; no text or name in the records' `Debug`. The lib tests of `account/search.rs` add a query whose caller left and its answer after the publish, answers of an older run, of a target not in flight and after a stop, a too-large answer, a new session's new plan; `message_search.rs` a publish after the end; `lib.rs` no exported method named `close` or `destroy`. `cleartext.rs` adds the switch turned off during a search, `live.rs` `live_message_search` |
| `details.rs` | The details slice's reads: `Room.details` with no request (a channel's names, kind, avatar, texts with their line breaks, count, marks and actions; a direct message's partner; a broadcast room; a thread's handle; `detach`), `leave` not offered without `leave-c`, a new topic, a favourite set elsewhere and a member count each publishing the timeline with a new `details_digest` and answered by `details`, hostile room texts (a megabyte, bidi and control characters: at most 2,000 characters); `Room.members` from the dev server's answer (`tests/fixtures/f8/`: the request, the owner's role, names by the real-names preference, `filter`, `status`, `offset`, `im.members` in a direct message) and a hostile one (10,000 members, a megabyte of name, long ids and user names, no user name, 42 roles: 25 rows, roles only the three), the refusals (a text over 256 characters with no request, a 403, a 404, a bare failure, a rate limit, `detach`); the three message lists from the dev server's answers equal to `Room.search`'s page of the same answer, 25 hits of 31 with the next offset; `Room.files` from the dev server's answer (every field of the row, `typeGroup`, `name`, `groups.files` in a private group) and a hostile one (10,000 files, a megabyte of name, a long id, another server's address, an address over 8 KiB, an encrypted upload); `Account.user_card` from the dev server's answers (bob in a channel with its roles, alice's own card, jonas's direct room and server roles, no roles asked in a direct message or without a room, an unknown user, an answer about another user, an unknown room and bad arguments with no request, the room's roles failing) and a hostile one (a megabyte of bio, of status text and of name, 10,000 roles, 10,000 role holders); a Kotlin cancellation of each of the four requests (the client closes it); a sign-out answering two reads in flight at once; no filter, name, bio or status text in a log line, an error or a `Debug` |
| `room_actions.rs` | The details slice's writes, each server answer held behind the mock's gate where the order matters: `set_favorite` answering after the stream's change when the server answered first and after the server's answer when the change came first (one request; the row and `details` read when the call returns), the mark the room has with no request; `hide` out of the room list with its handle still open and its timeline going on, a hidden room with no request; `leave` out of the list with both handles of the room ended `Gone`; a change that never arrives applied by the account after the wait; the refusals with no request (no `leave-c`, a direct message, `Favorite_Rooms` off, `detach`) and the server's (the dev server's answers in `tests/fixtures/f8/`: the last owner, a favourite of a room the user is not in; a 401, a rate limit, a 500 without its text) with nothing changed, `error-room-already-hidden` and `error-user-not-in-room` counted as done; two favourites at once sharing one request and a hide waiting behind them; a Kotlin cancellation that does not stop the action; a suspension while the request runs and while the call waits for its change (applied at once), a sign-out while one call waits for its change and another's request runs (`NotSignedIn` at once); a thread's handle acting on its room; the same by a room's id without opening it: nothing asked but the action, one queue with an open handle, which a leave ends, and the refusals |
| `people.rs` | A room's people (`tests/fixtures/f11/`, the dev server's answers): what a card and a room offer by the user's role (owner, moderator, plain member, an administrator) and the room (a channel, a private group, a team's main room, a read-only room, a room where the member is muted and ignored, a direct message, no room, the user's own card); each action's request (the endpoint by the room's type, by id or by name, ignoring as a query, `teams.removeMember` in a team's main room, a thread's handle acting on its room); refusals with nothing asked (the rule, the user acting on themselves by id and by their own user name, bad ids, `detach`); the server's refusals by code (already owner, not a moderator, the last owner, not in the room, an unknown user, a 403, a 500 without its text, a rate limit), an answer lost after the request (asked once) and a connection never made (`NotConnected`, nothing sent); the room's queue (a member action behind a favourite, a leave behind a member action, in order); a Kotlin cancellation that stops neither a member action nor an invite; what a failed action's `may_have_happened` says (refused, a rate limit, a second factor asked, a 503, an answer cut before and after its headers, a request that never left) and the ends of a running one (a suspension, a sign-out before and after the server's word, the account's end, the room gone meanwhile); a suspension (the running request answered, the next call `NotConnected` with nothing asked, an invite stopped before its next name) and a sign-out (an action's own answer, an invite's outcome with the name in flight unsure); `invite` (a refused name in the middle with the next one tried, an answer lost in the middle, a rate limit, an archived room ending at the first name, a group's endpoint, the bounds and the rule with nothing asked); `invite_link` (the record with expiry and uses, the desktop's defaults in the request, an address that is neither `https://` nor the server's refused without it, `not_authorized`, the rule; no link in a log line or a `Debug`) |
| `calls.rs` | Video calls (the video slice): a card per state for reported rows only, in a room and as a thread's parent, one request per row, the row's revision and its unchanged system line; no request for a hidden handle or a saved row; twenty rows within the budget; a passing failure repeated; the room's event, a failure inside the server that leaves the card; a reconnect, a resume and a room opened again asking about running calls; a call of another room, an answer about another call, an over-long id and a plain message with a block; direct calls (join, again, back, a block); a thousand people with long names; `RoomHeader.video_call` by setting, permission, room state and both block marks, in a preview; the options asked once, kept, forgotten when the server's apps change and at a resume, each provider code asked again at every call; a start that asks for the provider first and rings nobody, its failures, one per room, a caller that leaves, a suspension, a sign-out or a room closed to calls during the wait; the addresses of a join, a refusal without a reason told apart by the call, one join per call, a suspension and a sign-out; no address in a log line, snapshot, error or `Debug`, a call's id only escaped; `live.rs` `live_video_call_without_provider` |
| `moderation.rs` | Reports and blocks (the reports slice): the menu's `Report`/`ReportUser` by the core's rule and `report_max_chars`; one request each for a message, its author and the card's user, with the id and the trimmed description (the bound inclusive in characters); refusals with nothing sent (empty and over-long descriptions, ids, the user's own message and id, a system message, an unknown row, another room's message, a room message on a thread's handle); a second report of the same target in flight refused (a user from a message and from the card one target); a Kotlin cancellation that does not stop a report; a sign-out leaving a running report the server's answer and the target free after signing in again; what each failed report's `may_have_happened` says; a suspension (`NotConnected`, nothing sent); the server's refusals by code against a lost answer and a 502; no description in a flushed log line, an error text or a `Debug`; the card's `block` and `can_report` (the user's own card, another room, no room); block and unblock by `im.blockUser` and, before 8.6, the methods (answered once the subscription shows it, a second block joining the first, the 5-second rule's settle); a failed block (`error-invalid-room` as `NotAllowed`, by REST and by the method) changing nothing; no offer in a direct room whose record has not come (of two or three) or for an id its `uids` lacks, `member_action` refused with nothing sent; `MessageRow.collapsed` on room and thread rows by the stream (`IgnoredAuthor`, `BlockedAuthor`, its revision, own and system rows, blocked by the partner); `live.rs` `live_report_and_block` |
| `block_person.rs` | Blocking a person from a card of any room: what the card offers (a room of three people is not theirs, the permission, the user's own card); the ignoring, then the block, each answered once the state shows it, a second tap joining; the direct room made with the present user name and its members checked, then hidden while it is empty; every way to end halfway and the next call that finishes it; the methods before 8.6; a caller that leaves, a sign-out between the steps, during one and after the block; what `may_have_happened` says of the call's error and of `failed` |
| `room_notify.rs` | A room's notification settings: what the subscription holds shown, an unknown value as none and the account's default beside; a save naming only the fields that differ, nothing asked when none does; refusals, an answer cut off and a server error each with its error and the settings unchanged; a change from elsewhere during a call standing; calls in the order made; the room left meanwhile; a suspension meanwhile; a room muted by its id without opening it |
| `discussions.rs` | Discussions and a team's rooms: pages, search and a room gone between two pages; the refusals of the reads, a private team; what the details offer by right, setting and kind, a discussion's parent; the row that announces one; the draft's name and an encrypted parent without a first message; a creation refused, two calls at once making one, a lost answer found by the same call and one that did not arrive made then, what the found one lacks told and not sent, a first message refused after the room was made, a lost call forgotten by a new call once its discussion is listed and after ten minutes, no connection (`NotConnected`, nothing sent), a missing subscription, a sign-out in between |
| `settings.rs` | A room's settings: what is offered and locked by role (owner, moderator, plain member, an administrator) and room (a channel, a private group, a direct message, a team's main room, a broadcast room, a default room, an archived room, a topic the facade shows cut), with nothing asked; each field alone and several together (the request's body, the answer only after the stream's room and, for the name and the type, the subscription; `settings` showing it; a type change keeping the handle); nothing sent for an unchanged field, a value the facade shows normalised, a locked field with its value, no field; a locked field that differs, archiving and deleting not offered, bad names and texts over the bounds refused with nothing asked; the dev server's refusals by code (`tests/fixtures/f11/`: name taken, name invalid, not allowed, not authorized, a room gone), a rate limit, a 500 without its text, an answer lost after the request (asked once), a connection never made (`NotConnected`, nothing sent); archive and unarchive (out of the room list and back, the handle going on); a delete ending every handle of the room once with `Gone` before its answer; the 5-second bound applying the change (also a delete) and a newer copy standing; the room's queue (a save behind a favourite, two archivings sharing one request, a delete behind them, a second save with nothing left to send); a Kotlin cancellation; a suspension and a sign-out |
| `commands.rs` | `Room.run_command` (the input slice): a built-in command run as the desktop runs it (the list loaded once, `commands.run` with the name in lower case and without its slash, the parameters trimmed, the room, a fresh 17-character trigger id; the call answering only after the server, held behind the gate), on a thread's handle with `tmid`; every refusal with nothing sent (not a command, over 1 MiB, over the server's limit, unknown, an app's, without the permission, a 300-byte name, a read-only and an encrypted room, `detach`; an encrypted room whose server allows unencrypted messages and a room known only by its subscription, both `EncryptionRequired`; a room encrypted while the call waits for the list, `EncryptionRequired` at its turn; a thread's handle after threads were turned off, `Refused { ThreadsOff }`); the list loaded on demand, an empty list and a failed load as the call's error and tried again at once, a suggestion's load waited for; the server's refusals by code with no server text and no parameter in an error or a log line; a Kotlin cancellation that does not stop the command; two calls on one room in turn while another room's runs; a sign-out (`NotSignedIn` for a running, a queued and a list-waiting call) and a suspension (`NotConnected` for the queued call, the running one answered as usual) |
| `suggest.rs` | `Room.suggest` and `apply_suggestion` (the input slice): each trigger at a cursor in UTF-16 units with non-ASCII text before it and inside a surrogate pair; `/` only at the text's start; the local answer with nothing loaded (`pending`, one load for many calls) and after the load (the core's ranking, `@all`/`@here` by the room's rule, real names); `ask_server` merging the server's users and rooms without duplicates, cut to ten; a cancelled call (its query dropped, the load still kept); a failed members load tried again after the 15-second pause, an empty list kept five minutes; a call parked for one room's members not answered by another room's load; at most 64 rooms' members kept; the commands by permission, their retry pause and their i18n keys apart (`hint_key`, `subtitle_key`); emoji with the server's own first; a long room name that takes none of the ten places; nothing where the composer may not send; a direct message's members by its type; a thread suggesting for its room; the bounds; a sign-out (waiting calls `NotSignedIn`, a load in flight dropped, nothing kept for the next login) and a suspension (`NotConnected`, a query in flight dropped); no text in a log line or `Debug` |
| `own_status.rs` | The own status (`Me`'s status fields, `status_options`, the four writes) on the mock: the text, a future and a past expiry and a cut text in `Me`; the options by the invisible and text settings and the custom statuses (an over-long id left out); refusals before sending (a status, custom status or text not offered; a time not in the future, an offset or time out of range; a clear time on a server before 8.6: `Unsupported`); each request's body (a preset with an empty text, a custom status, a text alone, `expiresAt` for 30 minutes, a time, "Today" at two offsets, `Current`, "Keep this status"); a cut text sent back with nothing sent; the state published before the answer; a 500, a cut connection, a refusal and a rate limit applying nothing; `error-status-not-allowed`; nothing sent while suspended or before the first load; a waiting write checked at its turn (a suspension while the first runs: the first `Ok`, the second `NotConnected`); three writes in order behind a held answer; a Kotlin cancellation; the recent texts; a sign-out answering the running and the waiting write; no status text, custom name or server text in an error text or a log line. The lib tests of `dto/own.rs` and `dto/account.rs` add the bounds of the custom statuses and the recent texts and no text in the `Debug` of `Me` and `StatusOptions`; `live.rs` `live_own_status_round_trip` sets alice's status, text and 30-minute expiry on the dev server and sets them back (a guard restores them over REST when the test fails; a rate-limited write or restore waits as the server says, at most 61 s, and is sent once more) |
| `own_profile.rs` | The own profile and avatar on the mock: `profile()` from the own record and the settings (labels, a bio's breaks, the size limit, locked fields, no password, two-factor off, an over-long address left out); a cut nickname and bio shown bounded and never sent back, a change of them `Locked`; `check_profile`'s errors per field and `changes`; a save sending only the changed fields, trimmed, once; no request without changes; the state published before the answer (20 rounds); a rate limit with its wait, a 500 and a refusal applying nothing; the avatar file's checks before it is read (size, empty, a directory, a relative path, size before type) and its types; the multipart part and `AvatarChanged`; `reset_avatar`'s body; both refused without the setting; the profile's writes behind a held status write; nothing sent while suspended, `NotSignedIn` after a sign-out; no value, path or file name in an error text or a log line. The lib tests add the bounded read (`account::profile`) and no value in the `Debug` of `OwnProfile` and `ProfileEdits` (`dto::own`); `live.rs` `live_profile_save_and_restore` (a unique nickname saved and the old one saved back; a guard restores it over REST when the test fails) and `live_avatar_set_and_reset` (a small PNG, then the default; skipped when alice has a custom avatar; a guard resets it when the test fails); a rate-limited write or restore waits as the server says, at most 61 s, and is sent once more |
| `own_credentials.rs` | The change of the own password and e-mail (`change_password`, `change_email`) on the mock: each factor's one request, body and `x-2fa-*` headers byte for byte (the password as its SHA-256, codes trimmed, nothing for two-factor off); the plain current password in no byte the mock got; a wrong code for the method sent `TwoFactorInvalid` with nothing applied and the next try a new change, too many `TwoFactorAttemptsExceeded`; the server asking for another method (a wrong-code answer naming it, a challenge) `SecondFactorRequired` with the own record read again first; a factor other than the host's refused with nothing sent, at the call and at the turn; the policy read once per sign-in, a failed read not kept, dropped at a sign-out, another user's sign-in and a `PasswordRejected`, `check_password`'s rules, mismatch, empty and too long (1024 and 1025 bytes); the server's password refusals `PasswordRejected`; a 500, a broken answer and a rate limit each one request; a queued change refused at its turn after its field was locked; a sign-out answering a waiting change (never sent) and a running one; a cancelled caller's change sent and applied; locked fields; the state published before the answer (20 rounds); every check refusing with nothing sent (the address at 255 and 256 bytes, control characters and separators; the password and the proof at 1024 and 1025 bytes, the bounds sent); the e-mailed code only for `Email`, not for e-mail codes without a verified address; no secret in an error text, a `Debug` output, the state or a log line at trace (codes as sent, failing answers that echo the address and the password). `live.rs` `live_password_change_keeps_this_session` (a throwaway user that `admin` creates and deletes) |
| `mock_rc_session.rs` | The mock against a real `rocketchat` session |
| `log_sink.rs` | `set_log_sink` under the real global dispatcher |

A proxy in the environment does not matter to them: this device is reached
without it (`rocketchat::proxy`), also when `NO_PROXY` does not name it.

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
in rooms named `f1-…`, a picture (uploaded over REST) downloaded by
`download` from its thumbnail and original addresses, again from the disk,
and gone after the sign-out, and a small PNG sent by `send_file` (an `Image`
whose original downloads to the same bytes) and a text file sent into a
thread, in rooms named `f3-…`, a thread opened, paged (60 replies) and replied in
(also to the room), a thread opened by a reply's id, and a thread marked
read by call (the room header's `unread_threads` unlists it) in rooms named
`f4-…`, a thread marked read by the facade once its rows were reported, and
a reply with a link that stays unread until it was reported (skipped when
the server's `API_Embed` is off), a thread followed and unfollowed from
the room and from a thread list, and the thread list's filters and search
against what the server lists, in rooms named `t2-…`, a person and a
private group found by `find`, a page of each directory kind, room names
checked and a user's abilities, in a room named `f7-…`, a public channel
bob makes through the facade that alice finds, previews, joins and posts
into, a private group alice makes with bob (and its name then taken), and
alice's direct room with bob opened by user name (rooms named `f7-…`,
deleted afterwards; the direct room between the two dev users stays), a
word alice posted (and a thread reply with it) found by `Room.search` in a
private group named `f7-…`, the first of 120 messages (posted by `admin`,
whom the server's rate limit lets through) shown by `Room.reveal` from a
fresh handle of alice's, with and without its time, in a private group
named `f7-…`, the link `Room.message_link` makes for a message alice posted
recognised by `Account.link_target` and placed by `Room.locate` (its time,
no thread) in a private group named `f7-…`, the details, members, pinned
list and files of a private group alice makes with bob (a file alice sent
found and downloaded by its row's address) and the cards of bob and of
alice with their roles in it (named `f8-…`, deleted afterwards),
`Room.set_favorite`, `hide` and `leave` on two private groups named
`f8-…` (deleted afterwards): one alice makes (favoured and unfavoured,
refused `LastOwner` for her leave, hidden with its handle left open), one
`admin` makes with alice as a member (left: out of her room list, her
handle ended `Gone`), the suggestions in a private group alice makes with
bob and `Room.run_command` in one of her own (`/topic` seen in `details`,
an unknown command refused, `/shrug` posting a message; both named `f9-…`,
deleted afterwards), a room's people in a channel alice makes (named
`f11-…`, deleted afterwards): bob added (an unknown name refused by
itself), made moderator (a second time `NoChange`), muted, unmuted,
ignored and no longer ignored, each seen on his card, removed (then
`NotInRoom`), and the room's invite link made (the server keeps the link's
record after the room is deleted; the test removes it as `admin`), a room's
settings in a channel alice makes (named `f11-…`): topic and description
changed, made private (its handle gets a new message), made read-only,
archived (unarchiving refused with nothing asked: `unarchive-room` is an
administrator's by default) and deleted through `Room.delete` (its handle
ended `Gone`), reports and blocks against a throwaway user (`rep-…`, with
its group and direct room deleted afterwards): a message of theirs, its
author and the user from the card reported as alice, seen as `admin` in the
moderation console (the trimmed description, two user reports) and
dismissed again; block and unblock in the direct room read back from the
subscription's `blocker`; another throwaway user (`blk-…`) blocked from a
group (the direct room made, the ignoring and the block read back),
unblocked, blocked again and unblocked,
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

**CI for Android** (`.github/workflows/mobile.yml`, never on a tag, on pushes and
pull requests that touch the shared crates, `mobile/android`, `mobile/locales`,
`mobile/rules`, `Cargo.toml`/`Cargo.lock`, the Rust version
(`.github/rust-version`), the workflow or the Android release's scripts and
workflow):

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
- Every step that can fail appends its output to one log; on failure the
  last step turns compiler errors (`path:line: error:`) and the
  cargo-oriented patterns of `.github/scripts/test-annotations.py` into
  annotations, readable without access to the job logs.
- Instrumented Android tests do not run in CI (no emulator).
- The workspace jobs of `ci.yml` build and test `rustket-ffi` on the desktop
  hosts like any other member.

**CI for iOS** (`.github/workflows/ios.yml`, on pushes and pull requests that
touch the shared crates, `rustket-l10n`, `rustket-mock-rc`, `mobile/ios`,
`mobile/locales`, `mobile/rules`, the Cargo files, the Rust version
(`.github/rust-version`), the scripts it runs or the workflow, never on a tag;
weekly and by hand; the same log and annotations):

- `logic` (ubuntu-24.04): `bash -n` and shellcheck over the iOS scripts,
  `dev/ios-kit.sh test` and `lint` in the container, cargo with `--locked`, and
  clippy for `aarch64-apple-ios` with `-D warnings` through `dev/cross` (above).
  A failing step does not stop the ones after it. It does not use the dev
  server.
- `app` (macos-26, only after a green `logic`; Xcode 26.6 pinned as in
  `release.yml` and `app-store.yml`, the pins move together: docs/app-store.md,
  Xcode pin): checks that `MARKETING_VERSION` in `project.yml` equals the Cargo
  version; XcodeGen 2.49.0 from its release zip, verified by sha256;
  `walks.sh build`, `tests` and the three passes, each in a step of its own that
  runs whatever became of the one before. The simulator is the iPhone of the
  newest iOS runtime the pinned Xcode's simulator SDK supports; it starts at the
  job's beginning, beside the build.
- **The Rust library is cached** (`mobile/ios/build/generated`, `headers`,
  `RustketCoreFFI.xcframework` and the mock server's program) under a key of
  the Xcode version and the contents of everything that goes into it: the
  sources and manifests of the shared crates, the bindings generator and
  the mock server, `Cargo.toml`, `Cargo.lock`, `build-rust.sh`, the Rust
  version (`.github/rust-version`), and the library's cargo profile. A change of
  Swift alone builds no Rust. A new file that goes into the library and lies
  outside the listed paths must be added to the key, or CI tests an old
  library. The entry is saved right after the build, before a test can fail,
  and there is no fallback to a similar one.
- **The library's profile**: a push and a pull request build it with cargo's
  `release` (`RUSTKET_MOBILE_PROFILE`), without the slow link-time optimisation
  of `mobile`. A run by hand (Actions → iOS → Run
  workflow) and the weekly one on `main` build it with `mobile`, the profile
  that ships, always anew, and test the app with it: look at such a run before a
  release of the iOS app. `sizes.txt` names the profile; only `mobile`
  shows the shipping size.
- A run on `main` is not cancelled by the next push: its caches serve every
  branch. What was compiled is kept after a failure too (`cache-on-failure`),
  and after a cancelled run on a branch. Such an entry of rust-cache can be
  incomplete, and it is not saved again under the same key. When the runs
  report `full match: true` and still compile dependencies, delete the entry
  that the log names: `gh cache delete <key>`.
- **The device's library** is built on `main` only (`RUSTKET_IOS_SLICES`), and
  the app is linked with it there, unsigned. On a branch nothing compiles the C
  code or links for the device (the clippy above writes empty files for the C
  code): such a break shows on `main`, or earlier in a device build on a Mac.
- **Eight Macs** share the walks (the matrix of the job `app`), four at a time
  (`max-parallel`): GitHub gives five at once, `ci.yml` needs one, and a job that
  waits for a Mac longer than some 15 minutes is cancelled. The app's tests and
  the passes 1 to 5 and 24 on one, the rooms with the passes 8 to 11, 17 and 23
  on the second, a room with 12 to 16 and 25 on the third, writing with 7 and 18
  to 22 on the fourth, what is done to a message with 26 to 30 and its pictures with
  33 on the fifth, threads with 31 and 35, the picture viewer with 37
  and 38 and files with 39 to 41 on the sixth, the Kit's tests, the card of a person and reports with 32 and
  36, the pictures with 34, the password that the phone made with 45 and writing in an encrypted room with 46 and
  47 on the seventh, the tests of a room and the
  passes 6 and 42 to 44 (the keys of encrypted messages) on the eighth. The step limits of every part
  come near the 360 minutes that GitHub gives a job, and may not go over them. A new pass gets a
  step, its number in one of the eight lists and room under that part's limit, or
  a part of its own. The hosted tests are
  too long for one Mac: those of writing run on the fourth (`walks.sh tests
  writing`), those of a room, its messages and threads on the eighth (`tests
  room`), a class that `walks.sh` does not list with the others on the first
  (`tests others`), the Kit's on the seventh (`tests kit`). A Mac of GitHub did
  some 280 of the app's tests in an hour (2026-12-31); `logs/walks-tests-*.log`
  among the pictures has the time of each.
- The artifacts `ios-pictures-1` to `-8` (14 days, uploaded also after a
  failure): the walks' pictures and trees, where the lines of a room stood in
  each frame (ids and numbers), `test.log`, `sizes.txt` (the library, the app,
  the cache entry) and `facts.txt` (what this Xcode and simulator do).
  Artifacts of a public repository are public: only the mock server's invented
  workspace may show in a picture.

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
- The tag is pushed only when `CI` and `Mobile` are green for its commit on `main`
  (`gh run list --commit <full hash>`; `Mobile` has no run when the commit touches
  nothing of the Android build: then its last run on `main` counts). A tag starts
  neither of them (README.md, Build from source, says what to do about a
  cancelled or a missing run).
- A version code is used once. Never delete and recreate a release or a tag
  to replace a build: tag the next build number.
- Before the tag, by hand: `./gradlew connectedDebugAndroidTest` on emulators
  of API 34 and 36, and of API 26 as well when `decoder/` of the Android app
  changed. CI starts no emulator, so nothing about the real picture processes
  (`mobile/android/README.md`, The picture process) is proven there. When `decoder/`
  changed, also play a GIF in the viewer of the release package: the tests run a
  debug build, and R8 can take from a release what holds a frame's time.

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
screen). The iPhone's app has the file in its bundle when `build-rust.sh`
made the device's library, and shows it from "My account"
(`mobile/ios/README.md`; its titles are found by the lines of 78 "-" or "="
that `packaging/notices.py` draws around them: a change of that form there
changes `NoticeBlocks` in `RustketKit`).

- What it covers, in this order: a section of bundled entries, each title
  saying where the material is: the Rust standard library (statically linked
  into `librustket_ffi.so`), the emoji table, the list of top-level domains
  and the BIP-39 word list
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
- `RUSTKET_FCM_APP_ID`, `RUSTKET_FCM_API_KEY`, `RUSTKET_FCM_PROJECT_ID`,
  `RUSTKET_FCM_SENDER_ID` (optional, all four or none): the Firebase
  project of push notifications (Push notifications, Android), from the
  project's `google-services.json`: `client[0].client_info.mobilesdk_app_id`,
  `client[0].api_key[0].current_key`, `project_info.project_id` and
  `project_info.project_number`. Variables, not secrets: the values are in
  every APK. The unsigned build job passes them to the release build only
  (not to the tests and lint) and says "push: configured" or "push: not
  configured" in its log, never a value; with any of them unset the
  release has no push.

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
4. Tag the first build, once the commit's CI is green (`git tag android-v0.4.0-1 && git push origin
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

Later builds: tag `android-v<version>-<build>` (its commit's CI green first); the play job uploads the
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
  each and matching symbol files, the same third-party notices, no Firebase
  start-up provider in either manifest, in both exactly the permissions and
  the exported components the script lists, 16 KB alignment and the bundle's
  16 KB page-alignment setting). A permission or an exported component that a
  library's update brings, or takes away, fails the check with its name: look
  at why it is there, then take it out in the app's manifest
  (`tools:node="remove"`) or add its line to `PERMISSIONS` or `EXPORTED` in
  the script, and look whether Play's declarations change with it. A component
  that is not exported needs no entry. Artifact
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

## Releasing for iOS

`.github/workflows/ios-release.yml` builds the iPhone app, signs it and puts it into
App Store Connect, where TestFlight gives it to internal testers. It is made
like the Mac's `app-store.yml` (docs/app-store.md) and shares its environment
`app-store`, its certificate, its API key and the app's record in App Store
Connect. No GitHub release is made: the desktop updater reads
`releases/latest`. A submission for App Review or to external testers is made by
hand in App Store Connect; nothing here does it.

| Run | What happens |
| --- | --- |
| tag `ios-v<version>-<build>` | build, gates, sign, validate, upload |
| push to `ios-release-dry-run` | the same without the upload; without the profile's secret the signing is rehearsed, with a warning. `CI` and `iOS` do not run for this branch |
| manual run on `ios-release-dry-run`, `upload: true` | validates and uploads |
| manual run on an `ios-v*` tag | the same as the tag's push |
| manual run on another ref | only the build job (no signing environment) |

### Versions, tags and build numbers

- `<version>` is the `[workspace.package] version` of `Cargo.toml`, and
  `MARKETING_VERSION` in `mobile/ios/project.yml` says the same (the build job compares
  all three). `<build>` is a number from 1 to 99 without leading zeros. It only tells
  the tags of one version apart.
- The build number that App Store Connect sees (`CFBundleVersion`) is
  `<run number + IOS_BUILD_OFFSET>.<attempt>`, for example `7.1`, as for the
  Mac. It has to grow within a version. Raise the repository variable
  `IOS_BUILD_OFFSET` (optional, default 0) above the last uploaded number if the workflow is ever
  renamed: its runs then count from 1 again.
- "Re-run failed jobs" after a failed signing job takes the app that is already
  built, with the build number of the earlier attempt; the signing job accepts
  that. When App Store Connect already has that number, use "Re-run all jobs":
  it builds the app with a higher one.
- Tag a commit of `main` whose runs of `CI` and `iOS` are green: a tag starts no tests.

### The jobs

- `ios-build` (macos-26, no environment, no secret, 90 minutes at most): the version;
  the tests of the release scripts (`packaging/ios/test_ios_app.py`); the device's
  library with the shipping cargo profile and `--locked`; the third-party notices;
  `xcodebuild archive`, unsigned; the gates; a rehearsal of the signing. Artifacts:
  `Rustket-ios-unsigned.tar` (7 days) and `Rustket-ios-dSYMs.tar.gz` (90 days), which
  reads the crash reports of this build. The .ipa carries no symbols, so App Store
  Connect shows its reports unsymbolicated.
- `ios-upload` (macos-26, environment `app-store`, only the tags and the dry-run branch): runs no cargo,
  no XcodeGen, no build and none of the app's code. It unpacks the archive (only files and folders below
  `Rustket.app`; a link, a signature or a profile is refused), runs the gates
  again, signs, validates and uploads with `altool`, whose output
  `packaging/macos/altool_result.py` judges: an upload counts only with altool's words
  `UPLOAD SUCCEEDED` and `Delivery UUID`, and after them it is never tried again. The .ipa is
  kept 7 days. The keychain, the
  key and the profile are always removed.
- **The gates** (`packaging/ios/check-app.sh`, decisions in `ios_app.py`): arm64
  alone, iOS 17.0 and the SDK of the pinned Xcode in all three binaries; the
  version, build number and bundle id; `RustketPushEnvironment` is `production`;
  `ITSAppUsesNonExemptEncryption` is false; the icon, the notices and the privacy manifest
  are there; nothing of a build or a test lies in it; exactly the frameworks
  `RustketCore` and `RustketKit`; no debug switch and no name of the mock server in a
  binary (the names are read from `mobile/ios/Rustket/Debug`, the tests and the mock's
  `Cargo.toml`); every required-reason API is in the privacy manifest.
- **Signing** (`packaging/ios/sign.sh`): checks the profile, writes the
  entitlements, signs the frameworks and then the app, reads the signature back and
  packs the .ipa. The app claims exactly `application-identifier`, the team, `aps-environment`
  production, `get-task-allow` false, `beta-reports-active` true and its two keychain
  groups; what the profile allows beyond them is not taken over. A profile that does
  not fit stops the job with a sentence that says what to do.
- **The rehearsal** (`sign.sh --rehearse`) goes the same way with a profile it makes itself:
  ad hoc in the build job, and in the signing job, as long as something is missing, with the
  real certificate if that is there. Only Apple's own answer is then untried.

### The owner's steps

Apple's names of pages and buttons are those of its help on 2026-12-31. The certificate,
the API key and the variables are there already (docs/app-store.md). Keep the order of steps 2
and 3: step 3 opens the environment that holds them to refs which only step 2 protects.

1. developer.apple.com → Certificates, Identifiers & Profiles → **Identifiers** →
   `io.github.sokolcloud.rustket`: **Push Notifications** is ticked. Switching it on makes
   the Mac's profile invalid (docs/app-store.md, step 3).
2. GitHub → Settings → Rules → Rulesets: a tag ruleset for `ios-v*` and a branch ruleset
   for `ios-release-dry-run`, with the same restrictions and bypass list as Android's
   (Releasing for Android, GitHub settings) and for the same reason: whoever can push
   them can change the workflow and use the certificate.
3. GitHub → Settings → Environments → **app-store** → Deployment branches and tags: add
   the tag rule `ios-v*` and the branch rule `ios-release-dry-run`. Without them the signing
   job does not start.
4. developer.apple.com, the same page as in step 1 → **Profiles** → + → under Distribution
   **App Store Connect** (not "Mac App Store Connect")
   → Continue → the App ID `io.github.sokolcloud.rustket` → Continue → the **Apple
   Distribution** certificate that `MAS_CERTIFICATES_P12` holds (by its expiry date, when
   there are several) → Continue → name "Rustket iOS" → Generate → Download.
5. On the Mac, in the folder of the download:

   ```sh
   security cms -D -i Rustket_iOS.mobileprovision | grep -A1 -e aps-environment -e beta-reports-active
   base64 -i Rustket_iOS.mobileprovision | gh secret set IOS_PROVISIONING_PROFILE -R sokolcloud/rustket --env app-store
   ```

   The first command shows `production` and `<true/>`.
6. App Store Connect → Apps → Rustket → in the sidebar **Add Platform** → iOS → Add. The
   Mac app's record gets a second platform with the same Apple ID (`MAS_APPLE_ID`). Its version 1.0 may stay: set
   it to the real one before a submission. Do this before the first run that validates.
   Once an iOS build was uploaded the platform cannot be taken away again.
7. App Store Connect → Rustket → **TestFlight** → + next to **Internal Testing** → a name →
   tick **Enable automatic distribution** → Create. In the group → **Invite Testers**: users of
   App Store Connect with access to the app, 100 at most.
8. On the iPhone (iOS 17 or later): install **TestFlight** from the App Store and sign in with
   the invited Apple Account. After an upload Apple processes the build and writes an
   e-mail; then TestFlight offers it for 90 days. An error of the processing (a code
   `ITMS-…`) comes by the same way.

Each year, or when a capability of the App ID or the certificate changes: steps 4 and 5
again. The run warns when the profile has less than 30 days left.

### The first signed build

Look at it once by hand, on the .ipa artifact of the run:

```sh
unzip -q Rustket-*-ios.ipa -d ipa
codesign -d --entitlements - --xml ipa/Payload/Rustket.app | plutil -p -
```

`aps-environment` is `production` and the first keychain group ends in `.shared`. `sign.sh`
compares the same; this shows that it does. Then, on the phone:

- **An iPhone that had a build from Xcode**: remove that app before installing from
  TestFlight. Its keychain entries lie in the app's own group, new ones go into
  `.shared`, and with both the app could read the older one. The first start after a new
  installation deletes what is left in both (Clean first start, Secrets above).
- Sign in, close the app, open it again: the account is still signed in.
- **Notifications** need Apple's key at the server's push gateway, for the environment
  production (docs/push-setup.md, step 5), and the server pointed at that gateway.
  Without it the gateway answers such a push itself and nothing arrives; everything else can be tried.

### The privacy manifest

`mobile/ios/Rustket/PrivacyInfo.xcprivacy` lies in the app and in both frameworks, since
Apple asks for one in every bundle whose binary uses a listed API.

**No tracking, no collected data.** Apple counts data as collected when the developer or a
partner can access it for longer than answering the request takes:

- What a person writes, their account and their phone's push address go to the servers they
  add. Their organisations run those, not the publisher of Rustket (the review server aside, as for the Mac).
- A notification passes the server's push gateway and Apple. Only the publisher's gateways can
  send to the iPhone app (docs/push-setup.md, step 5), so its text and the push address pass
  through there. The gateway hands them on at once, stores and logs neither (docs/push-gateway.md), and
  keeps only hashes of addresses that Apple does not know, in memory, for 6 hours.
- There is no telemetry, no crash reporting of our own and no library that sends anything to its maker.

If the publisher runs a workspace for its users, or a gateway keeps more, this and
the App Privacy answers in App Store Connect change together.

**The listed APIs:**

| Category | Reason | Why |
| --- | --- | --- |
| File timestamp | C617.1, files in the app's container | SQLite's and Rust's `stat` family; the age of the offline cache and of downloads; `lstat` in `TextFolder.swift` |
| System boot time | 35F9.1, time between events in the app | the clocks of Rust and Swift behind every timeout and animation. The imports show none of the two listed names, only `clock_gettime`, which Apple's list leaves out |
| Disk space | E174.1, enough space to write | `statfs` and `fstatfs` from SQLite, which asks for the kind of the file system. None of Apple's reasons describes that; this is the nearest one |

`UserDefaults` and the list of keyboards are not used. When a file that the person picked is
looked at where it lies, outside the app's folders, the first category also needs 3B52.1. The gates compare what each
binary imports with these categories, not with the reasons: those are for a person to judge.

## Push notifications

### What is built (the client side in Rust)

The facade registers the device's push token with every signed-in account's
server that can deliver to this app (not one that sends through Rocket.Chat's
own gateway) and reads an incoming push for display: the host hands in the
token and the push's data map, on iOS the notification's `userInfo`. The
Android app's side is below (Android). The iPhone app asks for the permission,
gives the token, shows each account's state, opens the room of a tapped
notification, takes away the notifications that were read or are of nobody here
and sets the number on its icon (`mobile/ios/README.md`, Notifications). Answering
from a notification is not built.

- **`Rustket.set_push_token(kind, value, app_name)`**: `kind` is `Fcm` or
  `Apns`; `app_name` is the name the push gateway routes by (the APNs topic,
  the bundle id, on iOS). Kept in memory only: give it again at every start
  and whenever the platform renews it. An empty or over-long value (more
  than 4096 bytes) or app name (more than 256) is `InvalidArgument` and
  changes nothing. **`Rustket.clear_push_token()`** forgets it. Both are
  async: they store the token (or clear it) and tell every account's actor
  before they first wait, then return once every account has published the
  state that shows the call (`Waiting`; `Registered` or `Failed` unchanged
  for the same token; `ServerOff`; `OfficialGateway`; `NoToken`), so `state()`
  matches a returned call; with two calls at once it shows the token stored
  last. Neither waits for a server; a cancelled call stops only its wait. The
  token is treated as the auth token is: never in a snapshot, an error text, a
  `Debug` output or a log line.
- **`AccountSnapshot.push: PushState { status, official_gateway }`**:
  `status` is `NoToken` (no token given, or cleared), `ServerOff` (the
  server's public setting `Push_enable` is off: nothing is registered),
  `OfficialGateway` (the server sends through Rocket.Chat's own gateway:
  nothing is registered), `Waiting` (a token, but no session yet, or a
  registration, or the question before it, under way or due), `Registered`
  or `Failed` (the last attempt failed; the next one as below). A failed
  question replaces neither `OfficialGateway` nor, while no registration is
  due (the hour below), `Registered`; so an `official_gateway` of `Some(true)`
  never stands beside `Failed`.
  `official_gateway` is what `push.info` last said under this login, known
  before a registration: `Some(true)` when the server's gateway setting is
  Rocket.Chat's own gateway address, which delivers only to Rocket.Chat's
  own apps, so the host can tell the user that this server's pushes do not
  reach this app; `None` while not known (an older server cannot say).
  `OfficialGateway` stays while suspended and while the next session asks
  again. The server compares only the setting's text with the default address,
  so it can be wrong: `Some(true)` on a server in native mode that left the
  default address in the setting (no gateway is used), `Some(false)` for a
  multi-line setting whose first line is the official gateway (only the first
  line is used) or for the default address written another way. So a server in
  native mode with the default address left in the setting gets no registration
  from this app.
- **The gateway is asked first** (`push.info`, per account, in its actor):
  with a token, a session whose first sync completed (the server's settings
  are known then) and `Push_enable` not off, once per session; the answer
  holds for the session, also for a token that changes in it, and the next
  session start asks again (an administrator can change the gateway).
  - `defaultPushGateway` true: **the token is not registered**, since the
    server would send this person's notification texts to Rocket.Chat's cloud
    for an app it cannot deliver to. A token this login registered earlier in
    this process is removed (`DELETE push.token`), and once per login in this
    process the current token is removed without such a mark too: an earlier
    version of the app or an earlier process may have registered it (a 404
    is "none there"). While the token stays the current one the removal is not
    repeated, also not after a failure; only a registration sent since makes
    another one due.
  - false, no such field, or a server without the endpoint (a 404): the
    token is registered by the rules below.
  - Any other failure: nothing is registered, and the state is `Failed`. A
    401 or 403 holds the rest of the session (here and below a 401 of
    Rocket.Chat, in JSON; a gateway's page is a failure like a 5xx); after anything else (the
    network, a time-out, a 5xx) it is asked once more 60 seconds later, then
    at the next session start: one retry per session for the question and
    the registration together. Another token is asked for at once, except
    after a 401 or 403.
- **The rules of a registration** (`POST push.token`): at every session
  start, once the gateway is known not to be Rocket.Chat's own (or cannot be
  known), the token is registered, unless this login
  registered the same token less than an hour ago in this process; a token
  that differs from the registered one is registered at once with a session,
  otherwise at the next session start; one request in flight per account
  (the question, a registration or a removal), and a token that changed
  meanwhile is registered after it; an answer of an earlier login changes
  nothing. A failure is tried once more 60 seconds later while the session
  lives (also for the token this login had already registered), then at the
  next session start; a 401 or 403 is not retried in the session; the failure
  of a request sent in an earlier session changes nothing.
- **A token that is not wanted any more** is removed from the server
  (`DELETE push.token`), also when there is no session at that moment: the
  account keeps it, while it stays signed in, until the removal was answered
  (a 404 is "none there").
  - Kept are: a cleared token this login registered; a cleared or replaced one
    that an earlier process may have registered under this login (one cleared
    before the first session or before `push.info` was answered, also while the
    stored login could not be read yet; a removal too many is harmless); one
    whose registration failed, since the server may have taken it, or whose
    removal failed under Rocket.Chat's own gateway; and one
    cleared or replaced while its registration was in flight. A registered
    token that is replaced is not: the server keeps one record per login, and
    the new one's registration takes its place.
  - It goes out at once with a session, else with the next one: when its first
    sync completed, or when a lost connection is back; before a registration,
    whatever the gateway and `Push_enable` say. Nothing is sent while suspended
    or to a cleartext server that is not allowed.
  - A removal that failed (no connection, a time-out, any error status, a 401
    or 403 too) goes out again in the next session, once per session. One that
    got no answer (it may have been sent before the loss of the connection was
    noticed) goes out again in the same session too, once after each later
    sync, as a reconnect brings one. A removal that failed holds
    no registration back. After a 401 or 403 of `push.info` or of the current
    token's registration the session sends no removal either.
  - The same token set again before that is not removed; set again while its
    removal is under way, it is registered after the answer. A removal that
    failed here may still reach the server after that registration, so the
    next session start registers once more, also within the hour.
  - A sign-out and the server's end of the session drop what is kept: the
    server removes the record with the login. So does another user's sign-in.
    When the stored login could not be read and the same user signs in by
    hand, it stays kept: the earlier login was not ended, and the server
    removes by token and user. At most four tokens
    are kept, the newest: the server holds one record per login, so the others
    are there only because an answer did not say.
  - **Only in memory**: the token is never written to the disk, so what was not
    removed when the process ends (or the account's actor, after a panic)
    stays on the server. So does a token whose registration was given up here
    and reaches the server only after its removal. What cures that is the
    platform: when the person switches notifications off, the host also deletes
    the device token there (Firebase's `deleteToken`, iOS's
    `unregisterForRemoteNotifications`): through Rustket's gateway, which
    answers a send to a token it knows to be gone with 406, the server then
    drops the record at the next push (on other routes that depends on the
    platform's answer).
  - The host drops incoming pushes while its own switch is off, which is what
    makes the switch reliable on Android; on the iPhone the system shows a push
    without asking an app in the background, so there one may still come until
    the server has heard of it.
- A sign-out sends nothing for its own account (the server removes the login's
  record when the revoke reaches it) and the next login registers again. A
  token call still queued when the `Rustket` is gone changes nothing (an answer
  or a sync already in the actor's batch may still send one request). Nothing
  is sent while the app is suspended; the resume's session start asks the
  gateway again and registers (within the hour only when the token or the
  login changed).
- **Several accounts of one server.** The server keeps one record per token
  and app name, for the login that registered last; the others' `push.status`
  goes on saying `Registered`, although only that one gets pushes. When one of
  them signs out, is signed out by the server or is removed, the record may go
  with it, so every other signed-in account on that server registers again at
  once, whatever the hour's rule, a hold after a failure or a used retry say,
  and at its next session start without a session (suspended) or after a 401
  or 403 in it. The order against the revoke does not matter: a
  registration takes the record over for its own login. A registration of the
  ended login that is still under way can take it back once more, so its answer
  makes the others, and this account's own next login, register again. Two
  accounts are on one server when their addresses are equal, or both servers'
  public setting `uniqueID` is (one server under two addresses; `add_server`
  refuses the same address twice). An account elsewhere sends nothing. The
  removal of an account whose actor had stopped (`Failed`) tells nobody: the
  others register at their next session start after the hour.
- **The server's own address.** The server writes its own address (its
  `Site_Url`) as `host` into a push, whatever address the account was added
  under. The config keeps it per server (`site_url` of the entry): written,
  where it differs, at the end of every sync, in the first of a session before
  the token is registered, when settings that a sync did not bring arrive
  after it, and when the administrator changes them while the app is connected
  (a suspension that follows waits for the config as for every change of it);
  from the public settings `Site_Url` (only a full `http(s)` address) and
  `Force_SSL` (then the server writes `https` for `http`, except for
  `localhost` and `127.0.0.1`), normalised as an added server's address is. A
  change of the settings while the app is suspended or offline is known with the
  next sync; pushes in between are `None`. An entry of an older version of the app
  has none until its first sync with this one, and until then only the address
  it was added with counts. An older version that writes the config keeps the value and does not
  renew it. `push_note` and `push_note_apple` choose the account so:
  1. the one whose own address is `host` and whose user is `userId`; two of
     them: `None`;
  2. only when there is none: the account whose `site_url` is `host`, if it is
     the only one on the phone with this user id, and `host` is neither the
     address nor the `site_url` of any other entry, signed-out ones included;
  3. without a `userId`: only the single account with a user on the phone, by
     its address or, as in 2, its `site_url`.

  So an account that only 2 finds has its pushes read only while no other entry
  has its server's own address. Of two accounts on one server, one added under
  the server's own address and one under another, the second has none of its
  pushes read; of two added under two other addresses neither has; and a
  signed-out entry left under the server's own address silences the account
  under another one until it is removed. Such an account says `Registered`,
  Android shows nothing, the iPhone shows its pushes without a way to their room.

  `Site_Url` is the server's claim, and nothing proves it. What a server that
  names another's address as its own changes for the other's pushes:
  - An account added under that address keeps them (1 goes first).
  - An account that only 2 or 3 finds loses them: any other entry with that
    address, as its own or as its `site_url`, hides them, whatever its user and
    also when it is signed out. So does another account with the same user id,
    whatever its address (2), and for a push without a `userId` any other
    account with a user (3).
  - In one case they are shown as the claiming server's: no entry here has the
    address but the claiming one (the real server's was removed, or it is signed
    out, or in with another user, and its own address is not known here or has
    changed), the real server
    still sends, since the sign-out or removal did not reach it, and the account
    on the claiming server is the only one here with the push's user id (without
    a `userId`: the only account with a user). The phone has nothing to compare
    then. A note is untrusted in any case (below); whatever answers one must
    know that it can go to the claiming server.

  So `None` for a push with an `ejson` does not
  prove that it is for nobody here: a host that takes shown notifications away
  keeps one whose `userId` is the user of an account that is here
  (`AccountSnapshot.me.user_id`). `me` is not there yet while an account is
  restored, waits for its secrets or for a new sign-in: as long as that is so
  for an account that nobody signed out, such a notification is left alone and
  looked at again with the next state.
- **`Rustket.push_note(data) -> PushNote?`**: synchronous, no network, no
  session started; works while suspended, before the accounts are restored
  and before `start`, also when that failed: while the config is not loaded
  the servers come from the one early read of `config.toml` that
  `app_settings()` makes, by the same rules (a file it cannot read has no
  account, and its terms count as pending). It is the one place that decides
  which account a push is for: the account with a user whose server address,
  or else the address its server names as its own, equals the push's `host`
  (normalised as an added server's address is; the rules are above, The
  server's own address). A
  signed-out account, whose config entry has no user (a sign-out, also when
  its revoke did not reach the server, or the server's), gets no push, nor
  does one that is being removed; an account that waits for a new sign-in
  (its stored token was missing at the start) keeps its user and still does,
  and a host that opens it lands on its sign-in. With a `userId` key that is
  not empty the account's user must be that one (an empty one counts as
  absent). Without it the push is taken only when the device has exactly one
  account with a user, on whatever server, and `host` is that one's: a sender that names no user
  cannot pick among several. Rustket's gateway passes on the `userId` that
  the server always sends. `account_name` is the workspace's name (its
  address when it has none or shares it), so that a host needs no
  `AccountInfo` to show the push. `None` too for data over 8 KiB, an `ejson`
  that is not a JSON object or whose `host` is no server address (one with
  credentials in it included), a server no account has, and a map without
  `ejson` that has neither a title nor a text. `None` also for a video
  call's push that says the ringing is over (`notificationType` `videoconf`
  with a `status` other than 0) and for a voice call's that is not its
  ringing (`voip` with a `type` other than `incoming_call`: answered or
  declined elsewhere, given up, unanswered); one that rings is an ordinary
  `Message` until calls ring here (Video calls). Every string is bounded where the
  record is built (names and the title as labels of 300 characters, the text
  as one line of 1000, without the links of quoted messages, ids over 255
  bytes absent); an escaped lone surrogate in `ejson` reads as U+FFFD. What
  a host does with each kind:
  - `Message`: show `title` and `text` (the server's, already shortened by
    it; for an encrypted room, `encrypted` is true and the text is the
    server's placeholder), group by `group` (the server's `notId`, the same
    for every push of one room) or by `room_id`, and open the account's
    room (`thread_id` for a thread reply) on a tap.
  - `IdOnly` (`message-id-only`: the server's setting, or a gateway that
    shortened a large push): only `account_id`, `message_id` and the room
    when sent; show a generic notice for the account (the text is not
    fetched yet).
  - `Plain` (a push without `ejson`, such as the server's test push): show
    `title` and `text`; there is no account.

  `call` is true for a `Message` that is a ringing call: that its room was
  read does not end it. `in_thread` is true for a thread's reply, also one
  sent to the channel and one whose `thread_id` is absent for its length.

  A `PushNote` is untrusted input even after the match: whoever holds the
  device token (any server this device registered with, the gateway) can
  send one that names this account, with a title, text, names and ids of
  its choice. The host shows its title and text as plain text, builds no
  address or file path from its ids without encoding them, and opens a room
  only by the account's normal path (`open_room` with the id), which asks
  the account's own server.
- **`Rustket.push_note_apple(user_info) -> PushNote?`**: the same for a
  notification of Apple's push service, given as its `userInfo` in JSON (at
  most 8 KiB in all; more is `None`). It makes `push_note`'s map of it and
  nothing else, so the account is chosen by the same rules: `title` and
  `message` from `aps.alert` (`title` and `body`, or the alert when it is a
  text), `ejson`, `userId`, and `notId`, without one `aps.thread-id`. A text
  the phone looks up by itself (`loc-key`: "New message", "Encrypted
  message") gives no `text`. An `ejson` or `userId` that is there and no text
  is `None`; any other member of another kind counts as missing. Rustket's
  gateway sends the `userId`; a server that sends to Apple itself does not,
  and its push is taken only when the device has exactly one account with a
  user, not when one of several has its `host`. The gateway's `sent`, when the
  server made the push by the server's own clock, is `PushNote.sent_ms`
  (milliseconds since 1970): text of digits alone, after 1970 and before the
  year 10000; anything else is absent, as is the time of a push from an older
  gateway, of one whose payload had no room for it, or from a server that
  sends to Apple itself. `push_note` never fills
  it: Firebase tells the host a time. The payloads the gateway makes
  (`crates/rustket-push-gateway/tests/fixtures/apns.json`) are read by a test
  of the facade.
- **`RoomListSnapshot.unread_total`** (The room list) is the number for an
  app's icon.
- **`Rustket.push_expected() -> bool`**: whether an account is here that a
  push can be for, by the same rules and from the same source as
  `push_note`, also before `start`. Without one a host shows no notice of
  its own about pushes it could not read or never got.

### Facts that still constrain the design

Verified on Rocket.Chat 8.9.1 (`apps/meteor/server/api/v1/push.ts`,
`server/services/push/`, `packages/models/src/models/PushToken.ts`, and
live against the dev server):

- `POST push.token {type, value, appName}` ties the record to the caller's
  login (the hashed auth token). The server keeps one record per login and
  one per `{token, appName}`: a second registration by the same login
  replaces the login's record; registering a token that another login holds
  takes that record over (the same record id). **A logout removes the
  login's record** (the server watches the user's login tokens and removes
  records whose login is gone), so a token is registered again after every
  login and no removal is needed before a logout.
- `DELETE push.token {token}` removes **the user's** records with that
  token string, whichever of the user's logins holds them; it answers 404
  when there was none.
- `push.info` answers `pushGatewayEnabled` (`Push_enable`) and
  `defaultPushGateway` (whether `Push_gateway` is Rocket.Chat's own
  gateway). `Push_enable` is a public setting.
- The official gateway holds only Rocket.Chat's own APNs and Firebase
  credentials, so it delivers only to the official apps. Rustket's pushes
  come through Rustket's own gateway set as the server's `Push_gateway`
  (another branch), which delivers data-only Firebase messages.
- The data map of a push: `ejson` (a JSON object: `host`, `rid`, `type`,
  `name`, `messageId`, `tmid`, `messageType`, `notificationType`, `sender
  {_id, username, name}`, `senderName`), `title`, `message`, `notId`,
  `msgcnt`, `soundname`, `image`, `style` and, from a later gateway
  version, `userId`. **The short form** (`notificationType`
  `message-id-only`) carries only `host` and `messageId` in `ejson` and no
  title or text: the server sends it when its id-only setting is on, and a
  gateway sends it when a full push is too large for the platform.

### Android

The app's side (`mobile/android/README.md`, Push notifications, has the
pieces and the emulator's debug hook):

- **What a build needs**: the four values of a Firebase project,
  `RUSTKET_FCM_APP_ID`, `RUSTKET_FCM_API_KEY`, `RUSTKET_FCM_PROJECT_ID`
  and `RUSTKET_FCM_SENDER_ID`, as Gradle properties or environment
  variables (empty by default; none in the repository, no
  `google-services` plugin or file). Without all four the app never
  touches Firebase and says the build cannot receive notifications. The
  release workflow (`android-release.yml`, its unsigned build job) passes
  them from the repository variables of the same names (Releasing for
  Android); `mobile.yml` builds without them.
- **What goes to Google, and when**: neither the app's code nor Firebase
  contacts Google until an account is signed in and notifications are on (the
  switch `AppSettings.notifications`, on by default, and the system's
  permission) in a build with a project, except to delete what an earlier
  version of the app got: Firebase's start-up provider is removed and its
  automatic token is off. Then a Firebase installation ID and the device token
  (asked at the start, at the first sign-in, when the restored accounts become
  known, when the switch is turned on or the permission given, at each return
  to the foreground and when Firebase reports a new one; not on a device
  without Google Play services, where no push could arrive). While no account
  is signed in and one is still being restored, nothing is asked, and nothing
  is deleted unless the switch is off or the system blocks notifications. In an
  installation from Google Play the start waits up to 10 s for the first answer
  of the age check, and an app it closes counts as switched off
  (`mobile/android/README.md`, Age check). The
  messages' titles and texts
  pass through Firebase on their way from the gateway, unless the server sends
  ids only (`message-id-only`). A token no longer wanted (the last account
  signed out or was removed, the switch off, the system blocking
  notifications) is cleared (`clear_push_token`) and deleted at Firebase
  (`deleteToken`), and then the installation ID is deleted too; the app also
  drops incoming pushes while its switch is off. The device remembers that it
  may hold a token (marked before the first request) and that a clear is not
  finished, and clears again at the start and at each return to the foreground
  until both deletes succeeded (the facade's `DELETE push.token` is remembered
  only by the process, the platform's delete is what makes it stick). With no
  token wanted
  and none held, Firebase is not contacted at all; an app updated from a
  version without the mark clears once. Each Firebase call is waited for at
  most 30 s; one given up still runs at Firebase, so the next waits for its
  end (30 s more, else it is not made and the marks stay). When Firebase
  reports a new token, the current one is asked for and given (the reported
  one may have been deleted meanwhile), or cleared at once while none is
  wanted.
  What the app cannot delete, or not at once: without a connection the
  deletion waits for the next start or return to the foreground; a block in
  Android's settings is noticed only then too; after an uninstall or "clear
  data" no code of the app runs, so the token and the ID stay at Google
  (signing out of every account, or turning notifications off, **before**
  that deletes them); and an installation ID whose registration reached
  Google while its answer did not reach the phone, or arrived only after the
  delete, stays when the person signs out before a later token request
  succeeded, since Firebase sends a delete only for an installation it knows
  as registered. On the phone Firebase's own file in the app's private folder
  (`no_backup/PersistedInstallation…json`) keeps the deleted ID until a new
  installation overwrites it.
  A token is asked for at the first sign-in, before that server has said
  which gateway it uses, so Google holds one also when no server can use it.
  One contact with Google Play services is not push's: AndroidX's emoji
  support (`androidx.emoji2`, which Compose brings in, started by
  `EmojiCompatInitializer` under `androidx.startup.InitializationProvider`)
  asks the device's emoji font provider, which is Google Play services'
  where they are installed (`com.google.android.gms.fonts`), for the
  current emoji font shortly after the first activity starts, in every
  build. It is a request inside the device to a system font provider, made
  by the AndroidX library, with none of the app's data in it.
- **A process started for a push opens no session**: `begin_suspended()`
  before `start`; the first activity's start resumes.
- **No push is lost to a slow or failed start**: a push is read at once, and
  before the core's start `push_note` answers from the config file. Only when
  that throws, or the file names no account (`push_expected`), the push waits
  for the start and is read once more: until 15 s after the process began, all
  pushes together (Firebase hands over one message at a time and gives each 20
  s), and not at all after a start that failed. A push that the facade still
  fails to read is shown as one notice, "New message". When Firebase says that
  it dropped the messages it kept for the phone (`onDeletedMessages`), one
  notice says "You may have missed messages". Both notices open the app as it
  is, need an account that a push can be for, the switch on, the terms accepted
  and the app in the background, and go when it comes to the foreground.
- **Showing**: a data message goes to `push_note`; a room's message is not
  shown while the app is in the foreground; one notification per room (tag
  `<account id>|<room id>`) and one per thread (`<account id>|<room id>|<thread
  id>`, its title begins with the word, "Thread · general", since Android cuts a
  long one at its end; a reply whose `thread_id` is absent stands
  with its room), so that a tap opens what every line of it is in; each with its
  last 8 lines, each line with the time its message was sent (Firebase's; now when that is missing or in the future) and
  in that order, one per message id (a push delivered twice while its line is
  shown changes nothing); the notification's own time is its newest line's, but
  at most 13 days back, since Android 16 drops one older than 14 days without
  an error; title and text as plain text; marked private with a public version
  ("New message"), which Android shows on a secured lock screen only when the
  person has chosen there to hide sensitive content (the system's notification
  settings; by default the lock screen shows the content); channels "Messages"
  and "Other". A tap opens the room by the room list's normal path (its extras
  are checked: the app's action, ids of at most 255 bytes, an account of the
  app); a room the list lacks is not asked of the server: the tap waits up to
  15 s for it to arrive with the list (the first message of a new
  conversation), then shows the account's list. The app's log lines about a
  push carry a counter and the note's kind, or a notice's name, only; Android
  itself writes a notification's key, the tag with the account, room and thread
  ids included, to its own events log when the notification is posted, tapped or
  cancelled (seen on the emulator). These ids are not secrets, and that log is
  not readable by other apps.
- **Read elsewhere** (`ReadElsewhere`, `PushCancels.readElsewhere`): the
  notification of a room read on another device goes by itself, once the
  account has caught up after a return to the app and with each change of a
  row while the app is in the foreground ("mark read" in the list's menu
  included). In the background nothing asks: no session runs there.
  - A thread's own notification always stays: only the thread, or its room, on
    the phone's screen takes it away. What follows is the room's own.
  - A room on the screen takes it away only once it shows what the server has
    (`AppCore.showsAll`): saved rows or an account that has not caught up may
    lack the message, whose only copy is then the notification.
  - The push carries no time of its message (the server's `ejson` has none),
    so the time Firebase took it from the gateway stands for it
    (`RemoteMessage.sentTime`): never earlier than the message, by Google's
    clock. The notification keeps that of its newest push in its extras, no
    text or id, and so outlives the process; the phone's own clock is never
    used. A push without a time, a call, a reply whose thread is not known
    (`thread_id` absent), an id-only push
    and a notification of an earlier version of the app make the room's whole
    notification stay until its room is opened on the phone, whatever else it
    holds.
  - A thread's reply (`PushNote.in_thread`), also one sent to the channel:
    the room's row does not say whether it was seen. When any reply of a
    thread is deleted the server takes the thread out of everybody's unread
    ones, and a reading of the room, which shows no thread, then leaves
    nothing unread. So a thread's reply read elsewhere stays. An id-only push
    names no thread and may be such a reply.
  - `last_seen_ms` is by the server's clock. For a message outside threads the
    clocks do not decide alone: `last_message_ms`, by the same clock as the
    reading, must not be later than it, unless that message is the person's
    own (`last_message_own`): their reply in a thread sent to the channel too
    moves the one and not the other. Then only the push's time guards the
    messages between, whose mark goes when the last unread thread is read: a
    server clock ahead of Google's can count as read one that came within
    that lead after the last reading. The other way round, a server clock
    that is behind, a reading within a second or two of the push, or a push
    the server repeated later, leaves a read message's notification until the
    next reading.
  - A host on iOS compares `PushNote.sent_ms` with `last_seen_ms`: both are by
    the server's clock and the push is made after the message was saved, so
    what is said above of two clocks does not arise. It keeps `sent_ms` of
    each push with the notification. The delivery date of the notification
    itself (`UNNotification.date`) is by the phone's clock and is not to be
    used, nor is anything else in place of an absent `sent_ms`: such a
    notification stays, as one of a push without a time does here.
  - A message that a program sends in the person's name with their token marks
    the room read on the server, and the notification goes as with a reading.
- **"Reply" and "Mark as read"** (`Account.quick_reply`, `quick_read`,
  `reply_offered`, `account/rooms/quick.rs`; `app/NotificationActions.kt`):
  - No session is started: both use the account's REST client, also in a
    process that a push or the button itself started. Each call has a bound
    (Android gives 8 s, of the 10 s a broadcast has; the process's age counts against them only
    when it was started for this very press) and answers once; what it
    answers as not sent never leaves later, and no request of a mark leaves once its call was
    answered.
  - A reply's text is not lost for want of time. The facade begins none under 2 s, and Android
    makes no call under 3 s (the core's start and the account's are waited for in it too): the text
    then goes into the room's message field, at once or when the account was read, and the
    notification says so.
  - A reply goes out readable or not at all. The server is asked first, for at
    most 4 s, for the room and for the message that the reply answers: that
    message must be in the room and thread the push named, from its sender, and
    the room must have the kind and name the push said, since whoever holds the
    device's token can write a push. Only an app whose rooms are followed and
    that holds the message skips the question. Whether the text may leave is the core's
    `e2e::outgoing::reply_next`: never into a room that this device or the server calls
    encrypted, whatever was agreed to in the app. The server's word on the room is
    looked at once more right before the request and lets nothing leave after 6 s. It is taken in
    before the kind and the name are compared, so the text of a room that was made private or
    renamed and is encrypted now is not written to the disk with the message field.
  - A reply keeps its place: behind an older message of its room that still waits it waits
    too (`Kept`), also when the server can be reached.
  - The reply's message is one of its room: on the disk before it leaves,
    and once it waits under the core's `send_queue` like any other. When the
    server could not be asked it is kept (`Kept`; `Unsure` when a request left without
    an answer, its row was discarded or its room went meanwhile, or the phone did not confirm that it is on the disk) and goes out after the app was opened;
    what it answers is still looked for first (saved beside it), and when it is
    not there the message is left to the person as failed.
  - A slash command, a text that is too long, an encrypted room and a message that is not
    where the push said put the text into the room's message field, behind
    what is there (`InField`); of an encrypted room it is never written to the
    disk. The text stands there as it was typed, a command too, and an open field shows the same
    as the core's draft. When nobody is signed in, or the server says that the sign-in is over,
    the answer is `NotSent`: the message fields go with the sign-in. Only Rocket.Chat's own word
    ("You must be logged in…") says that. Any other 401 (a gateway's page) is no answer of the
    server: the reply is kept as without a connection, and a mark is `Failed` with `NotConnected`.
    A send that such a 401 refused is `Refused` with the id of the row that stands in the room.
  - "Mark as read" marks only what the notification showed. A mark of the server
    covers the whole room, so the newest messages are read first: when somebody
    else's is newer than the notification's last one, when it cannot be told, or when the
    person marked the room unread (the server leaves the last reading 1 ms before
    a message then), nothing is marked and only the notification goes. What this
    process itself marked unread after a message that went out by itself (Sent by
    itself) is no such mark. The mark goes after that request when it has left,
    inside the call's bound, and else that one does not leave. While a room is
    kept unread so, the server's word that it is read (it read it for the
    message) does not end the call: the newest messages decide as always, one
    of the system messages that mark a room unread counts there too, and so does
    a mark of the person's from before the message. After a wait for the request
    they are read again, and until then the room is still kept unread, also over
    another message that goes out. A message that comes
    between the last look and the mark is covered by it. A room's mark leaves its threads; a
    thread's marks the thread alone, and not when its last reply, whoever wrote it, is newer.
  - Not on a locked phone: a reply is refused there on every Android version (the text is dropped;
    the notification asks to unlock and write again), also from a watch. "Mark as read" works there.
  - No "Reply" in an encrypted or omnichannel room, a room the person cannot write to, for an
    id-only push, before the terms of use are accepted, and while the device's token is to be
    replaced (next point). The buttons belong to the whole notification: a line that hides its content takes
    "Reply" away, a call's line changes nothing. Only the facade's "no" takes it away: when the
    answer is late (`reply_offered`), the reply is offered.
  - **A server that was signed out of**: when a sign-out was not confirmed, or a server
    was removed (which does not wait for one), the token may still be registered there. It is then
    deleted at Firebase and a new one asked for, which every remaining account registers: at once,
    or at the next start or return to the app with a connection; until then no reply is
    offered or sent. Open: a server removed by an earlier version of the app; a push that was on
    its way under the old token (its account is gone, so it is not shown); the iPhone.
  - Each press ends with one silent post: the reply as an own line ("You"), or the app's sentence, which the next
    line replaces; it stands under the notification's title, so that a folded one names its room. A cancel that comes meanwhile (the own reply marks the room read on the
    server) waits for that post, which ends the system's spinner. When the process ends during a
    reply the spinner stays until the app's next start, which says that the reply may not have
    been sent; no job is scheduled for it.
  - Limits: a request already handed to the HTTP client can be frozen with the process and leave
    when it runs again. A room that is encrypted after a reply was kept there without a connection
    has its text on the disk until the next sync. A kept reply's sentence stays until the room is
    read or opened. Reading a room on Rocket.Chat also drops the person's own pushes that wait on
    the server. Another app that may read notifications can also press their buttons.
- **Settings**: a "Notifications" section with the switch, the build's and
  the system's state and each signed-in account's `push` state in words.

### Not built

- Fetching an id-only push's text (`push.get?id=`).
- Decrypting an encrypted room's push (the room key from
  `subscriptions.getOne`, the user's private key from the secret store).
- Reply and mark-read actions on the iPhone (the facade's calls are there).
- Per-account switches; avatars in notifications.
- An app switch that hides the text in notifications (only the system's
  lock-screen setting hides it).
- The iOS app's code: APNs, showing and opening the room on a tap, the number
  on the icon; the notification service extension.

## Uploads in the background

Android 14 and later (`mobile/android/README.md`, Pictures and files, has the
pieces). While an account has unfinished uploads the app holds its process
with one user-initiated data transfer job; the core's uploads go on in it,
with the account suspended.

- `uploads_active` begins and ends the hold, `uploads_summary()` gives the
  numbers of its notification: a count and a bar, no name of a file or a room.
- "Cancel" there is `cancel_uploads()` of every account; the host also ends its
  own loop that hands over picked files, and cancels by its id a file that
  `send_file` was still looking at (its room closed: `cancel_uploads()` again).
- What failed in the background (a difference of `failures`) is told once,
  before the hold ends: the process may die right after it.
  The return to the app takes away only what this process said: an earlier
  one's line is the only trace of its files.
- Android 13 and earlier have no such job. A foreground service would do the
  same there, and needs a declared type and Google Play's form for it: not built.
- An upload cut by a change of network is not repeated by itself.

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
  directory because its loader reads that one recursively. `ios.yml` holds
  the iPhone's own wordings (iOS output, below). A desktop key is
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

**iOS output** (checked in, generated):

- `mobile/ios/Strings/{en,ru,es,th,zh}.json`: the language, the name of its
  plural rule (`one_other`, `east_slavic`, `none`), `texts` by key and
  `plurals` by the group's base key, with the desktop's variants (`one`,
  `few`, `many`) that the language uses. Placeholders stay `%{name}`, and a
  `%` is a `%`.
- `mobile/ios/RustketKit/Strings/L10n.swift`: `enum L10n` with one member per
  key, named as the Android resource, the English text above it. A text
  without arguments is a constant (`L10n.legal_terms_title`), any other a
  function with labels (`L10n.mobile_error_invalid_url_reason(reason:)`), `count` first
  and the others sorted. Each gives a `LocalizedText`, as the facade does.
- `mobile/ios/RustketKitTests/Generated/plural-cases.json`: the desktop's
  variant for a list of counts in every language; a Swift test compares the
  resolver's rule with it.
- `mobile/ios/Rustket/Localizable/{en,ru,es,th,zh-Hans}.lproj/Localizable.strings`:
  the two texts that iOS itself looks up, because a notification of the push
  gateway names them (`loc-key` "New message" and "Encrypted message") instead
  of carrying them: the words of `mobile.push.new_message` and
  `mobile.push.encrypted_message`. iOS looks in the app's own bundle, while
  the app's other texts lie in RustketKit's. A test holds the gateway's names
  and these files together.

Beside those two there is no `Localizable` and no `.xcstrings`: this way every key, form and language is
proven by tests that need no Xcode.

A key `mobile.ios.X` (`mobile/locales/ios.yml`) is the iPhone's wording of
`mobile.X`: the iOS files hold it under `mobile.X`, the Android files never
get it. The generator fails, naming the key, when `mobile.X` is not exported,
is not of the same kind (one text or a plural group) or has other
placeholders. Nothing compares the wordings: whoever changes `mobile.X`
changes its twin too, and a comment above `mobile.X` says so. A test refuses
an iOS text that names Google, Firebase, Android or the Play Store.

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

**Resolving a text on iOS** (`RustketKit/Strings/Texts.swift`):
`Texts(directory:language:log:)` reads one language file and resolves a
`LocalizedText` or a `TextLabel` by the same rules as Android's resolver: an
unknown key, a `count` that is no number and a nesting deeper than 8 show the
key, and each problem is logged once, without values. It picks the plural form
itself, for the whole range of a count. `TextLanguage.choose` takes the app's
own language setting, else the first of the system's preferred languages that
the app has (Ukrainian, then Russian gives Russian, unlike on Android), else
English. Traditional Chinese is not one of them.

**Sentences of errors and of the connection** are chosen in two places: for iOS in
`crates/rustket-ffi/src/sentences.rs` (`FfiError::info`, `ErrorInfo::text`,
`ErrorInfo::worth_telling`, and `ErrorInfo::transient` and
`ErrorInfo::may_have_happened` beside them), for
Android in `ErrorText` and `WriteRules` (`app/Texts.kt`). Change both; the JVM test `RuleParityTest` compares them.
So are the lines about the connection: `Connection.line(suspended, elapsed_ms)`
and `SyncStatus.line(online, elapsed_ms)` give a `StatusLine { text, text_room,
detail, retry }` (`text_room`: the longer sentence whose room the first try's one keeps; `detail`: "next attempt in N s", counted down from `elapsed_ms`, the
time since the state arrived; once it is due and while the try runs a lost
connection says "Connecting…" there, so that its line keeps its height, and a
sync has none), and
`SignedOutReason.text()` the sentence above the login form. Android has them in
`StatusText` and `Countdown`. Which lines stand on the screen, and after what
wait, each app decides (`strip` in Rule tables). The facade gives a text's
arguments in the order of their names; Android's own texts may have another.

## Rule tables

Rules that are written twice, in two languages, are held to one table in
`mobile/rules`. Android reads them with a small JSON reader in the test sources
(`Json.kt`, `RuleTable.kt`). To add a case, add an object to its list; when a
rule changes, change the table and both rules.

| Table | The rules | Its readers |
|---|---|---|
| `room-list.json` | The room list's screens, in Kotlin and in Swift | `RoomListRulesTest`, `RoomListRulesTests` |
| `reading.json` | Reading a room, in Kotlin and in Swift | `ReadingRulesTest`; written for the iPhone's Kit tests as well |
| `composer.json` | Writing a message, in Kotlin and in Swift | `ComposerRulesTest`; `ComposerTextTests`, `QuoteRulesTests` and `SendFailureTests` |
| `push.json` | Push notifications, in Kotlin and in Swift | `PushRuleTableTest`, `PushRuleTableTests` |
| `avatar-pictures.json` | Which avatar files are decoded, in Swift (`PictureFile`) | `PictureFileTests`; Android does not read it yet |
| `read-elsewhere.json` | When a notification goes because its room was read elsewhere, in Kotlin and in Swift | `ReadElsewhereTest`, `ReadElsewhereTableTests` |
| `letter-avatar.json` | The server's letter avatars, in Kotlin (`LetterAvatars.parse`) and in the facade (`dto/letter_avatar.rs`), whose result the iPhone app draws | `LetterAvatarTest`, `the_rule_table_holds` in `letter_avatar.rs` |
| `seen.json` | What of a moving list counts as seen, in Kotlin (`SettledRule`, `ReportGap`) | `SeenTest`; written for the iPhone's rules of the same names as well |
| `message-actions.json` | The menu of a message, its quick reactions and the picker, in Kotlin (`MenuRules`, `QuickRules`, `PickerEmoji`) and in Swift (`MenuRules`, `QuickRules`, `PickerRules`) | `MessageActionsTableTest`, `MessageActionsTableTests` |
| `threads.json` | Threads and their list, in Kotlin (`ThreadRules`, `AlsoSendBox`, `ThreadListRules`) and in Swift (the same names) | `ThreadsTableTest`, `ThreadsTableTests` |
| `save-button.json` | The button that sends or saves an edit, in Kotlin (`ButtonRules`, `Composer`) and in Swift (`RoomWriting`, `MessageEdit`) | `SaveButtonTest`, `SaveButtonTableTests` |
| `people.json` | A person's card, its actions, a block and a report, in Kotlin (`CardRules`, `RoleRules`, `MemberRules`, `ReportRules`, `UserCardModel`) and in Swift (`CardRules`, `RoleRules`, `MemberRules`, `ReportRules`) | `PeopleTableTest`, `PeopleTableTests` |
| `encryption.json` | End-to-end encryption's words, locks and actions, in Kotlin (`EncryptionRules`, `SendText`) and in Swift (`RowContext`; only `placeholder` so far, without `opensUnlock`) | `EncryptionTableTest`, `RowValueTests` |
| `row-texts.json` | How much of a message's texts a row draws, in Kotlin and in Swift (`TextBudget`) | `RowTextsTest`, `RowTextsTests` |
| `files.json` | Pictures and files, looked at and sent, in Kotlin (`ImageBox`, `TapRules`, `Staging`, `AttachRules`, `FileRoute`, `SendSheet`, `UploadStrip`, `UploadTexts`) and in Swift (`PicturePlace`, `PictureLook`, `PictureTap`; only `place` and `picture` so far) | `FilesTableTest`, `FilesTableTests` |
| `find.json` | The room list's search and the bar of a room not joined, in Kotlin (`FindRules`, `SearchLines`, `JoinRules`) | `FindTableTest`; written for the iPhone's Kit tests as well |
| `room-page.json` | A room's page: its entries, actions, marks and the addresses in its texts, in Kotlin (`DetailsRules`) | `RoomPageTableTest`; written for the iPhone's Kit tests as well |
| `writes.json` | Whether a write that failed may have happened, in Kotlin (`DetailsRules`, `NotifyRules`, `SettingsRules`, `WriteRules`, `StatusRules`, `ProfileRules`) | `WritesTableTest`; written for the iPhone's Kit tests as well |
| `message-search.json` | The search of a room's messages, its lists and the search of every room, in Kotlin (`MessageSearchRules`, `MessageListRules`, `SearchAllRules`) | `MessageSearchTableTest`; written for the iPhone's Kit tests as well |
| `room-people.json` | A room's members, adding people, the invite link and the room's settings, in Kotlin (`MembersRules`, `Members`, `PickerLines`, `PeoplePicker`, `InviteRules`, `AddPeopleModel`, `InviteLinkRules`, `SettingsRules`, `RoomSettingsForm`) | `RoomPeopleTableTest`; written for the iPhone's Kit tests as well |
| `own-account.json` | The own profile, password, e-mail address, the reset of the keys and the account's deletion, in Kotlin (`ProfileRules`, `ProfileModel`, `CredentialRules`, `CredentialModel`, `DeleteRules`, `DeleteModel`, `ConfirmGate`) | `OwnAccountTableTest`; written for the iPhone's Kit tests as well |

A file is UTF-8 JSON, one object with exactly the members below, each a
list of cases. A case has a `name`, unique in its list, and every member
named for it; `null` is written, never left out. **Whatever a reader does not
know fails its test**: another member at any depth, a missing one, another
word, a number that is not whole. A new list, member or word therefore goes
into both readers with the table.

`content`, what the list's area shows (`ListRules.content`):

- `filter`, `revision`, `loaded`: the newest `RoomListSnapshot`'s; `rooms`:
  how many rooms its sections hold; `wanted`: the filter the screen asks for,
  `""` without a search. The two filters are compared without the white space
  around them, their letter case included.
- `shows`: `searching` (the answer to `wanted` is awaited), `loading`,
  `rooms`, `nothingFound`, `noRooms`.

`strip`, the lines above the list (`ListRules.stripDelayMs` and `strip`):

- `phase`: `"signedIn"` or `"suspended"`.
- `connection`: `"offline"`, `"connecting"`, `"online"`, `{"reconnecting":
  {"attempt", "retryInMs", "reason"}}` or `{"failed": reason}`. A null
  `retryInMs`: the time of the next attempt is not known; a null `reason`:
  none is known.
- `sync`: `"idle"`, `"loading"` or `{"retrying": {"attempt", "retryInMs",
  "reason"}}`, none of them null.
- A reason is an `ErrorKind`: `"network"`, `"timeout"` or `"tls"`, without
  further detail.
- `saved`: null when nothing saved is shown, else `{"time"}`: the time as it
  is shown, or null when it is not known.
- `elapsedMs`: since the state arrived; the countdowns run from there. It may
  be negative, which counts as 0.
- `delayMs`: how long there must have been something to show before the strip
  appears. It is 0 also when `lines` is empty.
- `lines`, in order: `key` is the text's key; `detail` the key of the second
  line or null; `retry` whether the line has the button. The texts' arguments
  are not in the table.

`typed`, the mark of what the person typed in a room
(`RowRules.typedMark`): `unsent` (`RoomRow.unsent`: null, `"waiting"` or
`"failed"`) and `draft` (`has_draft`); `shows`: null, `"draft"`, `"waiting"` or
`"notSent"`.

`time`, in which form a room's time is shown (`RoomTime.format`):

- `at`, `now`: always `yyyy-MM-ddTHH:mm:ss+HH:MM` (or `-HH:MM`), never `Z` or
  a fraction. The offset only names the moment; the days are those of `zone`,
  an IANA name, in the Gregorian calendar.
- `shows`: `time` (the time of day), `yesterday`, `weekday_0` (Monday) to
  `weekday_6` (Sunday), `dayMonth`, `full` (with the year).

`link`, what a link to a room does (`RoomRequestRules.decide`):

- `rid`, `path`: the link's (`LinkOutcome.OpenRoom`), each may be null.
- `signedIn`: whether the account is signed in; `filter` and `loaded`: the
  newest list's; `rows`, in the list's order: `{"rid", "kind", "roomName",
  "name"}`, the row's kind (`"channel"`, `"private"`, `"direct"`,
  `"groupDirect"`, `"discussion"`, `"team"` or `"omnichannel"`), its own name
  and the one it shows.
- `then`: `"wait"`, `"notFound"` or `{"open": rid}`.

`reading.json` has seven lists. Ids are message ids, and rows and lines are
oldest first (Android's list is the other way round). Unless said otherwise, no
member is null.

`visible`, which messages count as on screen (`VisibleRows.of`):

- `top`, `bottom`: the edges of the list's free area; `lines`: `{"id", "y",
  "height"}`, `y` being a line's upper edge, all in one unit and one direction
  (down). They may be negative; `bottom` may be `top` or less. A null `id`: a
  day, the divider or the top, which never count.
- `shown`: the ids that count, in the order of `lines`: at least half of the
  row is inside, or half of the area when the row is taller than it. A row or
  an area without a height counts nothing. Heights and `bottom - top` are even
  numbers, because Android halves whole pixels.

`bar`, the bar above an unread room (`UnreadBarRules.bar`):

- `kind`: `"channel"`, `"private"`, `"direct"`, `"groupDirect"`,
  `"discussion"`, `"team"` (public or private), `"omnichannel"`, or null when
  the room list has no row for the room. `count`: that row's number, 0 without
  a number or a row.
- `reading`: `"notWaiting"`, `"firstUnread"`, `"olderMessages"`,
  `"catchingUp"` or `"askingServer"` (`RoomReading`); `hasFirst`:
  `first_unread_id` names a row.
- `visible`: the room is on screen; `loadingBefore`, `firstPageLoaded`,
  `savedRows`: the timeline's.
- `firstBelow`, `firstShown`: the first unread row is newer than every row on
  screen, or among them; `waitedLong`: the short wait has lasted, or the bar
  stood there when it began. The rule takes the three as they are, both places
  at once included.
- `shows`: null for no bar, else `{"count", "canJump"}`; a null `count`: the
  bar says "Unread messages" without a number.
- `ReadingRulesTest` demands every `reading` with every value of the last
  three for `"channel"` and for `"direct"`.

`jump`, the next step to the first unread message (`JumpRules.next`):

- `reading` as in `bar`; `hasMoreBefore`; `rows`: the loaded ids; `first`:
  `first_unread_id`, or null.
- `then`: `"loadOlder"`, `"oldest"` (go to the oldest loaded row) or
  `{"scrollTo": id}`.

`below`, the number on the button to the newest message (`BelowCounter`):

- `rows`: `{"id", "mine", "delivery"}`, `delivery` being `"sent"`,
  `"sending"` or `"failed"`; `seen`: the newest message when the list was last
  at the bottom, null when it never was.
- `count`: the number, 0 for none.

`top`, what stands above the oldest message (`TimelineView.top`):

- `loadingBefore`, `hasMoreBefore`; `failed`: there is a `history_error`.
- `shows`: `"loading"`, `"failed"`, `"more"` (older messages exist, none are
  loading) or `"start"`.

`lines`, the lines of a room's list (`TimelineView.of`), not of a thread:

- `zone`, and `at` in `rows`: `{"id", "at"}`, as in `time`; `divider`: the row
  the divider is drawn above, or null. A row that is not loaded has no divider.
- `lines`: `"top"`, always there; `"d:<yyyy-MM-dd>"`, a day in `zone`, and
  `"d:<yyyy-MM-dd>/<n>"` when that day comes back for the n-th time (from 1),
  because rows may be out of order; `"unread:<id>"`; `"m:<id>"`.
- Which messages form a group is not in the table.

`opens`, whether an address of a message opens (`LinkRules.opens`):

- `url`, or null; `opens`: true or false. The addresses hold white space and
  control characters as JSON escapes; one of them anywhere means false. Meant
  are Unicode's categories Zs, Zl, Zp and Cc. Format characters (Cf), such as
  U+200B and U+2060, do not count: such an address opens.

`composer.json` has five lists. Ids are message ids.

`back`, the text in the field after a refused send (`Composer.refused`):

- `taken`: the field when it was sent, white space included, never blank;
  `typed`: the field when the refusal came.
- `text`: `taken`, and below it, after one line break, `typed` unless that is
  empty. Nothing is trimmed.

`excerpt`, the text on the bar above the field that names a quoted message
(`ReplyRules.draft`):

- `line`: the message's first line that is not blank, as drawn. It holds no
  line break and of the control characters only the tab.
- `shown`: without the white space at its ends (Unicode's categories Zs, Zl and
  Zp and the tab; format characters such as U+200B stay), then at most 80
  UTF-16 units and `…` when something is missing. A surrogate pair is never
  halved, so it may be 79; a letter and its accent or the parts of a joined
  emoji may be parted.

`quotes`, what is quoted after a refused send:

- `sent`: the quotes the send took; `since`: those chosen after it, at most 20
  different ones with the first.
- `quotes`: both in this order, each id once, at its first place.

`older`, a quote that is not among the loaded rows (`QuoteRules`), in a room
whose first page is loaded and where no page is loading, not in a thread (there
the rule is the same over the thread's rows and its parent, which counts as one
of `rows` once it is there and also when it failed to load: no page brings it):

- `ids`: the quoted ids; `at`: their times in the same order, a whole number
  (`MessageRow.ts_ms`) or null when it is not known; `rows`: the loaded ids,
  oldest first; `loadedFrom`: `TimelineSnapshot.loaded_from_ms`, or null. The
  rows' own times do not count: an own message found by `retry_send` stands
  above a gap. `hasMoreBefore`; `failed`: there is a `history_error`.
- A quoted message that is not in `rows` may be above them when its time or
  `loadedFrom` is null, or its time is not later than `loadedFrom`. Otherwise it is
  gone: no page is asked for it, and it makes no refusal say "not loaded".
- `needsOlder`: the send asks for an older page first; `notLoaded`: a refusal
  says that the message is not loaded, not that it is gone.
- The iPhone departs from this list in two places. A tap on "Send" asks for an older
  page also when `failed` is true. And when one of `ids` is gone, it asks for no
  page, and a refusal says that it is gone, also when `notLoaded` is true for
  another one.

`failure`, the sentence for a send that was refused or failed
(`SendText.failure`):

- `kind`: an `ErrorKind`, its first letter small, without further detail: no
  host, no reason and no time, of `unauthorized` and `storage` the reason
  `Other`. Only `server` has a reason, which is not shown. `refusal`: a
  `Refusal` beside `"refused"`, else null.
- `send`: the header's `SendAvailability`, `{"encryptionRequired": block}` with
  an `EncryptionBlock`, `{"askUnencrypted": why}` with an `UnencryptedReason`,
  or null without a header.
- `quoting`: the message quotes; `notLoaded`: as in `older`.
- `key`: the sentence's key, without its arguments.
- Not in the table, because the two apps say something else there:
  `notConnected`, `notSignedIn`, `unknownRoom`, and `commandNotSent` with a
  quote.
- `ComposerRulesTest` demands every other kind and every refusal except
  `catchingUp` (only an edit gets it, and `ComposerTable.swift` has no word for
  it), every `send` for `encryptionRequired` and `roomNotWritable`, and the four
  combinations of a quote for `invalidArgument`.

`push.json` has five lists. `switch` is always the app's own switch
(`AppSettings.notifications`), `allowed` whether the system lets the app show
notifications. The number on the iPhone's icon is not in it: Android has none.
Nor are the notifications' tags and a thread's title, which are Android's alone,
nor which account a push is for: both apps ask the facade, whose own test has
that table (`a_push_finds_its_account`).

`wanted`, whether a push token is asked for (`PushAccounts.wanted` and
`signedIn`):

- `phases`: the accounts', each an `AccountPhase` with its first letter small
  and without further detail: `restoring`, `waitingForSecrets`, `signedOut`,
  `signedIn`, `suspended`, `failed`.
- `wanted`: `true` (asked for), `false` (one that is there is cleared) or
  `null` (not known yet: nothing is asked and nothing cleared).

`show`, whether a push becomes a notification (`PushRules.decide`):

- `kind`: the `PushNoteKind`: `message`, `idOnly` or `plain`; `foreground`:
  the app is in the foreground.
- `ios`: whether the case binds the iPhone. In the background iOS shows a
  notification without asking the app, so only the cases in the foreground do.
- `shows`: `true` or `false`.

`target`, what a tap opens (`PushTap.target`), whose values are untrusted:

- `account`, `room`, `thread`: as the notification gives them, each may be
  null; `accounts`: the ids of the accounts that are there.
- `opens`: null (only the app) or `{"account", "room", "thread"}`, the last two
  null when they are not there or no id: empty, longer than 255 bytes of UTF-8,
  or with a control character.

`ask`, whether the app asks for the system's permission after a sign-in
(`PermissionRules.askAfterSignIn`):

- `system`: `never` (nobody was asked), `denied` or `granted`. Android knows
  only the last from the other two. `asked`: the app's own mark that it asked
  after a sign-in before; `terms`: the terms of use are accepted. While they
  are not, the question waits.
- `asks`: `true` or `false`. No case has `denied` without `asked`: there the
  two systems differ, since iOS asks a person only once.
- Turning the switch on asks as well, without `asked`; it is not in the table.

`section`, what the settings say of one signed-in account in a build that can
receive notifications (`PushSettingsRules.section`):

- `status`: the `PushStatus`, its first letter small; `officialGateway`: as in
  `PushState`, `true`, `false` or `null`.
- `lines`, in order: the keys of the texts, the system's block first, then the
  account's state, then the note about its server's gateway.
- The iPhone says `mobile.push.no_address` in place of
  `mobile.push.state_no_token` when Apple gave no address. That is its own and
  not in the table.

`avatar-pictures.json` has one list, `pictures`: whether a server's picture is
decoded or the app's own letter stays. It is decided by the file's bytes, before
any decoder sees them, because what a file costs does not show in its length. A
member that says nothing about the kind is null. Not in the table: a file whose
content type is known and is not `image/*`, or is that of an SVG, stays the
letter whatever its bytes are, on both platforms (`PictureRules.mayDecode`,
`PictureRoutes` in Kotlin).

- `kind`: by the first bytes, never by the content type: `"png"`, `"jpeg"`,
  `"gif"`, `"webp"`, `"tiff"`, `"bmp"`, `"ico"`, `"heic"`, `"avif"` or
  `"other"`. `width`, `height`: in pixels.
- PNG: `bits` of a channel, `colour` (`"grey"`, `"rgb"`, `"palette"`,
  `"greyAlpha"`, `"rgba"`), `interlaced`, `texts`: the packed length of all its
  packed texts and profiles.
- JPEG: `scans`. GIF: `data`, the length of the first frame's codes.
- WebP: `lossless`; `alpha` is `"none"`, `"plain"` or `"packed"`, the first for
  one without loss.
- `shows`: `"picture"`, `"letter"`, or `"either"` where the platforms differ on
  purpose: the case's name says why, and a reader checks no answer.
- The bounds: 10,000 pixels a side; 100,000,000 bytes for what is unpacked
  whole, with 4 bytes a pixel for an interlaced PNG, one with a palette and a
  WebP with loss, 8 for an interlaced PNG of 16 bits and a GIF, 2 for a grey PNG
  below 8 bits; the area of 512 x 512 pixels, whatever its sides, for a WebP
  without loss or with packed alpha; 100 scans; 2 MiB of a GIF.

`read-elsewhere.json` has one list, `goes`, whether a notification goes because
its room was read elsewhere (`ReadElsewhere`):

- `caughtUp`, `filter`: the newest `RoomListSnapshot`'s; `row`: the room's row
  in it, `{"read", "lastSeen", "lastMessage", "own"}`, the times null where the
  row has none, `own` its `last_message_own`; or null without a row.
- `pushes`: the room's pushes, in the order of arrival, each `{"sent",
  "kind"}`: when the push service took it, on iOS when the server made it
  (`PushNote.sent_ms`; null: not known), and what it is:
  `message`, `thread` (a thread's reply, which has a notification of its own),
  `threadUnknown` (one whose thread is not known, in the room's notification; so
  is every reply in one of an earlier version of the app), `call` or `idOnly`.
- `goes`: whether the room's own notification goes: `true` or `false` (it stays,
  or there is none). A thread's always stays.

`seen.json` has two lists. `settled`, in which frames of a list's movement what
it shows counts as seen (`SettledRule`):

- `rate`: the frames a second. `parts`: the movement, each part so many
  `frames` in which the list goes at `speed` (dp or points a second) and
  `finger` says whether one is on it. `settled`: a digit for each frame, `1`
  where what it shows counts.
- It counts at rest (no finger, two frames in a row without a movement), or
  after 0.15 s in which the list went with the finger at 800 a second or less,
  measured over the last thirtieth of a second. A frame that came late counts
  for a thirtieth of a second. Whatever else happens starts the time again.

`gap`, whether a new viewing begins before the rows on screen are reported
(`ReportGap`), since the facade takes all between two reported rows for seen:

- `loaded`: the timeline's messages, oldest first; `told`: for each `viewing`
  since the app last hid the room or renewed its viewing the messages last
  reported in it, the last one being now; `shown`: those on screen. All are ranges of numbers, each number a
  message's id and its time.
- `begins`: a loaded message lies between two others that were both reported
  later than it. What is gone from the timeline stood among those of its time.

`message-actions.json` has six lists, of which `quick`, `picker` and `menu` are
the thing itself, in its order, and not cases of a rule. A variation selector is
U+FE0F; the file writes it as an escape.

- `quick`: the emoji of the quick row.
- `picker`: the picker's groups: `title`, the key of the group's title, and its
  `emoji`.
- `given`, which of a row of emoji the person has given (`QuickRules.row`):
  `row`; `reactions`, the message's in their order, each `{"key", "emoji",
  "custom", "mine"}`, `custom` for one with a picture (`image_url`); `given`: for
  each emoji of the row the key of the first reaction that is one's own, no
  custom one and the same without selectors, or null.
- `tap`, what a tap on an emoji of the row or the picker asks of `Room.react`
  (`QuickRules.tap`): `asks`, the emoji as it stands there, or the key of the
  reaction given already, and `on`.
- `menu`, the entries: `action`, the `MessageAction` it stands for, or null for
  one of the app's own; `key`, its text's; `group`: a line divides two entries
  of different groups. Its order says nothing: that of a menu is the facade's.
- `entries`, a whole menu (`MenuRules.entries` and `quick`): `actions`, what
  `message_actions` answered; `text`: the row has a text to copy; `quick`: the
  quick row is there; `entries`: the names of the entries in their order. The
  app's own two stand together before the first entry of group 1 or higher, else
  at the end. The iPhone's test names the entries that its menu has not yet
  (`MessageActionsTableTests.later`).

`threads.json`. `follow`, `filters` and `closed` are the thing itself, every
entry of it, `filters` in its order.

- `opening`, what a tap on the line of a thread opens (`ThreadRules.opening`):
  the row's `id`, `tmid` (null for a parent) and `delivery` (`"sent"`,
  `"sending"`, `"waiting"`, `"failed"`); `opens`: the `thread` and the `id` that
  names it to `Account.open_thread` (the list then goes to that message).
- `follow`: the `key` of the words of following and of leaving a thread.
- `bell` (`ThreadRules.bell`): `following`, the facade's state (null: it offers
  none), and `busy`, the threads whose call has not answered; the thread is
  `p1`. `shows`: null without a bell, else the `label` of its state (null: not
  known), whether it is `busy` (it takes no tap), and what it `offers`: one, and
  a tap asks for it; two, and a tap opens a menu of them.
- `alsoSend`, the box "Also send to channel" (`AlsoSendBox`): `steps`, each with
  one member: `says`, the thread's `also_send_default` (null, true or false) in a
  snapshot; `set`, the person ticks or clears the box; `tap`, the tap on "Send",
  with what goes with its message; `sent`, the send of the last tap returned, with
  the server's value of that moment: a choice made since the tap stays, for the
  next message. A send that fails has no step. `checked`: the box after each step.
- `alsoSendTo`, the words of that box (`ThreadRules.alsoSend`): their `key` by the
  room's `kind` as in `room-list.json` (null: its header is not there yet).
- `button`, the room's button of its threads (`ThreadListRules.button` and
  `startQuery`): `threads` of the header, `unread`, how many threads its
  `unread_threads` holds, and `indicator`, its `threads_unread` (`count`,
  `variant`, `dot`; null for none). `shows`: null without a button, else the
  `badge` (its number and `tone`) or the `dot` (its tone) and the filter it
  `opens`.
- `filters`: each filter's `key`.
- `list`, the state of the list (`ThreadListRules`): `failed`, it could not be
  opened; `paging`, a `load_more` has not answered; `list`, the newest snapshot
  (`rows`: how many it holds) or null before the first. `rows`: the rows are
  drawn; `footer`: what stands after them, or alone in their place (`"none"`,
  `"loading"`, `"error"`, `"empty"`, `"failed"`); `asksMore`: the next page is
  asked for once the end of the list is in view, and never before; `spoken`: what
  a screen reader hears of how it ended, the text's `key` and its `count` (null
  for a text without one), or null.
- `closed`, by the `RoomClosedReason`: the `key` of what a closed thread or list
  says; `room`: its room has ended too, whose page says it, so that it is said
  once.

`save-button.json`. "Send" and "Save" are one button at one place: an answer
that ends an edit brings the draft back under a finger that meant the save.

- `taps`, whether a press of the button counts, by a finger, a key or a screen
  reader (`ButtonRules.counts`): `now`, whose text the field has (`editing`: the
  id of the message being edited; null: the draft) and how many `failures` it
  has shown; `drawn`, the same as the pressed button was drawn for; `ms`, the
  milliseconds since the field last changed its owner (an edit begun, over
  because it was saved or cancelled or its message deleted, another message's
  edit) or showed a failure, null when it never did. An edit that goes on after
  its save, because the person typed on, has the same owner: the button does not
  rest. `counts`: false, and nothing goes out, nothing changes
  and nothing is said. How the button looks meanwhile is each app's own: Android
  draws it as ever.
- `bases`, what the next save of an edit replaces (`base` of `Room.edit`): `base`,
  that of the save before, null for whatever is there; `text`, what it saved;
  `outcome`: `"saved"`, `"changedMeanwhile"`, `"refused"` (any other refusal),
  `"notConnected"`, `"lost"` (it may have been saved), or `"restored"`: no save,
  an edit whose text was changed came back after the end of the process, `base`
  and `text` as they were kept; `typedOn`: the person changed the text while the save was under way,
  which a field that is read-only then does not let happen. `open`: the edit goes
  on; `after`: the next `base` (null too when it is over); `says`: the field says
  that the message was changed elsewhere and that saving again replaces that.

`people.json`. The `key`s, `says`, `why` and the like are keys of texts. `actions`
is the thing itself, every `MemberAction`.

- `rows`, what a card shows, in its order: `card`, the parts of `UserCard`
  that decide (`name`, `username`, `statusText`, `roles`, `roomRoles`,
  `offsetMin`, `bio`), and whether it offers `message`, any of the `actions` and
  `report`. `shows`: `"name"` is the user name where there is no name; `"status"`
  the presence and, behind it, the status text; `"message"`, `"actions"` and
  `"report"` are buttons. How the last action ended stands above the actions.
- `roles` (`CardRules.roles`): the role's `id` and the `key` of its word; null:
  the id itself is shown.
- `time` (`CardRules.localTime`): `now`, written as in `room-list.json`;
  `offsetMin`, the person's minutes from UTC, or null; `shows`: the 24-hour
  clock there, or null.
- `message`, what "Message" opens (`CardRules.action`): `{"room": id}`, `{"user":
  name}` (`Account.open_target`), or null: it is not offered.
- `actions`: `label`, the same `inTeam`, a team's main room; `destructive`: drawn
  in the colour of errors; `done`: the sentence once it was done.
- `offered` (`UserCardModel.actions`): `room`: the card was opened from one;
  `gone`: the member or the room was found gone; `member`, `block` and
  `blocking` (its `action`) of `UserCard`; `actions`, in their order.
- `question`, what is asked before `action`: `direct`: the card's room is the
  direct message with the person (`UserCard.block` offers it); `ignores` of
  `UserCard.blocking`; `asks`: null, nothing is asked; `noName`: what stands for
  the room's name in the question when it has none, or null.
- `memberEnd`, `blockEnd` and `reportEnd`: how a call ended. `errors`: one end
  for each of them, the same for all; none: it was done. An error is an
  `ErrorKind` (`"timeout"`), `{"refused": refusal}` or `{"rateLimited":
  milliseconds or null}`. Those whose write may have happened by the facade's
  word (`may_have_happened`) stand together, all of them.
- `memberEnd` (`MemberRules.outcome`): `says`; `error`: in the colour of errors,
  and said by the room's page when the card is gone; `readAgain`: the card is
  read again; `actionsGone`: the member's actions leave the card;
  `membersChanged`: the list of members is read again.
- `blockEnd` (`MemberRules.blockOutcome`): `outcome`, null when the call answered
  an error, else `ignore` and the errors of `failed` (one end for each; none:
  null). `why`: the second sentence inside the first; `shown`: what is said
  instead once the card read again shows the change; `tell`: said by the room's
  page too when the card is gone, although nothing failed.
- `reportEnd` (`ReportRules.end` and `notice`): `about`: a message, its author or
  a person (`"user"`); `sendable`: the text was one the facade takes. `failed`
  and `why`: the two parts of `mobile.report.failed_why`; `closes`: the sheet
  closes, else it stays with the text; `unsure`: it may have been sent; `later`:
  what is said when the sheet was closed before the end.
- `fit`, the field after an edit (`ReportRules.fitted`): `old`, `new` as edited,
  `max` characters; `text`: what stays, cut before an emoji, a flag or a letter
  with its marks that does not fit whole; `cursor`: the text before the cursor, or
  null: nothing was cut, and it stays where it is. `left`: the characters left
  for `text` repeated `times` times, null while more than 100 are. `sendable`:
  whether "Report" takes the text. A character is a Unicode scalar value; white
  space is Unicode's `White_Space`, trimmed at the ends before a text is counted
  for `sendable`, never for the other two.

`row-texts.json` has one member, `texts`, how much of a text is drawn
(`RichRules.bounded`, `TextBudget`):

- `place`: `"body"` or `"attachments"` (the texts of all of a message's
  attachments share one budget); `opened`: the person asked for more of the
  message ("Show more").
- `blocks`: the text's blocks, each a list of `{"text", "times", "as", "spans"}`:
  `spans` spans in a row, each of that text repeated `times` times, as `"text"`,
  `"link"` (one the app opens), `"host"` (the host a link opens, `names_host`),
  `"mention"`, `"spoiler"` or `"time"` (a timestamp, whose text here is its
  stand-in).
- `kept`: the characters (UTF-16 units) drawn of each block, up to the one
  where the text ends, without the `…` it ends with; `cut`: something was
  left out.
- The budget is 12 000 for a body and 8 000 for the attachments, opened 48 000
  and 32 000. A character takes 1 of it, a block 40, and what ends a line
  (U+000A to U+000D, U+0085, U+2028, U+2029; a CR and its LF together once) 40
  as well. A span that is a link, a mention, a part of a spoiler or a time takes
  40 besides its characters, any other span after the first of its block 8; where
  that much is not left, the text ends before it. A `"host"` behind a link
  (it begins with a space) takes 8 and its characters before the link's label
  takes anything; one before a link the same, in its place. Where that is not
  left the text ends there, and the host is never cut: no label is drawn without
  its host.

`files.json`, pictures and files: how they are shown, and how one is sent. The
`key`s, `why` and `behind` are keys of texts; no member but these and those named
here is null.

- `place`, the place a picture takes in a row (`ImageBox.of`): `width`, `height`
  as its record claims them, each null when missing; `wide`, `high` in dp or
  points. The claimed size is shrunk, never grown, into 280 × 300, no side under
  16; without two sides above 0 it is 240 × 180. A narrower row shrinks the
  place further; that is not in the table.
- `tap`, what a tap on a file does (`TapRules.card`): `kind` (`"audio"`,
  `"video"`, `"other"`); `address`: the record has one; `state` of its download
  (`"idle"`, `"running"`, `"done"`, `"failed"`); `there`: the file is still on
  the disk. `does`: `"none"`, `"download"` (and open it then), `"cancel"`,
  `"openFile"` (each app decides what shows it), `"openVideo"`, `"audio"` (its
  player loads, plays and stops it).
- `picture`, what a tap on a message's picture does (`TapRules.picture`):
  `shown` (`"loading"`, `"bitmap"`, `"failed"`, or `"file"` for one that no
  decoder may get, an SVG say); `original`: there is an address of the whole
  file. `does`: `"viewer"`, `"retry"`, `"none"`, or `"file"`: what `tap` says.
- `types`, the type a file is sent with (`Staging.mime`): `given` is what the
  system says of it, null for nothing; `sent`: null passes none on, and the
  facade goes by the name. `kind` (`"image"`, `"video"`, `"audio"`, `"other"`)
  and `small`, whether a small picture of it may be decoded, go by `sent`.
- `names`, the name it is sent under (`Staging.name`): `given` by the system,
  null for none; `type`, and the `extension` the system gives for that type,
  each null for none. At most 200 bytes of UTF-8, a short extension kept.
- `button`, whether there is a button to choose files (`AttachRules.shown`,
  `takesTap`): `upload` and `send` of the room's header (`"keysLoading"`: the
  block of that name), `editing` a message. `takesTap`: false also without one.
- `route`, how a file would go (`FileRoute.of`): from `upload`, `send`,
  `encrypted`, `filesEncrypted` and `sending` of the header. `goes`: `"plain"`,
  `"encrypted"`, `"plainInEncryptedRoom"` (said before a file is chosen and
  beside each file to send) or `"refused"`; `why`: the sentence of a refusal,
  else null.
- `yes`, what the button that sends says yes to (`FileRoute.agreedBySend`,
  `readableBySend`): `goes` as above, `why` the question that is open (null:
  none), `sending`. `unencrypted`: the button says "Send unencrypted" and rests
  first; `readable`: `FileOptions.readable` of what it sends.
- `sheet`, one tap on "Send" (`SendSheet.send`): `words` in its field; `files`
  in order with what `send_file` answers (`"taken"`, `"refused"` for the file,
  `"wordsRefused"` for the text; `"unread"`: there is no copy to send). `calls`:
  the calls made, with the words each took along or null; `stays`: the files
  still in the sheet; `wordsLeft` in the field, without the white space around
  them; `wordsRefused`: a sentence beside the field says so.
- `strip`, the line of a file on its way (`UploadStrip.lines`): `state`,
  `size`, `sent`, `asks` and `maybeSent` of its `UploadRow`, `error` and
  `refusal` as `failure` in `composer.json` has them, null unless it failed;
  `limit`: the server's, null when it names none. `shows`: `"waiting"`,
  `"progress"` or `"failed"`; `percent`: null where no part can be told; `key`:
  why it failed; `behind`: the sentence behind that one, or null.
- `cut`, the sentence about files that the end of the app cut off
  (`UploadTexts.cut`): `files`, each with its `room`'s name (null: the room is
  gone) and its own (null: not told); `key` with its arguments `count`, `file`
  and `rooms` (`room` in the sentence of one file), each null when the sentence
  has none.

`find.json`, the people and rooms that the room list's search adds, and a room
the user has not joined. A `key` and an `error` are keys of texts. Ids and user
names are compared exactly, their letter case included. White space is Unicode's
`White_Space`; no case has U+0085 or U+001C to U+001F, which Kotlin sees
otherwise. U+200B is none.

- `sections`, what the search adds to the list (`FindRules.sections`): `answer`,
  the last answer of `Account.find`, null before one: `people`, each with its
  `username` and the `directRid` of `FoundPerson` (null: none), and `rooms`, each
  with `rid`, `joined`, `hidden` and `archived` of `FoundRoom`. `rows`: the ids
  of the rooms the list shows, those of folded sections included; `partners`: the
  user names of its direct rooms (`room_name` of the rows of the kind
  `"direct"`).
  `shows`, each in the order of the answer: `people`, by user name: those whose
  `directRid` is not in `rows` and whose name is not in `partners`; `mine`, by
  id: the rooms not in `rows` that are joined, not hidden and not archived (the
  core's search is looser than the list's filter); `rooms`: every other room not
  in `rows`. The server may send a row twice: a person, by user name, and a room,
  by id, stand once, where they came first and as they came first.
- `mark`, what a row says of a room (`FindRules.mark`): `joined`, `hidden`,
  `archived`; `key`, or null for none. All eight rooms there can be stand in it.
- `askable`, whether a text goes to the server (`FindRules.askable`): the field
  holds `around`, `text` repeated `times` times and `around` again. It is trimmed
  at both ends first; `asks`: 1 to 256 characters are left. A character is a
  Unicode scalar value, not what is drawn as one: a letter and its accent, a flag
  and a CR with its LF are two each.
- `lines`, what the page of the search lists (`SearchLines.of`): `filter`, the
  field's text as typed; `list`, what the list's area shows for it: `shows` of
  `content` in `room-list.json`; `rows` and `partners` as in `sections`, of the
  list on screen: for `"rooms"` the rows drawn (never empty then), for
  `"searching"` those of the list before.
  `find`, the state of the search: `text`, the trimmed text it belongs to (`""`
  when none was asked); `answer` as in `sections`; `asking`: a request is under
  way or waits for the typing to pause; `partial`: the server's part is missing,
  after a partial answer or a failure (then `answer` may be null); `canRetry`:
  the wait the facade gave is over, or it gave none.
  `shows`, the lines in their order, each a word or an object with one member:
  - `"own"`: all the lines of the list itself, its titles included, as one word;
    only with the `list` `"rooms"`. `"waiting"`: the progress line in their place
    for `"searching"` and `"loading"`. The other two states have no line.
  - `"messages"`: "Search messages" with the trimmed text, where that is
    `askable` and there is no `"waiting"`. **Android alone has this line so far:
    the iPhone's reader takes the word out of `shows` before it compares.** It
    does not count as something found: `"nothing"` may follow it.
  - `{"mine": rid}`: the rooms of `mine`, without a title. `"people"`, the title
    `room_composer.ac.people`, and a `{"person": username}` for each;
    `"rooms"`, the title `mobile.find.other_rooms`, and a `{"room": rid}` for
    each. A title stands only over rows. All of them only while `text` of `find`
    is the trimmed `filter`: nothing of a state for another text is shown.
  - `"asking"`: the server is being asked: `asking` of a state for this text;
    where the state is for another text, this one is `askable` (it will be asked
    once the typing pauses). Else `{"partial": canRetry}`, for a `partial` state
    of this text: the line with "Retry", which takes a tap when the value is
    true.
  - `"nothing"`: no other line but `"messages"` is there.
- `join`, the bar in the composer's place (`JoinRules.bar`, `canJoin`): `send` of
  the room's header as in `failure` of `composer.json`, null without a header;
  `offer`, its `join`: null or `{"codeRequired"}`; `busy`: a join is under way;
  `error`: the sentence of the last one's failure, or null; `code`: the text in
  the code's field as typed, `""` also where there is no field. `shows`: null
  without a bar (only `"notJoined"` has one: a join that was answered leaves it
  until the header says so), else `offer`, whether "Join" is there,
  `codeRequired`, whether the field is, `busy` and `error`; without an offer the
  last three are false, false and null. `takesTap`: "Join" takes a tap: it is
  there, not busy, and where a code is asked the field holds more than white
  space. False without a bar. The code goes out as typed, not trimmed; where
  none is asked none is sent.
- `unreadable`, what stands in place of the messages (`JoinRules.unreadable`):
  `send` and `offer` as in `join`, `send` null without a snapshot;
  `firstPageLoaded`, `loadingBefore`; `failed`: there is a `history_error`.
  `key`: only for `"notJoined"` with none of the three (the facade asked for no
  page, since the server lets no one read who is not a member):
  `mobile.join.to_read` with an offer, `mobile.join.cannot_read` without; else
  null.

`room-page.json`, a room's page: its entries, its actions, its marks and the
addresses in its texts; "the record" is `RoomDetails`. Android has every entry
and every action of the table. **A reader of an app that lacks one takes its
word out of `shows`, `sheet` and `page` before it compares, by a list of its own
that names each word. It checks that list in both directions: no word of it is
one the app has, and every word of the table that the app lacks stands in it.**
In `action` it leaves out the cases of those words.

- `entries`, the page's list, in order (`DetailsRules.entries`): `kind`, as in
  `link` of `room-list.json`; `partner`: `dm_username`, null for none, and `""`
  is none too; `call`: `RoomHeader.video_call`, `"available"`, `"unavailable"`
  or null; `threads` and `search`: whether this app gives the room a list of
  threads and a search inside it (an app without them has the word on its list,
  not false here); `discussions` and `teamChannels` (`team_channels`) of the
  record; `notifications`: whether the record has settings to show. `shows`, a
  word for each entry:
  - `"call"`, for both offers: one that is not available now is shown, and takes
    no tap; `"members"`, without a `partner` only (with one the page shows their
    card in its place, whatever the `kind`); `"pinned"` and `"starred"`, always;
    `"mentions"`, not in the kinds `"direct"` and `"groupDirect"`; `"files"`,
    always; `"threads"`; `"discussions"`; `"channels"` (by `teamChannels`, not by
    the kind); `"search"`; `"notifications"`.
  - A preview has no rule of its own: it differs only in what its record says.
- `actions`, what can be done with the room (`DetailsRules.actions`,
  `encryptionActions`): `favorite`: the room is one now; `offers`, five of
  `RoomActions`, each true or false but `archive` (`"notOffered"`, `"archive"` or
  `"unarchive"`); the other three, `invite`, `invite_link` and `edit`, are no
  actions of this list; `encryption`: null without a header, else `encrypted`,
  `canToggle` and `canResetKey` of `RoomHeader.encryption`. `sheet`: the actions,
  in order, in the sheet of a row of the room list; `page`: those on the room's
  page.
  - Both: `"unfavorite"` or `"favorite"` by `favorite`, where `offers` has the
    favourite; `"hide"`; `"leave"`. The page alone, behind them: `"archive"` or
    `"unarchive"`; `"delete"`; `"disableEncryption"` or `"enableEncryption"` by
    `encrypted`, where `canToggle`; `"resetRoomKey"` where `canResetKey`.
- `action`, each of those ten words once (`DetailsRules.confirms`,
  `destructive`, `rowKey`): `asks`: a question comes first; `destructive`: drawn
  in the colour of errors; `row`: the word of the row it stands in. An action and
  its opposite have one row, so that it stays, with the focus on it, when one
  takes the other's place.
- `marks`, the room's marks (`DetailsRules.marks`): `readOnly`, `archived`,
  `encrypted` and `broadcast` of the record; `keys`: the keys of their words, in
  order.
- `kind`, what the room is called (`DetailsRules.kind`): `kind` as above, each
  once; `key` of its word. A team is called the same, public or private.
- `links`, the addresses in the topic, the announcement and the description
  (`DetailsRules.links`, `hostBehindUser`): `text`; `links`, in order, each with
  `start` and `end` in UTF-16 units (`end` is the first unit behind it), `url`,
  exactly the text between them and what a tap opens, and `host`.
  - An address begins with `http://`, `https://` or `mailto:`, in any letter
    case, also in the middle of a word, and goes up to the next white space; at
    least one character follows. The search goes on behind that place, also when
    nothing of it became a link.
  - Then these signs are taken off its end, as many as stand there:
    `.` `,` `;` `:` `!` `?` `)` `]` `}` `'` `"` `»` `”` `’` `>`. A bracket goes
    also where its opening one is in the address.
  - What is left is a link when it opens (`LinkRules.opens`): something stands
    behind the scheme, and there is no control character in it.
  - `host`, shown behind the address (`https://a@b (b)`) where user info stands
    before the host, which the reader would take for the host. Else null, and
    always null for `mailto:`. It is read from what stands behind the first `:`,
    without the slashes and backslashes it begins with, up to the next `/`, `\`,
    `?` or `#`: the part behind its last `@`, in small letters, a port included;
    null when that is empty or there is no `@`. `%40` is no `@`.
  - White space in the cases is a space, a tab, a CR or an LF. **No case has
    another one (U+00A0, U+3000):** the pattern of the JVM that runs Android's
    tests takes them for a part of the address, which is then no link at all; the
    one of a phone ends the address there.

`writes.json` has one member, `outcomes`: whether a write that failed may have
happened all the same. Each `write` stands once:

- `"roomAction"`: the ten words of `action` in `room-page.json`
  (`DetailsRules.unknownOutcome`); `"notifications"`: `save_notifications`
  (`NotifyRules.failure`); `"settings"`: `save_settings`
  (`SettingsRules.outcome`).
- `"message"`: the changes of a message, following a thread and `mark_unread`;
  `"member"`: `member_action`; `"block"`: `block_person`, of the error of the
  call; `"report"`: the three reports. All four go by
  `FfiError.may_have_happened` (`WriteRules`).
- `"status"`: `set_status`, `set_custom_status`, `set_status_text` and
  `keep_status` (`StatusRules.errorText`); `"profile"`: `save_profile`,
  `set_avatar` and `reset_avatar` (`ProfileRules.errorText`). The password, the
  e-mail address, the reset of the keys and the account's deletion have rules of
  their own: `changeEnd` and `deleteEnd` of `own-account.json`.

`maybe` and `no` are lists of kinds of errors. `maybe`: the write may have
happened; the app says so and never sends it again by itself. `no`: this write
changed nothing, and the app says why (a refused save of several settings may
have saved some of them: "A room's settings"). Together they hold every
`ErrorKind` exactly once, by its name with a small first letter (`"timeout"`,
`"rateLimited"`), without what it carries: the answer is the same for every
refusal, every wait and every other value. A reader makes an error of each kind
and fails for a kind that a case does not name, for one named twice and for a word
that is no kind. An error that is not the facade's stands in no list: it is
`maybe` for every write.

The lists are what Android says today. Where the guide says something else of a
call, that is not settled; it concerns only these:

- `rateLimited` is `no` for `"notifications"`; for the errors of
  `save_notifications` the guide points to "A room's settings", where the write
  may have happened.
- `notSignedIn` and `accountStopped` are `no` for `"roomAction"`, `"status"` and
  `"profile"`; the guide says that a request already sent still reaches the server
  after a sign-out.
- `tls` is `no` for `"roomAction"` and `"notifications"` and `maybe` for the
  others. The guide does not name it for a room's actions; of a room's settings it
  says that only `NotConnected`, a refusal and the argument errors mean that
  nothing was done.

`message-search.json` has four lists: a room's search, its message lists (pinned,
starred, mentions) and its files, which are all paged lists, and the search of
every room. A `key` is a text's key. A number is a whole one, 0 or more.

- `footer`, what stands under the rows of a paged list
  (`MessageSearchRules.footer`). `fixed`: the list is asked also without a text
  (the message lists, the files), false for a room's search; `asked`: the trimmed
  text the rows are of, `""` for none; `rows`: how many are shown; `more`: there is
  a next page (`next_offset`); `loaded`: the first page of this text has answered;
  `loading`: a page is asked, or waits for the typing to pause; `failed`: the last
  page asked failed. `shows`, the first that applies:
  - `"hint"`: not `fixed`, and `asked` is not `askable` (`find.json`).
  - With `failed`: `"error"` (a line under the rows) when `loaded`, else
    `"failed"` (the sentence in the rows' place).
  - With `loading`: `"more"` (progress under the rows) when `loaded`, else
    `"loading"`.
  - `"nothing"`: `loaded`, no row and no next page. `"none"`: everything else. An
    empty page with a next one is `"none"`: the next is asked at once.
  - The sentence of `"hint"` is `room_panel.search_hint`; that of `"nothing"` is
    `room_panel.no_results` for the search, and `room_panel.no_pinned`,
    `no_starred`, `no_mentions` and `no_files` for the lists. They are not in the
    table, nor is when the end of a list counts as reached.
- `failure`, why a page failed (`MessageSearchRules.failure`,
  `MessageListRules.failure`). `kind` and `refusal` as in `failure` of
  `composer.json`, with the same lack of detail (only `server` has a reason, which
  is not shown); `waitMs`: the wait of `"rateLimited"`, null when the server named
  none and for every other kind. `search`: for a room's search; `list`: for a
  message list and the files. Each has the sentence's `key`, its one argument
  `count` (null: it has none) and `retry`, whether "Retry" is offered.
  - Without `retry`: `"invalidArgument"`, and the refusals `"encrypted"`,
    `"maybeEncrypted"` and `"notAllowed"`. The two differ only for the last.
  - A wait is said in seconds, rounded up and at least 1, below 120 of them, else
    in minutes, rounded up. "Retry" stands there from the start and takes a tap
    once the wait is over; nothing is asked by itself. That is not in the table.
  - Every kind of error stands in it. Of the refusals it has the four about
    reading and searching a room; `"other"` stands for all the rest, each with its
    usual sentence and `retry`.
  - For `"unauthorized"` the iPhone says `mobile.refusal.other` in a room
    (`Sentences.inRoom`): its reader names that difference.
- `row`, what the row of a hit says: `author` and `username` (null: none) of its
  `author`, `text`, `files`, `edited` and `thread` (its `thread_id`, or null).
  `shows`:
  - `author`: the shown name as it is, the user name when it is `""`, and `""`
    without either.
  - `body`: the text as it is, null when it is empty or only white space (no case
    has U+0085 or U+001C to U+001F; U+200B is none).
  - `files`: the `count` of `mobile.search.files`, null for none; `edited`:
    `room_render.edited`; `inThread`: `room_timeline.in_thread`, also for an empty
    text. They stand under the text in this order. The time is not in the table.
- `all`, the search of every room (`SearchAllRules.status`, `ended`, `items`,
  `body`) for a text that is not blank, over the newest `MessageSearchSnapshot`:
  - `phase`: `"idle"`, `"searching"`, `"waiting"`, `"done"` or `{"stopped": why}`,
    `why` being `"rejected"`, `"tooLarge"`, `"tooMany"` or `"notConnected"`.
    `done`, `total`, `failed`, `encrypted` and `skipped`: its `rooms_…`; `hits`:
    `hits_total`; `groupsMore`.
  - `groups`, in the facade's order: `rid`, `hits` (the ids of the newest, at most
    five), `count` and `cut`; `all`: null while the group is folded, else the ids
    that `room_hits` answered after "Show all", `[]` before an answer and for an
    empty one.
  - `replaced`: `on_closed(Replaced)` ended the search at this snapshot;
    `connection`: the key of the account's connection line, null while it is
    online.
  - `shows`: `searching`: a progress indicator is there; `over`: the sentences
    over the groups, in order, each with its `key` and its `args`, an object of
    numbers by name (`{}` for none); `again`: the button "Search again"; `body`:
    `"list"` when there is a line, else `"nothing"` (`search.no_results` and
    `search.no_results_body`) for a search that is done or stopped and has no
    group, else `"none"`; `lines`: the lines of the list.
  - `over` while it runs (`"searching"`, `"waiting"`, not `replaced`): one
    sentence, `mobile.search_all.waiting`, or `search.progress` with `done` and
    `total`, or `mobile.search_all.searching` while `total` is 0; then
    `connection`. No count of hits, no counter.
  - `over` once it ended, each only when its number is not 0, with the argument
    `count`: `mobile.search_all.found`; the sentence of the stop, without an
    argument (`mobile.search.invalid`, `mobile.search_all.too_large`, `too_many`,
    `interrupted`); `mobile.search_all.failed`; `not_searched` with `total` less
    `done`, only after a stop or when `replaced`; `encrypted`; `skipped`. `again`:
    for the stop `"notConnected"` and when `replaced` while it ran.
  - `lines`, each a word or an object with one member: `{"group": rid}`, a room's
    header; `{"hit": id}` for each of `hits`, or of `all` when that holds any;
    `{"showAll": count}` when `count` is over five, `"showLess"` in its place when
    `all` is not null; `"moreInRoom"` when `cut`; behind the last group
    `{"moreRooms": groupsMore}` when that is not 0. A room that comes a second time
    is left out with its hits, and so is a hit that comes twice in one room.
  - Not in the table: how often the numbers are spoken; what the app says of its
    own state, a new text that waits for its first snapshot, an older search's
    lines that stay meanwhile, a search that was refused or could not be opened.

Why a text is not searched (`RoomEncryption.search`) is in no table: "Words to
search for" above has the sentences. Over them, where the search is a page of its
own, stands the title `e2e.search_hint` for `Encrypted` and `e2e.search_not_yet`
for the other three (`SearchBlockRules`).

`room-people.json` and `own-account.json` write sentences and errors in one way:

- A sentence (the members `says`, `why`, `title`, `nothing` and every other one
  called a sentence below) is the key of a text that has no argument
  (`"errors.network"`), an object with that key and its arguments by name when it
  has some (`{"mobile.invite.wait": {"count": 3}}`), or null: nothing is said. An argument
  is a number (a count), a text, or another sentence, always written as an object
  (`{"errors.network": {}}` without arguments). Every argument stands there.
- `errors` are the facade's, as in `memberEnd` of `people.json`, and
  `{"unauthorized": "twoFactorAttemptsExceeded"}`. A word alone is the kind
  without further detail: `"unauthorized"` with `Other`, `"storage"` with `Other`,
  `"certificate"` without a host; `"server"` has a reason, `"notConnected"` none
  to tell. One end for each of them, the same for all; in `saveEnd` and `kept` an
  empty list: it was done.
- In each list of ends (`stopped`, `noOutcome`, `linkFailure`, `profileEnd`,
  `readFailure`, `changeEnd`, `codeError`, `deleteEnd`, and `saveEnd` with and
  without a name) every `ErrorKind` stands, and `"rateLimited"` with a wait and
  without one, for each write, change or confirmation it names. A refusal that is
  not named does what `"other"` does, with its own usual sentence in the place of
  `mobile.refusal.other`; a reader checks that too. Only for the change of the
  e-mail address, where `"other"` has a sentence of its own, `"notSent"` stands for
  those not named. An error that is not the facade's is in no list: of a write
  that was sent the app says what it says for `"internal"`.
- `{"rateLimited": 0}` counts as no wait where a case names it. Seconds are
  rounded up; the usual sentence of a wait is in `failure` of `message-search.json`.
- The usual sentence of `"unauthorized"` is Android's; see the iPhone's in `failure`
  of `message-search.json`.

`room-people.json` has eighteen lists. What one person may do with a member stands
in `people.json`, the entries of the room's page in `room-page.json`, which write
may have happened in `writes.json`.

- `members`, the words of the members' list (`MembersRules.title`, `nothing`):
  `total` of the newest `MembersPage`, null before one; `asked`: the trimmed text
  the rows are of; `online`: only those online. `title`: the sentence over the
  list; `nothing`: what stands in its place when it is loaded and empty. What the
  list's area shows otherwise is `footer` of `message-search.json`, with `fixed`.
  - Not in the table: while the field is empty, "Add users" and "Invite link" stand
    above the members for a person who may do so. A row says the name, or the user
    name without one, and the roles as in `roles` of `people.json`.
- `asks`, which pages are asked for (`Members`). `steps`, from the opened list on,
  each page answered at once (60 people, 25 to a page, offsets 0, 25 and 50):
  `{"type": text}`: the field now holds this text, and the pause after typing has
  passed; `{"online": bool}`: the switch; `"end"`: the end of the rows is reached;
  `"refresh"`: the list is asked for again (somebody was added, or "Retry").
  `asks`: every `MembersQuery` in order, the one of the opening first: `text`,
  `online` (`online_only`) and `offset`.
  - Every change of the trimmed text or of the switch drops the rows and the total
    and starts at 0; another white space around the text asks nothing. The switch
    asks at once, without the pause.
- `membersFailure` (`MembersRules.failure`): `says`; `retry`: "Retry" is offered.
  Only `"notAllowed"` differs from `search` of `failure` in `message-search.json`;
  the others stand here as a reminder, and not every kind does.
- `people`, whom the picker offers (`PickerLines.of`, `people`): `typed`: the
  field; `me`: the own user name, null while it is not known; `chosen`: the user
  names chosen; `find`: the newest state of the search (`find.json` asks it with
  the trimmed text, one leading `@` taken off, behind a new `@`): `text`, what it
  was asked; `answer`: null, or its `people` (`username`, `name` or null) and
  `rooms` (`kind`, `roomName`, which is the partner's user name for a direct
  message, `title`); `asking`, `partial` and `canRetry` as `find.json` has them.
  `shows`, in order:
  - `{"person": {"username", "title", "chosen"}}`: first the people, then the
    partners of direct messages of two, each user name once (compared exactly).
    Without a user name, or oneself (whatever the letter case): not offered.
    `title`: the name, or the user name for a blank one. `chosen`: marked, and a
    tap takes the person back. Whoever is in the room already is offered too: the
    picker does not know who is.
  - Behind them one of: `"asking"`: the server is being asked; `{"partial": bool}`:
    its part is missing (true: "Retry" is offered); `"nothing"`: nobody was found,
    and only when there is no other line. An empty text, or an `@` alone: no line.
  - `find` of another text than the field's shows none of its people: `"asking"`
    while the text is one that is asked (`askable` in `find.json`), else
    `"nothing"`.
- `pick`, the limit (`PeoplePicker`, `InviteRules.MAX_INVITES`): `before`: how many
  are chosen, called `u1`, `u2` and so on; `taps`: the rows tapped, in order, each
  a user name; `chosen`: how many are chosen then, `last`: the last two of them,
  `full`: the limit of 50 is reached. Full, a row that is not chosen takes no tap
  and the line `mobile.new.full` stands there; a chosen one can still go.
- `outcome`, what an `InviteOutcome` shows (`InviteRules.report`, `summary`,
  `changedMembers`): `chosen`: the people sent, each with its `username` and the
  `title` it was chosen under; `answer`: the facade's `added`, `failed`
  (`username`, `refusal`) and `stopped`, null or its `error`, `unsure` and
  `notTried`. Each person chosen stands in exactly one of the three lists or in
  `unsure`. `shows`:
  - `says`: the sentence over the lists, and the notice of a screen that was left;
    `added`, `failed` (`title`, and the sentence `why`), `unsure` and `notTried`:
    the titles, a name that was not chosen with an `@`. A refusal not named in the
    table says `mobile.invite.refused`, not its usual sentence.
  - `stopped`: why it stopped, the `why` of `mobile.invite.stopped`; `waitMs`: how
    long neither "Add" nor "Try again" takes a tap; `membersAgain`: the members are
    read again (somebody was added, or may have been).
  - Not in the table: the lists stand under `mobile.invite.added`, `failed`,
    `unsure` (with `unsure_help`) and `not_tried`; `mobile.invite.try_again` is
    offered only when `notTried` is not empty. A name in `unsure` is never sent
    again by the app.
- `stopped`, why an outcome stopped (`InviteRules.why`, `waitMs`): the sentence
  `why` and `waitMs`, null without one.
- `noOutcome`, a call that answered an error in place of an outcome
  (`InviteRules.error`, `unsureError`): `says`, and `membersAgain`, true exactly
  when people may have been added. The people stay chosen.
- `tries`, "Add" and "Try again" one after the other (`AddPeopleModel`). Each of
  the `steps` has a `step` and what stands after it. A `step`:
  `{"choose": [user names]}`; `"add"` and `"tryAgain"`, taps; `{"answers":
  outcome}`, written as `answer` above, and `{"fails": error}`, which end the call
  under way; `{"passes": milliseconds}`: the wait goes on by as much.
  - `sends`: the names a call took with it at this step, null: none went out;
    `chosen`: who is chosen; `notTried`: who is not added yet and waits for
    "Try again"; `waitLine`: the sentence under the button, null when nothing
    is waited for.
  - One call at a time. An outcome takes everybody sent out of the chosen; an
    error takes nobody and leaves the last outcome standing. "Try again" sends at
    most 50 of `notTried`, the first ones, and never a name that is only chosen.
    Whom an earlier call did not try and this one did not send stays, behind this
    one's. Nothing goes out by itself once a wait is over.
- `link`, the line under the invite link (`InviteLinkRules.caption`): `expires`:
  the moment as the app writes it, null: never; `usesLeft`, null: any number. The
  form of the time is not in the table. The link itself is in no case, and the app
  never writes it into a log, a saved state or an error.
- `linkFailure` (`InviteLinkRules.failure`): `says`. "Retry" is always offered.
- `form`, the settings' form (`SettingsRules.apply`, `edits`, `changes`). A set of
  all the fields has `name`, `topic`, `announcement`, `description`, `private`,
  `readOnly`, `reactWhenReadOnly` and `hideSystemMessages`; the other sets hold
  only the fields concerned, `{}` for none.
  - `room`: what `settings` answered, `locked`: the fields its `locks` lock;
    `restored`: changes of an earlier form, kept over a rotation; `typed`: what the
    person then changed, in the fields' order, a locked field taking no change.
  - `shows`: every field of the form; `sends`: the fields `save_settings` gets, the
    ones that differ from `room`, compared exactly; `reactShown`:
    `reactWhenReadOnly` stands in the form, only while it shows `readOnly`; `save`:
    "Save" takes a tap.
  - Not in the table: the fields stand in the order above, a locked one with
    `mobile.settings.locked`; a name or a text that is not taken is not said before
    the save, the facade says it.
- `limit`, the texts' `max` in characters, for each `field`: what goes over it is
  cut as in `fit` of `people.json`.
- `save`, when "Save" is offered (`SettingsRules.offersSave`, `canSave`):
  `differs`: something would be sent; `busy`: a save runs; `saved`: it has ended
  well and the form closes; `asking`: the question on screen, null, `"makePrivate"`,
  `"makePublic"` or `"discard"`. `on`: drawn as a button that is on; `takesTap`.
- `question`, what is asked before a save (`SettingsRules.ask`): `private`: the
  room's type now; `typed` as in `form`; `asks`: `"makePrivate"`, `"makePublic"` or
  null; `sends`: what one save sends, after "yes" when there is a question. Before
  the answer, and after "no", nothing goes out, and the form stays as it is. The
  sentences are `mobile.settings.make_private` and `make_public`, each with
  `_body` and `_button`.
- `leave`, leaving the form (`RoomSettingsForm.holdLeave`): `state`: `"reading"`
  (the room is not read yet; `differs` then means restored changes), `"open"`,
  `"saving"` or `"saved"`; `then`: `"closes"`, `"stays"`, or `"asks"`
  (`mobile.settings.unsaved`).
- `saveEnd`, how a save ended (`SettingsRules.outcome`): `sends`, as in `form`;
  `end`: `"saved"`, `"notSaved"` or `"unknown"`; `says`; `atName`: the sentence
  stands under the name, which it does only when a name was sent. Above "Save"
  stands that sentence or the form's own, never both; typing in the name takes it
  away.
- `kept`, what the form keeps after a save (`SettingsRules.rebuild`,
  `partlySaved`): `room` as read before, `typed`, the one of `errors` the save
  ended with, and `now`, the room read again after it, null when that failed.
  `shows` and `sends` as in `form`; `partly`: `mobile.settings.partly_saved` stands
  there, only after a refusal and when a field that was sent is no longer to be
  sent; `closes`: the form closes.
  - A field the person changed keeps that value over `now`; every other takes the
    room's. With `now` null the form stays as it was. Nothing is sent again by
    itself.

`own-account.json` has thirty-three lists. **No case holds a real secret**: what is
typed into a field of a password, a code, a user name or an address (`typed`,
`sends`, `left`, `text`, `own`, `address`, `email`, `who`, `{"type": …}`) is an
invented word such as `willow`, a made-up number, or an address of `example.com`.
A new case keeps to that, and a failing reader may therefore write out a case,
which the app never does with these values.

- `field`, a field of the profile (`ProfileRules.shown`, `max`, `counted`):
  `field`: `"name"`, `"nickname"` or `"bio"`; `state`, `value` and `limit` of its
  `ProfileField` (`"editable"`, `"locked"`, `"cut"`; `max_chars`); `typed`: what the
  person typed, null: nothing. `shows`: the field's text, which is the stored one
  unless the field is editable; `max`: the most UTF-16 units it takes, 300 without
  a `limit`; `counter`: `mobile.status.counter` stands there, only for an editable
  field with a `limit`; `under`: the key under a field that takes no text. Every
  field stands in every state.
- `allLocked`: the `states` of the three and the sentence over them, when all are
  `"locked"`.
- `fieldError` (`ProfileRules.errorKey`): `error` of `check_profile`
  (`"required"`, `"nameChars"`, `"locked"`, `{"tooLong": max}`) and what it `says`
  under the field.
- `fit`, a field after an edit (`ProfileRules.fit`), here in UTF-16 units: `old`,
  `new`, `max` and the `text` that stays. What the edit put in is cut, never the
  rest, and never half an emoji; an edit that does not make the text longer passes
  whole, also over the limit.
- `save`, when "Save" takes a tap (`ProfileRules.edits`, `canSave`,
  `ProfileModel.takesATap`): `stored`: the profile's three texts; `typed`: the
  fields the person touched; `canSend`; `connected`: the account is online;
  `busy`: the write that runs, a word of `writes`, or null; `check`: what the
  facade's check of `sends` answered, its three errors and `changes`, null before
  it did. `sends`: the touched fields that differ from `stored`, compared exactly;
  `takesTap`. A question on screen takes the tap too; that is not in the table.
- `leave` (`ProfileModel.holdLeave`): `saving`: the save of these fields runs;
  `asks`: whether their loss is asked about first.
- `picture`, a picked picture (`ProfileRules.pickRefused`): `profile`: null while
  it is not read, else `change` (`avatar.change`) and `canSend`; `connected`,
  `busy`; `says`: why it is not taken, null when it is.
- `writes`: for each `write` what is said while it is `running` and when it is
  `done`: `"save"`, `"avatar"`, `"reset"` (the picture taken off), `"password"`,
  `"email"`, `"keys"` (the reset of the encryption keys) and `"delete"`.
- `profileEnd`, a failed `save_profile`, `set_avatar` or `reset_avatar`
  (`ProfileRules.errorText`, `notice`): `writes`: the same end for each; `says`;
  `unsure`: it may have happened (`writes.json`), and is not sent again by itself;
  `later`: what is said when the screen was closed meanwhile.
- `readFailure` (`ProfileRules.readFailure`): what the screen `says` when the
  profile cannot be read.
- `rule`, a `rule` of the server's password policy (`CredentialRules.ruleText`):
  `{"minLength": n}`, `{"maxLength": n}`, `{"maxRepeating": n}`, `"lowercase"`,
  `"uppercase"`, `"number"` or `"special"`, and its sentence.
- `rules`, the lines under the new password (`CredentialRules.rules`): `policy`:
  its rules, null while it is not read; `known` and `unmet` of the check; `met`:
  for each rule of `policy`, in its order, whether it is met; null: the line
  `mobile.profile.policy_unknown` in their place; `[]`: nothing at all.
- `passwordError`, what stands at the two fields (`CredentialRules.error`):
  `check`: the facade's `PasswordCheck` (`known`, `unmet`, `mismatch`, `empty`,
  `tooLong`), null before it answered; `typed`: the fields the person has typed in,
  `"newPassword"` or `"confirm"`; `confirmFilled`: the repetition is not empty.
  `newPassword` and `confirm`: the sentences at each, or null. A rule that is not
  met is none of them: its line says it. Only the keyboard's "Done" on a password
  that misses one puts `account.err_password_policy` at the new password.
- `address`, a new e-mail address: `own`, the account's, or null; `typed`; `says`
  at the field; `takesTap`, with nothing else in the way. Compared without the white
  space around them, their letter case counted. Whether it is an address at all is
  the facade's word.
- `entry`, what a field is (`CredentialRules.input`, `secure`, `maxLength`):
  `field`: `"newPassword"`, `"confirm"`, `"address"` or `"proof"`; `factor` of
  `CredentialFactor`: `"none"`, `"password"`, `"totp"` or `"email"`; `secret`: its
  text is never drawn; `max` in UTF-16 units, cut as in `fit`, null: never cut.
- `factor`, what the second factor asks (`CredentialRules.proofHelp`, `codeButton`,
  `proofLabel`, `showsProof`, `codeFirst`): `code`: whether a code was mailed,
  `"notSent"`, `"sending"` or `"sent"`; `username`, null when not known. `help`:
  the sentence; `button`: the label of the one that asks for a mail; `field`: the
  label of the proof's field, null: there is none yet; `first`: for a new password
  the factor stands before it, since the mail takes its time. Nothing is mailed
  before the person taps the button.
- `proof` (`CredentialRules.proof`): what goes out for what was typed, null for no
  factor: a password as it was typed, a code without the white space around it.
- `offered`, the buttons of the profile (`CredentialRules.offered`, `lockedText`):
  `change`: `"password"`, `"email"` or `"encryptionReset"`; `state`: its `locked`
  or `editable` in `OwnProfile.credentials`; `confirm`: what confirms the account's
  deletion (`"password"`, `"username"`), which tells whether the account has a
  password at all; `button`: it is offered; `says`: what stands in its place. Where
  the reset is offered is said in "End-to-end encryption".
- `change`, when the change takes a tap (`CredentialRules.canSubmit`): `factor`,
  null while the profile is not read; `state` as above; `typed`: the fields that
  are not empty; `check` as in `passwordError`; `code` as in `factor`; `loading`:
  the profile is being read, `unread`: that failed; `sending`: the change runs;
  `slotFree`: no other write of the profile runs, the account is online and may
  send. `takesTap`.
- `held`, why it takes none although all is typed (`CredentialRules.heldBack`,
  `retries`): `failed`: the error the sheet's own read of the profile ended with,
  or null; `sending`; `screen`: what the profile's screen knows: `profile`
  (`"sends"`, `"cannotSend"` or null: gone), `loading`, `failed`, `connected`,
  `busy`. `says`: the sentence at the button; `retry`: "Retry" stands there.
- `changeEnd`, a failed `change_password`, `change_email` or `reset_keys`
  (`CredentialRules.outcome`, `maybeLine`, `notice`): `change` and `errors`;
  `factors`: for which factors, `[]`: whatever it was; `proofTooLong`: the proof
  was over 1,024 bytes of UTF-8 (false for every other case, also where it makes no
  difference).
  - `at`: the field the sentence `says` stands at, null: the sheet's own line;
    `maybe`: a second sentence under it, that it may have happened, when `says`
    does not say so itself; `unsure`: it may have happened; `later`: what is said
    when the sheet was closed meanwhile.
  - `clearsProof`: the proof's field is emptied; `newCode`: a mailed code no longer
    counts, and a new one is to be asked for; `readsProfile`: the profile is read
    again, whose factor may be another; `readsPolicy`: the policy likewise.
  - The sheet stays open after every one of them. What is not named keeps its
    text: the new password and the address always do.
- `codeError`, why no code was mailed (`CredentialRules.codeError`): what it
  `says` at the button. After `"invalidArgument"` the app does not show its
  sentence: the factor is another one by now, and the profile is read again.
- `background`, the app's screens go out of sight while the sheet is open
  (`CredentialModel.background`): `change`, `typed` and what is `left`: the
  passwords and the proof are emptied, an address stays; `saysSo`:
  `mobile.profile.cleared` stands there until the next letter.
- `confirm`, the one field of the deletion (`DeleteRules.fieldLabel`, `secure`,
  `fit`): for `"password"` and `"username"` (`AccountDeletion.confirm`) its
  `label`, `secret` and `max` as in `entry`.
- `deleteSends` (`DeleteRules.confirmation`): `own`: the account's user name, null
  when not known; `sends`: what `delete_account` gets.
- `deleteTap`, when "Delete account" takes a tap (`DeleteRules.canSubmit`):
  `typed`, `sending`, `slotFree` as in `change`; `warned`: the last owner's warning
  is shown, whose "Delete anyway" goes by the same rule and by `anyway`.
- `deleteHeld` (`DeleteRules.heldBack`, `switchedOff`): `sending`, `screen` and
  `says` as in `held`; `allowed`: `AccountDeletion.allowed` now; `onlyRefused`: the
  server has switched deletion off since the sheet opened: only
  `legal.delete_not_allowed` and "Cancel" stand there then, no field and no other
  button; not while the deletion runs.
- `anyway`, the rest of "Delete anyway" (`ConfirmGate`): `steps`, each at `atMs`:
  `"shown"`: the warning is drawn; `"touched"`: a finger comes down where the
  warning's buttons are; `"hidden"`: the app goes out of sight; `"tap"`: nothing but the
  question, whether a tap counts now. `takesTap`: the same question after the step.
  It counts a second after the warning came, a touch before that starts the second
  again. It is a button of its own, never "Delete account" with another label.
- `deleteEnd`, a failed deletion (`DeleteRules.end`, `notice`): `confirms`: for
  which confirmations; `end`: `"notDeleted"`, `"unknown"` (it may have been
  deleted) or `"closes"`; `says`; `atField`: at the field, else the sheet's own
  line; `empties`: the field is emptied; `readsProfile`; `later` as above.
- `rooms`, the last owner's warning (`DeleteRules.ownerLines`): `newOwner`,
  `moreNewOwner`, `removed` and `moreRemoved` of `DeletionOutcome::LastOwner`;
  `lines`: its sentences in order. Rooms' names are joined with a comma and a
  space, in every language.
- `deleteSheet`, the sheet step by step (`DeleteModel`): `confirm`: what it asks
  for at first. Each of the `steps` has a `step`, `sends` (what goes out at it: the
  `text`, and `anyway`, `relinquish_ownership`; null: nothing) and the `sheet`
  after it, null: closed. A `step`: `{"type": text}`: the field is changed to it;
  `"delete"`, `"deleteAnyway"` (its rest is over) and `"cancel"`, taps, also where
  the button is not shown, and then nothing happens; `{"answers": …}`: the call
  under way ends, with `"deleted"`, `"lastOwner"` or an error; `"background"`: the
  app goes out of sight; `{"confirm": …}`: the profile says that this confirms now.
  - `sheet`: `confirm`; `text` of the field; `warning`: the last owner's warning
    stands in the field's place; `error`: the sentence at the field; `says`: the
    sheet's own; `cleared` as `saysSo` in `background`.
- `doubt` (`DeleteRules.unsure`): whether the account may be gone for all the app
  knows, `before` and `after` a deletion's `end` (as in `answers`).
- `signedOut`, the login screen's line for an account (`DeleteRules.signedOutLine`),
  the first that applies: `deleted`; `running`: a deletion still runs; `unsure`:
  `doubt` with a `reason`, unless `keysReset`; `keysReset`: this account's own reset
  of the keys signed it out; `reason`: `"sessionExpired"`, `"forceLogout"`,
  `"rejected"` or null. `says` null: no line.

What Android does and the guide says otherwise; neither is settled by the tables:

- "Own password and e-mail" empties the password's and the code's fields after
  every answer. The app keeps the new password and its repetition, and the proof
  where `clearsProof` is false, until the sheet closes or goes out of sight. After
  too many wrong codes the guide closes the prompt; the app keeps the sheet.
- The guide has a code mailed when the prompt opens; the app waits for a tap.
- "Deleting the own account" empties the field after every answer but the last
  owner's. The app keeps it where `empties` is false.
- `notSignedIn` is a sure `"notSaved"` in `saveEnd`, and both it and
  `accountStopped` are so in `profileEnd`, as in `writes.json`. In `changeEnd` both
  are `unsure`.

`encryption.json` has eight lists, each with every case there is
(`EncryptionTableTest` demands them). A member of words is a text's key,
without its arguments, or null for none. A state is `Encryption`: `"off"`,
`"loading"`, `"passphraseNeeded"`, `"passphraseToSave"`, `"ready"`,
`"readOnly"` or `"failed"`; `opens` is `"unlock"` (the passphrase sheet),
`"save"` (the save screen) or null. The table holds one rule: where an app
still differs, its reader names the difference.

- `account`, the account's row and the banner above the room list
  (`EncryptionRules.stateText`, `banner`, `opens`): `state`, a failed one as
  `{"failed": {"failure", "retrying"}}`; `laterTapped`: "Later" was tapped;
  `ourRetry`: a retry the person asked for is under way. `words`: the row's;
  `banner`: null, or its `text`, `detail` and `action`, whether the action
  `takesTap`, and whether it has "Later" (`later`); `opens`: what the action
  and the row open.
- `line`, what stands in the composer's place (`EncryptionRules.composer`,
  `held`): `block` and the account's `state`. `held`: the field stays, with
  nothing going out, and `words` is null; else `words`, `action` and `opens`
  of the line.
- `mark`, what the field says about what is typed (`EncryptionRules.sendingMark`,
  `fieldHint`): `sending`, `held` (as in `line`; `sending` is `"off"` then) and
  `editing` a message. `mark`: `"closed"`, `"open"` or null, with its `words`;
  `emptyRoom` and `emptyThread`: the empty field's words.
- `question`, the question before readable text (`EncryptionRules.question`):
  `why` and `keyLocked`; `words`, and the `help` under them.
- `lock`, the lock of a message (`EncryptionRules.lock`, `lockLabel`, `note`):
  `encrypted` (an `EncryptedMark` or null) and `openLock` of its row. `lock`:
  `"closed"`, `"open"` or null, with its `words`; `note`: the line under the
  text.
- `placeholder`, what stands for a message that is not shown
  (`EncryptionRules.placeholder`, `hiddenWords`, `placeholderOpens`): `reason`; `explained`:
  the room's body says why; the account's `state`; `key`: the room's
  `RoomKeyState`, or null where it is not known. `words`: the password is
  named only in the state `"passphraseNeeded"`, the wait for the key not
  while `key` is `"establishing"`; `opensUnlock`: a tap opens the passphrase
  sheet.
- `body`, the room's body (`EncryptionRules.body`): `body`, or null for the
  messages as usual; `shows`: null, or `title`, `words`, `action` and `opens`.
- `tap`, a text that is sent, or sent again (`tapped`: `"send"`, `"retry"`):
  `lock`, as in `mark`, at the tap; `now`: how it would go out when its turn
  comes, `"encrypted"` or `"readable"`. `then`: `"sent"`, or `"back"` with
  `words` (into the field; a row stays).

`letter-avatar.json` has one member, `letter`:

- `svg` (a string, its UTF-8 bytes are meant) or `base64` (for bytes that are
  no text): exactly one of the two is there, the other is left out.
- `shows`: null when the bytes are no letter avatar, else `{"background",
  "foreground", "text"}`, a colour as eight capital hex digits `AARRGGBB`.
- What counts as a letter differs between Java and Rust for signs such as `²`
  and for vowel signs: no such case belongs in the table (a test in
  `letter_avatar.rs` pins the facade's answer).

## Lifecycle

The session runner, the session-event dispatcher and the sync driver live in
`rustket-core`; each account's
actor drives them as the desktop app does.

| When | The host calls |
|---|---|
| The app goes to the background (iOS `applicationDidEnterBackground`, inside a background task; Android process-lifecycle `onStop`) | `Rustket.suspend()`, after `Room.set_visible(false)` for rooms on screen |
| The app returns to the foreground | `Rustket.resume()`, `Rustket.secrets_status()`, then `Room.set_visible(true)` for the room on screen |
| The platform's reachability callback | `Rustket.network_changed(online)` |
| Before `start`, where the secure storage outlives the app (iOS), but not in a test or a preview | `Rustket.clean_first_start()` (Secrets, above) |
| A process that may start without a screen (Android: always, since the system starts it to deliver a push), before `start` | `Rustket.begin_suspended()`; the first activity's start is then a return to the foreground (`resume()`) |

A visible room means one on screen with the app in the foreground. A host
that hides its rooms on the way out must show the one on screen again after
`resume`: otherwise it stays hidden, is never marked read by itself and its
unread divider does not move. A host that does not hide it lets the room
count as seen while the app is in the background, up to the suspension
(under rule A; under rule B only rows it reports count). The room shown
again comes with another `viewing`, which asks for the rows on screen
(`Room.message_shown`).

- **Suspend.** The app's flag is set first, then every account: its timers
  stop (sync retry, a deferred network action), the poll of a pending
  browser login pauses, room watches go, the runner is dropped and the
  session closes in the background within 2 s (a close can otherwise block
  on a full socket for the 60 s write timeout). A ready session whose own
  status is `online` first says `UserPresence:away` on that session and
  waits up to 0.7 s for the answer, inside the 2 s (a status the person
  chose, busy, away or invisible, is left alone, as by the desktop's idle
  away; a reconnect, a sign-out and the actor's end say nothing). The
  socket's own state decides, not the account's view of it, which can lag:
  nothing is said unless that connection is up when the call is made, and
  the wait ends as soon as it leaves that connection (a call made while it
  is down would wait for a reconnect, so the old session would log in and
  subscribe again while the app is suspended). The reason: Rocket.Chat
  8.9.1 keeps a closed connection's status for about 15 s (measured; not
  read in its sources), and by default its push queue holds a push for
  120 s while the user's connections say online (`statusConnection`,
  `NOTIFICATIONS_SCHEDULE_DELAY_ONLINE`; away and offline: none; an
  administrator can change the delays), so a message in the first 15 s
  after the app left the screen was pushed two minutes late. Away changes only the connection's status, which the new
  session of the resume replaces (it starts online). A signed-in account becomes
  `Suspended` (connection `Offline`, sync `Idle`); other accounts keep their
  phase. The call waits up to 1 s for the config to reach the disk, counted
  from the accounts' answers (given up for this after 1.7 s), so that what a
  login handled just before the suspension changed is in it, and up to
  1 s for each account's offline cache (in parallel, never past its bound):
  an account with its cache open answers at the end of the batch that
  handles the suspension, once that batch's changes and the "Later" list are
  queued (one whose cache is still being opened answers once the open
  ended), and `suspend` waits on a blocking thread until they are written. A
  process killed after `suspend` returned loses nothing of what the cache
  had collected (unless the debug line "the offline data may not be saved
  before the app is suspended" says the flush ran out or the account
  answered too late; what is held back after a failed write and a thread
  timeline that write carried are not in it: Offline cache); one killed
  without a suspension can lose the batches still queued, the last moments'
  changes (Offline cache). The saved data of an account that signed out or
  was removed just before is waited for until it is deleted, inside the same
  bound. A sign-in's token still on its way to the secret
  store is waited for too, inside the same bound: every write of the account
  under way, also one that a sign-out meanwhile makes store nothing. A store
  that hangs (a locked keychain) costs the bound and no more: the debug line
  "the sign-in may not be saved before the app is suspended" names the server
  and the write goes on by itself. Not covered: a login whose answer the
  account takes only after the suspension (its token is written then, and a
  process killed before that asks for the sign-in again). The wait helps
  only a host that keeps its process alive until the call returns (iOS,
  inside a background task). The Android app does not: nothing there holds
  the process while `suspend` runs, so one killed before the token is
  written still loses the sign-in (open). The call goes on
  regardless. It returns within about 3 s whatever the network or the
  secret store does and runs to completion;
  `NotInitialized` before `start`; again while suspended it changes nothing.
- **While suspended** no account has, starts or restarts a session: a
  login, a token read or `reconnect()` that completes meanwhile leaves the
  account `Suspended`, and an account created or restarted meanwhile starts
  suspended. Requests already running finish and new REST requests are
  allowed (sending, history, read marks, assets); `logout` revokes over
  REST. Results of a sync of the closed session are dropped; history pages,
  sends and read marks still apply. A search of all rooms that is not over
  stops (`Stopped { NotConnected }`) and starts no request, the provider's
  lookup included, until the resume. An account restored without a user, or
  whose stored token is missing, does not fetch its login options: it is
  `SignedOut` with no options and no error, and the resume fetches them. A
  host's own request is served (`reload_login_options()`, `reconnect()`, a
  login or browser login that finds no options), and a sign-out fetches them
  as at any time.
- **Begin suspended.** `begin_suspended()` before `start` sets the app's
  flag as `suspend` does, so every account that `start` sets up starts
  suspended: a saved account reads its token and says `Suspended`, no
  account has or starts a session (one would show the user online on the
  server, which then sends no push), and none is asked for its login options,
  until `resume`. `push_note` works meanwhile. `resume` clears the flag also
  before `start` (an activity that starts while the core is still starting),
  and once `start` has loaded the config `begin_suspended` is ignored
  (`suspend` then).
- **Resume.** Returns at once. Each signed-in account starts a new session
  (a closed DDP client cannot reconnect) once its old session has closed,
  never two at once. When it is ready, the account catches up with a delta
  sync since the last sync instead of the full load, unless nothing was
  loaded yet or the app was suspended for 24 h or more (measured on the wall
  clock, since the monotonic clock stops while the device sleeps); open
  rooms are brought up to date, watched again, their failed first pages
  reloaded, and a room visible again (or never hidden) is marked read when
  it is unread (under rule B once nothing is left to wait for: Rooms,
  above). A signed-out account whose login options are missing, or whose last
  fetch of them failed, fetches them, also when a fetch from before the
  suspension still runs (its socket may be dead). While no options are held
  the oldest running fetch goes on beside the newest and any between them
  ends, so at most two run: on a slow server the login screen fills when the
  first one succeeds, however often the app returns, and the newest one's
  options then replace those (or its failure, also of only the settings or
  the services, stands beside them as `options_error`, and they are fetched
  again as after any failed fetch: Password login, above). The oldest one's failure is not shown. A caller waiting
  gets the first success or the newest one's failure. `reconnect()` while
  signed out does the same. An account still reading its token
  fetches them only once it finds none. Without a `suspend` before it, every live session reconnects
  now: after a freeze the old socket may be silently dead while still reported
  as connected. Does nothing before `start`.
- **Network changes.** An offline report is ignored (the sessions notice by
  themselves), except that it drops a report still waiting for the end of
  the app's 2-second interval. Otherwise each signed-in account gives its
  REST clients new connections (`session::renew_rest`; a resume does so too,
  and a lost connection), runs a waiting sync retry now, reconnects its live
  session and starts a new session's connection attempt anew, one that runs
  (it may hang on the old network) as one waiting in its backoff. The app
  acts at most once in 2 s and each account at most once in 10 s, since each
  reconnect resets the session's backoff; a report inside such an interval
  is acted on once at its end, so a handover from Wi-Fi to cellular is never
  lost. A signed-out account whose last fetch of the login options failed
  fetches them now, held back only by the app's 2 seconds. Ignored while suspended, and a suspension drops what was waiting.
- **A pending browser login across a suspension.** The poll stops between
  its requests (a login that a request already sent obtains is used or
  revoked); the pending login stays, with its 15-minute expiry, and its
  links are handled as at any time (a sign-in from one leaves the account
  `Suspended` until `resume`). `resume` starts the poll again with 5 more
  minutes of polling, or ends the login when it expired meanwhile
  (`LoginFailed` with `Timeout`, then `BrowserLoginEnded`).
  A browser login started while suspended polls from the resume on.
- **Shutdown** (the `Rustket` dropped): each account queues what its last
  batch changed and the "Later" list (nothing after a `suspend`: Offline
  cache), then its offline cache closes; its thread writes the queue and
  stops. Nothing waits for it.
- **Cold start.** `start` restores each saved account from its stored token
  and runs the full initial load: `last_sync` is not persisted. `/me` is
  asked beside the connect and again with the load, and no 401 but
  Rocket.Chat's own signs the account out (`docs/protocol.md`, Sync). A rate
  limit of `/me` costs neither the connection nor the load: the account is online
  with its saved user, in the status they had chosen, until a repeated `/me`
  brings the record. Without a saved user the load waits for it; one
  that failed before the saved data was read runs again as soon as it is, also when an
  event told of a room meanwhile (then only the user is taken from the saved data). The data
  saved for offline reading shows first when the load has not arrived yet,
  and the load replaces it (Offline cache, above).
- **Downloads.** `suspend` does not stop a download (the system decides how
  long the process runs; the limit between reads fails a transfer the
  system froze). A sign-out removes the account's download directory, and
  `start` sweeps it once per `Rustket` (Downloads, above).
- **Uploads.** `suspend` does not stop an upload either (it uses the account's
  REST client, not the session): the system decides how long the process runs,
  and the watchdog of `rocketchat` (60 s without progress, 120 s without an
  answer) fails a transfer the system froze, whose row then waits, `Failed`,
  for `retry_upload`. A waiting upload starts while suspended as in the
  foreground, an encrypted one with the key it holds (Encrypted files), each
  over new connections (the network may have changed unseen), and opens no
  session: the account stays `Suspended`. A sign-out, `remove_server` and the
  account's end stop every upload (Sending files, above).

## Open items and unverified points

- Push notifications: of two accounts on one server on one device only the
  one that registered last gets pushes (the server keeps one record per
  token and app name; a per-account app name would lift it), though each says
  `Registered`; when that one's login ends, another takes over. Of two accounts
  on one server under two addresses only the pushes of the one added under the
  server's own `Site_Url` are recognised, and none when neither was (The
  server's own address, above). The record of an account removed
  without reaching the server stays until its login ends; its pushes are
  `None` for `push_note` (no account matches, but for the one case under The
  server's own address), so Android drops them, while
  the iPhone's system shows them and the app can take them away only when it
  runs.
- Video calls: nothing rings (incoming and outgoing direct calls, call
  pushes); the session's call signals reach the facade and are dropped
  there. A call's information (title, everybody in it) and its discussion
  are not shown. The card of a real call was seen only against the mock: the
  dev server has no provider app. A member can make a call's document
  megabytes long; each of its events is one download of it, at most one in
  3 seconds per call.
- Own password and e-mail: when the user's authenticator or e-mailed codes
  were switched off on another device and this device's own record is
  stale, the server answers "wrong code" for the method sent, and the
  facade answers `TwoFactorInvalid` until the own record is updated (a host
  can offer "try again later"; nothing is at risk: only what the user typed
  for that prompt was sent). On a server whose own record carries no
  `isOAuthUser` and that refuses e-mailed codes to OAuth users, the factor
  is the password.
- Offline cache. Not measured: the cost of a write per
  batch on a phone, how long applying a large saved state keeps the
  account's actor busy, and how a full disk behaves beyond the unit test of
  the pause. Windows refuses to delete a file another handle holds open:
  `rustket_core::cache::destroy` tries again there for about 2 seconds
  while the deletion fails with a sharing violation or access denied (a
  cache thread still closing its database, a scanner), then reports the
  error; a database still open is not deleted. Not verified: that 2 seconds
  cover every such holder (Windows runs only on CI, the facade tests
  there), and that two cache threads on one
  database after an actor's panic (the old one finishing its queue while the
  restarted actor opens) only wait for each other (SQLite's locking and its
  5-second busy timeout). Known gap in the core's rule
  (`rustket_core::cache::account`): a full write after a failed one lists
  room timelines only, so a thread timeline that the failed write carried
  is saved again only at that thread's next change (a kill before it shows
  the thread's older saved rows, or none).
- Messages that wait are not sent while the app is in the background: no
  service and no wake-up (Sent by itself). Files
  are not sent by themselves either.
- Offline cache, not built: pictures and avatars are not saved (a saved room shows letter
  avatars and a picture's "did not load" tile); the thread list and the room
  list's thread data are not saved; search does not read saved messages; the
  saved data is not encrypted (Offline cache); there is no control to delete
  the saved data other than signing out. In the Android app the room screen
  has no connection line while it shows live rows: a lost connection shows
  on the room list and when a send fails. Checked on an emulator only (a
  cold start in airplane mode, saved rooms, the return of the network,
  sign-out); not on a phone.

- People slice: the iOS app uses none of it yet. `UserCard.member` is made
  from the viewer's permissions and the person's roles and does not look
  at membership: the card of somebody who is no longer in the room still
  carries the actions (a tap answers `NotInRoom`; the Android app drops
  them after a removal of its own). The dev server runs with the REST rate
  limiter off (`API_Enable_Rate_Limiter` in `dev/docker-compose.yml`), so
  an invite's `RateLimited` stop and its `not_tried` list are seen only
  against the mock server; no device has shown them.
- Settings slice: the iOS app uses none of it yet. `SettingLocks` says
  that a field is locked, not why. Not there:
  the room's retention policy, its join code (password), end-to-end
  encryption on or off, converting a channel to a team or a team back,
  the members of a team (adding rooms to it, moving one out), banning a
  member, the room's avatar, the favourite and default marks an
  administrator sets, and read-only for broadcast rooms. The 5-second
  bound and the newer copy that stands are as for the room actions
  (Details slice, below).
- Search-all slice: the iOS app uses none of it yet. Not in
  this slice: a local search, encrypted rooms (counted only), the
  desktop's query builder, a server-wide search's paging past its 100
  hits (a `cut` group opens the room's own search). The bound of 1,000
  hits is the facade's own (the desktop has none); the search waits
  through a reconnect but stops at a suspension, so the host asks again
  after the resume. As on the desktop: a provider lookup that hangs keeps
  a search at `Searching` with nothing asked until the client's request
  timeout (60 s), then it goes on with `chat.search`; a new session forgets
  a rate-limit pause the server set, so its first request may be refused
  once more.
- Input slice: commands of apps and the dialogs they open (UIKit) are not
  run or suggested; a command's answers shown only to the user (ephemeral
  messages: `/join` of a channel that does not exist) are not shown; the
  server's setting `Message_AllowUnrecognizedSlashCommand` is not followed
  (an unknown command is refused, never posted); mention groups (neither
  suggested nor expanded when sending), canned responses (`!`) and an emoji
  picker are not there. The facade holds no end-to-end key, so `suggest`
  and `run_command` refuse every encrypted room through `send`'s rule; the
  day it holds E2E keys, both must follow
  `rustket_core::e2e::outgoing::slash_commands_blocked` as the desktop
  does (no command where the room must stay encrypted).

- Details slice: the iOS app uses none of it yet. The room's
  topic, announcement and description, and a user's bio, cross as plain
  text with their line breaks: rendering them as rich text (links,
  mentions, emoji, as the desktop renders them as messages) is a later
  step. The user's e-mail addresses and nickname, which the desktop's card
  shows, and the card's moderation actions (mute, set roles, remove,
  block, report) are not in the card. The room roles of a card come from
  `channels.roles`/`groups.roles`, read one holder at a time (`RoomRole`,
  profile `ROOM_ROLE`); only the one user's role ids are kept.
  The room actions answer `Ok` once the state shows them, at the latest 5
  seconds after the server's answer, when the account applies what the
  server confirmed to its own copy of the subscription when that copy is
  still the one the request started from; the server's next copy
  replaces it. When a newer copy came meanwhile, it stays and the call
  answers `Ok`: if that copy was older than the server's own change and
  the change itself never comes, the list shows the older state until the
  server changes the subscription again or the next sync brings its copy.
  The bound is not configurable by
  a host.

- Third-party notices: nothing checks that `packaging/licenses/rust-std.txt`
  matches the toolchain of a build, of a mobile app or of a desktop package
  (it says which rustc shipped the notice it copies; CI installs the version
  in `.github/rust-version`). On Android:
  - JSpecify's holder: its POM names only a developer.
  - Which icons of `ui/Icons.kt` are Material's path data was judged by
    their shapes (no upstream file offline to compare with).
  - The notices are shown as generated, hard-wrapped at 78 columns, so lines
    break unevenly on a phone.
  - A selection in the notices covers only the blocks on screen (Compose's
    lazy list).

- Find slice: the iOS app uses none of it yet. Not in this
  version: making teams (`teams.create`) and encrypted rooms. Message search in a
  room came with the search slice (below), across rooms with the search-all
  slice (Searching all rooms, above). A preview is dropped by a full
  load unless the room's stream touched it after the load started (the
  core's `workspace/load.rs`, inferred from the code; the desktop does the
  same): an open preview then ends with `on_closed(Gone)`, for example
  after the full load that follows a long suspension. A creation or a
  join the server carried out whose subscription read failed, and that the
  session did not bring within 10 seconds (offline, suspended), answers
  the read's error: the room then arrives in the room list from the stream
  or the next sync, and a second creation is `NameTaken` (a second join is
  harmless). An `open_target` of a person whose read-back after
  `im.create` failed answers its error, with the direct room made (a retry
  finds it). `users.info` before `im.create` costs one request per user
  (the server's default limit is 10 a minute per endpoint, so a group of 7
  can meet it); on a server that does not let the user look users up it is
  `Refused { NotAllowed }` (an HTTP 403), while "User not found." is
  `Refused { Other }`. A rename between the lookup and `im.create` would
  make the server answer the user's own direct room (negligible). On a
  server that encrypts new direct messages by default
  (`E2E_Enabled_Default_DirectRooms`), a direct message `open_target`
  makes is encrypted: `im.create` takes no flag; the account's keys
  loaded, this device makes the room's first key and texts sent into it go
  out encrypted ("Changing the keys").

- Search slice: the iOS app uses none of it yet. Searching all rooms at
  once came later (Searching all rooms, above). Not built: searching
  an encrypted room (the desktop searches only what the server holds and
  says so; the facade refuses it). A search is not limited to one at a
  time per account as `find` is: a host that searches at every key stroke
  meets the server's limit of about 10 a minute (`RateLimited`). Hits are
  built when the page arrives and do not follow later edits or deletions
  of their messages; showing one that was deleted meanwhile answers
  `NotLoaded` (or `Gone` where the server keeps removed messages).
  `Room.reveal` shows a message at most 20 pages back that the seek asked
  for (about 1,000 shown messages), as the desktop counts them (pages that
  followed by themselves do not count; after 200 of them in a row the seek
  asks the next itself, and that one counts); where the desktop waits for such pages
  without a bound, the facade stops after 100 history requests in all. An
  older message cannot be shown, and the facade
  cannot load history around a message (the server's `loadSurroundingMessages`
  is not used, by the desktop neither). Without `ts_ms` it pages to that
  limit where the desktop does not page at all. A suspension ends a seek
  (`NotConnected`) where a plain `load_older` would go on.
  `Account.link_target` answers nothing before the account's first load
  (the desktop keeps such a link until the load and then opens it); a
  host that wants that waits for the load and asks again. A `direct`
  permalink of a room the account does not have goes to the browser, as on
  the desktop.

- Threads (F4): both apps use it. A thread list shows no
  thread started after it was opened and keeps the order of its pages
  (Rocket.Chat lists by the last reply); a new list shows them. The read
  rule has two windows no client closes: a reply the server saves after a
  `chat.readThread` was sent and before the server ran it is unlisted with
  the mark unseen (the server keeps no position per thread; the desktop has
  the same window); and in a room where a thread the user follows gets a
  reply more often than one question's round trip, without end, a visible
  thread waits (each `lr` move needs a question sent after it; the cost
  stays at one question per thread per 3 s). Two more cases are left as they
  are. What a thread's first page or a reconnect's sync brings in below a
  live reply reported while it was on its way is not waited for: the thread
  is marked before those rows were laid out (a room's range starts over in
  the sync's case; a thread's does not). And a thread the subscription lists
  only for a highlight word (the user does not follow it, so later replies
  move no `lr`) learns of a reply by the parent's `tlm` alone: a later reply
  that overtakes one held back by its preview closes that gap, and the
  thread is marked at its report. The core keeps the newest 1,000 entries of
  each of the subscription's unread thread lists (`tunread`, `tunreadUser`,
  `tunreadGroup`): in a room with more unread threads than that, an older
  one shows no mark in a list or a row and is never marked by the rule
  (reading it leaves it unread on the server and the web; `mark_read` on its
  handle works); the desktop does the same. The live test with a link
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
  tests use servers on 127.0.0.1, which are reached without a proxy whatever
  the environment or the system sets. The Rust tests run with any proxy; the
  Kotlin and Swift ones still skip themselves when a proxy variable is set and
  `NO_PROXY` lacks 127.0.0.1.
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
  login. That a token may reach the other app stays a risk where the return
  is an intent or a URL opening. On Android that is a browser login in a
  default browser without Auth Tabs (Chrome before 137, some other
  browsers), which opens in a Custom Tab: the app gives no warning there. An
  up-to-date browser with Auth Tabs avoids it, except on Android 8 to 11
  when another app opens every web address too: the system then names no
  default browser (read in Android's sources, not run). That
  `ASWebAuthenticationSession` and a real browser's Auth Tab keep the return
  inside the session is not verified on a device (the Android app's side is
  tested with a stand-in browser, `SignInTabTest`).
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
    full load races `watch_task`). A catch-up's room syncs therefore wait for
    the watches that are missing, at most 2 s (`rooms::watches_ready`; also
    after a plain reconnect, where the server had refused one). A deletion made
    between the server's read and the watch's `ready` is in neither only
    where the watch takes longer than that, and for a first page. Not handled.
  - A room whose own streams the server's rate limiter refuses (the ninth
    opened within 40 s, the sixth with read receipts and encryption on,
    `docs/protocol.md`, Rate limiting) shows its messages and is marked read
    as any other, since messages do not come over those streams; until the
    limiter lets them through (mostly within 40 s; after repeated refusals
    the wait grows, up to about 5 min) a deletion, typing or a call there
    does not show. The `Resync` then brings the deletions.
  - A row that takes its place among the reported ones outside a sync (a
    message broadcast late after its URL preview, an import, a row unhidden)
    starts the range over only when it becomes the first unread by that. With
    an older unread row before it that was not seen, it keeps the range, and
    counts as passed over once that older row is deleted or read elsewhere.
    The same holds for rows that a list at its end skipped while it followed
    new ones with an older unread row above: they count as passed over once
    the first unread moves to one of them, and so does what the published
    timeline holds after it.
    Rare; not handled. Nor is a late message with a time the last seen time
    has already passed: it is no unread message for the facade.
  - A mark reads everything the server holds at that moment
    (`subscriptions.read` moves the last seen time to the server's now), so
    when the subscription change of a new message arrives before the
    message and another loaded unread row explains the state, reporting the
    first unread also reads the message not yet arrived, which the user
    never saw. The desktop behaves the same. Only a count that rises after
    the first unread was seen makes the mark wait (row (e)); waiting while
    the count exceeds the loaded unread rows from others would cover the
    rest in counted rooms (direct messages, mentions); not done. Likewise the mark after an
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
    newest row reported in this viewing with their ids, up to where messages
    count as seen, `ls`, what a mark sent from here covers); an explicit
    mark ("explicit mark"), each change of a handle's visibility ("handle
    visibility") and, at trace level, every reported row ("row reported";
    without its id when it was laid out from another viewing) have theirs.
    Ids and times only. A walk on the emulator (S12, its report) saw only
    marks the table allows; a room read on the server by the same user
    elsewhere (a message posted from another client marks the room read
    there) changes `ls` with no such line.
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
    driver busy, so no sync ends a catch-up before the next connection gives
    that one up (a weakness of the driver).
- A cold start runs the full initial load (`last_sync` is not persisted);
  how long the server keeps the deletion records a delta after a long
  suspension relies on is not verified (the facade loads in full after
  24 h).
- `retry_send` sends the same message id again. When the first send did
  arrive, Rocket.Chat 8.9.1 stores nothing and answers a 400 without a code
  (`live_same_id_twice` in `crates/rocketchat/tests/live.rs`); the facade
  then looks for the message (`MessageRow.maybe_sent`, above). Other server
  versions were not tried.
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
  browser"), popup-style custom OAuth (it goes through the web app), an
  address other than `Site_Url`, OAuth and SAML two-factor, the legacy SAML return (a link with the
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
- Popup-style custom OAuth in the modern flow goes through the web app
  (Browser login, above). Not verified: the whole sign-in on a phone (it was
  run live on the desktop only), and that an Android browser tab keeps
  `window.opener` for the pop-up (on
  an iPhone simulator `window.open`, `window.opener`, `postMessage` and the
  child's `close()` work inside the system's sign-in window).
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
  shows that account, and the redeemed token stays valid and unused. The
  same hook runs on the last page of a SAML login with the modern flow on
  (`/saml/<token>?...&loginClient=desktop`); there `handle_url` answers the
  Token link with `Ignored`, since a pending SAML login takes none, so a
  session that ends with its first link would lose the SAML one. Which of
  the two links comes first is not known. An
  ephemeral authentication session avoids it, but "Continue from browser"
  needs a shared one; which a host uses for which service is not decided.
- A refused confirmation of a Token link leaves the link's token valid on
  the server (seen live): the facade does not hold it, and in the modern
  flow it is the user's own fresh login. Only a login the facade obtained
  for a confirmation (a SAML link's) is revoked.
- Not in the records yet: whether the server counts every message of a room
  in `unread` (the app's unread bar gives a number only for direct
  conversations), the display format of a message timestamp (only the point
  in time, `TextSpan.timestamp_ms`), and the desktop's own texts of
  omnichannel system messages (the facade shows the core's texts for them).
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
  (`blocks_for(md)`); the facade does (Sizes of a row).
- Files, not built: "also
  to the room" for a thread's file (the server refuses `tshow` in the
  confirm body), uploads of bytes without a file (a host writes a file
  first), mention groups and the `@all` confirmation for a file's text, the
  desktop's own rule for uploads in direct messages (the core's
  `direct_uploads_off` exists; the desktop's attach button does not call
  it yet), pictures of other
  hosts (owner's decision), a transfer that resumes after a failure (a
  failed download starts again from the beginning, a retried upload sends
  both steps again). The start's sweep and
  a server added at the same moment: the sweep reads the config again just
  before it removes a directory it does not know, so only a download of a
  server added in that instant could lose its directory. A file answered
  from the disk is trusted as it is (its size and type file), not checked
  against the server again.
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
  `connection` at `Reconnecting` for ever, `retry_in_ms` going to `None` at
  each try: the core's session runner gives up only on a rejected token, a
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
