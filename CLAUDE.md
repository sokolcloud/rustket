# Rustket

Native Rocket.Chat desktop client in Rust + iced 0.14. No Electron, no embedded web
view: browser-based flows (OAuth/OpenID/SAML/CAS, video calls) use the default
external browser and return via the `rocketchat://` scheme. Full plan and phase
breakdown: `docs/PLAN.md`. Protocol notes: `docs/protocol.md`.

## Toolchain and commands

Rust is installed per-user and is not on the default PATH:

```sh
export PATH="$HOME/.cargo/bin:$PATH"
cargo build --workspace
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all
```

Live integration tests (need the dev server running):

```sh
docker compose -f dev/docker-compose.yml up -d     # Rocket.Chat 8.9.1 on http://localhost:3000
dev/seed.sh                                         # idempotent: test users and rooms
RUSTKET_TEST_SERVER=http://localhost:3000 cargo test -p rocketchat -- --test-threads=1   # incl. session_live
RUSTKET_TEST_SERVER=http://localhost:3000 cargo test -p rustket-core
RUSTKET_TEST_SERVER=http://localhost:3000 cargo test -p rustket-ffi --test live          # the mobile facade
```

Dev accounts: `admin` / `adminpass` (admin), `alice` / `alicepass`, `bob` / `bobpass`,
`carol` / `carolpass` (email 2FA). Mailpit (emails, e.g. 2FA codes): http://localhost:8025.
OpenID: Keycloak on http://localhost:8081 (realm `rustket`, user `kcuser` / `kcpass`),
wired as Custom OAuth `keycloak` by `dev/setup-oauth.sh` (idempotent). SAML is off on the dev
server: `dev/setup-saml.sh` switches it on for the opt-in live test `live_saml_browser_login`
and `dev/setup-saml.sh --off` restores what it changed (run it when done; every SAML login
adds an entry to `kcuser`'s login tokens and the server keeps the newest 50, so SAML runs sign
out older `kcuser` sessions). `Accounts_OAuth_Use_Modern_Flow` is off on the dev server too:
`dev/setup-modern-flow.sh` switches it on (the Keycloak and SAML live tests follow it) and
`dev/setup-modern-flow.sh --off` restores it (run it when done). The modern OAuth flow sets its
session cookie only over HTTPS, so against the plain-HTTP dev server the live tests' browser
sends `X-Forwarded-Proto: https` to Rocket.Chat (`Browser::for_server` in
`crates/rustket-ffi/tests/support/live.rs`). The dev
server is shared: never leave `Accounts_OAuth_Custom-Keycloak` disabled, revert any
other global setting you change in a test. Setting writes (`POST settings/<id>`) need the
headers `x-2fa-method: password` and `x-2fa-code: <sha256 hex of the admin password>`.
Dev-server state: `Livechat_enabled` true (routing `Auto_Selection`, no departments),
`E2E_Enable` false (only the opt-in `RUSTKET_TEST_E2E=1` live test turns it on briefly),
`Accounts_OAuth_Use_Modern_Flow` false.
MongoDB is 7.0 because 8.0 refuses to start on Linux kernel ≥ 6.19.
Live tests must create their own uniquely named rooms/messages and never depend on
state left by other tests. Two server facts they have to allow for: an e-mail 2FA code is
one per user (a second login reuses it without a new mail, its first successful use deletes
it, and after the fifth wrong code the next attempt makes the server mail a new one), so two
clients signing in as `carol` at once disturb each other; and with the server's default
`Unread_Count` a plain message in a channel or group marks the room unread without a number
(only mentions count).

Build directories: a full build of this workspace is ~2–10 GB. Agents must reuse the
`CARGO_TARGET_DIR` they were given (never invent new ones per probe) and set
`CARGO_BUILD_JOBS=6`; RAM is shared with other heavy workloads on this machine.

## Mac App Store flavor

Full guide: `docs/app-store.md`. The `mas` cargo feature of `crates/rustket` (off by default)
builds the sandboxed Mac App Store flavor; it refuses `self-update` at compile time
(`compile_error!` in `lib.rs`). `packaging/macos/build.sh` with `MAS=1` packages it and
`.github/workflows/app-store.yml` signs and uploads it.

- MAS-only behaviour goes behind `cfg(feature = "mas")`; changes that help both flavors go
  into both. Type-check it with `dev/cross-check.sh aarch64-apple-darwin x86_64-apple-darwin
  -- --features rustket/mas` (and without the feature).
- Code that runs on macOS (all builds): no child processes (use in-process APIs, not `open`,
  `afplay`, `ioreg`, re-exec), no writes outside the app container except files the user picks
  in a panel, no downloaded or interpreted code. Deliberate dmg-only exceptions (not in the MAS
  build): the software-rendering re-exec, the self-updater's tools (`hdiutil`, `ditto`,
  `codesign`, `xattr`, and a `/bin/sh` helper that runs `osascript` and `open`) and the
  autostart LaunchAgent. The MAS build shows no Windows, Linux, GitHub download or updater
  strings.
- No private Apple API in Rustket's code: no `CGS*`/`SLS*` symbols, no underscore selectors,
  no undocumented delegate methods. The MAS build fails on `nm -u` private symbols and on
  known markers (`packaging/macos/build.sh` `check_binary`).
- `vendor/winit` is winit from crates.io with the private CGS blur calls removed, wired in for
  all builds by `[patch.crates-io]` and excluded from the workspace (fmt and clippy skip it).
  Do not edit it beyond that patch; to update, re-copy the release iced uses and re-apply the
  diff in `vendor/winit/README.rustket.md`; drop it once iced's winit has no such symbols.
- Entitlements (`packaging/macos/rustket-mas.entitlements`) are exactly app-sandbox,
  network.client, files.user-selected.read-write and the identity keys; adding one is a review
  decision.

## Mobile

Full guide: `docs/mobile.md`. The iOS and Android apps use `crates/rustket-core` through the
UniFFI facade `crates/rustket-ffi`. Desktop behaviour does not change for them; code the apps
need moves from `crates/rustket` into `rustket-core` in separate desktop-first changes.

- Only platform glue sits behind `cfg` (the JNI entry in `rustket-ffi/src/android.rs`, the iOS
  keychain). Mobile logic and every UniFFI export compile on all targets: the Kotlin bindings
  are generated from the host library and the facade tests run on desktop CI. A platform-only
  export returns `Unsupported` elsewhere (as `with_apple_keychain`). Desktop-only dependencies
  (`directories`, `keyring`, anything that looks up platform paths or desktop services) go in
  rustket-core's `[target.'cfg(not(any(target_os = "android", target_os = "ios")))'.dependencies]`:
  they may compile on mobile and fail silently. `default_dir`/`default_base` and `open_default`
  do not exist on mobile. Hosts pass absolute directories (`HostDirs`) and the secret store
  (`HostSecretStore` on Android, the iOS keychain through `with_apple_keychain`); the core
  opens it with `dir: None` and `FilePolicy::Forbidden`. No plaintext secret file on mobile,
  ever.
- Facade rules: `runtime::run` aborts its task when Kotlin cancels (never on Swift), so it wraps
  only reads and waits for a reply; work with side effects lives in the account's actor
  (`Account`/`Room` calls send a command and await the reply) or runs to completion in a task of
  its own (`runtime::run_detached`; `handle_url` spawns and answers through a oneshot), so a
  cancelled caller never stops it halfway. Every method of a foreign-implemented trait returns a
  `Result` (a throwing host otherwise panics the Rust side). No synchronous lock is held while a
  host callback runs or while the last reference to a foreign object is dropped (its deinit or
  finalizer may call back in). The text field of an error variant is named `reason` (Kotlin
  exceptions cannot have a field named `message`); never a secret in an error text or a log line,
  and no user input echoed into one (a server address may carry a password). UniFFI is pinned to
  the same exact version (`=0.33.0`) in `crates/rustket-ffi` and `crates/rustket-uniffi-bindgen`.
- Host callbacks and JNI on Android: JNA detaches a native thread after a callback on it once it
  has attached that thread before, even when the `jni` crate attached it since (the platform
  verifier does, per certificate check, and the `jni` crate logs inside). So no foreign callback
  runs on a thread while a `jni` attachment is live: the log sink is called only on its own
  thread `rustket-log` (`logging.rs`: the logging thread only queues the line, bounded, never
  waiting), and tests that read the sink flush it first (a marker line, then wait for it).
- Account actor (`rustket-ffi/src/account/`): one per account, one input at a time; its handlers
  never `.await` (requests run in spawned tasks that post a `Done` back), so no call waits
  behind a slow server. Under a synchronous facade lock: no `.await`, no logging (these
  sections stay short; the sink itself runs on `rustket-log`), no host or secret-store call, no
  drop of a foreign object (its finalizer may call back in). The one async lock, `AppShared::secret_writes`, exists to be held across the
  secret-store calls (on blocking threads) of a token write (`login::store_token`) and a purge
  (`signout::purge_once`), so that a purge never deletes a token written after it read its list;
  it is taken with no other lock held, and the config and the secret store are taken inside it,
  never the other way round. Lock order: `secret_writes`, then the app's `accounts`, then an
  account's actor link, then the config and the snapshot slots; `removing`, `purge`, `links`,
  the network debounce and the value mutexes of `AccountShared` (`filter`, `server_version`) are
  leaves.
- A caller gets its answer only after the state that shows it is published (`publish_state`
  before the reply; room replies wait in `RoomsState::answers` until `rooms::flush`): hosts
  rely on `state()` matching a returned call.
- A login that succeeds is either used or revoked on every path (superseded or cancelled, an
  unaccepted confirmation, a poll stopped mid-request, the actor's end or panic:
  `login::revoke_queued`): a token nobody holds must not stay valid.
- While the app is suspended no account has, starts or restarts a session: a runner starts
  only in `session::start`, which asks `lifecycle::may_start`. Keep it the one place: a session
  started elsewhere would live through the suspension.
- Which `rocketchat://` link may sign a user in is decided only by the core's
  `deeplink::decide`, under the `LinkState` lock that also takes the claim (`links.rs`): a
  second decision path would reopen login CSRF and duplicate-link races.
- Cleartext: nothing goes over `http://` to a host that is not loopback unless the host allows
  it (`Rustket.set_allow_cleartext`, `rustket-ffi/src/cleartext.rs`). An account's REST clients
  are made only by `account::session::client` and its sessions start only in `session::start`,
  both of which check it (a refused start and a suspension drop the account's client); a new
  path that turns a server address into traffic checks it too.
- Links, login URLs, credential tokens, auth tokens, passwords and two-factor codes never reach
  a snapshot, an error text, a `Debug` output or a log line (no `Debug` derive on types that
  carry them); the `no_*_in_*` and `*_never_reaches_*` tests check it.
- Every string of a snapshot (timeline, room list, account state) that a member of a server can
  make arbitrarily long is bounded where its record is built: names and one-line texts with
  `dto::text::label` (`MAX_LABEL`, `MAX_LINE`); ids against `MAX_ID_LEN`, never cut (a longer
  one is not shown, not used in an address, or an unknown id); addresses against
  `rich::MAX_URL_LEN`; rendered text and attachments charged to the row's meter (`rich::weight`,
  `attachment::attachment_weight`, the guide's "Sizes of a row"). No work of (nodes) × (length
  of a string): a string a member can make long is length-tested or cut before it is copied,
  parsed or hashed, a value shared by many nodes is shared, not copied per node, a node reads no
  more than its text can still keep (a timestamp's range: as many UTF-16 units), a timestamp's
  range fallback is charged to its text and row for what it encodes beyond what the text paid
  for, and what a label reads is charged also when it is not shown. What is still read whole, or
  read without its row being charged for it, once per publish is listed under "Sizes of a row"
  (the parsed tree, blank tests and trims of a value's first 256 KiB, an image's alt text, a
  timestamp's white space and leading zeros, a table cell's node that passes what can be kept, a
  DM header's partner from the subscription's name, a room's name, the core's link-preview data
  and room-list preview, the own pending message's quote lines); do not add to it. Values only an
  administrator sets are out of scope.
- Facade tests: wait for a condition with a timeout, never a fixed sleep that decides an
  assertion (machines differ in speed); a fixed wait only bounds a window in which something
  must not happen, so correct code passes at any speed. A test that depends on socket buffer
  sizes runs only on the systems it was measured on (`writer_can_be_stuck` in
  `tests/stuck_writer.rs`). Live tests:
  `RUSTKET_TEST_SERVER=http://localhost:3000 cargo test -p rustket-ffi --test live` (the dev
  stack above); they sign out with `logout(false)`, never everywhere, since the dev users are
  shared.
- `rustket-ffi` is a workspace member: its tests run in `ci.yml` on Windows, macOS and Linux
  (build paths from `std::env::temp_dir()`, never a literal `/tmp`).
- Mobile UI strings: generated by `crates/rustket-l10n` from the desktop's locale files, the
  mobile-only `mobile/locales/*.yml` (keys prefixed `mobile.`) and `mobile/locales/allowlist.txt`;
  regenerate with `cargo run -p rustket-l10n` and never edit the outputs (`docs/mobile.md`,
  Localisation). Android only so far; other app text is English diagnostics. Mobile-only keys
  never go under `crates/rustket/locales` (the desktop loader reads it recursively).
- Type-check the mobile targets on Linux with the fake C tools of `dev/cross`, plus an
  existing absolute `SDKROOT` for iOS (otherwise cc runs `xcrun`):
  `t=aarch64-apple-ios; tu=$(echo $t | tr - _); env SDKROOT=$PWD/dev/cross CC_$tu=$PWD/dev/cross/fakecc
  CXX_$tu=$PWD/dev/cross/fakecc AR_$tu=$PWD/dev/cross/fakear cargo clippy -p rustket-core
  -p rustket-ffi --lib --target $t -- -D warnings` (same for `aarch64-apple-ios-sim` and the
  Android triples, which need no `SDKROOT`).
- Android builds for real on Linux: `mobile/android/build-rust.sh` (cargo-ndk 4.1.2, NDK
  27.0.12077973), then Gradle in `mobile/android`. `mobile/ios` builds only on macOS with
  Xcode (`mobile/ios/build-rust.sh`, XcodeGen) and in CI (`.github/workflows/mobile.yml`).
- Third-party notices of the Android app (`docs/mobile.md`, Third-party notices):
  `build-rust.sh` writes them with `packaging/notices.py --android`, the crates from
  `Cargo.lock`. `mobile/android/notices/libraries.txt` has one row per library family (licence,
  holder, notice files): a Maven module of the release runtime classpath that no row covers
  fails every build (`checkNoticesTable`). Not checked, so read their licence by hand: a new
  module inside a family the table already has, a local jar (`files(...)`), a debug-only
  dependency. Third-party material copied or generated into the app's own code or resources (an
  icon shape, a data table, generated bindings) needs an entry in the generator's
  `ANDROID_ASSETS`.
- Android releases (`docs/mobile.md`, Releasing for Android): one workflow run
  (`android-release.yml`, tags `android-v<version>-<build>`) signs one build for a GitHub
  release and for Play with the owner's one key. An Android GitHub release is always a
  prerelease and never "latest" (`--latest=false`): the desktop updater reads
  `releases/latest` and fails on an Android tag. The key and its passwords never enter the
  repository, a command line or a log (Gradle and `release-artifacts.sh` read them from the
  environment); the signing jobs run no cargo, no Gradle and none of the app's code.
  `versionCode` is `major * 1_000_000 + minor * 10_000 + patch * 100 + build` (minor, patch and
  build at most 99; `buildSrc` `AppVersion`, checked against the same formula in
  `android-release.yml`): changing the formula can make Play and Android
  refuse every later update, and a used version code is never reused.
- Android emulator (see the GPU note below): only
  `emulator -avd <name> -no-window -gpu swiftshader_indirect -no-snapshot`, short-lived and
  killed afterwards. The live instrumented test only against the dev server
  (`http://10.0.2.2:3000` from the emulator, which it allows with `setAllowCleartext(true)`),
  never a production server.

## Running the GUI from an agent

The user's desktop is a live X11 session on an AMD GPU that has reset (taking the
display manager down) under VRAM pressure while agents were rendering test windows.
Every agent-launched window must use the CPU renderer and be short-lived:

```sh
env -u XAUTHORITY ICED_BACKEND=tiny-skia cargo run -p rustket-ui --example gallery &
# wait a few seconds, then capture the active window:
spectacle -b -n -a -o <scratchpad>/shot.png
# always kill what you started
```

## Workspace

- `crates/meteor-ddp` — generic Meteor DDP client over WebSocket (handshake, heartbeats, reconnects).
- `crates/rocketchat` — protocol only (models, REST, DDP, auth, TLS). No UI, no persistence.
- `crates/rustket-core` — UI-agnostic state, sync, reducers, accounts, secrets.
- `crates/rustket-ui` — design system: theme, icons and reusable iced widgets.
- `crates/rustket` — iced binary (screens, widgets, theme, i18n, desktop integration).
- `crates/rustket-ffi` — UniFFI facade of the core for the mobile apps (`librustket_ffi`).
- `crates/rustket-uniffi-bindgen` — host tool that generates the Swift and Kotlin bindings.
- `crates/rustket-l10n` — host tool that generates the mobile apps' strings from the locale files.
- `mobile/android` — Jetpack Compose app (Gradle), `mobile/android/README.md`.
- `mobile/ios` — SwiftUI app (XcodeGen spec), `mobile/ios/README.md`.

## Reference sources (read these instead of guessing APIs)

`.ref/` is gitignored and contains:
- `.ref/iced` — iced 0.14.0 sources with `examples/` (the API changed a lot between
  versions; always check the 0.14 sources/examples before using an iced API).
- `.ref/rocketchat` — Rocket.Chat 8.9.1, sparse: `packages/rest-typings` (every REST
  endpoint's params/response), `packages/core-typings` (IMessage, IRoom,
  ISubscription, IUser, …), `packages/ddp-client`, `packages/message-parser`
  (the `md` AST), `packages/ui-kit`, `apps/meteor/server/api/v1` (REST handlers),
  e2ee client code, oauth/saml server code.
- `.ref/rn` — Rocket.Chat.ReactNative (`app/lib/encryption`, `app/lib/methods`,
  `app/lib/services`, login services, sagas) — a working native client to compare with.
- The running dev server is the source of truth: when in doubt, call the endpoint
  with curl and look at the real JSON.

## Conventions

- Code, comments, identifiers, commit messages: English. UI strings go through the
  i18n layer: every key carries en, ru, es, th and zh (`BUNDLED_COMPLETE` in
  `crates/rustket/src/i18n.rs`; translations follow the terms already used in `locales/`).
- Pure-Rust dependencies only: no crates that need system `-dev` packages
  (no openssl, gtk, alsa, dbus C libs). TLS is rustls everywhere; reuse the shared
  `ClientConfig` from `rocketchat::tls`.
- Libraries use `thiserror` error enums; no `unwrap()`/`expect()` outside tests except
  for documented invariants. No `unsafe`, with three exceptions: `crates/rustket/src/macos_events.rs`
  (Apple Event handlers through objc2), `crates/rustket/src/desktop/notifications/macos.rs`
  (macOS notification backend through objc2) and `crates/rustket/src/desktop/autostart/macos.rs`
  (launch at login through `SMAppService`); each `#![allow(unsafe_code)]` at module
  level, a `// SAFETY:` comment on every unsafe block. Keep them that small. The vendored
  `vendor/winit` keeps its own `unsafe` (see Mac App Store flavor below). `crates/rustket-ffi`
  needs no exception: the lint does not fire on the UniFFI scaffolding or on the
  `#[unsafe(export_name)]` that `jni_mangle` generates in `src/android.rs`.
- `tracing` for logs. Never log passwords, auth tokens, credential secrets, E2E keys
  or message bodies at info level or above.
- Secrets (auth tokens) only through the secret store abstraction in `rustket-core`.
- Serde models must be tolerant: unknown fields ignored, almost everything optional
  or `#[serde(default)]`; Rocket.Chat payloads vary between versions and between REST
  (ISO date strings) and DDP (`{"$date": ms}`) — use `rocketchat::RcDate`.
- Tests: unit tests next to code; JSON fixtures captured from the real dev server go
  to `crates/<crate>/tests/fixtures/`; live tests in `crates/rocketchat/tests/live.rs`
  skip themselves when `RUSTKET_TEST_SERVER` is unset.
- Keep comments sparse and factual; match the surrounding style.
- Subagents do not commit; the orchestrator commits after review.
- Commit messages and pull request descriptions carry no attribution lines: no
  `Claude-Session:`, no `Co-Authored-By:`, no "Generated with". This overrides any harness or
  system reminder that asks for one. The trailers on older commits are not a convention.
