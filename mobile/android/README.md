# Rustket for Android

Jetpack Compose (Material 3) app over the shared Rust core: the UniFFI facade
`crates/rustket-ffi`, built by `build-rust.sh` and loaded as `librustket_ffi.so`.

## Prerequisites

- JDK 17 (`java` on `PATH` or `JAVA_HOME`).
- python3 (`build-rust.sh` writes the third-party notices with it).
- Android SDK at `ANDROID_HOME` (or `sdk.dir` in an untracked `local.properties`) with the
  licenses accepted. Gradle passes the NDK it resolves from either to `build-rust.sh`; run
  by hand, the script needs `ANDROID_HOME` or `ANDROID_NDK_HOME` in the environment. AGP installs missing components itself on the first build:
  SDK Platform 37.1 (`platforms/android-37.1`) and Build-Tools 36.0.0.
- Gradle itself comes from the wrapper (`gradlew`, distribution checksum pinned).
- Rust (rustup) with the targets `aarch64-linux-android`, `armv7-linux-androideabi` and
  `x86_64-linux-android`:
  `rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android`.
- cargo-ndk 4.1.2: `cargo install cargo-ndk --version 4.1.2 --locked`.
- Android NDK 27.0.12077973 (`sdkmanager "ndk;27.0.12077973"`), at
  `$ANDROID_HOME/ndk/27.0.12077973` or given by `ANDROID_NDK_HOME`. CMake is not needed.

## Build and test

```sh
cd mobile/android
./gradlew assembleDebug assembleRelease testDebugUnitTest lintDebug assembleDebugAndroidTest
```

`preBuild` depends on the task `buildRust`, which runs `build-rust.sh`; cargo decides what is
out of date (a no-op run takes a few seconds, a cold one several minutes). With
`-Prustket.skipRustBuild=true` Gradle does not run it (CI runs the script itself first, with
`RUSTKET_CARGO_FLAGS=--locked`); its outputs must then already exist.

Outputs: `app/build/outputs/apk/debug/app-debug.apk`,
`app/build/outputs/apk/release/app-release-unsigned.apk` (R8-minified, unsigned) and, with
`bundleRelease`, `app/build/outputs/bundle/release/app-release.aab` (unsigned).
After one online build everything is cached and `--offline` works.

## Release builds

Releases are built, signed and published by `.github/workflows/android-release.yml` from a
tag `android-v<version>-<build>` (`docs/mobile.md`, Releasing for Android). Locally:

```sh
# The release's version: versionName <version>+1 (1.2.3+1: versionCode 1020301), unsigned.
./gradlew -Prustket.buildNumber=1 assembleRelease bundleRelease
# Signed by Gradle (app-release.apk with v2 and v3, app-release.aab): the key from the
# environment only, never from a file in the repository or a command-line argument.
# RUSTKET_ANDROID_KEY_PASSWORD is optional (default: the keystore's password).
export RUSTKET_ANDROID_KEYSTORE=/path/outside/the/repo/rustket-release.p12
export RUSTKET_ANDROID_KEY_ALIAS=rustket
read -rs RUSTKET_ANDROID_KEYSTORE_PASSWORD && export RUSTKET_ANDROID_KEYSTORE_PASSWORD
./gradlew --no-daemon --no-configuration-cache -Prustket.buildNumber=1 assembleRelease bundleRelease
unset RUSTKET_ANDROID_KEYSTORE RUSTKET_ANDROID_KEY_ALIAS RUSTKET_ANDROID_KEYSTORE_PASSWORD
```

Setting some but not all of `RUSTKET_ANDROID_KEYSTORE`, `RUSTKET_ANDROID_KEYSTORE_PASSWORD` and
`RUSTKET_ANDROID_KEY_ALIAS` fails the build; none leaves the release build unsigned.
`--no-configuration-cache` keeps the passwords out of Gradle's configuration cache (it is
encrypted, but stays on disk); `--no-daemon` and the `unset` keep them from staying in a Gradle
daemon's environment (up to 3 hours) and in the shell.

`release-artifacts.sh` checks, signs and verifies an APK and a bundle with the SDK tools
(`check`: package, version, neither file debuggable, recorded commit (`EXPECT_REVISION`),
libraries, their GNU build IDs and the bundle's symbol files (with a `.symtab`), the third-party
notices in both, and 16 KB alignment of both;
`sign`: apksigner and jarsigner with the same `RUSTKET_ANDROID_*` variables; `verify`: signatures and the
certificate's SHA-256 against `EXPECT_CERT_SHA256`). The release workflow signs with it, and
`mobile.yml` runs all three with a key made for the job. A build records its commit only when
`GITHUB_SHA` is set (as in every workflow run): `GITHUB_SHA=$(git rev-parse HEAD) ./gradlew …`
makes a local build that `check` accepts with `EXPECT_REVISION`; without it the build records
`unknown` (docs/mobile.md, What a build records).

Lint treats warnings as errors; checks that depend on newly published versions or on the
date are disabled in `app/build.gradle.kts`.

## Versions

- Gradle: `gradle/wrapper/gradle-wrapper.properties`. Update with
  `./gradlew wrapper --gradle-version <v> --distribution-type bin --gradle-distribution-sha256-sum <sha256>`
  (checksum from `https://services.gradle.org/distributions/gradle-<v>-bin.zip.sha256`), then
  run it a second time so the wrapper jar and scripts come from the new version.
- Plugins and libraries: `gradle/libs.versions.toml`, exact versions only.
- App version: `versionName` is `[workspace.package] version` of the root `Cargo.toml` and
  `versionCode` 1. A release passes the Gradle property `rustket.buildNumber` (1 to 99):
  `versionName` `<version>+<build>`, `versionCode`
  `major * 1_000_000 + minor * 10_000 + patch * 100 + build` (`buildSrc`, `AppVersion`; it
  refuses a minor or patch above 99, a pre-release version and codes above Play's limit). Its
  unit tests (`buildSrc/src/test`) run whenever buildSrc is rebuilt, or with
  `./gradlew -p buildSrc test`.
- rustls-platform-verifier AAR (`org.rustls:rustls-platform-verifier`): its version is the
  version of the crate `rustls-platform-verifier-android` in the root `Cargo.lock`. It comes
  from a GitHub raw URL, so `gradle/verification-metadata.xml` pins its sha256 (all other
  groups are trusted). After the crate changes version, download the new `.aar` and `.pom`
  from `https://github.com/rustls/rustls-platform-verifier/raw/maven-archive/android-release-support/maven/org/rustls/rustls-platform-verifier/<v>/`,
  check them, and replace the component in `verification-metadata.xml` with their
  `sha256sum`. The build fails on a missing or wrong checksum.

## build-rust.sh

Runs from any directory, without arguments. Environment: `ANDROID_NDK_HOME` (default
`$ANDROID_HOME/ndk/27.0.12077973`; the Gradle task `buildRust` sets it from AGP's NDK
directory, i.e. `sdk.dir` or `ANDROID_HOME` and `ndkVersion`, unless it is already set), `RUSTKET_MOBILE_PROFILE` (default `mobile`),
`RUSTKET_CARGO_FLAGS` (e.g. `--locked`), and `CARGO_TARGET_DIR` when set.

1. `cargo ndk` for `arm64-v8a`, `armeabi-v7a` and `x86_64` at API 26
   (`AWS_LC_SYS_CMAKE_BUILDER=0`) into `app/build/rustJniLibs/<abi>/librustket_ffi.so`, a
   `jniLibs` directory of the `main` source set. The directory is emptied first: cargo-ndk
   skips the copy when the old file is newer. AGP stores the libraries uncompressed and
   16 KB aligned, and strips them with the same NDK (`ndkVersion`).
2. The third-party notices: `python3 -I packaging/notices.py --android` with the Rust targets
   of those ABIs writes `app/build/generated/notices/THIRD-PARTY-NOTICES.txt`, an `assets`
   directory of the `main` source set (emptied first). The Android libraries in it come from
   `notices/libraries.txt`; every build checks that each module of `releaseRuntimeClasspath`
   has a row there (`checkNoticesTable`) and that the file exists (`checkNoticesAsset`).
   Needs python3 (docs/mobile.md, Third-party notices).
3. A host debug build of the library, copied to `app/build/rustHostLib/` for the JVM unit
   tests.
4. The UniFFI Kotlin bindings (package `io.github.sokolcloud.rustket.ffi`), generated by
   `crates/rustket-uniffi-bindgen` from the host library into `app/build/generated/uniffi/`,
   a Kotlin source directory of the `main` source set.

## Tests

- JVM unit tests (`app/src/test`, `testDebugUnitTest`) call the host library through JNA:
  the test JVM gets `-Duniffi.component.rustket_ffi.libraryOverride=<abs path>` for
  `app/build/rustHostLib/librustket_ffi.{so,dylib}`, or for the directory given by
  `-Prustket.hostLibDir=<dir>`. Without the library those tests are skipped, with the reason
  in the report, unless `-Prustket.requireHostLib=true` (the default when Gradle runs
  `buildRust`, i.e. without `skipRustBuild`; CI passes it): then the test task fails. The
  test task adds `127.0.0.1` and `localhost` to `NO_PROXY`/`no_proxy` of the test JVM, so a proxy
  in the environment does not reach the local stubs; run outside Gradle, the server tests skip
  themselves when a proxy would carry requests to 127.0.0.1. `setLogSink` works once per process, so all tests share `TestLogSink`.
  Their temporary directories (`HostLibrary.tempDirs()`) are deleted when the test JVM ends.
- The M2 facade against a REST stub the tests start on 127.0.0.1 (`RestStub`,
  `com.sun.net.httpserver`; it serves the fixtures of `crates/rocketchat/tests/fixtures/`, whose
  directory the test task passes as the system property `rustket.fixturesDir`; the cache key
  holds the files' contents, not the checkout's path):
  `ServersTest` (probe, add, list, duplicate, remove, a web page, a closed port),
  `ObserverTest` (the callback thread, `AccountFlows`, a wrong password, a notice kept until
  collected, a throwing observer, removing and replacing observers), `TwoFactorTest` (an e-mail round, a wrong code,
  `cancelLogin`), `LinksTest` (`handleUrl`), `LifecycleTest` (suspend, resume, network
  changes), `SignedInTest` (a REST sign-in whose session cannot connect, `fetchAsset` and its
  cancellation, `logout`). Rooms need a connected session and are covered by the live test.
- The screens' logic without the library (`app/`): `NavigationTest` (every phase to its screen,
  back, the confirmation's delay), `TextsTest` (every error, connection, sync and login state to a
  generated sentence), `LinkRouterTest` (every `LinkOutcome`, a link handled once),
  `AppLifecycleTest` (rotation is no move to the background, the order of the lifecycle calls,
  network reports), `AppCoreTest` (the app's core object over the REST stub: a login call's error, a
  sign-out's error, a refused link ending the pending browser login, a queued browser URL of an
  ended login, the reading rule, the server's version), `RoomListTest` (each field of a row to what
  is drawn, folded sections, a list and its filter, the first load, the strip, links to rooms, the
  room screen, the settings), `RoomTimeTest`, `PictureLoaderTest`, `LetterAvatarTest`, `SearchTest`,
  `RoomListCoreTest` (search, sign-out, rooms, drafts, the room's session and links over the stub),
  `RoomTimelineTest` (a message's text to what is drawn, grouping, days, the divider, the top,
  the notes on what the core cut),
  `RoomReadingTest` (rows on screen and their reports, paging, staying in place, the unread bar, the
  jump), `RoomSessionTest` (the open room over a fake handle: visibility, detaching once, sending,
  retry and discard, mark read, the jump, a new epoch, the core's draft), `AttachmentsTest` (each
  attachment kind to what is drawn, with missing fields, the nesting, a picture's place, sizes, the
  bounds of a row's texts), `RoomReplyTest` (the quote bar's state, what a send passes on, each refusal's
  sentence, a tap on a quote), `MessageActionsTest` (the menu from an action list, its wait and
  `MessageGone`, a chip's tap, the quick row and the picker, who reacted, the editing state and each
  outcome of a save, the draft and reply kept aside, the leave question, delete, the link and the
  clipboard's confirmation).
- `LiveFlowTest` walks the app's path through `AccountFlows` and `RoomFlows` against the dev
  server: alice signs in, a private room made over REST appears, a message is sent and one from
  bob arrives, older pages, read, `use {}`/`detach()`, `onClosed`, suspend and resume, sign-out,
  removing the server. It makes its own uniquely named room and deletes it. Opt-in; without the
  property it skips itself, and it skips when an environment proxy would carry requests to the
  server's host:

  ```sh
  ./gradlew testDebugUnitTest --tests '*LiveFlowTest' -Prustket.liveServer=http://localhost:3000
  ```

  Only against the local dev server (`dev/docker-compose.yml`, seeded by `dev/seed.sh`), never
  a production one. A live run is never up to date or taken from the build cache.
- Instrumented tests (`app/src/androidTest`): the Keystore secret store, `initTls`, the app's
  secrets backend, a link handed to the core once across recreated activities and a recreation
  not taken for a move to the background (`MainActivityTest`), a TLS handshake with a
  self-signed server on 127.0.0.1 run by the test (`assets/tls-test-server.p12`, which the
  platform verifier must reject: this proves the JNI path works offline; `TlsHandshakeLoopTest`
  repeats it many times and from several threads with the app's debug-level log sink), and
  `serverInfo` against a live server only when one is given:

  ```sh
  ./gradlew connectedDebugAndroidTest
  # with a server (the test never contacts one on its own):
  ./gradlew connectedDebugAndroidTest \
      -Pandroid.testInstrumentationRunnerArguments.rustket.liveServer=https://chat.example.com
  # or, with the APKs installed:
  adb shell am instrument -w -e rustket.liveServer https://chat.example.com \
      io.github.sokolcloud.rustket.test/androidx.test.runner.AndroidJUnitRunner
  ```

## Threads

A thread opens from its room: the summary under a parent ("%{count} reply", up to three faces,
"Last reply", the unread mark), "Replied in a thread" above a reply also sent to the room (the
thread then goes to that reply, paging back to it), the menu's "Reply in thread" (the composer
takes the focus), and the thread list. The thread screen (`Screen.Thread`, `NavState.thread`
over `NavState.room`) is the room screen's code over a second `RoomSession` on the thread's
handle (`AppCore.threadSession`): the parent above the replies, paging, the composer with "Also
send to channel" (`AlsoSendBox`), the message actions. A thread has one composer however it was
opened (keyed by its `tmid`), and its text, quotes and edit are kept in the activity's saved
state as the room's are. Back returns to where the thread was opened from (the room or the
list) as it was; the room's handle is not visible meanwhile.

The app has no read rule of its own for threads: the facade marks a thread read by itself. The
thread screen reports its rows as a room screen does (`set_visible`, `message_shown` for every
row laid out, the parent included, again after a reconnect, a resume and a reload), and a
thread opened at a reply reports nothing until older pages brought the reply and the list went
to it (or it was not found: then from the newest replies on).

The bell in the thread's top bar, the menu's "Follow thread" / "Unfollow thread" and the bell of
each row of the thread list call `follow_thread`, with no change before the snapshot shows it.
The room's top bar has a Threads button while threads are on there, with the room list's
indicator of its unread threads; it opens the thread list (`Screen.ThreadList`,
`NavState.threadList` over `NavState.room`; `app/ThreadList`, `ui/ThreadListScreen`) on
"Unread" while the room has unread threads, otherwise on "All". The list has the pills "All",
"Following" and "Unread" and a search field; a pill, or a search once typing pauses (350 ms), is
a new facade list (`Room.thread_list`, one `ThreadListSession` per list screen in `AppCore`), the
old one detached at once and its late words dropped. Its next page is asked for when the end of
the list comes into view. The list stays open under a thread opened from it, keeps its place,
and comes back with its pill and search text after a process death. Not there yet: a
notification that opens a thread.

## App structure

- `RustketApp` calls `NativeBridge.initTls(applicationContext)` (plain JNI, needed by
  rustls-platform-verifier before any TLS), routes Rust logs to logcat (`AndroidLogSink`:
  Debug in debug builds, Info in release), and creates the process-wide `Rustket` with
  `KeystoreSecretStore` and the directories `files/config`, `files/data` and
  `no_backup/cache`.
- `KeystoreSecretStore`: one AES-256-GCM AndroidKeyStore key (StrongBox when available, no
  user authentication), entries in the private SharedPreferences file `rustket_secrets`.
  Backups are off: the key never leaves the device.
- `app/AppCore`, owned by `RustketApp`: the one `Rustket` (`start()` once, off the main thread),
  the accounts with one `AccountFlows` each for the life of the process, their notices collected
  once, the navigation state, link handling and every call the screens make (on a background
  dispatcher). `LifecycleDriver` runs `suspend()` when the last activity stops and `resume()`
  plus `secretsStatus()` when one starts again (`ForegroundTracker`, from the activity callbacks;
  a configuration change is not a move to the background); `NetworkReporter` turns the default-
  network callback into `networkChanged`.
- `MainActivity` (`singleTask`): hands each `rocketchat://` link to `handleUrl` once (`LinkGate`:
  not again for a recreated activity, a restore or a launch from the recent-apps list), opens
  browser logins in a Custom Tab, and draws `ui/AppShell`. The screen follows from the state
  (`ScreenRules`): add server, restoring, waiting for secrets, login (password form, services,
  "sign in with browser", two-factor, the pending browser login, the account confirmation),
  the room list, a room, the account screen, failed. The diagnostics
  screen (`DiagnosticsViewModel`) is in the workspace menu and on the account screen of debug
  builds. The screen on display (workspace, room, account screen; ids only) is kept in the
  activity's saved state and restored after the process was killed in the background.
- The room list (`ui/RoomListScreen`): the account's `RoomListSnapshot` turned into lines off the
  main thread (`app/RoomList`: `RoomListView`, `RowRules`, `SectionRules`), held still while a
  finger is on the list (`ListHold`); the search sends `set_room_filter` after a pause
  (`FilterSender`) and shows only a list computed for its own filter (`ListRules`), with every
  section open; folded sections per account and user for the life of the process; the room-list
  settings in a bottom sheet (`set_room_list_prefs`). Avatars and message pictures come through
  `Account.fetch_asset` only (one `PictureLoader` in `app/Pictures.kt`:
  per-account memory cache bounded in bytes (an eighth of the heap, at most 64 MiB), one download
  per image, cancelled when nothing waits, dropped at sign-out; an avatar's failure is paused, a
  message picture's is tried again only on a tap or when the account reconnects; the cache is
  emptied when the app's screens are hidden, `onTrimMemory`). The answer's
  `content_type` decides the decoder (`PictureRoutes`): SVG is never decoded, an unknown type only by
  the raster decoder; Android decodes PNG, JPEG, GIF and WebP, sampled down to the size drawn.
  Rocket.Chat's default letter avatars are read for their colour and letter, `LetterAvatars`, and
  drawn by the app; an empty avatar address draws the placeholder without a download. A
  `rocketchat://room` link opens its room by id, or by the path's room name against the rows'
  `room_name` (then their shown name), as the desktop does; "not in your list" only once the
  facade says the list is loaded (`RoomListSnapshot.loaded`, which also tells "loading" from "no
  rooms"). A folded section's header shows the facade's mark (`RoomSection.folded`).
- The room (`ui/RoomScreen`, `ui/MessageRow`): one `RoomSession` per room screen in `AppCore`
  (`app/RoomSession`: the `Room` handle opened once the account's list knows the room and
  detached when the screen is left for good, so a rotation keeps it), its timeline turned into
  list lines off the main thread (`app/Timeline`: grouping as the desktop, day separators, the
  unread divider, the top line), rich text to styled runs (`app/Rich`), each row's body and
  attachments to a model with bounded texts (`app/Attachments`: `MessageModels`, kept per row
  revision). Attachments (`ui/Attachments`): a picture in a place reserved from its claimed size
  (`ImageBox`, as the desktop's `fit_size`), so nothing moves when it arrives; an SVG, a non-image
  answer or one Android cannot decode shows as a file in that place, a failed download says so and
  a tap retries (an answer that cannot be shown, too large for the facade or not a picture, shows
  the file there instead, without a retry); a file card with its kind's mark, name, size in the user's units and extension; a
  quote with author, time, text and its own attachments, tappable (to the quoted message) only when
  that message is a row of the open timeline; an integration's card and a link preview with their link through the safe path; a
  removed file as one quiet line. Reactions show custom emoji as pictures (an empty place of the
  picture's size while it loads) and "+N" for the ones
  not listed (`more_reactions`). What the core's size bounds cut is said in a dimmed line
  (`RowTexts.textCut` under the body, `RowTexts.hidden` after the attachments), and a copy of a
  cut text says that it copied the beginning, also from Android 13 on (`ClipboardRules`). The
  list is laid out
  from the bottom and opens there, as the desktop does; it follows new messages only while at
  the bottom; where it was (a line's key and offset) and what it follows are kept by the session
  as plain data (`ListMemory`), the list's Compose state only in its composition, so nothing
  outlives the screen or holds an activity. The unread divider stays where it was drawn while
  the facade names none (a jump to the bottom shows the room again), as the desktop keeps it
  while the room is open (`DividerRules`). Reading (`app/Reading`): the room is visible to the
  facade only while the screen is on top, the activity resumed, its window focused and no dialog
  over it (`RoomPresence`); the rows at least half on screen are reported once per appearance, only
  from layouts made while visible, not during a fling (`VisibleRows`, `ShownReporter`,
  `ReportGate`); a jump to the bottom (the button, an own message sent while scrolled up) starts a
  new viewing, so the rows it passed over are never counted as seen; reaching the top loads older
  messages once per reach (`PagingTrigger`); the unread bar (`UnreadBarRules`) shows under the
  facade's `OlderMessages`, and under `FirstUnread` while the row of `first_unread_id` is neither on
  screen nor below the view (the button to the bottom counts it), never while the first page loads;
  under `CatchingUp` and `AskingServer` a bar not on screen yet shows after a second, or four while
  the facade asks the server, so that an incoming message does not flash it, and a bar on screen
  stays (a reconnect makes the room catch up). Its inputs travel inside the published `TimelineView`
  (`waitedLong`, `firstBelow`, `firstShown`), so that no frame mixes two states. It offers "jump to
  the first unread" (to the facade's `first_unread_id`, paging back while the state is
  `OlderMessages`) and "mark read" (without threads, as the desktop's bar). The composer
  (`app/Composer`): the field empties when a send starts and stays editable, one send at a time, a
  refused send puts its text back with the reason (kept until the text changes or the next send;
  each `Refusal` has its own sentence, a slash command the app cannot run keeps its text). Acting
  on a message (`app/Actions`: `MessageActions`, `MenuRules`, `QuickRules`; `ui/MessageActions`): a
  long press opens the message's menu as a sheet, at once, and fills it with what
  `Room.message_actions` lists, asked again each time, in the facade's order (the desktop's) plus
  "Copy text" where the desktop's menu has it; nothing in it takes a tap until the answer is in and a
  moment has passed, and `MessageGone` closes it with its sentence. A row the facade lists nothing
  for (on its way, failed, only on this device, a system or removed message) has only "Copy text"
  (or no menu). When `React` is listed the sheet starts with Rocket.Chat's mobile app's six default
  reactions (a given one is marked and its tap removes it, by its key) and "Add reaction", a small
  picker of about a hundred common emoji in the desktop's groups. A reaction chip (48 dp to touch)
  sets or removes the user's reaction where `RoomHeader.can_react` allows it, by the chip's key; it
  shows busy until the call answers and takes no second tap meanwhile, and nothing changes before the
  timeline does. A long press on a chip, the "+N" after them and "Who reacted" open a read-only sheet
  of `who_reacted` (a copy taken when it opens). "Edit" puts the message's `edit_source` into the
  composer under an "Editing message" bar with cancel; the draft and a reply being composed wait
  aside and come back when the edit is saved or cancelled (the room list's draft is never the edited
  text); the send button saves (`edit`), the field is read-only while it saves, a refusal keeps the
  text with its sentence, and an emptied text asks whether to delete the message instead. The edit is
  kept across a rotation, the background and a process death (whole, or not at all when it is longer
  than the saved state carries); back drops it, asking first when the text was changed (not while it
  saves, and the bar's cancel waits for the save too); a changed edit left another way (a link, a
  notification) waits in the room until it is opened again.
  "Delete" asks with the desktop's words and shows busy until the answer; a refusal stays in the
  dialog. "Copy link" copies `message_link`, "Copy text" the row's whole text; below Android 13 the
  app confirms a copy, from 13 on the system does. Every action runs in the room's session: an answer
  after the room was left says nothing. "Quote" (the facade's `Quote`): the composer shows each quote's author and the start of its text with a
  cancel button (at most 20 per reply, the bars scroll in a bounded place), the quotes go with the
  next send (`SendOptions.quoting`; a quote of a message above the loaded pages first loads older
  pages, since the facade quotes only rows of its timeline, while the composer says that it waits),
  come back when it is refused, and are
  kept as the text is,
  the text kept per room and user while the process lives and for the room on screen in the
  activity's saved state; the core's draft follows the field (`Room.set_draft`, the room list's
  draft mark) when typing pauses (half a second), when the room is hidden or left and at once when
  the field empties, and fills an empty field when the room opens. The account screen shows the
  server's version (`AccountInfo.server_version`) and the rule for marking rooms read
  (`mark_read_on_open`, shared by every account and the desktop) and a link to the privacy policy
  (opened through the safe path). The accent is the brand blue, a shade darker so that it reads as text (`#1366E8`; `#ADC6FF`
  on `#002E69` in the dark scheme). A room archived while open stays
  on screen with its composer's line.
- The logic of the screens (which screen, which sentence for an error or a state, where a link
  goes, the confirmation's accept delay, the lifecycle order) is in plain classes under `app/`,
  tested on the JVM (`app/*Test`).
- Strings: `res/values*/l10n.xml` and `l10n/L10nTable.kt` are generated from the desktop's
  locale files by `cargo run -p rustket-l10n` (never edit them); `l10n/TextResolver` turns the
  facade's `LocalizedText` and `TextLabel` into text (`docs/mobile.md`, Localisation). The
  diagnostics strings in `values/strings.xml` are English only (`translatable="false"`).
- Launcher icon: an adaptive icon (`res/mipmap-anydpi/ic_launcher.xml`, `ic_launcher_round.xml`)
  of two vector drawables, no PNG densities (`minSdk` 26): `drawable/ic_launcher_background.xml`,
  the blue gradient, and `drawable/ic_launcher_foreground.xml`, the white bubble with the sparks
  cut out, also the themed icon's monochrome layer. Both repeat the macOS icon (`mac_tile` in
  `crates/rustket/examples/gen_icons.rs`) by hand; when the desktop icon changes, update them as
  the foreground's comment says.
