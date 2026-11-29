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
```

Dev accounts: `admin` / `adminpass` (admin), `alice` / `alicepass`, `bob` / `bobpass`,
`carol` / `carolpass` (email 2FA). Mailpit (emails, e.g. 2FA codes): http://localhost:8025.
OpenID: Keycloak on http://localhost:8081 (realm `rustket`, user `kcuser` / `kcpass`),
wired as Custom OAuth `keycloak` by `dev/setup-oauth.sh` (idempotent). The dev
server is shared: never leave `Accounts_OAuth_Custom-Keycloak` disabled, revert any
other global setting you change in a test. Setting writes (`POST settings/<id>`) need the
headers `x-2fa-method: password` and `x-2fa-code: <sha256 hex of the admin password>`.
Dev-server state: `Livechat_enabled` true (routing `Auto_Selection`, no departments),
`E2E_Enable` false (only the opt-in `RUSTKET_TEST_E2E=1` live test turns it on briefly).
MongoDB is 7.0 because 8.0 refuses to start on Linux kernel ≥ 6.19.
Live tests must create their own uniquely named rooms/messages and never depend on
state left by other tests.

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
- Facade rules: every exported async fn runs through `runtime::run`, which aborts the task when
  Kotlin cancels and never on Swift: a side-effecting call (login, send) needs a variant that
  runs to completion. Every method of a foreign-implemented trait returns a `Result` (a
  throwing host otherwise panics the Rust side). No lock is held while a host callback runs or
  while the last reference to a foreign object is dropped (its deinit or finalizer may call
  back in). The text field of an error variant is named `reason` (Kotlin exceptions cannot have
  a field named `message`); never a secret in an error text or a log line, and no user input
  echoed into one (a server address may carry a password). UniFFI is pinned to the same exact version
  (`=0.33.0`) in `crates/rustket-ffi` and `crates/rustket-uniffi-bindgen`.
- `rustket-ffi` is a workspace member: its tests run in `ci.yml` on Windows, macOS and Linux
  (build paths from `std::env::temp_dir()`, never a literal `/tmp`).
- Mobile UI strings: until the generator (`docs/mobile.md`, Localisation) exists, only English
  diagnostic strings in `strings.xml` or SwiftUI. Mobile-only keys never go under
  `crates/rustket/locales` (the desktop loader reads it recursively).
- Type-check the mobile targets on Linux with the fake C tools of `dev/cross`, plus an
  existing absolute `SDKROOT` for iOS (otherwise cc runs `xcrun`):
  `t=aarch64-apple-ios; tu=$(echo $t | tr - _); env SDKROOT=$PWD/dev/cross CC_$tu=$PWD/dev/cross/fakecc
  CXX_$tu=$PWD/dev/cross/fakecc AR_$tu=$PWD/dev/cross/fakear cargo clippy -p rustket-core
  -p rustket-ffi --lib --target $t -- -D warnings` (same for `aarch64-apple-ios-sim` and the
  Android triples, which need no `SDKROOT`).
- Android builds for real on Linux: `mobile/android/build-rust.sh` (cargo-ndk 4.1.2, NDK
  27.0.12077973), then Gradle in `mobile/android`. `mobile/ios` builds only on macOS with
  Xcode (`mobile/ios/build-rust.sh`, XcodeGen) and in CI (`.github/workflows/mobile.yml`).
- Android emulator (see the GPU note below): only
  `emulator -avd <name> -no-window -gpu swiftshader_indirect -no-snapshot`, short-lived and
  killed afterwards. The live instrumented test only against the dev server
  (`http://10.0.2.2:3000` from the emulator), never a production server.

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
