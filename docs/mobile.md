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
| `mobile/android` | Gradle project, app `io.github.sokolcloud.rustket` ([README](../mobile/android/README.md)) |
| `mobile/ios` | XcodeGen spec and SwiftUI sources, app `io.github.sokolcloud.rustket` ([README](../mobile/ios/README.md)) |
| `.github/workflows/mobile.yml` | CI for both apps |

Bindings: Kotlin package `io.github.sokolcloud.rustket.ffi` (file
`rustket_ffi.kt`), Swift module `RustketCore` (`RustketCore.swift`, plus the C
module `RustketCoreFFI`: `RustketCoreFFI.h` and its module map). Both are
generated at build time and never committed (`crates/rustket-ffi/uniffi.toml`).

## State

| Milestone | Content | State on this branch |
|---|---|---|
| M0 | Library builds; `hello` from Swift and Kotlin; CI | Android: the library builds for three ABIs and the APKs assemble; the Kotlin calls pass in JVM unit tests against the host library. iOS: scripts, project and tests written, never built (no Mac used yet). CI workflow written, not run yet. |
| M1 | Core changes for mobile | Done for secrets, directories and the User-Agent. Moving the session runner, dispatcher and sync driver into core is in progress on `refactor/session-to-core` (see Lifecycle). |
| M2 | Facade: server, login, rooms, messages | Started: `server_info` and the secret store. No login, rooms or messages yet. |
| M3 | Minimal UI | Diagnostic screens only (version, secrets backend, ping). |
| M4 | Offline cache and lifecycle | Planned. |
| M5 | Push notifications | Designed (below), not implemented. |

### The facade today

Errors: `FfiError` (`Internal`, `InvalidArgument`, `Unsupported`,
`NotInitialized`, `InvalidUrl`, `Network`, `Timeout`, `Certificate { host }`,
`Tls`, `NotRocketChat`, `RateLimited`, `Unauthorized`, `Server`) and
`HostSecretStoreError` (`Unavailable`, `Failure`). Text fields are always
named `reason`. `rocketchat::Error` maps to `FfiError` in
`crates/rustket-ffi/src/error.rs`; every reason passes through
`rocketchat::session::log_safe` (control characters escaped, capped). An
unexpected foreign exception keeps only the first line of what the bindings
pass (Kotlin passes the whole stack trace). `InvalidUrl` never echoes the
input: an address with `user:password@` gets a fixed reason, other parse
errors only the parser's text.

Functions: `hello`, `ffi_version`, `set_log_sink`.

Object `Rustket`, one per process:

- Constructors: `with_host_secrets(dirs, secrets)`,
  `with_apple_keychain(dirs, access_group)` (`Unsupported` except on iOS),
  `with_memory_secrets(dirs)` (tests and previews). They check that the
  directories are absolute and start the runtime; they open nothing.
- `dirs()`, `set_connection_listener(listener)`, `ping(delay_ms)` (a
  placeholder that reports Connecting and Online).
- `secrets_status()`: opens the secret store on the first call (a probe
  write/read/delete), later calls retry the platform store while secrets are
  in memory. Call it at start, on return to the foreground and when protected
  data becomes available.
- `server_info(url)`: normalises user input and reads `/api/info`; a 404, an
  answer that is not JSON (a web page) or one without a version is
  `NotRocketChat`.

Android only, plain JNI: `NativeBridge.initTls(context)` (below). Until it
has succeeded, network calls return `NotInitialized`.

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
  overridden on the xcodebuild command line. Build numbers: `rustket.versionCode` (Gradle property) and
  `CURRENT_PROJECT_VERSION`, both 1 for now.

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
  futures on their own executors, so every exported async fn spawns its body
  with `runtime::run` and awaits only the join handle. Dropping the future
  (Kotlin cancellation) aborts the task; Swift ignores `Task.cancel()`, so on
  iOS the task always runs to the end. Side-effecting calls (login, sending)
  will need a variant that runs to completion on both platforms.
- **Callbacks return `Result`.** Every method of a foreign-implemented trait
  (`ConnectionListener`, `LogSink`, `HostSecretStore`) returns a `Result`;
  with a unit return a throwing host implementation panics the Rust side.
- **No lock held across a callback.** The facade clones the listener out of
  its mutex before calling it, and drops a replaced listener after releasing
  the lock (its finalizer may call back in). The core's `retry_keyring`
  follows the same rule (Secrets, Fallback).
- **Streams later as snapshots.** Room lists and timelines will reach the UI
  as whole snapshots or diffs pulled by the host, not as one callback per
  event (planned with M2).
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
(`LogForwarder`, debug and trace marked private). Debug builds pass `Debug`,
release builds `Info`, because debug and trace events include protocol frames
with message bodies. The transport targets of `rocketchat::LOG_FILTER_PINS`
(HTTP, TLS, WebSocket) are capped at their pinned level and never exceed
`max_level`: they log credentials at trace. An event the sink itself causes on
the same thread is dropped. Records of the `log` crate (rustls, the platform
verifier's certificate failures, reqwest, tungstenite, keyring-core) reach the
sink through `tracing_log::LogTracer`, installed by `set_log_sink`, with their
own target and the same filter.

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

## Build and test

Details, prerequisites and the app structure are in the platform READMEs.

**Android** (Linux or macOS; JDK 17, Android SDK, Rust Android targets,
cargo-ndk 4.1.2, NDK 27.0.12077973):

```sh
mobile/android/build-rust.sh      # librustket_ffi.so for arm64-v8a, armeabi-v7a, x86_64 (API 26),
                                  # the host library for JVM tests, the Kotlin bindings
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
(offline), and, with
`-Pandroid.testInstrumentationRunnerArguments.rustket.liveServer=<url>`,
`serverInfo` against a server.

**iOS** (macOS with Xcode 26, Rust iOS targets, XcodeGen 2.49.0):

```sh
mobile/ios/build-rust.sh          # static libraries (device, arm64 simulator), Swift bindings,
                                  # build/RustketCoreFFI.xcframework
cd mobile/ios && xcodegen generate
xcodebuild -project Rustket.xcodeproj -scheme Rustket -configuration Debug \
  -destination "platform=iOS Simulator,id=<udid>" test
```

**On Linux without a Mac**, the iOS code can only be type-checked, with the
fake C tools of `dev/cross` and `SDKROOT` set to an existing absolute path
(otherwise cc runs `xcrun`):

```sh
t=aarch64-apple-ios; tu=$(echo $t | tr - _)
env SDKROOT=$PWD/dev/cross CC_$tu=$PWD/dev/cross/fakecc CXX_$tu=$PWD/dev/cross/fakecc \
  AR_$tu=$PWD/dev/cross/fakear cargo clippy -p rustket-core -p rustket-ffi --lib --target $t -- -D warnings
```

**CI** (`.github/workflows/mobile.yml`, on pushes and pull requests that touch
the shared crates, `mobile/`, `Cargo.toml`/`Cargo.lock` or the workflow):

- `android` (ubuntu-24.04): installs NDK 27.0.12077973 if absent and
  cargo-ndk 4.1.2, validates the Gradle wrapper, runs clippy for
  `aarch64-linux-android` with `-D warnings` (the Android-only code is
  compiled out of `ci.yml`), `build-rust.sh` with `--locked`, then Gradle
  with `skipRustBuild` and `requireHostLib`: `assembleDebug
  assembleRelease testDebugUnitTest lintDebug assembleDebugAndroidTest`.
  Checks 16 KB alignment of `librustket_ffi.so` in the debug APK
  (`zipalign -c -P 16`) and of the LOAD segments of the 64-bit libraries
  (`llvm-readelf`, 0x4000), and uploads the debug APK (14 days).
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

## Localisation (planned)

Nothing is generated yet; the apps have a few English diagnostic strings.
The plan:

- A future workspace crate (e.g. `crates/rustket-l10n`) generates
  `Localizable.xcstrings` and Android `strings.xml` from
  `crates/rustket/locales/*.yml` (en, ru, es, th, zh), plus mobile-only files
  outside that directory (the desktop loader reads it recursively), with
  keys prefixed `mobile.`.
- Only an allowlist of keys is exported (exact keys, plural bases,
  `prefix.*`); desktop wording (windows, keyboard shortcuts, "click") and the
  `_fmt` date formats stay out.
- Plural groups (`_one`/`_few`/`_many`) map to CLDR categories per language
  (en, es: one and other; ru: one, few, many and other; th, zh: other);
  placeholders `%{name}` become numbered positional arguments, the count
  argument numeric.
- `zh` becomes `zh-Hans` on Apple and `values-zh` on Android.
- A test checks that the checked-in output equals the generator's, as
  `crates/rustket-core/tests/policy_templates.rs` does for the policy
  templates.

## Lifecycle (planned)

- The session runner, the session-event dispatcher and the sync driver live
  in the desktop crate today. They are being moved into `rustket-core` on the
  branch `refactor/session-to-core` (desktop behaviour unchanged, released to
  the desktop first) so that the facade can drive sessions the same way.
- **Suspend** (app to background): mark the workspace disconnected, drop the
  room watches, close the session with a timeout (a close can otherwise block
  on a full socket for up to the 60 s write timeout), flush the cache and stop
  writing.
- **Resume:** start a new session (a closed DDP client cannot reconnect) and
  run a delta sync (`subscriptions.get`/`rooms.get` with `updatedSince`, plus
  `chat.syncMessages` for open rooms) instead of a full initial load; re-watch
  open rooms. Always reconnect on resume: after a freeze the old socket may be
  silently dead while still reported as connected.
- Network changes call `reconnect_now`, debounced, since each call resets the
  backoff.
- `last_sync` is not persisted, so a cold start still does a full initial
  load.

## Open items and unverified points

- Nothing has run on a device or an emulator: not `initTls` or a TLS
  handshake on Android, not the Keystore store (the instrumented tests,
  including the offline TLS handshake test, are compiled only), not JNA on
  ART, not the R8-minified release build at runtime (checked statically in
  the dex). The legacy PKCS12 of the TLS test (3DES, SHA-1 MAC) was chosen
  for Android's PKCS12 loader; that it loads on API 26 is not verified.
- The iOS build is validated only by CI, which has not run yet: the bindgen
  on the thin-LTO static library, the exact native-static-libs list, the
  XcodeGen project (optional generated source, test target header search
  paths, `TEST_HOST`), the Swift test code.
- Keychain behaviour in an unsigned (ad hoc signed) simulator host: the test
  for `withAppleKeychain` only prints the backend it gets. The keychain path
  is type-checked only.
- CI: the runner images' Android SDK and NDK, `sdkmanager`, iPhone
  simulators and the XcodeGen zip layout are assumed, not verified from this
  repository. The action pins gradle/actions v6.4.1
  (`8da46b539cd8fe6ab27ca75128919a18d757604c`) and actions/setup-java v6.3.0
  (`d1374f8ac74474200d16ef8ecee22c7ae7a51880`) were checked against their
  release tags on 2026-11-29.
- The `server_info` tests (Rust and Kotlin) use servers on 127.0.0.1 and skip
  themselves only when a proxy set through environment variables would carry
  those requests (`HTTP_PROXY`/`ALL_PROXY` with `NO_PROXY` lacking
  127.0.0.1). reqwest also uses the macOS and Windows system proxy, which
  they do not check: on a developer machine with a system-wide proxy they
  fail instead of skipping.
- Cleartext: the core talks to `http://` servers, and Android's cleartext
  policy does not apply to its sockets (the manifest has no
  `usesCleartextTraffic`; the platform verifier AAR's network security
  config is the one that applies to Java code). Whether mobile refuses
  `http://` (except loopback or the dev server) is to be decided in the
  core's URL handling before login (M2).
- The OAuth return over the shared `rocketchat://` scheme is ambiguous when
  the official Rocket.Chat app is installed: iOS picks either handler,
  Android shows a chooser or uses a default, and the credential token and
  secret could reach the other app. Decide with M2: an app-specific scheme or
  a verified Universal Link / App Link for the return.
- `server_info` uses the default REST timeout (60 s per call); mobile may want
  a shorter probe.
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
  API 33 only `KeyPermanentlyInvalidatedException` is recognised. None of
  this has run on a device.
- iOS app version: `MARKETING_VERSION` in `project.yml` is kept by hand; CI
  only checks it against the Cargo version.
